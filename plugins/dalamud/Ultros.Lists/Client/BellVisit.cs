namespace Ultros.Client;

/// <summary>What one retainer earned from sales since the previous summoning-bell visit.</summary>
public sealed record BellSale(string Retainer, long Gil);
public sealed record BellSummary(DateTimeOffset? Since, BellSale[] Sales)
{
    public long Total => Sales.Sum(s => s.Gil);
}

/// <summary>
/// Adds up the sales found while a summoning bell is open. Reopening the bell within a few
/// minutes continues the same visit, so its summary does not vanish between retainers.
/// </summary>
public sealed class BellVisit
{
    private static readonly TimeSpan SameVisit = TimeSpan.FromMinutes(5);
    private readonly Dictionary<string, long> earned = new(StringComparer.Ordinal);
    private readonly Dictionary<string, long> unannounced = new(StringComparer.Ordinal);
    private string? character;
    private DateTimeOffset? since;
    private DateTimeOffset closedAt;
    private BellSummary? current;

    public bool Open { get; private set; }

    /// <summary>Null until this visit has found a sale.</summary>
    public BellSummary? Current => Open ? Volatile.Read(ref current) : null;

    public void Begin(string contentId, DateTimeOffset? previousVisit, DateTimeOffset now)
    {
        if (Open && character == contentId) return;
        if (character != contentId || now - closedAt > SameVisit)
        {
            earned.Clear();
            since = previousVisit;
            Volatile.Write(ref current, null);
        }
        unannounced.Clear();
        character = contentId;
        Open = true;
    }

    public void Observe(IEnumerable<GilEventUpload> events)
    {
        if (!Open) return;
        var found = false;
        foreach (var sale in events)
        {
            if (sale.Category != GilCategory.RetainerSale || sale.RetainerDelta <= 0) continue;
            var retainer = sale.RetainerName ?? "Retainer";
            earned[retainer] = earned.GetValueOrDefault(retainer) + sale.RetainerDelta;
            unannounced[retainer] = unannounced.GetValueOrDefault(retainer) + sale.RetainerDelta;
            found = true;
        }
        if (found) Volatile.Write(ref current, Summary(earned));
    }

    /// <summary>End the visit. Returns only the sales found since the bell was last opened, or null when there were none.</summary>
    public BellSummary? End(DateTimeOffset now)
    {
        if (!Open) return null;
        Open = false;
        closedAt = now;
        var result = unannounced.Count == 0 ? null : Summary(unannounced);
        unannounced.Clear();
        return result;
    }

    private BellSummary Summary(Dictionary<string, long> sales) =>
        new(since, [.. sales.OrderByDescending(s => s.Value).ThenBy(s => s.Key, StringComparer.Ordinal).Select(s => new BellSale(s.Key, s.Value))]);
}
