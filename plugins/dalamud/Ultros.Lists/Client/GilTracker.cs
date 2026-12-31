using System.Text.Json;
using Ultros.Lists;

namespace Ultros.Client;

/// <summary>Language-independent UI/condition snapshot sampled at the moment a gil balance changes.</summary>
public sealed record GilUiContext(
    bool SummoningBell = false,
    bool BankOpen = false,
    bool MarketBoardOpen = false,
    bool VendorOpen = false,
    bool RepairOpen = false,
    bool MeldOpen = false,
    bool FcChestOpen = false,
    bool TradeOpen = false,
    bool MailOpen = false,
    bool TeleportActive = false,
    bool QuestOrDuty = false);

/// <summary>Recent player inventory delta used to attach item context to market/vendor gil changes.</summary>
public sealed record GilItemDelta(int ItemId, bool Hq, int QuantityDelta);

public sealed record GilLocalEvent(
    string EventId,
    DateTimeOffset ObservedAt,
    string CharacterContentId,
    string CharacterName,
    int HomeWorld,
    string Category,
    long PocketDelta,
    long RetainerDelta,
    string? RetainerName = null,
    int? ItemId = null,
    bool? Hq = null,
    int? Quantity = null)
{
    public long NetDelta => PocketDelta + RetainerDelta;
}

public sealed record GilLocalCharacter(
    string ContentId,
    string Name,
    int HomeWorld,
    long PocketGil,
    long RetainerGil,
    long TodayBaselineGil,
    string TodayDateUtc,
    DateTimeOffset LastObservedAt,
    ObservedRetainerGil[] Retainers,
    DateTimeOffset? LastBellAt = null)
{
    public long TotalGil => PocketGil + RetainerGil;
    public long TodayNet => TotalGil - TodayBaselineGil;
}

public sealed record GilLocalView(
    GilLocalCharacter? CurrentCharacter,
    GilLocalCharacter[] Characters,
    long LocalTotalGil,
    long SessionNet,
    long TodayNet,
    GilLocalEvent[] RecentEvents);

public sealed record GilObservationOutput(
    string CharacterContentId,
    string CharacterName,
    int HomeWorld,
    GilSnapshotUpload Snapshot,
    GilEventUpload[] Events);

/// <summary>
/// Pure local gil tracker and language-independent categorization engine.
/// Works offline and before browser authorization; never uploads pre-authorization history.
/// </summary>
public sealed class GilTracker
{
    private const int MaxLocalEvents = 200;
    private const int MaxLocalFileBytes = 2 * 1024 * 1024;
    private sealed record PersistedState(GilLocalCharacter[] Characters, GilLocalEvent[] Events);
    private sealed record PendingBankTransfer(long PocketDelta, DateTimeOffset At);

    private readonly object gate = new();
    private readonly string? storagePath;
    private readonly Dictionary<string, GilLocalCharacter> characters = new(StringComparer.Ordinal);
    private readonly Dictionary<string, long> sessionBaselines = new(StringComparer.Ordinal);
    private readonly Dictionary<string, List<PendingBankTransfer>> pendingBankTransfers = new(StringComparer.Ordinal);
    private readonly List<GilLocalEvent> recentEvents = [];
    private string? activeContentId;
    private DateTimeOffset lastPeriodicSnapshot = DateTimeOffset.MinValue;
    private bool storageCorrupt;
    private DateTime? storedAt;

    public GilTracker(string? storagePath = null)
    {
        this.storagePath = storagePath;
        if (storagePath is not null) MergeStoredLocked();
    }

    /// <summary>
    /// Load what another game client on this PC saved since our last read or write. Both
    /// share this file, and each only observes its own character. Returns false when the file
    /// must not be replaced now.
    /// </summary>
    private bool MergeStoredLocked()
    {
        try
        {
            var file = new FileInfo(storagePath!);
            if (!file.Exists || file.LastWriteTimeUtc == storedAt) return true;
            if (file.Length > MaxLocalFileBytes)
            {
                storageCorrupt = true;
                return false;
            }
            var loaded = JsonSerializer.Deserialize<PersistedState>(File.ReadAllBytes(storagePath!), Protocol.Json);
            foreach (var ch in loaded?.Characters ?? [])
            {
                if (string.IsNullOrWhiteSpace(ch.ContentId) || ch.PocketGil < 0 || ch.RetainerGil < 0) continue;
                if (!characters.TryGetValue(ch.ContentId, out var known)
                    || ch.ContentId != activeContentId && ch.LastObservedAt > known.LastObservedAt)
                    characters[ch.ContentId] = ch;
            }
            var mine = recentEvents.Select(e => e.EventId).ToHashSet(StringComparer.Ordinal);
            var others = (loaded?.Events ?? []).Where(e => mine.Add(e.EventId)).ToArray();
            if (others.Length > 0)
            {
                // A stable sort keeps events recorded at the same instant in their saved order.
                var merged = recentEvents.Concat(others).OrderByDescending(e => e.ObservedAt).Take(MaxLocalEvents).ToArray();
                recentEvents.Clear();
                recentEvents.AddRange(merged);
            }
            Remember(file.LastWriteTimeUtc);
            return true;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            // The other client may be replacing it. The next change tries again.
            return false;
        }
        catch
        {
            // Preserve existing file on disk rather than overwriting corrupt data.
            storageCorrupt = true;
            return false;
        }
    }

    /// <summary>
    /// File times are coarse, so the other client can save again within the same tick. A
    /// time only proves that nothing changed once that tick is well past.
    /// </summary>
    private void Remember(DateTime written) => storedAt = DateTime.UtcNow - written > TimeSpan.FromSeconds(2) ? written : null;

    /// <summary>Record a summoning-bell visit and return the time of the one before it.</summary>
    public DateTimeOffset? MarkBell(string contentId, DateTimeOffset now)
    {
        lock (gate)
        {
            if (!characters.TryGetValue(contentId, out var character)) return null;
            characters[contentId] = character with { LastBellAt = now };
            PersistLocked();
            return character.LastBellAt;
        }
    }

    public GilLocalView Snapshot()
    {
        lock (gate)
        {
            var allChars = characters.Values
                .OrderByDescending(c => c.TotalGil)
                .ThenBy(c => c.Name, StringComparer.Ordinal)
                .ToArray();
            GilLocalCharacter? current = activeContentId is not null && characters.TryGetValue(activeContentId, out var found)
                ? found
                : null;
            var totalGil = allChars.Sum(c => c.TotalGil);
            long sessionNet = 0;
            foreach (var (cid, baseline) in sessionBaselines)
            {
                if (characters.TryGetValue(cid, out var ch))
                    sessionNet += ch.TotalGil - baseline;
            }
            var todayKey = DateTimeOffset.UtcNow.ToString("yyyy-MM-dd");
            var todayNet = allChars
                .Where(c => c.TodayDateUtc == todayKey)
                .Sum(c => c.TodayNet);
            return new GilLocalView(current, allChars, totalGil, sessionNet, todayNet, [.. recentEvents]);
        }
    }

    /// <summary>
    /// Observe a character's current pocket gil and optional complete summoning-bell retainer roster.
    /// Returns a snapshot/events package when a meaningful change (or initial baseline / heartbeat) occurred.
    /// </summary>
    public GilObservationOutput? Observe(
        string contentId,
        string characterName,
        int homeWorld,
        long pocketGil,
        ObservedRetainerGil[]? retainers,
        GilUiContext ui,
        GilItemDelta[] recentItems,
        DateTimeOffset now)
    {
        if (string.IsNullOrWhiteSpace(contentId) || string.IsNullOrWhiteSpace(characterName) || homeWorld <= 0 || pocketGil is < 0 or > 999_999_999)
            return null;
        if (retainers is not null && (retainers.Length > 10 || retainers.Any(r => r.Gil is < 0 or > 999_999_999 || string.IsNullOrWhiteSpace(r.ContentId) || string.IsNullOrWhiteSpace(r.Name))))
            return null;

        lock (gate)
        {
            var today = now.UtcDateTime.ToString("yyyy-MM-dd");
            var switched = activeContentId != contentId;
            activeContentId = contentId;

            if (!characters.TryGetValue(contentId, out var prev))
            {
                var initialRetainers = retainers ?? [];
                var initialRetainerGil = initialRetainers.Sum(r => r.Gil);
                var created = new GilLocalCharacter(
                    contentId,
                    characterName,
                    homeWorld,
                    pocketGil,
                    initialRetainerGil,
                    pocketGil + initialRetainerGil,
                    today,
                    now,
                    initialRetainers);
                characters[contentId] = created;
                sessionBaselines[contentId] = created.TotalGil;
                lastPeriodicSnapshot = now;
                PersistLocked();
                var initialSnap = new GilSnapshotUpload(NewId(), now, pocketGil, retainers);
                return new GilObservationOutput(contentId, characterName, homeWorld, initialSnap, []);
            }

            // Reset daily baseline when UTC calendar day rolls over.
            var todayBaseline = prev.TodayDateUtc == today ? prev.TodayBaselineGil : prev.TotalGil;
            if (!sessionBaselines.ContainsKey(contentId))
                sessionBaselines[contentId] = prev.TotalGil;

            var emittedEvents = new List<GilEventUpload>();
            var pendingList = GetPendingTransfersLocked(contentId, now);

            var pocketDelta = pocketGil - prev.PocketGil;
            var prevRetainerMap = prev.Retainers.ToDictionary(r => r.ContentId, StringComparer.Ordinal);
            var nextRetainers = prev.Retainers;
            var nextRetainerGil = prev.RetainerGil;
            var retainerRosterChanged = false;

            if (retainers is not null)
            {
                var newRetainerTotal = retainers.Sum(r => r.Gil);
                if (prev.Retainers.Length == 0 && retainers.Length > 0)
                {
                    // First summoning bell discovery for this character: adjust
                    // baselines upward so pre-existing retainer gil is not counted as earned.
                    if (newRetainerTotal > 0)
                    {
                        todayBaseline += newRetainerTotal;
                        sessionBaselines[contentId] = sessionBaselines[contentId] + newRetainerTotal;
                    }
                    nextRetainers = retainers;
                    nextRetainerGil = newRetainerTotal;
                    retainerRosterChanged = true;
                }
                else
                {
                    // Diff each retainer against prior bell observation.
                    var perRetainerDiffs = new List<(string Name, long Delta)>();
                    var seen = new HashSet<string>(StringComparer.Ordinal);
                    foreach (var r in retainers)
                    {
                        seen.Add(r.ContentId);
                        var priorGil = prevRetainerMap.TryGetValue(r.ContentId, out var oldR) ? oldR.Gil : 0L;
                        var diff = r.Gil - priorGil;
                        if (diff != 0)
                            perRetainerDiffs.Add((r.Name, diff));
                        else if (oldR is null || oldR.Name != r.Name)
                            retainerRosterChanged = true;
                    }
                    foreach (var oldR in prev.Retainers)
                    {
                        if (!seen.Contains(oldR.ContentId))
                        {
                            retainerRosterChanged = true;
                            if (oldR.Gil > 0)
                                perRetainerDiffs.Add((oldR.Name, -oldR.Gil));
                        }
                    }

                    // 1. Absorb pending bank transfers observed while Bank dialog was open.
                    for (var i = perRetainerDiffs.Count - 1; i >= 0; i--)
                    {
                        var (_, rDelta) = perRetainerDiffs[i];
                        var matchIdx = pendingList.FindIndex(p => p.PocketDelta == -rDelta);
                        if (matchIdx >= 0)
                        {
                            pendingList.RemoveAt(matchIdx);
                            perRetainerDiffs.RemoveAt(i);
                            retainerRosterChanged = true;
                        }
                    }

                    // 2. Match simultaneous equal-and-opposite pocket & retainer change.
                    if (pocketDelta != 0)
                    {
                        var exactIdx = perRetainerDiffs.FindIndex(d => d.Delta == -pocketDelta);
                        if (exactIdx >= 0)
                        {
                            var matched = perRetainerDiffs[exactIdx];
                            perRetainerDiffs.RemoveAt(exactIdx);
                            emittedEvents.Add(new GilEventUpload(
                                NewId(), now, GilCategory.RetainerTransfer,
                                pocketDelta, -pocketDelta, matched.Name));
                            pocketDelta = 0;
                            retainerRosterChanged = true;
                        }
                        else if (perRetainerDiffs.Count > 0 && perRetainerDiffs.Sum(d => d.Delta) == -pocketDelta)
                        {
                            emittedEvents.Add(new GilEventUpload(
                                NewId(), now, GilCategory.RetainerTransfer,
                                pocketDelta, -pocketDelta, perRetainerDiffs[0].Name));
                            perRetainerDiffs.Clear();
                            pocketDelta = 0;
                            retainerRosterChanged = true;
                        }
                    }

                    // 3. Remaining retainer diffs are retainer sales (+delta) or other (-delta).
                    foreach (var (rName, rDelta) in perRetainerDiffs)
                    {
                        var category = rDelta > 0 ? GilCategory.RetainerSale : GilCategory.Other;
                        emittedEvents.Add(new GilEventUpload(
                            NewId(), now, category, 0, rDelta, rName));
                        retainerRosterChanged = true;
                    }

                    nextRetainers = retainers;
                    nextRetainerGil = newRetainerTotal;
                }
            }

            // Handle remaining pocket delta.
            if (pocketDelta != 0)
            {
                if (ui.BankOpen || (ui.SummoningBell && retainers is null))
                {
                    // Pocket moved inside summoning bell / retainer bank before bell roster refreshed.
                    pendingList.Add(new PendingBankTransfer(pocketDelta, now));
                    emittedEvents.Add(new GilEventUpload(
                        NewId(), now, GilCategory.RetainerTransfer, pocketDelta, -pocketDelta));
                    nextRetainerGil = Math.Max(0, nextRetainerGil - pocketDelta);
                }
                else
                {
                    var (category, item) = CategorizePocketDelta(pocketDelta, ui, recentItems);
                    emittedEvents.Add(new GilEventUpload(
                        NewId(),
                        now,
                        category,
                        pocketDelta,
                        0,
                        null,
                        item?.ItemId,
                        item?.Hq,
                        item is not null ? Math.Abs(item.QuantityDelta) : null));
                }
            }

            var changed = emittedEvents.Count > 0
                || retainerRosterChanged
                || prev.PocketGil != pocketGil
                || prev.RetainerGil != nextRetainerGil
                || prev.Name != characterName
                || prev.HomeWorld != homeWorld;

            var heartbeatDue = switched || now - lastPeriodicSnapshot >= TimeSpan.FromMinutes(15);
            if (!changed && !heartbeatDue)
                return null;

            var updated = new GilLocalCharacter(
                contentId,
                characterName,
                homeWorld,
                pocketGil,
                nextRetainerGil,
                todayBaseline,
                today,
                now,
                nextRetainers,
                prev.LastBellAt);
            characters[contentId] = updated;
            lastPeriodicSnapshot = now;

            if (emittedEvents.Count > 0)
            {
                for (var i = emittedEvents.Count - 1; i >= 0; i--)
                {
                    var ev = emittedEvents[i];
                    recentEvents.Insert(0, new GilLocalEvent(
                        ev.EventId,
                        ev.ObservedAt,
                        contentId,
                        characterName,
                        homeWorld,
                        ev.Category,
                        ev.PocketDelta,
                        ev.RetainerDelta,
                        ev.RetainerName,
                        ev.ItemId,
                        ev.Hq,
                        ev.Quantity));
                }
                if (recentEvents.Count > MaxLocalEvents)
                    recentEvents.RemoveRange(MaxLocalEvents, recentEvents.Count - MaxLocalEvents);
            }

            if (changed)
                PersistLocked();

            var snapshot = new GilSnapshotUpload(NewId(), now, pocketGil, retainers);
            return new GilObservationOutput(contentId, characterName, homeWorld, snapshot, [.. emittedEvents]);
        }
    }

    public static (string Category, GilItemDelta? MatchedItem) CategorizePocketDelta(
        long pocketDelta,
        GilUiContext ui,
        GilItemDelta[] recentItems)
    {
        if (ui.FcChestOpen)
            return (GilCategory.FcChest, null);
        if (ui.TradeOpen)
            return (GilCategory.Trade, null);
        if (ui.MailOpen)
            return (GilCategory.Mail, null);
        if (ui.MarketBoardOpen && pocketDelta < 0)
            return (GilCategory.MarketPurchase, MatchItem(recentItems, gained: true));
        if (ui.VendorOpen)
        {
            return pocketDelta < 0
                ? (GilCategory.VendorBuy, MatchItem(recentItems, gained: true))
                : (GilCategory.VendorSell, MatchItem(recentItems, gained: false));
        }
        if (ui.RepairOpen && pocketDelta < 0)
            return (GilCategory.Repair, null);
        if (ui.MeldOpen && pocketDelta < 0)
            return (GilCategory.Meld, null);
        if (ui.TeleportActive && pocketDelta is < 0 and >= -10_000)
            return (GilCategory.Teleport, null);
        if (ui.QuestOrDuty && pocketDelta > 0)
            return (GilCategory.QuestDuty, null);
        return (GilCategory.Other, null);
    }

    private static GilItemDelta? MatchItem(GilItemDelta[] items, bool gained)
    {
        var matching = items
            .Where(i => i.ItemId > 0 && (gained ? i.QuantityDelta > 0 : i.QuantityDelta < 0))
            .GroupBy(i => (i.ItemId, i.Hq))
            .Select(g => new GilItemDelta(g.Key.ItemId, g.Key.Hq, g.Sum(x => x.QuantityDelta)))
            .Where(i => gained ? i.QuantityDelta > 0 : i.QuantityDelta < 0)
            .ToArray();
        return matching.Length == 1 ? matching[0] : null;
    }

    private List<PendingBankTransfer> GetPendingTransfersLocked(string contentId, DateTimeOffset now)
    {
        if (!pendingBankTransfers.TryGetValue(contentId, out var list))
        {
            list = [];
            pendingBankTransfers[contentId] = list;
        }
        list.RemoveAll(p => now - p.At > TimeSpan.FromMinutes(2));
        return list;
    }

    private void PersistLocked()
    {
        if (storagePath is null || storageCorrupt || !MergeStoredLocked()) return;
        try
        {
            var payload = new PersistedState([.. characters.Values], [.. recentEvents]);
            var bytes = JsonSerializer.SerializeToUtf8Bytes(payload, Protocol.Json);
            if (bytes.Length <= MaxLocalFileBytes)
            {
                AtomicFile.Write(storagePath, bytes);
                Remember(File.GetLastWriteTimeUtc(storagePath));
            }
        }
        catch { }
    }

    private static string NewId() => Guid.NewGuid().ToString("N");
}
