using System.Numerics;
using Dalamud.Bindings.ImGui;
using Ultros.Client;

namespace UltrosPlugin.Ui;

/// <summary>
/// Connecting, reconnecting and permissions. The status line is on every page with the one
/// action that helps right now. The rest is at the top of Settings.
/// </summary>
internal sealed class ConnectionPanel
{
    private readonly AccountPrivacy privacy = new();
    private string label = ClientWorker.DefaultLabel;
    private bool revealCode;
    private string? pendingCode;

    /// <summary>Request approval and open it in the browser. Null keeps the current name.</summary>
    internal Action<string?> Connect { get; init; } = _ => { };
    internal Action ReviewPermissions { get; init; } = () => { };
    internal Action Disconnect { get; init; } = () => { };
    internal Action Retry { get; init; } = () => { };
    internal Action Cancel { get; init; } = () => { };
    internal Action UseSeparateConnection { get; init; } = () => { };
    internal Action<bool> SetStaySignedIn { get; init; } = _ => { };
    internal Action<string> Open { get; init; } = _ => { };

    internal void Track(ClientView view, bool visible)
    {
        privacy.Track(view.Session, visible, view.Connected);
        if (!visible || pendingCode != view.HumanCode) revealCode = false;
        pendingCode = view.HumanCode;
    }

    internal void Reset() { privacy.Reset(); revealCode = false; }

    internal void StatusLine(ClientView v)
    {
        var (text, color) = v.State switch
        {
            ConnectionState.Connected => ("Connected", UiKit.Success),
            ConnectionState.Approving => ($"Waiting for your approval in the browser · code {ConnectionAccess.PartialCode(v.HumanCode ?? "")}", UiKit.Accent),
            ConnectionState.Retrying => ("Ultros can’t be reached. Retrying…", UiKit.Warning),
            ConnectionState.NeedsReconnect => ("Signed out. Reconnect to keep syncing.", UiKit.Warning),
            ConnectionState.InUse => ("Another game client on this PC is using this connection.", UiKit.Warning),
            ConnectionState.UpdateRequired => ("Update Ultros in /xlplugins to reconnect.", UiKit.Warning),
            ConnectionState.NotConnected => ("Not connected. Market prices work without an account.", ImGui.GetStyle().Colors[(int)ImGuiCol.TextDisabled]),
            _ => ("Starting…", ImGui.GetStyle().Colors[(int)ImGuiCol.TextDisabled]),
        };
        UiKit.Dot(color);
        ImGui.SameLine(0, 8 * UiKit.Scale);
        ImGui.AlignTextToFramePadding();
        ImGui.TextUnformatted(text);
        NextStep(v, "status");
    }

    /// <summary>What the last action did. The status line already says whether you are connected.</summary>
    internal static string Footer(ClientView v) => v.Status.TrimEnd('.') is "Connected" or "Disconnected" ? "" : v.Status;

    /// <summary>The one button that moves this state forward. The keyboard ID keeps the two places apart.</summary>
    private void NextStep(ClientView v, string id)
    {
        ImGui.PushID(id);
        try
        {
            switch (v.State)
            {
                case ConnectionState.NotConnected:
                    UiKit.Inline(110);
                    if (ImGui.Button("Connect")) Connect(label);
                    break;
                case ConnectionState.NeedsReconnect:
                    UiKit.Inline(110);
                    if (ImGui.Button("Reconnect")) Connect(null);
                    break;
                case ConnectionState.Retrying:
                    UiKit.Inline(110);
                    if (ImGui.Button("Retry now")) Retry();
                    break;
                case ConnectionState.InUse:
                    UiKit.Inline(230);
                    if (ImGui.Button("Use a separate connection")) UseSeparateConnection();
                    if (ImGui.IsItemHovered()) ImGui.SetTooltip("Connect this game client on its own. You approve it once, and it is remembered for next time.");
                    break;
                case ConnectionState.Approving:
                    UiKit.Inline(230);
                    if (ImGui.Button("Open approval page")) Open(v.ApprovalUrl ?? v.VerificationUrl);
                    UiKit.Inline(80);
                    if (ImGui.Button("Cancel")) { Cancel(); revealCode = false; }
                    break;
            }
        }
        finally { ImGui.PopID(); }
    }

    internal void Draw(ClientView v)
    {
        UiKit.Section("Connection");
        if (v.Session is { } session)
        {
            ImGui.TextUnformatted($"Account: {(privacy.Revealed ? session.AccountName : AccountPrivacy.MaskName(session.AccountName))}");
            if (v.Connected)
            {
                UiKit.Inline(140);
                var reveal = privacy.Revealed;
                if (ImGui.Checkbox("Show account", ref reveal)) privacy.Revealed = reveal;
                if (ImGui.IsItemHovered()) ImGui.SetTooltip("Hidden again when you leave Settings or close this window.");
            }
            if (privacy.Revealed) UiKit.Hint($"Account ID: {session.AccountId}");
            UiKit.Hint($"This game client: {session.Label}");
        }

        switch (v.State)
        {
            case ConnectionState.NotConnected:
                ImGui.TextWrapped("Connect your Ultros account for shared lists, private retainer listings, gil history and price alerts in game. Your browser opens so you can approve it.");
                if (v.SeparateConnection) UiKit.Hint("Another game client is using the main connection, so this one gets its own.");
                ImGui.SetNextItemWidth(240 * UiKit.Scale);
                ImGui.InputText("Name for this game client", ref label, 64);
                ImGui.Spacing();
                if (ImGui.Button("Connect to Ultros")) Connect(label);
                break;
            case ConnectionState.NeedsReconnect:
                ImGui.TextWrapped("Reconnect with the same account to keep your permissions and alert rules. Gil changes found in the meantime sync afterwards.");
                NextStep(v, "panel");
                UiKit.Inline();
                DisconnectButton("Forget this account…");
                break;
            case ConnectionState.Retrying:
                ImGui.TextWrapped("You’re still signed in. Ultros reconnects on its own when the website is back.");
                NextStep(v, "panel");
                UiKit.Inline();
                DisconnectButton("Disconnect…");
                break;
            case ConnectionState.InUse:
                ImGui.TextWrapped("Two game clients can’t share one connection. Close the other one, or give this one its own.");
                NextStep(v, "panel");
                break;
            case ConnectionState.UpdateRequired:
                ImGui.TextWrapped("This version is too old for the website. Update Ultros in /xlplugins, then reload it. Your saved work is kept.");
                break;
            case ConnectionState.Approving:
                Approval(v);
                break;
            case ConnectionState.Connected:
                Permissions(v);
                if (ImGui.Button("Change permissions")) ReviewPermissions();
                if (ImGui.IsItemHovered()) ImGui.SetTooltip("Choose them on the website. This connection keeps working until you approve.");
                UiKit.Inline();
                if (ImGui.Button("Manage game clients")) Open(new Uri(new Uri(v.VerificationUrl), "/plugin/devices").AbsoluteUri);
                UiKit.Inline(130);
                DisconnectButton("Disconnect…");
                break;
        }

        if (v.CanStaySignedIn && v.State is not (ConnectionState.InUse or ConnectionState.Starting)) StaySignedIn(v);
        DisconnectPopup();
    }

    private static void Permissions(ClientView v)
    {
        if (!ImGui.BeginTable("access", 2, ImGuiTableFlags.SizingFixedFit)) return;
        try
        {
            foreach (var group in ConnectionAccess.Describe(v.Scopes))
            {
                ImGui.TableNextRow();
                ImGui.TableNextColumn();
                ImGui.TextUnformatted(group.Title);
                ImGui.TableNextColumn();
                if (group.Allowed) ImGui.TextUnformatted(group.Access);
                else UiKit.Muted(group.Access);
            }
        }
        finally { ImGui.EndTable(); }
    }

    private void Approval(ClientView v)
    {
        ImGui.TextWrapped("Check the account in your browser, then approve this game client. The page should show the same code.");
        ImGui.SetWindowFontScale(1.45f);
        ImGui.TextUnformatted(revealCode && v.HumanCode is { } code ? code : ConnectionAccess.PartialCode(v.HumanCode ?? ""));
        ImGui.SetWindowFontScale(1);
        NextStep(v, "panel");
        if (!ImGui.CollapsingHeader("Approve on a phone or another PC")) return;
        ImGui.TextWrapped($"Open {v.VerificationUrl} there and enter the code.");
        ImGui.Checkbox("Show the whole code", ref revealCode);
        UiKit.Inline(120);
        if (ImGui.Button("Copy code")) ImGui.SetClipboardText(v.HumanCode ?? "");
        UiKit.Hint("Don’t show the whole code on a stream. Anyone who enters it can connect this game client to their account.");
    }

    private void StaySignedIn(ClientView v)
    {
        ImGui.Spacing();
        var stay = v.StaySignedIn;
        if (ImGui.Checkbox("Stay signed in after restarting the game", ref stay)) SetStaySignedIn(stay);
        UiKit.Hint("Linux, Steam Deck and Mac have no protected storage the game can use, so this keeps your sign-in in an ordinary file. Other programs running as your user can read it and use this connection until you disconnect it. When this is off, you reconnect after each restart.");
    }

    private bool openDisconnect;
    private void DisconnectButton(string text) { if (ImGui.Button(text)) openDisconnect = true; }
    private void DisconnectPopup()
    {
        // Opened here because a popup belongs to the ID scope that draws it.
        if (openDisconnect) { ImGui.OpenPopup("Disconnect this game client?"); openDisconnect = false; }
        if (!ImGui.BeginPopupModal("Disconnect this game client?", ImGuiWindowFlags.AlwaysAutoResize)) return;
        ImGui.TextUnformatted("List sync, retainer uploads, gil sync and alerts will stop on this client.");
        ImGui.TextUnformatted("Everything already saved stays on Ultros.");
        if (ImGui.Button("Disconnect")) { Disconnect(); Reset(); ImGui.CloseCurrentPopup(); }
        ImGui.SameLine();
        if (ImGui.Button("Cancel")) ImGui.CloseCurrentPopup();
        ImGui.EndPopup();
    }
}
