using Dalamud.Bindings.ImGui;
using Ultros.Client;

namespace UltrosPlugin.Ui;

/// <summary>One stable listing view for all retainers; no per-retainer lookup window.</summary>
internal sealed class RetainerListingsPanel
{
    private bool showDisabled;
    private (string Id, string Name)? deleting;
    private bool openDelete;
    internal Func<int, string> ItemName { get; init; } = id => $"Item #{id}";
    internal Func<int, string> WorldName { get; init; } = id => $"World #{id}";
    internal Func<int, bool> Marketable { get; init; } = _ => false;
    internal Func<int, bool, ImTextureID?>? ItemIcon { get; init; }
    internal Action<int> OpenItem { get; init; } = _ => { };
    internal Action<string, bool> SetEnabled { get; init; } = (_, _) => { };
    internal Action<bool> SetUploadsHere { get; init; } = _ => { };
    internal Action<string, bool> SetCharacterUploads { get; init; } = (_, _) => { };
    internal Action<string> DeleteListings { get; init; } = _ => { };
    /// <summary>Called while listings are visible, so prices load only when someone looks.</summary>
    internal Action WatchPrices { get; init; } = () => { };

    internal void Draw(ClientView view)
    {
        if (!view.Connected) { UiKit.Empty("Connect to see your listings", "Use Connect at the top of this window."); return; }
        if (!view.Scopes.Contains("retainers:read")) { UiKit.Empty("Retainer access is not approved", "Choose Change permissions in Settings to allow it."); return; }
        if (view.Characters.Length == 0) { UiKit.Empty("No retainers saved yet", "Visit a summoning bell. Your characters and retainers sync automatically."); return; }

        DrawSummary(view);
        WatchPrices();

        if (view.Characters.SelectMany(c => c.Retainers).Any(r => r.Disabled))
            ImGui.Checkbox("Show disabled retainers", ref showDisabled);

        foreach (var character in view.Characters)
        {
            var visible = character.Retainers.Where(r => showDisabled || !r.Disabled).ToArray();
            if (visible.Length == 0) continue;
            ImGui.PushID(character.Id);
            try
            {
                UiKit.Section($"{character.Name} · {WorldName(character.HomeWorld)}");
                if (!character.UploadEnabled) ImGui.TextColored(UiKit.Warning, "Uploads paused for this character.");
                foreach (var retainer in visible)
                {
                    ImGui.PushID(retainer.Id);
                    try
                    {
                        ImGui.Spacing();
                        ImGui.SetWindowFontScale(1.15f);
                        ImGui.TextUnformatted(retainer.Name);
                        ImGui.SetWindowFontScale(1);
                        if (retainer.Disabled) UiKit.Hint("Disabled · saved listings kept; uploads paused.");
                        else if (retainer.Available == false) UiKit.Hint("Unavailable in game at the last bell visit. Turn it off below if you no longer use it.");
                        if (retainer.GroupingConflict) { UiKit.Hint("Saved under another character. Check Uploads below."); continue; }
                        if (!retainer.Registered) { UiKit.Hint("Waiting for this retainer to sync with your account."); continue; }
                        var snapshot = view.RetainerSnapshots?.FirstOrDefault(s => s.RetainerId == retainer.Id);
                        if (snapshot is null)
                        {
                            UiKit.Hint(view.RetainerSnapshots is null
                                ? (view.RefreshingRetainers ? "Loading uploaded listings…" : "Refresh listings to load this retainer's last upload.")
                                : "Open this retainer's Markets window to upload its listings.");
                            continue;
                        }
                        long retainerTotal = 0;
                        foreach (var l in snapshot.Listings) retainerTotal += l.UnitPrice * l.Quantity;
                        UiKit.Hint($"Last uploaded {TimestampFormat.FormatRelativeOrLocal(snapshot.ObservedAt)} · {snapshot.Listings.Length} / 20 listings · {retainerTotal:N0} gil");
                        if (snapshot.Listings.Length == 0) { ImGui.TextUnformatted("No items for sale at the last upload."); continue; }
                        Listings(snapshot.Listings, view.RetainerPrices?.GetValueOrDefault(retainer.Id));
                    }
                    finally { ImGui.PopID(); }
                }
            }
            finally { ImGui.PopID(); }
        }
    }

    private static void DrawSummary(ClientView view)
    {
        var activeRetainers = view.Characters
            .SelectMany(c => c.Retainers)
            .Where(r => r.Registered && !r.Disabled && !r.GroupingConflict)
            .ToArray();
        if (activeRetainers.Length == 0) return;

        var activeIds = activeRetainers.Select(r => r.Id).ToHashSet();
        var snapshots = (view.RetainerSnapshots ?? []).Where(s => activeIds.Contains(s.RetainerId)).ToArray();
        var listedSlots = snapshots.Sum(s => s.Listings.Length);
        long totalGil = 0;
        foreach (var s in snapshots)
            foreach (var row in s.Listings) totalGil += row.UnitPrice * row.Quantity;

        UiKit.KpiRow(
            new KpiCard("Active retainers", activeRetainers.Length.ToString("N0"), $"{snapshots.Length} with snapshots"),
            new KpiCard("Listing slots", $"{listedSlots:N0} / {activeRetainers.Length * 20:N0}", "Across active retainers"),
            new KpiCard("Listed value", $"{totalGil:N0} gil", "Private snapshot total", UiKit.Accent));
    }

    /// <summary>
    /// Everything that decides whether a listing uploads, from this PC down to one retainer.
    /// A listing uploads when every switch above it is on.
    /// </summary>
    internal void Uploads(ClientView view, bool here, bool canUploadHere, string status)
    {
        var canUpload = view.Connected && view.Scopes.Contains("retainers:upload");
        var canManage = view.Connected && view.RetainerPreferences && view.Scopes.Contains("retainers:register");
        if (ImGui.BeginTable("uploads", 3, ImGuiTableFlags.RowBg | ImGuiTableFlags.BordersInnerH | ImGuiTableFlags.SizingStretchProp))
        {
            try
            {
                ImGui.TableSetupColumn("Upload listings from", ImGuiTableColumnFlags.WidthStretch, 1);
                ImGui.TableSetupColumn("Status", ImGuiTableColumnFlags.WidthStretch, 1.2f);
                ImGui.TableSetupColumn("##delete", ImGuiTableColumnFlags.WidthFixed, 130 * UiKit.Scale);
                ImGui.TableHeadersRow();
                Row("This game client", here, canUploadHere, SetUploadsHere, here ? status : "Off for every character on this PC");
                foreach (var character in view.Characters)
                {
                    ImGui.PushID(character.Id);
                    ImGui.Indent(18 * UiKit.Scale);
                    try
                    {
                        Row($"{character.Name} · {WorldName(character.HomeWorld)}", character.UploadEnabled, canUpload && character.Registered,
                            on => SetCharacterUploads(character.Id, on),
                            !character.Registered ? "Visit a summoning bell to save its retainers" : !character.UploadEnabled ? "Paused on every PC" : character.Retainers.Count(r => r.Registered && !r.Disabled) is var on and not 1 ? $"{on} retainers" : "1 retainer");
                        ImGui.BeginDisabled(!canUpload || !character.Registered);
                        if (ImGui.SmallButton("Delete listings…")) { deleting = (character.Id, character.Name); openDelete = true; }
                        ImGui.EndDisabled();
                        ImGui.Indent(18 * UiKit.Scale);
                        foreach (var retainer in character.Retainers)
                        {
                            ImGui.PushID(retainer.Id);
                            Row(retainer.Name, !retainer.Disabled, canManage && retainer.Registered && !retainer.GroupingConflict, on => SetEnabled(retainer.Id, on),
                                retainer.GroupingConflict ? "Saved under another character"
                                    : !retainer.Registered ? "Not saved yet"
                                    : retainer.Disabled ? "Off · saved listings kept"
                                    : retainer.Available == false ? "Unavailable in game" : "");
                            ImGui.PopID();
                        }
                        ImGui.Unindent(18 * UiKit.Scale);
                    }
                    finally { ImGui.Unindent(18 * UiKit.Scale); ImGui.PopID(); }
                }
            }
            finally { ImGui.EndTable(); }
        }
        if (openDelete) { ImGui.OpenPopup("Delete saved listings?"); openDelete = false; }
        if (!ImGui.BeginPopupModal("Delete saved listings?", ImGuiWindowFlags.AlwaysAutoResize)) return;
        ImGui.TextUnformatted($"Pause uploads and delete the saved listings of {deleting?.Name}?");
        UiKit.Hint("Your retainers stay on your account.");
        if (ImGui.Button("Delete saved listings")) { if (deleting is { } target) DeleteListings(target.Id); ImGui.CloseCurrentPopup(); }
        ImGui.SameLine();
        if (ImGui.Button("Cancel")) ImGui.CloseCurrentPopup();
        ImGui.EndPopup();
    }

    private static void Row(string name, bool on, bool allowed, Action<bool> set, string status)
    {
        ImGui.TableNextRow();
        ImGui.TableNextColumn();
        ImGui.BeginDisabled(!allowed);
        // '#' starts an ImGui ID, so show the full-width character instead.
        if (ImGui.Checkbox($"{name.Replace('#', '＃')}##on", ref on)) set(on);
        ImGui.EndDisabled();
        ImGui.TableNextColumn();
        UiKit.Hint(status);
        ImGui.TableNextColumn();
    }

    private void Item(PrivateListing row)
    {
        UiKit.ItemIcon(ItemIcon, row.ItemId, row.Hq, 20f);
        var name = ItemName(row.ItemId).Replace('#', '＃');
        if (Marketable(row.ItemId))
        {
            if (ImGui.Selectable($"{name}##item")) OpenItem(row.ItemId);
        }
        else ImGui.TextWrapped(name);
        if (ImGui.IsItemHovered()) ImGui.SetTooltip(ItemName(row.ItemId));
    }

    private static RetainerPriceQuote? Quote(RetainerPriceLookup? prices, PrivateListing row) =>
        // Prices can still describe the previous upload. Only compare the same listing.
        prices?.Listings.FirstOrDefault(q => q.Slot == row.Slot && q.ItemId == row.ItemId && q.Hq == row.Hq && q.CurrentPrice == row.UnitPrice);

    private static void Competitor(RetainerPriceLookup? prices, PrivateListing row)
    {
        var quote = Quote(prices, row);
        if (quote is null) UiKit.Muted(prices is null ? "…" : "—");
        else if (quote.CompetitorPrice is not { } price) UiKit.Muted("None");
        else ImGui.TextColored(price < row.UnitPrice ? UiKit.Warning : UiKit.Success, price.ToString("N0"));
        if (!ImGui.IsItemHovered() || quote is null) return;
        ImGui.SetTooltip(quote.CompetitorPrice is null ? "No other seller had this item when the market was last checked."
            : $"{(quote.CompetitorPrice < row.UnitPrice ? "Someone is cheaper than you." : "You have the lowest price.")}"
                + (quote.MarketCheckedAt is { } at ? $"\nMarket checked {TimestampFormat.FormatRelativeOrLocal(at)}." : "")
                + (quote.CompetitorPrice < row.UnitPrice && quote.CanSuggest(DateTimeOffset.UtcNow) ? $"\nTo undercut: {quote.SuggestedPrice:N0} gil." : ""));
    }

    private void Listings(PrivateListing[] rows, RetainerPriceLookup? prices)
    {
        if (ImGui.GetContentRegionAvail().X < 700 * UiKit.Scale)
        {
            foreach (var row in rows)
            {
                ImGui.PushID(row.Slot);
                try
                {
                    Item(row);
                    ImGui.TextUnformatted($"{(row.Hq ? "HQ" : "NQ")} · {row.Quantity:N0} × {row.UnitPrice:N0} gil");
                    UiKit.Muted($"Total {(row.UnitPrice * row.Quantity):N0} gil · cheapest other ");
                    ImGui.SameLine(0, 0);
                    Competitor(prices, row);
                    ImGui.Separator();
                }
                finally { ImGui.PopID(); }
            }
            return;
        }
        if (!ImGui.BeginTable("listings", 6, ImGuiTableFlags.RowBg | ImGuiTableFlags.BordersInnerH | ImGuiTableFlags.SizingStretchProp)) return;
        try
        {
            ImGui.TableSetupColumn("Item", ImGuiTableColumnFlags.WidthStretch, 1);
            ImGui.TableSetupColumn("Quality", ImGuiTableColumnFlags.WidthFixed, 55 * UiKit.Scale);
            ImGui.TableSetupColumn("Your price", ImGuiTableColumnFlags.WidthFixed, 95 * UiKit.Scale);
            ImGui.TableSetupColumn("Cheapest other", ImGuiTableColumnFlags.WidthFixed, 105 * UiKit.Scale);
            ImGui.TableSetupColumn("Qty", ImGuiTableColumnFlags.WidthFixed, 44 * UiKit.Scale);
            ImGui.TableSetupColumn("Total", ImGuiTableColumnFlags.WidthFixed, 108 * UiKit.Scale);
            ImGui.TableHeadersRow();
            foreach (var row in rows)
            {
                ImGui.PushID(row.Slot);
                try
                {
                    ImGui.TableNextRow();
                    ImGui.TableNextColumn(); Item(row);
                    ImGui.TableNextColumn(); UiKit.QualityBadge(row.Hq);
                    ImGui.TableNextColumn(); ImGui.TextUnformatted(row.UnitPrice.ToString("N0"));
                    ImGui.TableNextColumn(); Competitor(prices, row);
                    ImGui.TableNextColumn(); ImGui.TextUnformatted(row.Quantity.ToString("N0"));
                    ImGui.TableNextColumn(); ImGui.TextUnformatted((row.UnitPrice * row.Quantity).ToString("N0"));
                }
                finally { ImGui.PopID(); }
            }
        }
        finally { ImGui.EndTable(); }
    }
}
