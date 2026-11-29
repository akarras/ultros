using Dalamud.Game.ClientState.Conditions;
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

    internal GilCapture(ClientWorker worker, RetainerCapture reader, Configuration config)
    {
        this.worker = worker;
        this.reader = reader;
        this.config = config;
        var localPath = Path.Combine(Plugin.Interface.GetPluginConfigDirectory(), "gil-local.json");
        tracker = new GilTracker(localPath);
        if (reader.Compatible && reader.GameBuild is not null && config.GilTrackingGameBuild is null)
        {
            config.GilTrackingEnabled = true;
            config.GilTrackingGameBuild = reader.GameBuild;
            Plugin.Interface.SavePluginConfig(config);
        }
        Plugin.Inventory.InventoryChanged += OnInventoryChanged;
        Plugin.Framework.Update += Update;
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
        if (config.GilTrackingGameBuild != reader.GameBuild)
        {
            lastAuthorizedContext = null;
            Status = "Game build changed. Confirm Gil tracking for this build in Gil or Settings.";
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
            if (Plugin.Condition[ConditionFlag.OccupiedSummoningBell] && TryReadRetainerGil(out var observedRetainers))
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

            var view = worker.View;
            var canSync = view.Connected && view.Scopes.Contains("gil:write");
            if (canSync && view.Session is { } session)
            {
                var authKey = $"{session.Id}/{contentIdStr}";
                if (output is not null)
                {
                    worker.EnqueueGilObservation(output);
                    lastAuthorizedContext = authKey;
                }
                else if (lastAuthorizedContext != authKey)
                {
                    // On fresh authorization or character switch after authorization,
                    // push a clean current-balance baseline snapshot (no pre-auth history).
                    var snap = new GilSnapshotUpload(Guid.NewGuid().ToString("N"), now, pocketGil, retainers);
                    worker.EnqueueGilObservation(new GilObservationOutput(contentIdStr, characterName, homeWorld, snap, []));
                    lastAuthorizedContext = authKey;
                }
                Status = retainers is not null
                    ? "Tracking pocket and retainer gil (syncing to Ultros)."
                    : "Tracking pocket gil (visit a summoning bell for retainer gil; syncing to Ultros).";
            }
            else
            {
                lastAuthorizedContext = null;
                Status = view.Connected
                    ? "Tracking locally. Authorize gil sync in browser to share with your Ultros profile."
                    : "Tracking locally (offline). Connect to Ultros to sync across characters.";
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
        Plugin.Inventory.InventoryChanged -= OnInventoryChanged;
        Plugin.Framework.Update -= Update;
        recentItemDeltas.Clear();
    }
}
