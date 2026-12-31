using System.Text.Json;
using Ultros.Lists;

namespace Ultros.Client;

/// <summary>
/// Account-partitioned durable outbox for gil balance snapshots and categorized
/// transaction events. Only populated for an account that approved gil:write, ensuring
/// pre-authorization local tracking is never silently uploaded. While that account is
/// offline, only characters it already syncs are queued, under the consent epoch last
/// seen, so the server still rejects anything recorded before a pause.
/// </summary>
public sealed class GilOutbox
{
    private const int MaxPendingSnapshots = 200;
    private const int MaxPendingEvents = 500;
    private const int MaxSyncedCharacters = 128;
    private const int MaxFileBytes = 2 * 1024 * 1024;
    private const int BatchSnapshotCap = 64;
    private const int BatchEventCap = 200;

    public sealed record QueuedCharacter(
        string CharacterContentId,
        string CharacterName,
        int HomeWorld,
        long? GilEpoch,
        string? PendingOperationId,
        GilSnapshotUpload[] Snapshots,
        GilEventUpload[] Events);

    /// <summary>A character the server last reported as syncing, and its consent epoch.</summary>
    public sealed record SyncedCharacter(string Name, int HomeWorld, long GilEpoch);

    private sealed record Saved(QueuedCharacter[] Characters, SyncedCharacter[]? Synced = null);

    private readonly string path;
    private Saved saved;
    private string[] pendingEventIds = [];

    public GilOutbox(string path)
    {
        this.path = path;
        if (File.Exists(path) && new FileInfo(path).Length > MaxFileBytes)
            throw new IOException("Local gil sync queue exceeds its size limit. The original file has been preserved.");
        saved = File.Exists(path)
            ? JsonSerializer.Deserialize<Saved>(File.ReadAllBytes(path), Protocol.Json) ?? new([])
            : new([]);
        if (saved.Characters is null)
            throw new JsonException("Incomplete gil sync queue.");
        pendingEventIds = EventIds(saved);
    }

    public int PendingCount => Volatile.Read(ref saved).Characters.Sum(c => c.Snapshots.Length + c.Events.Length);
    public string[] PendingEventIds => Volatile.Read(ref pendingEventIds);
    private static string[] EventIds(Saved state) => [.. state.Characters.SelectMany(c => c.Events).Select(e => e.EventId)];

    public SyncedCharacter? Synced(string name, int homeWorld) =>
        saved.Synced?.FirstOrDefault(c => c.Name == name && c.HomeWorld == homeWorld);

    /// <summary>Replace the remembered characters with the server's current, enabled ones.</summary>
    public void Remember(IEnumerable<SyncedCharacter> characters)
    {
        var next = characters.Take(MaxSyncedCharacters).ToArray();
        if (!next.SequenceEqual(saved.Synced ?? [])) Save(saved with { Synced = next });
    }

    /// <summary>Stop queuing this character until the server reports it as syncing again.</summary>
    public void Forget(string name, int homeWorld)
    {
        if (Synced(name, homeWorld) is not null)
            Save(saved with { Synced = [.. saved.Synced!.Where(c => !(c.Name == name && c.HomeWorld == homeWorld))] });
    }

    public void Enqueue(GilObservationOutput output, long? knownEpoch)
    {
        var list = saved.Characters.ToList();
        var idx = list.FindIndex(c => c.CharacterContentId == output.CharacterContentId);
        if (idx >= 0)
        {
            var cur = list[idx];
            // Consent changed since these were queued. The server would reject the whole
            // batch, including the new observation that current consent does cover.
            if (knownEpoch is { } epoch && cur.GilEpoch is { } queued && epoch != queued)
                cur = cur with { Snapshots = [], Events = [] };
            var snaps = cur.Snapshots.Append(output.Snapshot).TakeLast(MaxPendingSnapshots).ToArray();
            var events = cur.Events.Concat(output.Events).TakeLast(MaxPendingEvents).ToArray();
            list[idx] = cur with
            {
                CharacterName = output.CharacterName,
                HomeWorld = output.HomeWorld,
                GilEpoch = knownEpoch ?? cur.GilEpoch,
                PendingOperationId = null,
                Snapshots = snaps,
                Events = events,
            };
        }
        else
        {
            list.Add(new QueuedCharacter(
                output.CharacterContentId,
                output.CharacterName,
                output.HomeWorld,
                knownEpoch,
                null,
                [output.Snapshot],
                output.Events.TakeLast(MaxPendingEvents).ToArray()));
        }
        Save(saved with { Characters = [.. list] });
    }

    /// <summary>Build the next bounded idempotent sync batch without removing items until acknowledged.</summary>
    public GilSyncBatch? PeekNextBatch()
    {
        var list = saved.Characters.ToList();
        var idx = list.FindIndex(c => c.Snapshots.Length > 0 || c.Events.Length > 0);
        if (idx < 0) return null;
        var entry = list[idx];
        var opId = entry.PendingOperationId ?? Guid.NewGuid().ToString("N");
        if (entry.PendingOperationId is null)
        {
            list[idx] = entry with { PendingOperationId = opId };
            Save(saved with { Characters = [.. list] });
            entry = list[idx];
        }
        // A history window can contain 20 sale receipts. Bound the additional
        // payload so a run of full windows still fits the 256 KiB sync route.
        var count = 0;
        var snaps = entry.Snapshots.Take(BatchSnapshotCap)
            .TakeWhile(s => (count += s.Sales?.Length ?? 0) <= 200).ToArray();
        var events = entry.Events.Take(BatchEventCap).ToArray();
        return new GilSyncBatch(opId, entry.CharacterContentId, entry.CharacterName, entry.HomeWorld, entry.GilEpoch, snaps, events);
    }

    public void Acknowledge(GilSyncBatch batch, long confirmedEpoch)
    {
        var snapIds = batch.Snapshots.Select(s => s.SnapshotId).ToHashSet(StringComparer.Ordinal);
        var eventIds = batch.Events.Select(e => e.EventId).ToHashSet(StringComparer.Ordinal);
        var next = new List<QueuedCharacter>();
        foreach (var entry in saved.Characters)
        {
            if (entry.CharacterContentId != batch.CharacterContentId)
            {
                next.Add(entry);
                continue;
            }
            var remSnaps = entry.Snapshots.Where(s => !snapIds.Contains(s.SnapshotId)).ToArray();
            var remEvents = entry.Events.Where(e => !eventIds.Contains(e.EventId)).ToArray();
            if (remSnaps.Length > 0 || remEvents.Length > 0)
            {
                next.Add(entry with
                {
                    GilEpoch = confirmedEpoch,
                    PendingOperationId = null,
                    Snapshots = remSnaps,
                    Events = remEvents,
                });
            }
        }
        var synced = new SyncedCharacter(batch.CharacterName, batch.HomeWorld, confirmedEpoch);
        var others = (saved.Synced ?? []).Where(c => !(c.Name == synced.Name && c.HomeWorld == synced.HomeWorld));
        Save(new([.. next], [.. others.TakeLast(MaxSyncedCharacters - 1), synced]));
    }

    /// <summary>Drop queued entries for a character after pause, delete, or epoch conflict.</summary>
    public void DropCharacter(string characterContentId)
    {
        var next = saved.Characters.Where(c => c.CharacterContentId != characterContentId).ToArray();
        if (next.Length != saved.Characters.Length)
            Save(saved with { Characters = next });
    }

    public void DropByNameAndWorld(string characterName, int homeWorld)
    {
        var next = saved.Characters.Where(c => !(c.CharacterName == characterName && c.HomeWorld == homeWorld)).ToArray();
        if (next.Length != saved.Characters.Length)
            Save(saved with { Characters = next });
    }

    public void ClearAll()
    {
        if (saved.Characters.Length > 0 || saved.Synced is { Length: > 0 })
            Save(new([]));
    }

    private void Save(Saved next)
    {
        var bytes = JsonSerializer.SerializeToUtf8Bytes(next, Protocol.Json);
        if (bytes.Length > MaxFileBytes)
            throw new IOException("Local gil sync queue is full.");
        AtomicFile.Write(path, bytes);
        Volatile.Write(ref saved, next);
        Volatile.Write(ref pendingEventIds, EventIds(next));
    }
}
