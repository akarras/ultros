namespace Ultros.Client;

public enum GilLedgerKind { All, Sales, Purchases, Upkeep, Other }

/// <summary>What the player is looking at. A different filter is a different ledger.</summary>
public sealed record GilLedgerFilter(string? CharacterId = null, GilLedgerKind Kind = GilLedgerKind.All, bool Transfers = false);

/// <summary>Loaded rows, newest first. Loading is only true before the first rows of a filter arrive or while adding more.</summary>
public sealed record GilLedgerView(GilLedgerFilter Filter, GilLedgerEvent[] Events, bool HasMore, bool Loading,
    DateTimeOffset? FetchedAt = null, string? Error = null);

/// <summary>One local calendar day of the ledger. Totals are null unless every row of the day is loaded.</summary>
public sealed record GilLedgerDay(DateTime Day, GilLedgerEvent[] Events, long? Earned, long? Spent);

public static class GilLedger
{
    public const int PageSize = 50;
    public const int MaxPage = 200;
    public const int MaxLoaded = 1000;

    /// <summary>
    /// The list can gain rows between two pages, which moves older rows onto the next page
    /// again. Keep the first copy of each.
    /// </summary>
    public static GilLedgerEvent[] Append(GilLedgerEvent[] loaded, GilLedgerEvent[] page)
    {
        var known = loaded.Select(e => e.Id).ToHashSet(StringComparer.Ordinal);
        return [.. loaded, .. page.Where(e => known.Add(e.Id))];
    }

    /// <summary>
    /// Group rows by day in the player's own time zone. The oldest day can continue on the
    /// next page, and a filtered day is not the whole day, so neither gets a total.
    /// </summary>
    public static GilLedgerDay[] ByDay(GilLedgerView ledger, TimeZoneInfo zone)
    {
        var days = ledger.Events.GroupBy(e => TimeZoneInfo.ConvertTime(e.ObservedAt, zone).Date).ToArray();
        var whole = ledger.Filter.Kind == GilLedgerKind.All;
        return [.. days.Select((day, index) =>
        {
            var events = day.ToArray();
            var complete = whole && (!ledger.HasMore || index < days.Length - 1);
            var counted = events.Where(e => !GilCategory.IsTransfer(e.Category)).ToArray();
            return new GilLedgerDay(day.Key, events,
                complete ? counted.Where(e => e.NetDelta > 0).Sum(e => e.NetDelta) : null,
                complete ? counted.Where(e => e.NetDelta < 0).Sum(e => -e.NetDelta) : null);
        })];
    }

    /// <summary>Show this client's own log in the same table, for players without a connection.</summary>
    public static GilLedgerView FromLocal(GilLedgerFilter filter, IEnumerable<GilLocalEvent> events)
    {
        var categories = GilCategory.For(filter.Kind, filter.Transfers);
        var rows = events
            .Where(e => filter.CharacterId is null || e.CharacterContentId == filter.CharacterId)
            .Where(e => categories.Length == 0 ? filter.Transfers || !GilCategory.IsTransfer(e.Category) : categories.Contains(e.Category))
            .Select(FromLocal);
        return new GilLedgerView(filter, [.. rows], false, false);
    }

    public static GilLedgerEvent FromLocal(GilLocalEvent e) =>
        new(e.EventId, e.CharacterContentId, e.CharacterName, e.HomeWorld, e.ObservedAt, e.Category,
            e.PocketDelta, e.RetainerDelta, e.NetDelta, e.RetainerName, e.ItemId, e.Hq, e.Quantity);
}
