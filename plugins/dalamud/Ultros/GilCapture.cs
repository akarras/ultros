using Dalamud.Game.Chat;
using Dalamud.Game.ClientState.Conditions;
using Dalamud.Game.Text;
using Dalamud.Game.Text.SeStringHandling;
using Dalamud.Game.Text.SeStringHandling.Payloads;
using Dalamud.Game.Inventory;
using Dalamud.Game.Inventory.InventoryEventArgTypes;
using Dalamud.Plugin.Services;
using FFXIVClientStructs.FFXIV.Client.Game;
using Ultros.Client;

namespace UltrosPlugin;

/// <summary>
/// Framework-thread read-only observer for player pocket gil, summoning-bell
/// retainer gil, UI context, and inventory deltas. Pointers never leave this class.
/// </summary>
internal sealed unsafe class GilCapture : IDisposable
{
    private static readonly HashSet<GameInventoryType> PlayerBagTypes =
    [
        GameInventoryType.Inventory1, GameInventoryType.Inventory2,
        GameInventoryType.Inventory3, GameInventoryType.Inventory4,
        GameInventoryType.Crystals, GameInventoryType.EquippedItems,
        GameInventoryType.ArmoryMainHand, GameInventoryType.ArmoryOffHand,
        GameInventoryType.ArmoryHead, GameInventoryType.ArmoryBody,
        GameInventoryType.ArmoryHands, GameInventoryType.ArmoryLegs,
        GameInventoryType.ArmoryFeets, GameInventoryType.ArmoryEar,
        GameInventoryType.ArmoryNeck, GameInventoryType.ArmoryWrist,
        GameInventoryType.ArmoryRings, GameInventoryType.ArmorySoulCrystal,
    ];

    private sealed record TimedItemDelta(GilItemDelta Delta, DateTimeOffset At);

    private readonly ClientWorker worker;
    private readonly RetainerCapture reader;
    private readonly Configuration config;
    private readonly GilTracker tracker;
    private readonly List<TimedItemDelta> recentItemDeltas = [];
    private readonly RetainerHistoryCapture history;
    private readonly Queue<GilSaleReceipt[]> pendingSales = new();
    private string? saleContext;
    private DateTimeOffset historySince;
    private readonly BellVisit bell = new();
    private bool bellObserved;
    private DateTimeOffset nextRead;
    private DateTimeOffset lastBellOpen;
    private DateTimeOffset lastBankOpen;
    private DateTimeOffset lastMarketOpen;
    private DateTimeOffset lastVendorOpen;
    private DateTimeOffset lastRepairOpen;
    private DateTimeOffset lastMeldOpen;
    private DateTimeOffset lastFcChestOpen;
    private DateTimeOffset lastTradeOpen;
    private DateTimeOffset lastMailOpen;
    private DateTimeOffset lastTeleportActive;
    private DateTimeOffset lastQuestDuty;
    private string? lastAuthorizedContext;
    private string status = "Gil tracker starting…";

    internal string Status
    {
        get => status;
        private set
        {
            if (status == value) return;
            status = value;
            Plugin.Log.Information("Ultros gil tracker: {Status}", value);
        }
    }

    internal GilLocalView LocalView => tracker.Snapshot();
    /// <summary>What retainers sold since the previous visit, while a summoning bell is open.</summary>
    internal BellSummary? BellSales => bell.Current;
    /// <summary>Raised on the framework thread after a visit that found new sales.</summary>
    internal event Action<BellSummary> BellClosed = _ => { };

    internal GilCapture(ClientWorker worker, RetainerCapture reader, Configuration config)
    {
        this.worker = worker;
        this.reader = reader;
        this.config = config;
        var localPath = Path.Combine(Plugin.Interface.GetPluginConfigDirectory(), "gil-local.json");
        tracker = new GilTracker(localPath);
        history = new RetainerHistoryCapture(reader, () => SaleContext() is not null, OnHistory);
        Plugin.Chat.ChatMessage += OnChat;
        Plugin.Inventory.InventoryChanged += OnInventoryChanged;
        Plugin.Framework.Update += Update;
    }

    // Receipts belong to one approved account, character and consent epoch. They keep
    // while that account is offline, because the queue does too.
    // Never retain the message, buyer, or a game pointer in the upload queue.
    private string? SaleContext()
    {
        if (!config.GilTrackingEnabled || !reader.Confirmed || !Plugin.Player.IsLoaded
            || Plugin.Player.ContentId == 0) return null;
        var view = worker.View;
        if (view.Session is not { } session || !view.Scopes.Contains("gil:write")) return null;
        var (name, world) = (Plugin.Player.CharacterName, (int)Plugin.Player.HomeWorld.RowId);
        var character = view.GilSummary?.Characters.FirstOrDefault(c => c.Name == name && c.HomeWorld == world);
        if (character is { GilEnabled: false }) return null;
        var epoch = character?.GilEpoch ?? worker.SyncedGilEpoch(name, world);
        if (!view.Connected && epoch is null) return null;
        return $"{session.AccountId}/{Plugin.Player.ContentId}/{epoch}";
    }

    private void OnChat(IHandleableChatMessage message)
    {
        if (message.LogKind != XivChatType.RetainerSale || !Plugin.Framework.IsInFrameworkUpdateThread) return;
        try
        {
            if (saleContext is null || SaleContext() != saleContext || pendingSales.Count >= 32) return;
            var original = SeString.Parse(message.OriginalMessage.Data.Span);
            var links = original.Payloads.OfType<ItemPayload>().Take(2).ToArray();
            if (links.Length != 1 || links[0].ItemId is 0 or > int.MaxValue
                || !Plugin.Data.GetExcelSheet<Lumina.Excel.Sheets.Item>().HasRow(links[0].ItemId)) return;
            var sale = GilSales.Notification(original.TextValue, (int)links[0].ItemId, links[0].IsHQ, DateTimeOffset.UtcNow);
            if (sale is not null) pendingSales.Enqueue([sale]);
        }
        catch { /* A malformed link must never interfere with chat. */ }
    }

    private void OnHistory(string retainer, ReadOnlySpan<byte> data)
    {
        if (saleContext is null || saleContext != SaleContext() || pendingSales.Count >= 32) return;
        var rows = GilSales.History(data, retainer, historySince, DateTimeOffset.UtcNow);
        if (rows.Length > 0 && rows.All(s => Plugin.Data.GetExcelSheet<Lumina.Excel.Sheets.Item>().HasRow((uint)s.ItemId)))
            pendingSales.Enqueue(rows);
    }

    private void OnInventoryChanged(IReadOnlyCollection<InventoryEventArgs> changes)
    {
        if (!config.GilTrackingEnabled || !reader.Compatible) return;
        var now = DateTimeOffset.UtcNow;
        foreach (var change in changes)
        {
            switch (change)
            {
                case InventoryItemAddedArgs added when PlayerBagTypes.Contains(added.Inventory):
                    RecordItemDelta(added.Item.BaseItemId, added.Item.IsHq, added.Item.Quantity, now);
                    break;
                case InventoryItemRemovedArgs removed when PlayerBagTypes.Contains(removed.Inventory):
                    RecordItemDelta(removed.Item.BaseItemId, removed.Item.IsHq, -removed.Item.Quantity, now);
                    break;
                case InventoryItemChangedArgs changed when PlayerBagTypes.Contains(changed.Inventory):
                    if (changed.Item.BaseItemId == changed.OldItemState.BaseItemId && changed.Item.IsHq == changed.OldItemState.IsHq)
                    {
                        var diff = changed.Item.Quantity - changed.OldItemState.Quantity;
                        if (diff != 0)
                            RecordItemDelta(changed.Item.BaseItemId, changed.Item.IsHq, diff, now);
                    }
                    else
                    {
                        if (!changed.OldItemState.IsEmpty)
                            RecordItemDelta(changed.OldItemState.BaseItemId, changed.OldItemState.IsHq, -changed.OldItemState.Quantity, now);
                        if (!changed.Item.IsEmpty)
                            RecordItemDelta(changed.Item.BaseItemId, changed.Item.IsHq, changed.Item.Quantity, now);
                    }
                    break;
            }
        }
        PruneOldItems(now);
    }

    private void RecordItemDelta(uint baseItemId, bool isHq, int quantityDelta, DateTimeOffset now)
    {
        if (baseItemId is 0 or > int.MaxValue || quantityDelta == 0) return;
        recentItemDeltas.Add(new TimedItemDelta(new GilItemDelta((int)baseItemId, isHq, quantityDelta), now));
        if (recentItemDeltas.Count > 64)
            recentItemDeltas.RemoveRange(0, recentItemDeltas.Count - 64);
    }

    private void PruneOldItems(DateTimeOffset now)
    {
        recentItemDeltas.RemoveAll(d => now - d.At > TimeSpan.FromSeconds(4));
    }

    private void Update(IFramework framework)
    {
        var now = DateTimeOffset.UtcNow;
        SampleUiContext(now);
        if (now < nextRead) return;
        nextRead = now.AddMilliseconds(350);

        if (!config.GilTrackingEnabled || !Plugin.Player.IsLoaded || Plugin.Player.ContentId == 0)
        {
            pendingSales.Clear();
            saleContext = null;
            bellObserved = false;
            bell.End(now);
        }
        if (!config.GilTrackingEnabled)
        {
            lastAuthorizedContext = null;
            Status = "Gil tracking is off on this game client.";
            return;
        }
        if (!reader.Compatible)
        {
            lastAuthorizedContext = null;
            Status = $"Gil tracking disabled: {reader.CompatibilityStatus}";
            return;
        }
        if (reader.GameBuild is null)
        {
            lastAuthorizedContext = null;
            Status = "Gil tracking disabled: ffxivgame.ver could not be read.";
            return;
        }
        if (!reader.Confirmed)
        {
            lastAuthorizedContext = null;
            Status = RetainerCapture.ConfirmHint;
            return;
        }
        if (!Plugin.Player.IsLoaded || Plugin.Player.ContentId == 0 || Plugin.Condition[ConditionFlag.BetweenAreas])
        {
            Status = "Waiting for a loaded character.";
            return;
        }

        try
        {
            var playerContentId = Plugin.Player.ContentId;
            var characterName = Plugin.Player.CharacterName;
            var homeWorld = (int)Plugin.Player.HomeWorld.RowId;
            if (string.IsNullOrWhiteSpace(characterName) || homeWorld <= 0)
            {
                Status = "Waiting for character details.";
                return;
            }

            if (!TryReadPocketGil(out var pocketGil))
            {
                Status = "Waiting for loaded currency inventory.";
                return;
            }

            ObservedRetainerGil[]? retainers = null;
            var atBell = Plugin.Condition[ConditionFlag.OccupiedSummoningBell];
            if (atBell && TryReadRetainerGil(out var observedRetainers))
                retainers = observedRetainers;

            if (Plugin.Player.ContentId != playerContentId)
                return;

            PruneOldItems(now);
            var ui = BuildStickyUiContext(now);
            var recent = recentItemDeltas.Select(d => d.Delta).ToArray();
            var contentIdStr = playerContentId.ToString();
            var output = tracker.Observe(contentIdStr, characterName, homeWorld, pocketGil, retainers, ui, recent, now);

            if (output is not null && output.Events.Length > 0)
                recentItemDeltas.Clear();
            if (retainers is not null)
            {
                if (!bell.Open) bell.Begin(contentIdStr, tracker.MarkBell(contentIdStr, now), now);
                if (output is not null) bell.Observe(output.Events);
            }
            else if (!atBell && bell.End(now) is { } sales) BellClosed(sales);

            var view = worker.View;
            var context = SaleContext();
            if (context != saleContext)
            {
                pendingSales.Clear();
                saleContext = context;
                bellObserved = false;
                // A resumed character must not import sales from a paused epoch.
                var known = view.GilSummary?.Characters.FirstOrDefault(c => c.Name == characterName && c.HomeWorld == homeWorld);
                historySince = known is { GilEpoch: 0 } && view.Session is { } device ? device.CreatedAt : now;
            }
            var firstBell = retainers is not null && !bellObserved;
            bellObserved = retainers is not null;
            // Without a connection the worker queues changes for the remembered account.
            if (view.Session is { } session && view.Scopes.Contains("gil:write"))
            {
                // Coming back online also sends the current balance once.
                var authKey = $"{session.Id}/{contentIdStr}/{view.Connected}";
                pendingSales.TryPeek(out var receipts);
                if (receipts is not null && (receipts.Any(s => s.SoldAt > now || s.SoldAt < now.AddDays(-30))
                    || (receipts[0].RetainerName is { } seller
                        && (retainers is null || !retainers.Any(r => r.Name == seller)))))
                {
                    pendingSales.Dequeue();
                    receipts = null;
                }
                if (output is not null || firstBell || lastAuthorizedContext != authKey || receipts is not null)
                {
                    // Even an unchanged visit closes the previous sales window.
                    output ??= new GilObservationOutput(contentIdStr, characterName, homeWorld,
                        new GilSnapshotUpload(Guid.NewGuid().ToString("N"), now, pocketGil, retainers), []);
                    if (receipts is not null)
                        output = output with { Snapshot = output.Snapshot with { Sales = receipts } };
                    if (worker.EnqueueGilObservation(output))
                    {
                        if (receipts is not null) pendingSales.Dequeue();
                        lastAuthorizedContext = authKey;
                    }
                }
                Status = !view.Connected ? "Tracking gil. Changes sync when Ultros reconnects."
                    : retainers is not null ? "Tracking gil and syncing it to Ultros."
                    : "Tracking gil and syncing it to Ultros. Visit a summoning bell to update retainers.";
            }
            else
            {
                lastAuthorizedContext = null;
                Status = "Tracking gil on this PC only.";
            }
        }
        catch
        {
            Status = "Gil capture paused because game memory state was transient. Retrying shortly.";
        }
    }

    private static bool TryReadPocketGil(out long pocketGil)
    {
        pocketGil = 0;
        var inventory = InventoryManager.Instance();
        if (inventory == null) return false;
        var currency = inventory->GetInventoryContainer(InventoryType.Currency);
        if (currency == null || !currency->IsLoaded || currency->Items == null) return false;
        var raw = inventory->GetGil();
        if (raw > 999_999_999u) return false;
        pocketGil = raw;
        return true;
    }

    private static bool TryReadRetainerGil(out ObservedRetainerGil[] retainers)
    {
        retainers = [];
        var manager = RetainerManager.Instance();
        if (manager == null || !manager->IsReady) return false;
        var entries = manager->Retainers.ToArray();
        var list = new List<ObservedRetainerGil>(10);
        for (var i = 0; i < entries.Length && i < 10; i++)
        {
            var r = entries[i];
            if (r.RetainerId == 0) continue;
            var name = r.NameString;
            if (name.Length is < 1 or > 64 || r.Gil > 999_999_999u) return false;
            list.Add(new ObservedRetainerGil(r.RetainerId.ToString(), name, r.Gil));
        }
        retainers = [.. list];
        return true;
    }

    private void SampleUiContext(DateTimeOffset now)
    {
        if (Plugin.Condition[ConditionFlag.OccupiedSummoningBell]) lastBellOpen = now;
        if (IsAddonVisible("Bank")) lastBankOpen = now;
        if (IsAddonVisible("ItemSearch") || IsAddonVisible("ItemSearchResult")) lastMarketOpen = now;
        if (IsAddonVisible("Shop") || IsAddonVisible("ShopExchangeCurrency") || IsAddonVisible("ShopExchangeItem")
            || IsAddonVisible("InclusionShop") || IsAddonVisible("GrandCompanyExchange"))
            lastVendorOpen = now;
        if (IsAddonVisible("Repair")) lastRepairOpen = now;
        if (IsAddonVisible("MateriaAttach") || IsAddonVisible("MateriaAttachDialog")) lastMeldOpen = now;
        if (IsAddonVisible("FreeCompanyChest")) lastFcChestOpen = now;
        if (IsAddonVisible("Trade")) lastTradeOpen = now;
        if (IsAddonVisible("LetterList") || IsAddonVisible("LetterViewer") || IsAddonVisible("LetterHistory"))
            lastMailOpen = now;
        if (IsAddonVisible("Teleport") || IsAddonVisible("TeleportTown") || IsAddonVisible("AirShipExploration")
            || Plugin.Condition[ConditionFlag.Casting] || Plugin.Condition[ConditionFlag.BetweenAreas])
            lastTeleportActive = now;
        if (Plugin.Condition[ConditionFlag.BoundByDuty] || IsAddonVisible("JournalResult")
            || IsAddonVisible("GuildLeve") || IsAddonVisible("ContentsFinderConfirm"))
            lastQuestDuty = now;
    }

    private GilUiContext BuildStickyUiContext(DateTimeOffset now)
    {
        static bool Recent(DateTimeOffset seen, DateTimeOffset current, double seconds = 3.0) =>
            current - seen <= TimeSpan.FromSeconds(seconds);
        return new GilUiContext(
            SummoningBell: Recent(lastBellOpen, now, 2.0),
            BankOpen: Recent(lastBankOpen, now, 2.5),
            MarketBoardOpen: Recent(lastMarketOpen, now, 3.0),
            VendorOpen: Recent(lastVendorOpen, now, 3.0),
            RepairOpen: Recent(lastRepairOpen, now, 3.0),
            MeldOpen: Recent(lastMeldOpen, now, 3.0),
            FcChestOpen: Recent(lastFcChestOpen, now, 3.0),
            TradeOpen: Recent(lastTradeOpen, now, 3.0),
            MailOpen: Recent(lastMailOpen, now, 3.0),
            TeleportActive: Recent(lastTeleportActive, now, 5.0),
            QuestOrDuty: Recent(lastQuestDuty, now, 5.0));
    }

    private static bool IsAddonVisible(string name)
    {
        var addon = Plugin.GameGui.GetAddonByName(name, 1);
        return !addon.IsNull && addon.IsReady && addon.IsVisible;
    }

    public void Dispose()
    {
        history.Dispose();
        Plugin.Chat.ChatMessage -= OnChat;
        pendingSales.Clear();
        Plugin.Inventory.InventoryChanged -= OnInventoryChanged;
        Plugin.Framework.Update -= Update;
        recentItemDeltas.Clear();
    }
}
