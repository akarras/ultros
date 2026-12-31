using Dalamud.Bindings.ImGui;
using Ultros.Client;

namespace UltrosPlugin.Ui;

internal sealed class BellRetainerPanel
{
    internal Action<ObservedCharacter> Refresh { get; init; } = _ => { };
    internal Action<ObservedCharacter> UseGameOrder { get; init; } = _ => { };
    internal Action Manage { get; init; } = () => { };
    internal Action OpenLedger { get; init; } = () => { };

    internal void Draw(ClientView view, ObservedCharacter character, BellSummary? sales = null)
    {
        var allowed = view.Connected && view.Scopes.Contains("retainers:register");
        var missing = allowed ? RetainerRoster.Missing(view.Characters, character) : 0;
        ImGui.BeginDisabled(view.Registering);
        if (ImGui.SmallButton(view.Registering ? "Ultros · Refreshing…"
            : missing > 0 ? $"Ultros · Refresh retainers (+{missing})"
            : sales is not null ? $"Ultros · +{sales.Total:N0} gil"
            : "Ultros"))
        {
            if (missing > 0) Refresh(character);
            else ImGui.OpenPopup("Ultros retainers");
        }
        ImGui.EndDisabled();
        if (ImGui.IsItemHovered())
            ImGui.SetTooltip(missing > 0 ? "Save missing retainers to your Ultros account."
                : sales is not null ? "Sold since your last visit. Click for details."
                : "Refresh retainers, match the game's order, or open your gil ledger.");
        ImGui.SetNextWindowBgAlpha(1);
        if (!ImGui.BeginPopup("Ultros retainers")) return;
        try
        {
            if (sales is not null)
            {
                UiKit.Muted(sales.Since is { } since ? $"Since your last visit ({TimestampFormat.FormatRelativeOrLocal(since)})" : "Since your last visit");
                if (ImGui.BeginTable("bell-sales", 2, ImGuiTableFlags.SizingFixedFit))
                {
                    foreach (var sale in sales.Sales)
                    {
                        ImGui.TableNextRow();
                        ImGui.TableNextColumn();
                        ImGui.TextUnformatted(sale.Retainer);
                        ImGui.TableNextColumn();
                        ImGui.TextColored(UiKit.Success, $"+{sale.Gil:N0}");
                    }
                    ImGui.EndTable();
                }
                ImGui.Separator();
            }
            if (ImGui.MenuItem("Open ledger")) OpenLedger();
            if (ImGui.MenuItem("Refresh retainers", "", false, allowed && !view.Registering)) Refresh(character);
            var saved = ClientWorker.LatestObservation(view.Characters, character);
            var canOrder = allowed && view.RetainerPreferences && !view.Registering && saved is not null && RetainerRoster.GameOrder(saved, character) is not null;
            if (ImGui.MenuItem("Use in-game order", "", false, canOrder)) UseGameOrder(character);
            if (ImGui.IsItemHovered()) ImGui.SetTooltip("Save this character's retainer order on Ultros as well as in this client.");
            if (ImGui.MenuItem("Manage retainers…")) Manage();
            if (!allowed) UiKit.Hint(view.Connected ? "Allow retainers in Settings to refresh here." : "Connect to Ultros to refresh here.");
        }
        finally { ImGui.EndPopup(); }
    }
}
