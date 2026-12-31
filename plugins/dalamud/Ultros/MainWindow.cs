using System.Numerics;
using Dalamud.Bindings.ImGui;
using Dalamud.Interface.Textures;
using Dalamud.Interface.Windowing;
using Ultros.Client;
using Ultros.Lists;
using UltrosPlugin.Ui;
using Item = Lumina.Excel.Sheets.Item;

namespace UltrosPlugin;

internal sealed class MainWindow : Window
{
    private readonly ClientWorker worker;
    private readonly RetainerCapture capture;
    private readonly InventoryAcquisition inventoryProgress;
    private readonly GilCapture gilCapture;
    private readonly Configuration config;
    private readonly ConnectionPanel connection;
    private readonly MarketPanel market;
    private readonly ListsPanel lists;
    private readonly NotificationPanel notifications;
    private readonly RetainerListingsPanel retainerListings;
    private readonly GilPanel gilPanel;
    private Page page = Page.Market;
    private bool firstDraw = true;
    private bool localhost;
    private string localOrigin, profile;
    private Page? openPage;
    private bool manageRetainers;
    private string uiStatus = "";
    private string? browserError;

    internal MainWindow(ClientWorker worker, RetainerCapture capture, InventoryAcquisition inventoryProgress, GilCapture gilCapture, Configuration config, GameRecipeCatalog recipeCatalog)
        : base($"Ultros v{ClientBuild.Version.ToString(4)}###UltrosConnected")
    {
        this.worker = worker;
        this.capture = capture;
        this.inventoryProgress = inventoryProgress;
        this.gilCapture = gilCapture;
        this.config = config;

        connection = new ConnectionPanel
        {
            Connect = label => Submit(worker.Connect(label, Open)),
            ReviewPermissions = () => Submit(worker.ReviewPermissions(Open)),
            Disconnect = () => Submit(worker.Disconnect()),
            Cancel = () => Submit(worker.CancelPairing()),
            Retry = () => Submit(worker.Refresh()),
            UseSeparateConnection = () =>
            {
                config.SeparateConnections = true;
                Plugin.Interface.SavePluginConfig(config);
                worker.UseSeparateConnection();
            },
            SetStaySignedIn = on =>
            {
                config.StaySignedIn = on;
                Plugin.Interface.SavePluginConfig(config);
                Submit(worker.SetStaySignedIn(on));
            },
            Open = Open,
        };
        market = new MarketPanel
        {
            ItemName = ItemName,
            WorldName = WorldName,
            Marketable = Marketable,
            HasItem = HasItem,
            SearchItems = SearchMarketableItems,
            ItemIcon = ItemIcon,
            FetchItem = (id, s) => Submit(worker.FetchItem(id, s)),
            AddToList = (id, quality, qty) => AddToList(id, ListEditTarget.Capture(worker.View), quality, qty),
            OpenWebsite = OpenItemWebsite,
        };
        lists = new ListsPanel
        {
            ItemName = ItemName,
            WorldName = WorldName,
            HasItem = HasItem,
            SearchAllItems = SearchAllItems,
            ItemIcon = ItemIcon,
            RecipeCatalog = recipeCatalog,
            SearchRecipes = recipeCatalog.SearchRecipes,
            CanSyncBagStock = () => inventoryProgress.CanSnapshot,
            SyncBagStock = target =>
            {
                if (inventoryProgress.TrySnapshotTotals(out var totals))
                    Submit(worker.SyncBagStock(target, totals));
                else
                    uiStatus = "Waiting for a loaded character and compatible inventory reader.";
            },
            Refresh = () => Submit(worker.Refresh()),
            SelectList = id => Submit(worker.SelectList(id)),
            RetrySave = target => Submit(worker.RetrySave(target)),
            RefreshEstimate = target => Submit(worker.Estimate(target)),
            RetryRecovery = target => Submit(worker.RetryRecovery(target)),
            UseServerCopy = target => Submit(worker.UseServerCopy(target)),
            AddItem = (dest, id, quality, qty) => Submit(worker.AddItem(dest, id, quality, qty)),
            AddTarget = (dest, recipeId, count) => Submit(worker.AddTarget(dest, recipeId, count)),
            Edit = (target, edit) => Submit(worker.Edit(target, edit)),
            OpenItem = id => ShowItem(id),
            Notify = msg => uiStatus = msg,
        };
        notifications = new NotificationPanel
        {
            Test = () => Submit(worker.TestNotification()),
            Refresh = () => Submit(worker.Refresh()),
            MarkRead = id => Submit(worker.MarkRead(id)),
            Delete = (session, ids) => Submit(worker.DeleteNotifications(session, ids)),
            OpenItem = id => ShowItem(id),
            OpenList = id => { Submit(worker.SelectList(id)); openPage = Page.Lists; },
        };
        retainerListings = new RetainerListingsPanel
        {
            ItemName = ItemName,
            WorldName = WorldName,
            Marketable = Marketable,
            ItemIcon = ItemIcon,
            OpenItem = id => ShowItem(id),
            SetEnabled = (id, enabled) => Submit(worker.SetRetainerEnabled(id, enabled)),
            SetUploadsHere = on => { config.CaptureEnabled = on; Read(on); },
            SetCharacterUploads = (id, on) => Submit(worker.UploadConsent(id, on)),
            DeleteListings = id => Submit(worker.UploadConsent(id, false, true)),
            WatchPrices = worker.WatchRetainerPrices,
        };
        gilPanel = new GilPanel
        {
            ItemName = ItemName,
            WorldName = WorldName,
            ItemIcon = ItemIcon,
            OpenItem = id => ShowItem(id),
            Refresh = () => Submit(worker.RefreshGil()),
            AuthorizeGil = () => Submit(worker.Authorize(["gil:read", "gil:write"], Open)),
            Watch = worker.WatchGilLedger,
            More = worker.MoreGilLedger,
            SetConsent = (id, enabled, deleteHistory) => Submit(worker.SetGilConsent(id, enabled, deleteHistory)),
            OpenUrl = Open,
        };

        localhost = config.Localhost;
        localOrigin = config.LocalOrigin;
        profile = config.Profile;
        Size = new Vector2(960, 720);
        SizeCondition = ImGuiCond.FirstUseEver;
        SizeConstraints = new WindowSizeConstraints { MinimumSize = new Vector2(650, 440), MaximumSize = new Vector2(float.MaxValue) };
    }

    private void Submit(bool accepted) { uiStatus = accepted ? "" : "Ultros is still busy with your last clicks. Try again in a moment."; }

    /// <summary>Save a reader setting. Turning one on also confirms the current game build.</summary>
    private void Read(bool enabled)
    {
        if (enabled && capture.Compatible && capture.GameBuild is { } build) config.ConfirmedGameBuild = build;
        Plugin.Interface.SavePluginConfig(config);
    }

    private void Open(string url) => _ = OpenBrowser(url);

    private async Task OpenBrowser(string url)
    {
        // Approval links are validated by Connection; other URLs are built from
        // the configured origin. Dalamud's helper logs the full URL on failure.
        if (!await BrowserLinks.Open(url).ConfigureAwait(false))
            Interlocked.Exchange(ref browserError, "Could not open your browser. Open the website manually or retry this button.");
    }

    private void OpenItemWebsite(int id, string scope)
    {
        var baseUri = new Uri(worker.View.VerificationUrl);
        var path = scope.Length > 0 ? $"/item/{Uri.EscapeDataString(scope)}/{id}" : $"/item/{id}";
        Open(new Uri(baseUri, path).AbsoluteUri);
    }

    private static bool HasItem(int id) => id > 0 && Plugin.Data.GetExcelSheet<Item>().HasRow((uint)id);
    private static string ItemName(int id) => Plugin.Data.GetExcelSheet<Item>().TryGetRow((uint)id, out var item) ? item.Name.ToString() : $"Item #{id}";
    private static bool Marketable(int id) => id > 0 && Plugin.Data.GetExcelSheet<Item>().TryGetRow((uint)id, out var item) && item.ItemSearchCategory.RowId != 0;
    private static string WorldName(int id) => id > 0 && Plugin.Data.GetExcelSheet<Lumina.Excel.Sheets.World>().TryGetRow((uint)id, out var world) ? world.Name.ToString() : $"World #{id}";

    private static (int Id, string Name)[] SearchMarketableItems(string term) =>
        Plugin.Data.GetExcelSheet<Item>()
            .Where(i => i.ItemSearchCategory.RowId != 0)
            .Select(i => (Id: checked((int)i.RowId), Name: i.Name.ToString()))
            .Where(i => i.Name.Contains(term, StringComparison.OrdinalIgnoreCase))
            .Take(25)
            .ToArray();

    private static (int Id, string Name)[] SearchAllItems(string term) =>
        Plugin.Data.GetExcelSheet<Item>()
            .Where(i => i.RowId > 0)
            .Select(i => (Id: checked((int)i.RowId), Name: i.Name.ToString()))
            .Where(i => i.Name.Length > 0 && i.Name.Contains(term, StringComparison.OrdinalIgnoreCase))
            .Take(25)
            .ToArray();

    private static ImTextureID? ItemIcon(int id, bool hq)
    {
        if (id <= 0 || !Plugin.Data.GetExcelSheet<Item>().TryGetRow((uint)id, out var item) || item.Icon == 0)
            return null;
        var lookup = new GameIconLookup(item.Icon, hq);
        return Plugin.TextureProvider.GetFromGameIcon(lookup).TryGetWrap(out var wrap, out _) ? wrap.Handle : null;
    }

    internal void ShowItem(int id, string? priceWorld = null)
    {
        market.SelectItem(id, priceWorld);
        Show(Page.Market);
    }

    private void Show(Page target) { openPage = target; IsOpen = true; }
    internal void ShowGil() => Show(Page.Gil);
    internal void ShowSettings() => Show(Page.Settings);

    internal void Run(ChatCommand command)
    {
        switch (command.Target)
        {
            case CommandTarget.Toggle: Toggle(); break;
            case CommandTarget.Market: Show(Page.Market); break;
            case CommandTarget.Lists: Show(Page.Lists); break;
            case CommandTarget.Retainers: Show(Page.Retainers); break;
            case CommandTarget.Gil: Show(Page.Gil); break;
            case CommandTarget.Notifications: Show(Page.Notifications); break;
            case CommandTarget.Settings: Show(Page.Settings); break;
            case CommandTarget.Search: market.Search(command.Search); Show(Page.Market); break;
        }
    }

    internal void ShowRetainers()
    {
        manageRetainers = true;
        Show(Page.Retainers);
    }

    internal void AddToList(int id, ListEditTarget? destination, string quality = "any", int quantity = 1)
    {
        Show(Page.Lists);
        uiStatus = destination is not null && worker.AddItem(destination, id, quality, quantity)
            ? ""
            : "Choose a writable list, then add the selected item. Choose Change permissions in Settings if your lists are view only.";
    }

    internal void AddRecipeToList(int recipeId, ListEditTarget? destination, int count = 1)
    {
        Show(Page.Lists);
        uiStatus = destination is not null && worker.AddTarget(destination, recipeId, count)
            ? ""
            : "Choose a writable list, then add the selected recipe. Choose Change permissions in Settings if your lists are view only.";
    }

    public override void OnClose() => connection.Reset();
    public override void OnOpen() => connection.Reset();
    public override void PreDraw() => ImGui.SetNextWindowBgAlpha(1);

    public override void Draw()
    {
        if (Interlocked.Exchange(ref browserError, null) is { } browserFailure) uiStatus = browserFailure;
        var v = worker.View;
        var activatePage = firstDraw || openPage is not null;
        market.SyncScope(v);
        // A new player starts where connecting is explained. Everyone else starts at the market.
        if (firstDraw) { page = v.State == ConnectionState.NotConnected ? Page.Settings : Page.Market; firstDraw = false; }
        if (openPage is { } requested) { page = requested; openPage = null; }

        var unread = v.Inbox.Count(d => v.ReadNotificationIds?.Contains(d.Id) != true);
        UiKit.BeginStyle();
        try
        {
            connection.StatusLine(v);
            page = UiKit.Navigation(page, unread, activatePage);
            connection.Track(v, page == Page.Settings);
            // Kept for the whole frame, because the page below can change it.
            var footer = uiStatus.Length > 0 ? uiStatus : ConnectionPanel.Footer(v);
            var dismissible = uiStatus.Length > 0;
            UiKit.BeginContent(footer, dismissible);
            try
            {
                if (config.Localhost) UiKit.Muted("LOCALHOST DEVELOPMENT");
                GameBuildBanner();
                switch (page)
                {
                    case Page.Market:
                        market.Draw(v);
                        break;
                    case Page.Lists:
                        lists.Draw(v);
                        break;
                    case Page.Retainers:
                        UiKit.Heading("Retainers", "Your uploaded listings, grouped by character and retainer.");
                        Characters(v);
                        break;
                    case Page.Gil:
                        gilPanel.Draw(v, gilCapture.LocalView, gilCapture.Status);
                        break;
                    case Page.Notifications:
                        notifications.Draw(v);
                        break;
                    case Page.Settings:
                        connection.Draw(v);
                        Settings();
                        break;
                }
            }
            finally { UiKit.EndContent(footer, dismissible ? () => uiStatus = "" : null); }
        }
        finally { UiKit.EndStyle(); }
    }

    /// <summary>One question after a game update, for everything that reads game data.</summary>
    private void GameBuildBanner()
    {
        if (!capture.Compatible)
        {
            UiKit.Banner("game-data", "Ultros needs an update to read game data",
                "Listing uploads, gil tracking and list progress are paused. Update Ultros in /xlplugins, then reload it. Lists, prices and alerts still work.");
            return;
        }
        if (capture.GameBuild is not { } build || capture.Confirmed
            || !config.CaptureEnabled && !config.GilTrackingEnabled && !config.InventoryProgressEnabled) return;
        UiKit.Banner("game-data", "FFXIV was updated",
            "Listing uploads, gil tracking and list progress are paused in case the update moved something. If you are not sure, wait until other players report that Ultros works on this version.",
            "Resume", () =>
            {
                config.ConfirmedGameBuild = build;
                worker.CancelQueuedInventory();
                Plugin.Interface.SavePluginConfig(config);
            });
    }

    private void Characters(ClientView v)
    {
        ImGui.BeginDisabled(!v.Connected || !v.Scopes.Contains("retainers:read") || v.RefreshingRetainers);
        if (ImGui.Button(v.RefreshingRetainers ? "Refreshing…" : "Refresh")) Submit(worker.RefreshRetainers());
        ImGui.EndDisabled();
        UiKit.Inline(170);
        if (ImGui.Button("Open on Ultros")) Open(new Uri(new Uri(v.VerificationUrl), "/retainers/listings").AbsoluteUri);
        if (capture.Bell is { } bell)
        {
            var saved = ClientWorker.LatestObservation(v.Characters, bell.Character);
            UiKit.Inline(170);
            ImGui.BeginDisabled(!v.RetainerPreferences || !v.Scopes.Contains("retainers:register") || saved is null || RetainerRoster.GameOrder(saved, bell.Character) is null);
            if (ImGui.Button("Use in-game order")) Submit(worker.UseGameRetainerOrder(bell.Character));
            ImGui.EndDisabled();
        }
        // A bell visit saves new retainers by itself. This is for the ones it did not.
        if (capture.Character is { } current && v.Connected && v.Scopes.Contains("retainers:register") && ClientWorker.NeedsRegistration(v.Characters, current))
        {
            UiKit.Inline(200);
            ImGui.BeginDisabled(v.Registering);
            if (ImGui.Button(v.Registering ? "Saving retainers…" : $"Save {current.Name}'s retainers")) Submit(worker.Register(current));
            ImGui.EndDisabled();
        }
        UiKit.Hint(v.RosterStatus.Length > 0 ? v.RosterStatus : capture.Status);
        retainerListings.Draw(v);
        if (!v.Connected || v.Characters.Length == 0) return;
        ImGui.Spacing();
        ImGui.Spacing();
        if (manageRetainers) { ImGui.SetNextItemOpen(true, ImGuiCond.Always); ImGui.SetScrollHereY(); manageRetainers = false; }
        if (ImGui.CollapsingHeader("Uploads"))
            retainerListings.Uploads(v, config.CaptureEnabled, capture.Compatible && capture.GameBuild is not null, capture.Status);
    }

    private void Settings()
    {
        UiKit.Section("Alerts");
        var chatEnabled = config.NotificationChatEnabled;
        if (ImGui.Checkbox("Print alerts in game chat", ref chatEnabled))
        {
            config.NotificationChatEnabled = chatEnabled;
            Plugin.Interface.SavePluginConfig(config);
        }
        UiKit.Hint("Turn off to hide [Ultros] chat lines (for example while streaming). Alerts remain available in the Notifications tab.");
        if (chatEnabled)
        {
            var chat = Math.Max(0, Array.FindIndex(GameNotifications.ChatTypes, t => (int)t == config.NotificationChatType));
            ImGui.SetNextItemWidth(220 * UiKit.Scale);
            if (ImGui.Combo("Chat category", ref chat, GameNotifications.ChatLabels, GameNotifications.ChatLabels.Length))
            {
                config.NotificationChatType = (int)GameNotifications.ChatTypes[chat];
                Plugin.Interface.SavePluginConfig(config);
            }
            UiKit.Hint("Enable this category in your game chat tab's filters to see [Ultros] messages.");
        }
        var popup = config.NotificationPopup;
        var playSound = config.NotificationSound;
        if (ImGui.Checkbox("Also show a popup notification", ref popup)) { config.NotificationPopup = popup; Plugin.Interface.SavePluginConfig(config); }
        if (ImGui.Checkbox("Play notification sound", ref playSound)) { config.NotificationSound = playSound; Plugin.Interface.SavePluginConfig(config); }
        if (playSound)
        {
            var sound = config.NotificationSoundId;
            ImGui.SetNextItemWidth(220 * UiKit.Scale);
            if (ImGui.SliderInt("Sound effect", ref sound, 1, 16)) { config.NotificationSoundId = sound; Plugin.Interface.SavePluginConfig(config); }
        }
        if (ImGui.Button("Test notification"))
        {
            Plugin.TestNotification();
            if (!config.NotificationChatEnabled && !config.NotificationPopup && !config.NotificationSound)
                uiStatus = "Game chat, popup, and sound outputs are all turned off. Enable at least one to preview alerts.";
        }

        UiKit.Section("In game");
        var itemShortcuts = config.ItemContextMenuEnabled;
        if (ImGui.Checkbox("Show item right-click shortcuts", ref itemShortcuts))
        {
            config.ItemContextMenuEnabled = itemShortcuts;
            Plugin.Interface.SavePluginConfig(config);
        }
        UiKit.Hint("Search Ultros, add to a list, or open the website from any item's menu.");
        var bellShortcut = config.BellShortcutEnabled;
        if (ImGui.Checkbox("Show the Ultros button at summoning bells", ref bellShortcut))
        {
            config.BellShortcutEnabled = bellShortcut;
            Plugin.Interface.SavePluginConfig(config);
        }
        UiKit.Hint("Shows what sold since your last visit, and saves or sorts your retainers.");
        var bellChat = config.BellSummaryChatEnabled;
        ImGui.BeginDisabled(!config.NotificationChatEnabled);
        if (ImGui.Checkbox("Print sales in chat after a summoning bell", ref bellChat))
        {
            config.BellSummaryChatEnabled = bellChat;
            Plugin.Interface.SavePluginConfig(config);
        }
        ImGui.EndDisabled();
        UiKit.Hint(config.NotificationChatEnabled ? "One line with the total, when something sold." : "Needs “Print alerts in game chat”.");
        var serverBar = config.ServerBarGilEnabled;
        if (ImGui.Checkbox("Show today's gil in the server info bar", ref serverBar))
        {
            config.ServerBarGilEnabled = serverBar;
            Plugin.Interface.SavePluginConfig(config);
        }

        UiKit.Section("Game data");
        UiKit.Hint("Ultros only reads these. It never buys, sells or changes anything in game.");
        var canEnable = capture.Compatible && capture.GameBuild is not null;
        var uploads = config.CaptureEnabled;
        ImGui.BeginDisabled(!canEnable && !uploads);
        if (ImGui.Checkbox("Upload retainer listings from this game client", ref uploads)) { config.CaptureEnabled = uploads; Read(uploads); }
        ImGui.EndDisabled();
        UiKit.Hint(capture.Status);
        var automatic = config.InventoryProgressEnabled;
        ImGui.BeginDisabled(!canEnable && !automatic);
        if (ImGui.Checkbox("Mark items acquired on your list as you get them", ref automatic))
        {
            config.InventoryProgressEnabled = automatic;
            worker.CancelQueuedInventory();
            Read(automatic);
        }
        ImGui.EndDisabled();
        UiKit.Hint(inventoryProgress.Status);
        if (ImGui.CollapsingHeader("How inventory progress works"))
            ImGui.TextWrapped("New items entering your bags count toward the active writable list. Existing items are the baseline. Transfers from retainers and saddlebags count; moving items within bags and equipment does not. Consuming items does not undo progress.");

        var gilEnabled = config.GilTrackingEnabled;
        ImGui.BeginDisabled(!canEnable && !gilEnabled);
        if (ImGui.Checkbox("Track gil you carry and gil on retainers", ref gilEnabled))
        {
            config.GilTrackingEnabled = gilEnabled;
            Read(gilEnabled);
        }
        ImGui.EndDisabled();
        UiKit.Hint(gilCapture.Status);

        UiKit.Section("Advanced");
        if (ImGui.CollapsingHeader("More than one game client"))
        {
            var separate = config.SeparateConnections;
            if (ImGui.Checkbox("Give each game client on this PC its own connection", ref separate))
            {
                config.SeparateConnections = separate;
                Plugin.Interface.SavePluginConfig(config);
                if (separate) worker.UseSeparateConnection();
            }
            UiKit.Hint("When off, a second game client waits until the first one closes.");
            ImGui.InputText("Connection name on this PC", ref profile, 32);
            if (UltrosEndpoint.LocalhostAvailable) ImGui.Checkbox("Target localhost development server", ref localhost);
            if (localhost) ImGui.InputText("Local origin", ref localOrigin, 128);
            if (ImGui.Button("Save connection settings (reload plugin)"))
            {
                try
                {
                    _ = new UltrosEndpoint(localhost, localOrigin);
                    if (profile.Length < 1 || profile.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not '-' and not '_'))
                        throw new ArgumentException();
                    config.Localhost = localhost;
                    config.LocalOrigin = localOrigin;
                    config.Profile = profile;
                    Plugin.Interface.SavePluginConfig(config);
                    uiStatus = "Connection settings saved. Reload Ultros in Dalamud to apply.";
                }
                catch { uiStatus = "Use a loopback origin and a profile containing letters, numbers, '-' or '_'."; }
            }
        }
        if (ImGui.CollapsingHeader("Diagnostics"))
        {
            ImGui.TextWrapped($"Connection: {worker.View.Status}");
            ImGui.TextWrapped($"Sign-in: {worker.View.StorageMode}");
            ImGui.TextWrapped($"Capture compatibility: {capture.CompatibilityStatus}");
            ImGui.TextWrapped($"Game build: {capture.GameBuild ?? "ffxivgame.ver unavailable"} (confirmed: {config.ConfirmedGameBuild ?? "none"})");
        }
        if (UltrosEndpoint.LocalhostAvailable && ImGui.Button("Open local CRDT merge lab")) Plugin.OpenLab();
    }
}
