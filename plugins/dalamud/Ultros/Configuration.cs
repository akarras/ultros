using Dalamud.Configuration;
using Ultros.Client;
namespace UltrosPlugin;
[Serializable]
internal sealed class Configuration : IPluginConfiguration
{
    public int Version { get; set; } = 2;
    public string Profile { get; set; } = "main";
    public bool Localhost { get; set; }
    public string LocalOrigin { get; set; } = "http://localhost:8080";
    /// <summary>Give a second game client on this PC its own connection instead of waiting for the first.</summary>
    public bool SeparateConnections { get; set; }
    /// <summary>Only where Windows protection does not exist. The player is told what this means before turning it on.</summary>
    public bool StaySignedIn { get; set; }
    /// <summary>The one game build the player confirmed for reading game data.</summary>
    public string? ConfirmedGameBuild { get; set; }
    public bool CaptureEnabled { get; set; } = true;
    public bool InventoryProgressEnabled { get; set; }
    public bool GilTrackingEnabled { get; set; } = true;
    public bool BellSummaryChatEnabled { get; set; } = true;
    public bool ServerBarGilEnabled { get; set; }
    public bool ItemContextMenuEnabled { get; set; } = true;
    public bool BellShortcutEnabled { get; set; } = true;
    public bool NotificationChatEnabled { get; set; } = true;
    public int NotificationChatType { get; set; } = (int)Dalamud.Game.Text.XivChatType.Echo;
    public bool NotificationPopup { get; set; }
    public bool NotificationSound { get; set; }
    public int NotificationSoundId { get; set; } = 2;

    // Version 1 confirmed each reader separately. Read once by Confirm, then left alone.
    public string? CaptureGameBuild { get; set; }
    public string? GilTrackingGameBuild { get; set; }
    public string? InventoryProgressGameBuild { get; set; }

    /// <summary>Set the first confirmed build, from version 1 settings when there are any.</summary>
    internal void Confirm(string build)
    {
        if (ConfirmedGameBuild is not null) return;
        // Version 1 saved a build with every explicit pause. Without one, an old
        // default-off value was never the player's choice.
        CaptureEnabled |= CaptureGameBuild is null;
        GilTrackingEnabled |= GilTrackingGameBuild is null;
        ConfirmedGameBuild = GameBuild.Confirmed(build,
            [(CaptureEnabled, CaptureGameBuild), (GilTrackingEnabled, GilTrackingGameBuild), (InventoryProgressEnabled, InventoryProgressGameBuild)]);
        Version = 2;
        Plugin.Interface.SavePluginConfig(this);
    }
}
