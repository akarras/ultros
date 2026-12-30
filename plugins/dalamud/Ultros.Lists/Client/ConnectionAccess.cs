namespace Ultros.Client;

/// <summary>What a connection may do, in the same four groups the approval page uses.</summary>
public sealed record AccessGroup(string Title, string Access, bool Allowed);

public static class ConnectionAccess
{
    public static AccessGroup[] Describe(string[] scopes)
    {
        bool Has(string scope) => scopes.Contains(scope);
        return
        [
            Group("Lists", Has("lists:write") ? "View and edit" : Has("lists:read") ? "View only" : null),
            Group("Retainers", !Has("retainers:read") ? null
                : (Has("retainers:register"), Has("retainers:upload")) switch
                {
                    (true, true) => "Save retainers and upload listings",
                    (true, false) => "Save retainers",
                    (false, true) => "Upload listings",
                    _ => "View only",
                }),
            Group("Gil", Has("gil:write") ? "Sync and view" : Has("gil:read") ? "View only" : null),
            Group("Alerts", Has("notifications:read") ? "Receive in game" : null),
        ];
    }
    private static AccessGroup Group(string title, string? access) => new(title, access ?? "Off", access is not null);

    /// <summary>
    /// The first half of the code is enough to match this request with the approval page. The
    /// whole code would let anyone watching a stream approve it with their own account.
    /// </summary>
    public static string PartialCode(string code) => code.Length == 9 ? code[..5] + "••••" : "••••-••••";
}
