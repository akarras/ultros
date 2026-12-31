namespace Ultros.Client;

/// <summary>
/// Reading game data stops when the game is patched, until the player confirms once. Older
/// versions asked separately for listings, gil and inventory.
/// </summary>
public static class GameBuild
{
    /// <summary>
    /// Turn the old per-feature confirmations into one. A feature that was never set up does
    /// not count, so a new installation starts without a question. If any feature in use was
    /// last confirmed for another build, that build is returned and the player is asked once.
    /// </summary>
    public static string Confirmed(string current, IEnumerable<(bool Enabled, string? Build)> features) =>
        features.Where(f => f.Enabled && f.Build is not null && f.Build != current).Select(f => f.Build!).FirstOrDefault() ?? current;
}
