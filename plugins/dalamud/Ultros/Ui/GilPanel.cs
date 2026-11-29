using System.Numerics;
using Dalamud.Bindings.ImGui;
using Ultros.Client;

namespace UltrosPlugin.Ui;

internal sealed class GilPanel
{
    private bool showTransfers;
    private bool openDeleteModal;
    private string? pendingDeleteCharId;
    private string? pendingDeleteCharName;

    internal Func<int, string> ItemName { get; init; } = id => $"Item #{id}";
    internal Func<int, string> WorldName { get; init; } = id => $"World #{id}";
    internal Func<int, bool, ImTextureID?>? ItemIcon { get; init; }
    internal Action<int> OpenItem { get; init; } = _ => { };
    internal Action Refresh { get; init; } = () => { };
    internal Action AuthorizeGil { get; init; } = () => { };
    internal Action<string, bool, bool> SetConsent { get; init; } = (_, _, _) => { };
    internal Action<string> OpenUrl { get; init; } = _ => { };

    internal void Draw(
        ClientView view,
        GilLocalView local,
        string captureStatus,
        (string Title, string Message, string ActionLabel, Action OnAction)? buildBanner)
    {
        UiKit.Heading("Gil", "Private pocket and retainer gil tracking across your characters.");

        if (buildBanner is { } banner)
            UiKit.Banner("gil-build", banner.Title, banner.Message, banner.ActionLabel, banner.OnAction, warning: true);

        var hasRead = view.Connected && view.Scopes.Contains("gil:read");
        var hasWrite = view.Connected && view.Scopes.Contains("gil:write");

        if (view.Connected && !hasWrite)
        {
            UiKit.Banner(
                "gil-auth",
                "Share gil tracking with your Ultros profile",
                "Local tracking is active. Authorize gil syncing in your browser to view cross-character earnings and charts on your Ultros profile.",
                "Authorize gil sync in browser",
                AuthorizeGil,
                warning: false);
        }
        else if (!view.Connected)
        {
            UiKit.Hint("Tracking locally on this PC. Connect your Ultros account in Account to sync gil across characters to your profile.");
            ImGui.Spacing();
        }

        // Top KPI cards
        var synced = hasRead ? view.GilSummary : null;
        var accountTotal = synced is { HasData: true } ? synced.TotalGil : local.LocalTotalGil;
        var accountSub = synced is { HasData: true }
            ? $"{ShortGil(synced.PocketGil)} pocket · {ShortGil(synced.RetainerGil)} ret"
            : $"{local.Characters.Length} local character(s)";
        var currentChar = local.CurrentCharacter;
        var currentVal = currentChar is not null ? $"{currentChar.TotalGil:N0}" : "—";
        var currentSub = currentChar is not null
            ? $"{ShortGil(currentChar.PocketGil)} pocket · {ShortGil(currentChar.RetainerGil)} ret"
            : "Log in to observe gil";

        UiKit.KpiRow(
            new KpiCard(synced is { HasData: true } ? "Account Total" : "Local Total", $"{accountTotal:N0}", accountSub, UiKit.HqGold),
            new KpiCard(currentChar?.Name ?? "Current Character", currentVal, currentSub),
            new KpiCard("Session Net", SignedGil(local.SessionNet), "Since plugin load", DeltaColor(local.SessionNet)),
            new KpiCard(synced is { HasData: true } ? "24h Account Net" : "Today Net",
                SignedGil(synced is { HasData: true } ? synced.Net24h : local.TodayNet),
                synced is { HasData: true } ? $"7d {SignedShortGil(synced.Net7d)} · 30d {SignedShortGil(synced.Net30d)}" : "UTC day",
                DeltaColor(synced is { HasData: true } ? synced.Net24h : local.TodayNet)));

        ImGui.Spacing();
        ImGui.BeginDisabled(!hasRead || view.RefreshingGil);
        if (ImGui.Button(view.RefreshingGil ? "Refreshing…" : "Refresh totals")) Refresh();
        ImGui.EndDisabled();
        UiKit.Inline(220);
        if (ImGui.Button("Open Gil Tracker on Ultros"))
            OpenUrl(new Uri(new Uri(view.VerificationUrl), "/profile/gil").AbsoluteUri);
        if (view.PendingGilUploads > 0)
        {
            UiKit.Inline(180);
            UiKit.Pill($"{view.PendingGilUploads} queued", UiKit.Warning);
        }
        UiKit.Hint(captureStatus);
        if (view.GilStatus.Length > 0) UiKit.Hint(view.GilStatus);

        // Synced characters table
        if (synced is { Characters.Length: > 0 })
        {
            UiKit.Section("Synced Characters");
            DrawSyncedCharactersTable(synced.Characters, hasWrite);
        }
        else if (local.Characters.Length > 0)
        {
            UiKit.Section("Local Characters");
            DrawLocalCharactersTable(local.Characters);
        }

        // Recent local categorized transactions
        UiKit.Section("Recent Activity");
        ImGui.Checkbox("Show neutral transfers (retainer & FC chest)", ref showTransfers);
        var filteredEvents = local.RecentEvents
            .Where(e => showTransfers || !GilCategory.IsTransfer(e.Category))
            .Take(80)
            .ToArray();
        if (filteredEvents.Length == 0)
        {
            UiKit.Empty("No transactions recorded yet", "Buy or sell items, visit a summoning bell after retainer sales, or complete duties to see categorized activity here.");
        }
        else if (ImGui.BeginTable("gil-events", 4, ImGuiTableFlags.RowBg | ImGuiTableFlags.BordersInnerH | ImGuiTableFlags.SizingStretchProp | ImGuiTableFlags.Resizable))
        {
            try
            {
                ImGui.TableSetupColumn("Time", ImGuiTableColumnFlags.WidthFixed, 76 * UiKit.Scale);
                ImGui.TableSetupColumn("Category", ImGuiTableColumnFlags.WidthFixed, 125 * UiKit.Scale);
                ImGui.TableSetupColumn("Details", ImGuiTableColumnFlags.WidthStretch, 1f);
                ImGui.TableSetupColumn("Change", ImGuiTableColumnFlags.WidthFixed, 120 * UiKit.Scale);
                ImGui.TableHeadersRow();
                foreach (var ev in filteredEvents)
                {
                    ImGui.TableNextRow();
                    ImGui.TableNextColumn();
                    UiKit.Muted(ev.ObservedAt.ToLocalTime().ToString("HH:mm:ss"));

                    ImGui.TableNextColumn();
                    ImGui.TextUnformatted(GilCategory.Label(ev.Category));

                    ImGui.TableNextColumn();
                    DrawEventDetails(ev);

                    ImGui.TableNextColumn();
                    if (ev.Category == GilCategory.RetainerTransfer && ev.NetDelta == 0)
                        UiKit.Muted($"<-> {Math.Abs(ev.PocketDelta):N0}");
                    else
                        ImGui.TextColored(DeltaColor(ev.NetDelta), SignedGil(ev.NetDelta));
                }
            }
            finally { ImGui.EndTable(); }
        }

        DrawDeleteCharacterModal();
    }

    private void DrawSyncedCharactersTable(GilCharacterSummary[] characters, bool canManage)
    {
        var wide = ImGui.GetContentRegionAvail().X >= 720 * UiKit.Scale;
        var cols = wide ? 6 : 4;
        if (!ImGui.BeginTable("gil-synced-chars", cols, ImGuiTableFlags.RowBg | ImGuiTableFlags.BordersInnerH | ImGuiTableFlags.SizingStretchProp))
            return;
        try
        {
            ImGui.TableSetupColumn("Character", ImGuiTableColumnFlags.WidthStretch, 1.4f);
            if (wide)
            {
                ImGui.TableSetupColumn("Pocket", ImGuiTableColumnFlags.WidthFixed, 95 * UiKit.Scale);
                ImGui.TableSetupColumn("Retainers", ImGuiTableColumnFlags.WidthFixed, 95 * UiKit.Scale);
            }
            ImGui.TableSetupColumn("Total", ImGuiTableColumnFlags.WidthFixed, 105 * UiKit.Scale);
            ImGui.TableSetupColumn("30d Net", ImGuiTableColumnFlags.WidthFixed, 100 * UiKit.Scale);
            ImGui.TableSetupColumn("Sync", ImGuiTableColumnFlags.WidthFixed, 130 * UiKit.Scale);
            ImGui.TableHeadersRow();
            foreach (var ch in characters)
            {
                ImGui.PushID(ch.Id);
                try
                {
                    ImGui.TableNextRow();
                    ImGui.TableNextColumn();
                    ImGui.TextUnformatted($"{ch.Name} ({WorldName(ch.HomeWorld)})");
                    if (!ch.GilEnabled) { ImGui.SameLine(); UiKit.Pill("Paused", UiKit.Warning); }
                    if (!wide) UiKit.Muted($"{ShortGil(ch.PocketGil)} pocket · {ShortGil(ch.RetainerGil)} ret");

                    if (wide)
                    {
                        ImGui.TableNextColumn();
                        ImGui.TextUnformatted($"{ch.PocketGil:N0}");

                        ImGui.TableNextColumn();
                        ImGui.TextUnformatted($"{ch.RetainerGil:N0}");
                    }

                    ImGui.TableNextColumn();
                    ImGui.TextColored(UiKit.HqGold, $"{ch.TotalGil:N0}");

                    ImGui.TableNextColumn();
                    ImGui.TextColored(DeltaColor(ch.PeriodNet), SignedGil(ch.PeriodNet));

                    ImGui.TableNextColumn();
                    ImGui.BeginDisabled(!canManage);
                    if (ImGui.SmallButton(ch.GilEnabled ? "Pause" : "Resume"))
                        SetConsent(ch.Id, !ch.GilEnabled, false);
                    ImGui.SameLine();
                    if (ImGui.SmallButton("Delete…"))
                    {
                        pendingDeleteCharId = ch.Id;
                        pendingDeleteCharName = ch.Name;
                        openDeleteModal = true;
                    }
                    ImGui.EndDisabled();
                }
                finally { ImGui.PopID(); }
            }
        }
        finally { ImGui.EndTable(); }
    }

    private void DrawLocalCharactersTable(GilLocalCharacter[] characters)
    {
        var wide = ImGui.GetContentRegionAvail().X >= 680 * UiKit.Scale;
        var cols = wide ? 5 : 3;
        if (!ImGui.BeginTable("gil-local-chars", cols, ImGuiTableFlags.RowBg | ImGuiTableFlags.BordersInnerH | ImGuiTableFlags.SizingStretchProp))
            return;
        try
        {
            ImGui.TableSetupColumn("Character", ImGuiTableColumnFlags.WidthStretch, 1.4f);
            if (wide)
            {
                ImGui.TableSetupColumn("Pocket", ImGuiTableColumnFlags.WidthFixed, 105 * UiKit.Scale);
                ImGui.TableSetupColumn("Retainers", ImGuiTableColumnFlags.WidthFixed, 105 * UiKit.Scale);
            }
            ImGui.TableSetupColumn("Total", ImGuiTableColumnFlags.WidthFixed, 110 * UiKit.Scale);
            ImGui.TableSetupColumn("Today", ImGuiTableColumnFlags.WidthFixed, 105 * UiKit.Scale);
            ImGui.TableHeadersRow();
            foreach (var ch in characters)
            {
                ImGui.TableNextRow();
                ImGui.TableNextColumn();
                ImGui.TextUnformatted($"{ch.Name} ({WorldName(ch.HomeWorld)})");
                if (!wide) UiKit.Muted($"{ShortGil(ch.PocketGil)} pocket · {ShortGil(ch.RetainerGil)} ret");
                if (wide)
                {
                    ImGui.TableNextColumn();
                    ImGui.TextUnformatted($"{ch.PocketGil:N0}");
                    ImGui.TableNextColumn();
                    ImGui.TextUnformatted($"{ch.RetainerGil:N0}");
                }
                ImGui.TableNextColumn();
                ImGui.TextColored(UiKit.HqGold, $"{ch.TotalGil:N0}");
                ImGui.TableNextColumn();
                ImGui.TextColored(DeltaColor(ch.TodayNet), SignedGil(ch.TodayNet));
            }
        }
        finally { ImGui.EndTable(); }
    }

    private void DrawEventDetails(GilLocalEvent ev)
    {
        if (ev.ItemId is { } itemId and > 0)
        {
            var hq = ev.Hq == true;
            UiKit.ItemIcon(ItemIcon, itemId, hq, 18f);
            var label = ev.Quantity is { } qty and > 1
                ? $"{ItemName(itemId)} x{qty}"
                : ItemName(itemId);
            if (ImGui.Selectable($"{label}##gil-ev-{ev.EventId}"))
                OpenItem(itemId);
            if (hq) { ImGui.SameLine(); UiKit.QualityBadge(true); }
            return;
        }
        if (ev.RetainerName is { Length: > 0 } retName)
        {
            ImGui.TextUnformatted(retName);
            return;
        }
        if (ev.Category == GilCategory.RetainerTransfer && ev.NetDelta == 0)
        {
            UiKit.Muted(ev.PocketDelta > 0 ? "Retainer -> Pocket" : "Pocket -> Retainer");
            return;
        }
        UiKit.Muted(ev.CharacterName);
    }

    private void DrawDeleteCharacterModal()
    {
        if (openDeleteModal)
        {
            ImGui.OpenPopup("Delete synced gil history?");
            openDeleteModal = false;
        }
        if (ImGui.BeginPopupModal("Delete synced gil history?", ImGuiWindowFlags.AlwaysAutoResize))
        {
            ImGui.TextUnformatted($"Pause gil sync and delete all synced gil history for {pendingDeleteCharName ?? "this character"}?");
            UiKit.Hint("Local tracking on this PC is unaffected until cleared separately.");
            if (ImGui.Button("Delete synced history"))
            {
                if (pendingDeleteCharId is not null)
                    SetConsent(pendingDeleteCharId, false, true);
                pendingDeleteCharId = null;
                pendingDeleteCharName = null;
                ImGui.CloseCurrentPopup();
            }
            ImGui.SameLine();
            if (ImGui.Button("Cancel"))
            {
                pendingDeleteCharId = null;
                pendingDeleteCharName = null;
                ImGui.CloseCurrentPopup();
            }
            ImGui.EndPopup();
        }
    }

    private static string SignedGil(long amount) =>
        amount > 0 ? $"+{amount:N0}" : amount < 0 ? $"-{Math.Abs(amount):N0}" : "0";

    private static string ShortGil(long amount)
    {
        var abs = Math.Abs((double)amount);
        var sign = amount < 0 ? "-" : "";
        return abs >= 1_000_000_000 ? $"{sign}{abs / 1_000_000_000:0.##}B"
            : abs >= 1_000_000 ? $"{sign}{abs / 1_000_000:0.#}M"
            : abs >= 1_000 ? $"{sign}{abs / 1_000:0.#}K"
            : $"{sign}{Math.Abs(amount):N0}";
    }

    private static string SignedShortGil(long amount) =>
        amount > 0 ? $"+{ShortGil(amount)}" : ShortGil(amount);

    private static Vector4 DeltaColor(long amount) =>
        amount > 0 ? UiKit.Success : amount < 0 ? UiKit.Danger : new Vector4(0.65f, 0.65f, 0.70f, 1f);
}
