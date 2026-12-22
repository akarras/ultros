# ClickHouse recovery

Postgres `sale_history` is authoritative. The live ClickHouse writer has a
10,000-row queue plus one 1,000-row retry batch. It retains the complete batch
until the insert is acknowledged, with a ten-second attempt timeout. An
unavailable startup retries schema initialization every minute. Rollups wait
for that initialization. Graceful SIGTERM/Ctrl-C shutdown stops the analyzer,
waits for its in-flight sale batch and final snapshot, and drains rows already
sent to the writer within the process's overall 30-second shutdown deadline.

This does not drain the sale-history broadcast bus. Producers and the analyzer
share a cancellation signal, so the history consumer can exit while committed
sale events are still queued, or before an in-flight producer publishes its
last event. Those events reach neither the final RAM snapshot nor the writer's
drain. Reconciliation can therefore be necessary even after an orderly shutdown
that finishes within the deadline; successful joins and flushes do not prove
Postgres/ClickHouse parity.

This is not durable replication. Queue overflow, broadcast lag, an unclean
process exit, undrained shutdown events, or expiry of the shutdown deadline can
still leave gaps. Retrying
an ambiguous insert can temporarily create physical duplicate rows; analytics
queries use `FINAL` to deduplicate them before aggregating.

`listing_events` and `floor_changes` (added 2026-09) have **no Postgres
backfill**: Postgres holds only the current board, so dropped rows are gone.
`floor_changes` self-heals on the analyzer's next resync (every boot, and after
bus lag); `listing_events` simply has a gap. Watch
`ultros_clickhouse_writer_dropped_rows_total{table=...}`.

## Detect and reconcile gaps

Monitor increases in:

- `ultros_clickhouse_writer_dropped_rows_total`, labeled `reason` with
  `queue_full`, `queue_closed`, or `shutdown_unflushed`.
- `ultros_clickhouse_writer_flush_failures_total` and
  `ultros_clickhouse_writer_migration_failures_total`.
- `ultros_analyzer_history_recovery_required_total` for broadcast lag.

`ultros_clickhouse_writer_queued_rows` reports pending channel rows sampled by
the worker. It excludes the retained retry batch and is not a durable backlog.
These metrics do not count sale events abandoned on the broadcast bus during
shutdown. Use parity checks after deployments as well as after reported drops.

1. Restore ClickHouse availability and verify new inserts succeed.
2. Run `cargo run -p ultros-clickhouse --bin clickhouse_parity_check -- <start-year>` against the
   intended deployment credentials. This is a potentially expensive historical
   scan; choose the smallest affected year range. The command uses logical
   (`FINAL`) sales counts, not physical pre-merge duplicate counts.
3. Identify affected `(world_id, year_month)` chunks from the output. Existing
   `_backfill_state` markers cause the backfill tool to skip completed chunks,
   including a chunk that later acquired a gap. Clear only those markers before
   rerunning the backfill; for example, in the intended ClickHouse database:

   ```sql
   ALTER TABLE _backfill_state DELETE
   WHERE world_id = 40 AND year_month = 202609
   SETTINGS mutations_sync = 1;
   ```

4. Run `cargo run -p ultros-clickhouse --bin clickhouse_backfill -- <start-year>`, then rerun parity.
   Backfill overlaps are safe because both paths use the real Postgres sale id.
   Counts from a live system can move between the Postgres and ClickHouse reads;
   investigate persistent drift rather than assuming every live difference is
   a lost row. Repairing ClickHouse does not rebuild the analyzer's RAM history.

## Corrupted data

ClickHouse checks a checksum on every compressed block it reads and refuses a
block that fails (`Code: 40 CHECKSUM_DOESNT_MATCH`; also `CANNOT_DECOMPRESS`,
`CORRUPTED_DATA` and a couple of broken-part codes). When a client query hits
one, the request fails and the error is labelled `corruption`. When a
**background merge** hits one, nothing fails visibly: the merge is abandoned
and retried every few seconds, indefinitely. In December 2026 one damaged
`listing_alive` block did this about 20,000 times a day for at least two weeks.
It cost roughly one core of merge time and left the table with a dozen
overlapping snapshots.

### What reports it

The rollup leader runs `ultros_clickhouse::integrity::check` every five minutes:

- Error tracker: **"ClickHouse background merges keep failing on corrupted
  data"** carries `table`, `suspect_parts` and the newest exception. It is
  re-reported every six hours while the merges keep failing, or straight away
  when the suspect part changes.
- Error tracker: **"ClickHouse rejected corrupted data outside background
  merges"** means corrupted blocks in client reads or rollup inserts that the
  failed merges do not account for. It is reported at most hourly.
- `ultros_clickhouse_failed_merges{table, error}` counts failed merges and
  mutations in the latest window, and is zero again once they recover.
- `ultros_clickhouse_corruption_errors` holds the server's cumulative count
  since it last started.

Scheduled rollups retry once after a corruption error. A one-off flip
therefore costs a five-second retry, not a whole refresh cadence.

### Is it the disk, or a one-off?

1. Find the part. Background merges in this database that failed in the last
   hour, and the parts every failed attempt shared:

   ```sql
   SELECT table, count() AS failures, groupArrayIntersect(merged_from) AS suspects
   FROM system.part_log
   WHERE database = currentDatabase() AND error = 40
     AND event_time > now() - INTERVAL 1 HOUR
   GROUP BY table;
   ```

2. Check each suspect. It only reads, and costs one read of the part:

   ```sql
   CHECK TABLE listing_alive PART 'all_11070_11070_1'
   SETTINGS check_query_single_value_result = 0;
   ```

   A part that fails `CHECK` every time is damaged on disk. If `CHECK` passes
   and the error does not repeat, a bit was flipped in memory while the block
   was being read.

3. Read the exception. ClickHouse names the byte and bit
   (`single bit flip in data block at byte 6415, bit 6`). The same bit flipping
   at different offsets, in unrelated tables, points at the host's memory
   rather than its disks (see [Hardware](#hardware) below).

### Recover a damaged part

`DETACH PART` is reversible: it moves the part into the table's `detached/`
directory, where `ALTER TABLE … ATTACH PART '<name>'` restores it. Merges
resume as soon as the part is gone.

| Table | What to do |
| --- | --- |
| `listing_alive` | Nothing. Each refresh builds a new table and swaps it in, so the damaged part is dropped with the old snapshot within 15 minutes. |
| `item_stats_window`, `sale_stats_window`, `item_quality_score`, `item_vendor_price`, `item_category_map` | `ALTER TABLE <t> DETACH PART '<part>'`. Every row is recomputed from `sales` or the game data on the next refresh (the 30- and 90-day windows refresh every six hours; restarting the leader runs every refresh at once). |
| `world_kpi_5min`, `sales_hourly` | Detach as above. Refreshes only rewrite the last 50 h and 30 h, and these tables keep older buckets indefinitely, so older buckets from the detached part stay missing. To regenerate them, run the table's refresh `INSERT` from `rollups.rs` by hand with a wider `sold_date` bound. |
| `sales` | Detach, then rebuild the affected months from Postgres with the parity check and backfill steps above. The part name starts with its `YYYYMM` partition. Clear the matching `_backfill_state` rows first. |
| `listing_events`, `floor_changes`, `floor_anchors` | There is no Postgres copy, so try [the lossless repair](#repair-a-single-flipped-bit) first. Detaching for good loses the rows in that part, which leaves gaps in listing ages and history. That is usually still better than a merge failing forever. Note the part's time range (`SELECT min(event_time), max(event_time) … WHERE _part = '…'` works if the damaged column is a different one) before detaching. |

`system.detached_parts` also collects `broken-on-start` parts after an unclean
server shutdown. ClickHouse detached them automatically. Check that their rows
are covered elsewhere (for `sales`, the parity check) before removing them with
`ALTER TABLE <t> DROP DETACHED PART '<name>' SETTINGS allow_drop_detached = 1`.

### Repair a single flipped bit

When the exception says `The mismatch is caused by single bit flip in data
block at byte B, bit N`, ClickHouse has already tried that flip and found that
undoing it makes the checksum match. The block can therefore be restored
exactly, with no lost rows. Use this for tables that have no other copy.
`checksum_on_read = 0` is not a substitute: a flip inside the compressed stream
still fails to decompress.

1. From the exception, note the part name, the file (`data.bin`, or
   `<column>.bin` in a wide part), `compressed data header: <50 hex digits>`,
   and the byte and bit.
2. `ALTER TABLE <t> DETACH PART '<part>'`. Its rows are missing from queries
   until step 5. If the part has merged into another since, start again from
   the new exception.
3. Find the detached copy:
   `SELECT path FROM system.detached_parts WHERE table = '<t>' AND name = '<part>'`.
   Copy that directory somewhere outside ClickHouse's data directory.
4. Flip the bit back. The script refuses a file outside `detached/`, and a
   header that is missing or not unique:

   ```bash
   docker exec -i <container> perl - <path>/data.bin <header> <byte> <bit> \
     < scripts/unflip-clickhouse-block.pl
   ```

5. `ALTER TABLE <t> ATTACH PART '<part>'`. It comes back under a new name, so
   look that up in `system.parts` and run `CHECK TABLE <t> PART '<new name>'`.
   It must pass. If it fails, detach it again and restore the copy.

Merges across the repaired part can stay blocked for about eight minutes
(`old_parts_lifetime`) while ClickHouse clears the placeholder that `DETACH`
left behind. `OPTIMIZE` reports `CANNOT_ASSIGN_OPTIMIZE` until then.

### Hardware

ClickHouse's checksums only protect ClickHouse. When it keeps reporting
single-bit flips at the same bit position across unrelated blocks, the host's
memory is the likeliest cause, and the same flips can land anywhere else
without being caught:

- If `/sys/devices/system/edac/mc/` is empty, the kernel is not reporting
  memory errors at all, either because the memory is not ECC or because no
  EDAC driver is loaded. Run a memory test (memtest86+) in a maintenance
  window. Reseat or replace modules if it fails, or if flips continue.
- Postgres detects corrupted pages only when the cluster has data checksums
  (`SHOW data_checksums`). They can be turned on with `pg_checksums --enable`
  while the cluster is stopped. That rewrites every page, so plan the downtime
  by database size.
- Keep the cluster's backups independent of the host until the cause is found.

## Follow-up: durable replication

Add a Postgres outbox entry in the same transaction that inserts each sale.
Poll pending outbox rows in bounded batches with a replica-safe lease; write
ClickHouse first, then acknowledge the exact outbox ids only after insert
completion. An ambiguous acknowledgement replays the same sale identity. Use
lease expiry to recover a crashed worker, instrument oldest pending age, and
prune acknowledged entries in bounded batches. Cover failure before/after the
ClickHouse acknowledgement and concurrent transactions with tests against real
Postgres and ClickHouse.

Do not use `max(sale_history.id)` alone as a permanent checkpoint: PostgreSQL
transactions can commit out of id order. A sold-date lookback also misses old
sales imported late. Existing historical gaps still need a scoped one-time
reconciliation when introducing an outbox; avoid adding an unbounded full-table
scan to every running replica.
