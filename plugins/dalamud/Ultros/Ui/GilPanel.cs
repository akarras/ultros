using System.Globalization;
using System.Numerics;
using Dalamud.Bindings.ImGui;
using Ultros.Client;

namespace UltrosPlugin.Ui;

/// <summary>The gil ledger: the synced account history, or this PC's own log without a connection.</summary>
internal sealed class GilPanel
{
    private static readonly (GilLedgerKind Kind, string Label)[] Kinds =
    [
        (GilLedgerKind.All, "Everything"), (GilLedgerKind.Sales, "Sales"), (GilLedgerKind.Purchases, "Purchases"),
        (GilLedgerKind.Upkeep, "Travel & repairs"), (GilLedgerKind.Other, "Other"),
    ];
    private GilLedgerKind kind;
    private bool showTransfers;
    private bool showCharacters;
    private (string Id, string Name, int HomeWorld)? character;
    private bool characterSynced;
    private (GilLedgerView Ledger, GilLedgerDay[] Days)? grouped;
    private (string? Newest, int Count, GilLedgerView Ledger)? localLedger;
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
    /// <summary>Called every frame the ledger is visible, with what the player wants to see.</summary>
    internal Action<GilLedgerFilter> Watch { get; init; } = _ => { };
    internal Action More { get; init; } = () => { };

    internal void Draw(ClientView view, GilLocalView local, string captureStatus)
    {
        UiKit.Heading("Gil ledger", "Where your gil comes from and goes. Only you can see this.");

        var hasRead = view.Connected && view.Scopes.Contains("gil:read");
        var hasWrite = view.Connected && view.Scopes.Contains("gil:write");
        if (view.Connected && !hasWrite)
            UiKit.Banner("gil-auth", "Gil sync is off",
                "This PC keeps its own log. Allow gil sync to keep a full history across characters and PCs, with charts on the website.",
                "Allow gil sync…", AuthorizeGil, warning: false);

        var synced = hasRead ? view.GilSummary : null;
        Totals(synced, local);

        ImGui.Spacing();
        if (ImGui.Button("Open charts on Ultros"))
            OpenUrl(new Uri(new Uri(view.VerificationUrl), "/profile/gil").AbsoluteUri);
        UiKit.Inline(120);
        ImGui.BeginDisabled(!hasRead || view.RefreshingGil);
        if (ImGui.Button(view.RefreshingGil ? "Refreshing…" : "Refresh")) Refresh();
        ImGui.EndDisabled();
        UiKit.Inline(180);
        if (ImGui.Button(showCharacters ? "Hide characters" : "Characters and sync")) showCharacters = !showCharacters;
        var sync = view.PendingGilUploads == 0 ? view.GilStatus : view.Connected ? "Syncing recent changes…" : "Recent changes sync when you reconnect.";
        UiKit.Hint($"{captureStatus} {sync}".Trim());

        if (showCharacters)
        {
            if (synced is { Characters.Length: > 0 }) DrawSyncedCharactersTable(synced.Characters, hasWrite);
            else if (local.Characters.Length > 0) DrawLocalCharactersTable(local.Characters);
            else UiKit.Hint("Log in to a character to start.");
        }

        Ledger(view, local, hasRead && view.GilLedgerSupported ? synced : null);
        DrawDeleteCharacterModal();
    }

    private static void Totals(GilOverview? synced, GilLocalView local)
    {
        var account = synced is { HasData: true };
        var current = local.CurrentCharacter;
        UiKit.KpiRow(200,
            account
                ? new KpiCard("All characters", $"{synced!.TotalGil:N0}", $"{ShortGil(synced.PocketGil)} carried · {ShortGil(synced.RetainerGil)} on retainers", UiKit.HqGold)
                : new KpiCard("Characters on this PC", $"{local.LocalTotalGil:N0}", $"{local.Characters.Length} character{(local.Characters.Length == 1 ? "" : "s")}", UiKit.HqGold),
            new KpiCard(current?.Name ?? "Current character", current is null ? "—" : $"{current.TotalGil:N0}",
                current is null ? "Log in to see its gil" : $"{ShortGil(current.PocketGil)} carried · {ShortGil(current.RetainerGil)} on retainers"),
            new KpiCard("This session", SignedGil(local.SessionNet), "Since you logged in", DeltaColor(local.SessionNet)),
            account
                ? new KpiCard("Last 24 hours", SignedGil(synced!.Net24h), $"7 days {SignedShortGil(synced.Net7d)} · 30 days {SignedShortGil(synced.Net30d)}", DeltaColor(synced.Net24h))
                : new KpiCard("Today", SignedGil(local.TodayNet), "Since 00:00 server time", DeltaColor(local.TodayNet)));
    }

    /// <param name="synced">The account whose ledger the server can send, or null to show this PC's log.</param>
    private void Ledger(ClientView view, GilLocalView local, GilOverview? synced)
    {
        ImGui.Separator();
        // The server and this PC name characters differently, so a choice does not carry over.
        if (characterSynced != synced is not null) { character = null; characterSynced = synced is not null; }
        var choices = synced is not null
            ? synced.Characters.Select(c => (c.Id, c.Name, c.HomeWorld)).ToArray()
            : local.Characters.Select(c => (Id: c.ContentId, c.Name, c.HomeWorld)).ToArray();
        if (character is { } selected && choices.All(c => c.Id != selected.Id)) character = null;
        Filters(choices);

        var filter = new GilLedgerFilter(character?.Id, kind, showTransfers && kind is GilLedgerKind.All or GilLedgerKind.Other);
        GilLedgerView? ledger;
        if (synced is not null)
        {
            Watch(filter);
            ledger = view.GilLedger?.Filter == filter ? view.GilLedger : null;
            Waiting(view, local, filter);
        }
        else
        {
            ledger = LocalLedger(filter, local.RecentEvents);
            UiKit.Hint(view.Connected && view.Scopes.Contains("gil:read") ? "Showing this PC’s latest 200 changes. The full history is on the website." : "Showing this PC’s latest 200 changes.");
        }

        if (ledger?.Error is { } error) UiKit.Hint($"{error} Trying again shortly.");
        if (ledger is null || ledger is { Loading: true, Events.Length: 0 }) { UiKit.Hint("Loading…"); return; }
        if (ledger.Events.Length == 0)
        {
            if (ledger.Error is null)
                UiKit.Empty(filter == new GilLedgerFilter() ? "Nothing here yet" : "Nothing matches this filter",
                    "Buy or sell something, or visit a summoning bell after your retainers make a sale.");
            return;
        }

        if (!ReferenceEquals(grouped?.Ledger, ledger)) grouped = (ledger, GilLedger.ByDay(ledger, TimeZoneInfo.Local));
        var showCharacter = character is null && choices.Length > 1;
        foreach (var day in grouped!.Value.Days) Day(day, showCharacter);
        if (!ledger.HasMore) return;
        ImGui.Spacing();
        if (ledger.Events.Length >= GilLedger.MaxLoaded) { UiKit.Hint("Older entries are on the website."); return; }
        ImGui.BeginDisabled(ledger.Loading);
        if (ImGui.Button(ledger.Loading ? "Loading…" : "Load more")) More();
        ImGui.EndDisabled();
    }

    private GilLedgerView LocalLedger(GilLedgerFilter filter, GilLocalEvent[] events)
    {
        var newest = events.FirstOrDefault()?.EventId;
        if (localLedger is not { } cached || cached.Ledger.Filter != filter || cached.Newest != newest || cached.Count != events.Length)
            localLedger = cached = (newest, events.Length, GilLedger.FromLocal(filter, events));
        return cached.Ledger;
    }

    private void Filters((string Id, string Name, int HomeWorld)[] choices)
    {
        if (choices.Length > 1)
        {
            ImGui.SetNextItemWidth(200 * UiKit.Scale);
            if (ImGui.BeginCombo("##ledger-character", character?.Name ?? "All characters"))
            {
                if (ImGui.Selectable("All characters", character is null)) character = null;
                foreach (var choice in choices)
                    if (ImGui.Selectable($"{choice.Name} ({WorldName(choice.HomeWorld)})##{choice.Id}", character?.Id == choice.Id)) character = choice;
                ImGui.EndCombo();
            }
            UiKit.Inline(170);
        }
        ImGui.SetNextItemWidth(160 * UiKit.Scale);
        if (ImGui.BeginCombo("##ledger-kind", Kinds.First(k => k.Kind == kind).Label))
        {
            foreach (var (value, label) in Kinds)
                if (ImGui.Selectable(label, kind == value)) kind = value;
            ImGui.EndCombo();
        }
        if (kind is not (GilLedgerKind.All or GilLedgerKind.Other)) return;
        UiKit.Inline(170);
        ImGui.Checkbox("Show transfers", ref showTransfers);
        if (ImGui.IsItemHovered()) ImGui.SetTooltip("Gil moved to or from retainers and the free company chest. It never counts as earned or spent.");
    }

    /// <summary>What just happened is on this PC first. Show it until the synced ledger has it.</summary>
    private void Waiting(ClientView view, GilLocalView local, GilLedgerFilter filter)
    {
        if (view.PendingGilEventIds is not { Length: > 0 } pending) return;
        var rows = GilLedger.FromLocal(filter with { CharacterId = null }, local.RecentEvents
            .Where(e => pending.Contains(e.EventId) && (character is not { } only || e.CharacterName == only.Name && e.HomeWorld == only.HomeWorld))).Events;
        if (rows.Length == 0) return;
        ImGui.Spacing();
        UiKit.Muted("Waiting to sync");
        Rows("ledger-waiting", rows, character is null);
    }

    private void Day(GilLedgerDay day, bool showCharacter)
    {
        ImGui.Spacing();
        ImGui.TextUnformatted(DayLabel(day.Day));
        if (day.Earned is { } earned && day.Spent is { } spent && (earned > 0 || spent > 0))
        {
            ImGui.SameLine();
            ImGui.TextColored(UiKit.Success, $"+{earned:N0}");
            ImGui.SameLine();
            ImGui.TextColored(UiKit.Danger, $"-{spent:N0}");
        }
        Rows($"ledger-{day.Day:yyyyMMdd}", day.Events, showCharacter);
    }

    private static string DayLabel(DateTime day)
    {
        var age = (DateTime.Now.Date - day).Days;
        return age == 0 ? "Today" : age == 1 ? "Yesterday"
            : day.ToString(day.Year == DateTime.Now.Year ? "dddd, d MMMM" : "d MMMM yyyy", CultureInfo.InvariantCulture);
    }

    private void Rows(string id, GilLedgerEvent[] events, bool showCharacter)
    {
        if (!ImGui.BeginTable(id, 4, ImGuiTableFlags.RowBg | ImGuiTableFlags.BordersInnerH | ImGuiTableFlags.SizingStretchProp)) return;
        try
        {
            // The same widths in every day keep the columns in line without repeating a header.
            ImGui.TableSetupColumn("Time", ImGuiTableColumnFlags.WidthFixed, 52 * UiKit.Scale);
            ImGui.TableSetupColumn("Type", ImGuiTableColumnFlags.WidthFixed, 128 * UiKit.Scale);
            ImGui.TableSetupColumn("Details", ImGuiTableColumnFlags.WidthStretch, 1f);
            ImGui.TableSetupColumn("Change", ImGuiTableColumnFlags.WidthFixed, 112 * UiKit.Scale);
            foreach (var ev in events)
            {
                ImGui.PushID(ev.Id);
                try
                {
                    ImGui.TableNextRow();
                    ImGui.TableNextColumn();
                    UiKit.Muted(ev.ObservedAt.ToLocalTime().ToString("HH:mm", CultureInfo.InvariantCulture));
                    ImGui.TableNextColumn();
                    ImGui.TextUnformatted(GilCategory.Label(ev.Category));
                    ImGui.TableNextColumn();
                    Details(ev, showCharacter);
                    ImGui.TableNextColumn();
                    if (ev.NetDelta == 0) UiKit.Muted($"{Math.Abs(ev.PocketDelta):N0}");
                    else ImGui.TextColored(DeltaColor(ev.NetDelta), SignedGil(ev.NetDelta));
                }
                finally { ImGui.PopID(); }
            }
        }
        finally { ImGui.EndTable(); }
    }

    private void Details(GilLedgerEvent ev, bool showCharacter)
    {
        var who = ev.RetainerName is { Length: > 0 } retainer
            ? showCharacter ? $"{retainer} · {ev.CharacterName}" : retainer
            : showCharacter ? ev.CharacterName : "";
        if (ev.ItemId is { } item and > 0)
        {
            var hq = ev.Hq == true;
            UiKit.ItemIcon(ItemIcon, item, hq, 18f);
            var name = ItemName(item).Replace('#', '＃');
            if (ImGui.Selectable($"{name}{(hq ? " HQ" : "")}{(ev.Quantity is { } quantity and > 1 ? $" x{quantity}" : "")}##item")) OpenItem(item);
            if (ImGui.IsItemHovered()) ImGui.SetTooltip(SaleTooltip(ev));
            if (who.Length > 0) UiKit.Muted(who);
            return;
        }
        if (ev.Category == GilCategory.RetainerTransfer && ev.NetDelta == 0)
        {
            var direction = ev.PocketDelta > 0 ? "Taken from a retainer" : "Given to a retainer";
            UiKit.Muted(who.Length > 0 ? $"{direction} · {who}" : direction);
        }
        else if (who.Length > 0) UiKit.Muted(who);
    }

    private static string SaleTooltip(GilLedgerEvent ev)
    {
        var sold = ev.SoldAt is { } at ? $"Sold {TimestampFormat.FormatRelativeOrLocal(at)}." : "";
        var source = ev.SaleSource == "inferred" ? "Item worked out from your last uploaded listings." : "";
        return string.Join("\n", new[] { sold, source, "Click for market prices." }.Where(line => line.Length > 0));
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
