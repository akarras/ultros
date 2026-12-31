namespace Ultros.Client;

public enum CommandTarget { Toggle, Market, Lists, Retainers, Gil, Notifications, Settings, Search }

/// <summary>What the text after /ultros opens. Anything that is not a page name searches the market for that item.</summary>
public sealed record ChatCommand(CommandTarget Target, string Search = "")
{
    public const string Help = "Open Ultros. Add a page (gil, lists, retainers, market, alerts, settings) or an item name to search the market.";

    public static ChatCommand Parse(string arguments)
    {
        var text = arguments.Trim();
        return text.ToLowerInvariant() switch
        {
            "" => new(CommandTarget.Toggle),
            "gil" or "ledger" => new(CommandTarget.Gil),
            "list" or "lists" or "cart" => new(CommandTarget.Lists),
            "retainer" or "retainers" => new(CommandTarget.Retainers),
            "market" or "prices" => new(CommandTarget.Market),
            "alert" or "alerts" or "notification" or "notifications" => new(CommandTarget.Notifications),
            "setting" or "settings" or "config" or "connect" or "account" => new(CommandTarget.Settings),
            _ => new(CommandTarget.Search, text.Length > 100 ? text[..100] : text),
        };
    }

    /// <summary>The item to open right away: an exact name, or the only match.</summary>
    public static int? Pick(string search, (int Id, string Name)[] matches)
    {
        var exact = matches.Where(m => m.Name.Equals(search, StringComparison.OrdinalIgnoreCase)).ToArray();
        return exact.Length > 0 ? exact[0].Id : matches.Length == 1 ? matches[0].Id : null;
    }
}
