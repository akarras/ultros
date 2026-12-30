using Dalamud.Game.Gui.Dtr;
using Dalamud.Plugin.Services;

namespace UltrosPlugin;

/// <summary>Today's gil change in the game's server info bar. Off until the player turns it on.</summary>
internal sealed class GilServerBar : IDisposable
{
    private readonly GilCapture gil;
    private readonly Configuration config;
    private readonly Action open;
    private IDtrBarEntry? entry;
    private DateTimeOffset nextUpdate;

    internal GilServerBar(GilCapture gil, Configuration config, Action open)
    {
        this.gil = gil;
        this.config = config;
        this.open = open;
        Plugin.Framework.Update += Update;
    }

    private void Update(IFramework framework)
    {
        if (!config.ServerBarGilEnabled || !config.GilTrackingEnabled)
        {
            entry?.Remove();
            entry = null;
            return;
        }
        var now = DateTimeOffset.UtcNow;
        if (now < nextUpdate) return;
        nextUpdate = now.AddSeconds(1);
        entry ??= Plugin.ServerBar.Get("Ultros gil today");
        entry.OnClick ??= _ => open();
        var local = gil.LocalView;
        entry.Text = $"{(local.TodayNet > 0 ? "+" : "")}{local.TodayNet:N0} gil";
        entry.Tooltip = $"Ultros: gil change today, across the characters on this PC.\nTotal {local.LocalTotalGil:N0} gil. Click to open the ledger.";
        entry.Shown = Plugin.Player.IsLoaded && local.Characters.Length > 0;
    }

    public void Dispose()
    {
        Plugin.Framework.Update -= Update;
        entry?.Remove();
    }
}
