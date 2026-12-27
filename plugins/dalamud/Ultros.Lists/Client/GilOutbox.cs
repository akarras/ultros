using System.Text.Json;
using Ultros.Lists;

namespace Ultros.Client;

/// <summary>
/// Account-partitioned durable outbox for gil balance snapshots and categorized
/// transaction events. Only populated while authorized with gil:write, ensuring
/// pre-authorization local tracking is never silently uploaded.
/// </summary>
public sealed class GilOutbox
{
    private const int MaxPendingSnapshots = 200;
    private const int MaxPendingEvents = 500;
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

    private sealed record Saved(QueuedCharacter[] Characters);

    private readonly string path;
    private Saved saved;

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
    }

    public int PendingCount => Volatile.Read(ref saved).Characters.Sum(c => c.Snapshots.Length + c.Events.Length);

    public void Enqueue(GilObservationOutput output, long? knownEpoch)
    {
        var list = saved.Characters.ToList();
        var idx = list.FindIndex(c => c.CharacterContentId == output.CharacterContentId);
        if (idx >= 0)
        {
            var cur = list[idx];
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
        Save(new([.. list]));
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
            Save(new([.. list]));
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
        Save(new([.. next]));
    }

    /// <summary>Drop queued entries for a character after pause, delete, or epoch conflict.</summary>
    public void DropCharacter(string characterContentId)
    {
        var next = saved.Characters.Where(c => c.CharacterContentId != characterContentId).ToArray();
        if (next.Length != saved.Characters.Length)
            Save(new(next));
    }

    public void DropByNameAndWorld(string characterName, int homeWorld)
    {
        var next = saved.Characters.Where(c => !(c.CharacterName == characterName && c.HomeWorld == homeWorld)).ToArray();
        if (next.Length != saved.Characters.Length)
            Save(new(next));
    }

    public void ClearAll()
    {
        if (saved.Characters.Length > 0)
            Save(new([]));
    }

    private void Save(Saved next)
    {
        var bytes = JsonSerializer.SerializeToUtf8Bytes(next, Protocol.Json);
        if (bytes.Length > MaxFileBytes)
            throw new IOException("Local gil sync queue is full.");
        AtomicFile.Write(path, bytes);
        Volatile.Write(ref saved, next);
    }
}
