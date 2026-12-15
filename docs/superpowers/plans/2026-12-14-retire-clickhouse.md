# Retiring ClickHouse from market analytics

Keep `ULTROS_ANALYTICS_BACKEND=clickhouse` in production while the migration runs in isolation. The target is a Rust market worker with durable input, private Parquet history and replaceable memory-mapped serving tables. PostgreSQL remains authoritative for sales. Historical reconciliation works offline. Durable live sales are available for staging. The open-year backfill, other event streams and read cutover still need work.

## 1. Prove we can rebuild historical sales without ClickHouse

Use a private, frozen PostgreSQL restore when possible. A read replica also works, but a long snapshot can conflict with recovery. Each export counts and streams a closed UTC year in the same read-only repeatable-read transaction. Budget two database scans per export. Source rows need no sorting or new index. Avoid running the historical scan on the serving primary.

Choose a fresh local directory on a volume with room for sorted runs and their merged output. Keep it separate from the live store and any web download directory. The example assumes Bash and a configured libpq service named `ultros_restore`.

```bash
set -euo pipefail
umask 077
cargo build --locked --release -p ultros-store --bin ultros-store-import
tool=target/release/ultros-store-import
export PGSERVICE=ultros_restore
store=/srv/ultros-archive-trial
year=2024

# Read the source again for the comparison. Do not reuse the first pipe.
"$tool" postgres-sql --year "$year" | psql -Xq |
  "$tool" import-postgres --store-dir "$store" --year "$year"
"$tool" verify --store-dir "$store"
"$tool" postgres-sql --year "$year" | psql -Xq |
  "$tool" reconcile-postgres --store-dir "$store" --year "$year"
```

For an existing ClickHouse-derived archive, run just `verify` and `reconcile-postgres` on a private working copy. The [original importer](../specs/2026-12-14-ultros-store-parquet-mmap-design.md#archive-trial) is still available. Keep the original version until all differences have been explained. Track the expected years independently from the manifest. Missing years cannot be detected by verifying the files that happen to be listed.

- `postgres-sql` produces a **psql script**. Use `-Xq` so startup scripts and command tags stay out of its output. The importer requires the expected columns, year, independent count and completion marker. Truncated input, invalid fields, empty years and duplicate sale keys fail before publication.
- Sorting uses up to 1,048,576 records per run and merges up to 32 runs at a time. Both import and comparison write temporary Parquet under the archive directory. Budget space for two generations plus the archive being checked. Allow for Parquet buffers, metadata and the filesystem cache when measuring RAM.
- `verify` checks each listed file's name, byte size, SHA-256 and footer count. `reconcile-postgres` compares every sale by item, HQ, world, UTC second and signed PostgreSQL ID. It checks price, quantity and buyer ID as well. Negative IDs are valid after the sequence wraps. A mismatch exits nonzero and reports missing, extra and changed rows from the archive's perspective. Investigate the first differing scope and timestamp. A changed key appears as a missing and an extra row.
- This is the eight-field analytics projection. Fractional seconds, buyer names and receipt timing cannot be reconstructed from it. Retain independent database backups. The private archive contains stable identifiers. Leave `ULTROS_ARCHIVE_DIR` unset until a separately reviewed public export exists.

**Acceptance.** For every expected year, record the source restore identifier, coverage, row count, SHA-256 and reconciliation result. Restore the files and manifest from independent storage into an empty store. Re-run verification and comparison there. Exercise `build-rollups --store-dir "$store" --now <unix-seconds>` on the restored copy at a timestamp within the fixture. The offline builder uses an empty vendor-price map, so check production-equivalent rollups separately. Resolve late sales in a fresh edition and repeat the comparison. Do not replace an immutable public filename.

## 2. Make current sales recoverable

### Staging rollout

1. Back up the database and provision a private persistent volume for the worker. Use a separate staging database. A subscription belongs to one store per database. Keep ClickHouse writes and reads available.
2. Apply `m20261214_000003_native_sale_outbox` with the usual migrator. It adds two small tables and a statement trigger on `sale_history`. No historical scan or index build touches that table. Trigger installation and first registration each need a short write lock with a five-second lock timeout. Retry during quieter traffic if necessary. Check write latency before and after the change.
3. Start one worker with both `ingest` and `market`, `ULTROS_ANALYTICS_BACKEND=shadow` and `ULTROS_STORE_DIR` pointing at the persistent volume. This also enables the exclusive PostgreSQL worker lease for a combined web worker. Only the first successful registration starts capture. Check `SELECT store_id, started_at FROM native_sale_subscription` and compare the UUID with `native-sale-store-id` in the store root. Keep that file, WAL and Parquet together. A new volume is refused once bound. A stale clone with the same UUID requires reconciliation before use.
4. Take the open-year snapshot **after** registration. A separate backfill still needs to merge overlapping deliveries by canonical key, reject conflicting payloads and reconcile at a shared cutoff before native reads can be trusted. Late events go to their UTC sale day in the daily directory. Closed archives are untouched. Incorporate corrections in a verified new edition. Never run the offline importer on the live volume.

### Delivery and failure handling

- Every committed insert after activation, including writes by older processes, queues the eight sale fields in the same transaction. Queue failure rolls back the source insert. No buyer names are copied. PostgreSQL remains the recovery source. The ClickHouse queue drains independently.
- The native worker fetches up to 1,000 rows at a time, syncs a checksummed WAL frame, then deletes exact outbox IDs. An uncertain acknowledgement retries only the delete. Concurrent commits can arrive out of order. On restart, matching signed IDs and payloads in the recovered WAL settle pending acknowledgements before compaction. Mismatches and complete frames with bad checksums stop startup. Inspect and restore from a verified copy before retrying. Never truncate a suspect WAL to make the worker boot.
- Delivery runs separately from rollups and listing refreshes. After 15 minutes or the batch reaching 65,536 buffered sales, it merges affected UTC days and resets the WAL only after publication. On Unix it syncs directories as well as files. A failed flush pauses new batches and retries with backoff up to 30 seconds. Check free disk on **both** the worker and PostgreSQL. The database backlog can grow throughout an outage. After a failed WAL write that cannot be rolled back, fix storage and restart the worker for replay.
- Watch `ultros_native_sales_pending_approx` (ID span, including gaps), `ultros_native_sales_oldest_seconds` (age at the first pending ID), `ultros_native_sales_quarantined`, `ultros_native_sales_failures_total` and `ultros_native_sales_delivered_total`. With delivery stopped, inspect the queue directly. Inspect invalid rows using `SELECT id, pg_id, quarantined_reason FROM native_sale_outbox WHERE quarantined_reason IS NOT NULL`. Reconcile each with the source before correcting and releasing it. Pending counts exclude quarantined rows.
- To pause delivery, return to `clickhouse` and restart the worker. **Capture stays active** so offline sales accumulate. Resume with the same volume. For a permanent rollback, quiesce all sale writers, drain and resolve the entire queue, then stop the native worker. Under a write lock on `sale_history`, verify the queue is empty and remove only the matching subscription. The down migration refuses to run with a subscription or any pending or quarantined row. Resume writers in ClickHouse mode. Re-enabling capture later requires reconciling the gap.

Test on an isolated PostgreSQL instance with a database owned by `ultros_plugin`. The ignored test creates its own schema, runs the migrations, and exercises live ingest, out-of-order commits, quarantine, restarts on both sides of acknowledgement and rollback protection.

```bash
export ULTROS_PLUGIN_TEST_DATABASE_URL=postgres://ultros_plugin@127.0.0.1:55432/ultros_plugin_native
cargo test --locked -p ultros --bin ultros native_sale_delivery -- --ignored
cargo test --locked -p ultros-store --lib
```

**Acceptance.** Reconcile the live tail and closed partitions against the source. Exercise sustained backlog, disk exhaustion and power loss on the target filesystem. Confirm that catch-up finishes without missing or duplicate sales, that the old writer continues independently and that memory stays within budget through refreshes.

## 3. Preserve event history and replace dependent readers

Export retained ClickHouse event history before it expires. The current PostgreSQL board cannot reconstruct removed listings, reprices, past floors or the original time a sale arrived. Record per-world coverage and known gaps, including the snapshot boundary. Test capture and replay with new events arriving during the copy.

| Dependency today | Required replacement |
| --- | --- |
| `ultros/src/main.rs`, `ultros-ingest`, manual refreshes in `ultros/src/web.rs` | Persist websocket, catch-up and manual listing events, floor updates and sale receipts. Give every stream a replay boundary and gap reporting. |
| `ultros/src/analytics.rs` | Replace the unconditional listing snapshot and stock reads. Seed and continuously update floor history, coverage anchors and undercut events. Make readiness depend on coverage and freshness for each requested scope. |
| `ultros-analyzer/src/analyzer_service.rs` | Move latest-floor recovery, floor writes, deep scans and sparklines behind the shared backend. Test resync, repricing, removals and empty boards. |
| `ultros-alerts/src/median_cache.rs` and bot startup | Route median baselines through the backend and compare alert decisions without sending duplicate notifications. |
| `ultros-store/src/lib.rs` and `ultros/src/analytics.rs` | Window refreshes now skip cold row groups by timestamp. Replace the six-hour full-history daily-bar rebuild with incremental partitions. Bound listing ages, retainer sets and output vectors during refresh. |

**Acceptance.** Replay a restart, a world with incomplete history, same-second repricing and a late sale. Verify freshness and explicit degraded responses when coverage is missing. Account for receipt consumers and operational queries outside the web API.

## 4. Compare results and measure the VPS budget

Use the same frozen inputs, as-of time, vendor data and world mappings for both backends. Keep serving ClickHouse results while measuring shadow overhead. Check the sampled comparisons by stable key, with no customer identifiers in metric labels.

For `bulk_sale_stats`, let the worker refresh each window with the configured datacenters and regions before switching reads. Older scope IDs contain digest estimates and are ignored. Single-world rows remain usable while a missing combined scope gives a temporary unavailable response. A world-only import cannot seed these combined rows.

Investigate median differences by sorting the raw unit prices for the same item, HQ flag and worlds at the same inclusive cutoff. Count each sale once, regardless of stack size. The native result is the observation at zero-based index `(count - 1) / 2` using integer division. Clean deep scans use a different filter and rank. ClickHouse merges t-digests for raw sales, so keep recording differences above the shadow tolerance of one gil or 1% of the ClickHouse value, whichever is larger. Verify zero and missing results separately and review the effect of any exceptions before cutover.

- Require exact keys, counts, quantities, floor prices, OHLC values and bucket boundaries. Compare missing versus zero explicitly. Document acceptable quantile error per endpoint and measure changes to ranking, confidence and alerts.
- Replay hot and cold traffic for worlds, datacenters and regions. Include charts, density, deep scans, listing windows and bot requests. Measure p50, p95, p99, errors and freshness against the same ClickHouse workload.
- Test the intended 16 GiB host budget with PostgreSQL, both web replicas, the worker and OS together. Include mapped pages, cold startup, concurrent ingestion, the largest refresh, compaction and worker replacement. Record peak memory, page faults, swap, scratch disk and refresh duration. A fast single-query benchmark cannot establish host capacity.

**Acceptance.** Resolve unexplained result or alert differences. Meet existing refresh intervals, avoid sustained backlog or memory pressure and match or improve the baseline latency and error rates under representative traffic. Document any exceptions before cutover.

## 5. Cut over with a tested rollback

1. Add independent read and write switches. The current `native` switch still starts ClickHouse jobs and can fall back to it. Prove a staging worker can boot, ingest, refresh, answer queries and restart with ClickHouse unreachable and no hidden attempts to connect.
2. Canary native reads while keeping both writers current. Expand by query family after checking values, latency, freshness and backlog across peak traffic and the longest scheduled refresh. On regression, restore ClickHouse reads and restart the worker. Keep the native files for diagnosis.
3. Once all readers have moved, retire the ClickHouse scheduler, then writers. Disable PostgreSQL enqueueing for the retired sink in coordination with draining its backlog. Verify no remaining direct reads, writes, scheduled queries or accumulating outbox rows. Preserve a replayable delta for rollback after writes stop.
4. Rehearse restoration from the retained snapshot plus delta. Keep ClickHouse storage and backups until that succeeds and the rollback window has been explicitly closed. Any data deletion or change to PostgreSQL retention is a separate decision.
