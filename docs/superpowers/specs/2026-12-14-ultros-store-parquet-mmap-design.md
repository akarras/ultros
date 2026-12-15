# Market analytics storage and rollout

**Production stays on ClickHouse.** This change introduces an experimental Rust store, an offline importer, and a shared market query interface. It leaves PostgreSQL sale retention, ClickHouse ingest, scheduled rollups and existing backups unchanged. The archive is an analytics projection. It omits buyer names and insertion metadata and cannot restore a complete database.

## Deploy and rollback

1. Check the database backup and available disk space before deployment. Leave `ULTROS_ANALYTICS_BACKEND` unset or set to `clickhouse`. Leave `ULTROS_ARCHIVE_DIR` unset to keep downloads disabled.
2. Upgrade the single `ingest,market,bot` worker first. It owns the migration lock and adds the HTTP routes used by new web replicas. Keep the web replicas on `ULTROS_SKIP_MIGRATIONS=true`. The worker may take time to start while concurrent DDL waits for old transactions.
3. Confirm the worker passes `/healthz`. Check that the materia foreign key still references the primary key with both cascades and the delivery indexes are valid. Probe item stats and chart requests through the market worker before rolling the web replicas. Follow the split deployment package archive procedure for both web versions.
4. For an application rollback, revert the web replicas before reverting the worker. Keep the new indexes in place and use `ULTROS_SKIP_MIGRATIONS=true` on an older worker that cannot recognize the two new migration names. Restore normal migration ownership on the current binary. A database rollback is separate. Use the new migrator to roll back exactly these two migrations only when they are the latest applied migrations and ample disk is available to rebuild the original indexes.

### PostgreSQL checks

The listing migration verifies item-prefix coverage, keeps `idx_active_listing_world` for the world FK, and drops only the redundant standalone item index and duplicate unique constraint on `id`. The constraint change needs an exclusive table lock. Its one-second lock timeout bounds each acquisition attempt, not the duration of the whole migration. The same statement recreates the dependent materia FK from its catalog definition. Any unexpected dependency blocks the drop and rolls that statement back. Rollback rebuilds the unique index concurrently, attaches the constraint, and leaves the FK on the equivalent primary key.

The delivery migration creates full btrees for the pending-notification trigger and cascades. The migration runner serializes concurrent DDL on a dedicated session. A retry checks the catalog and repairs matching invalid indexes from interrupted builds. Investigate lock holders or unexpected definitions before retrying. Do not manually mark a failed migration applied.

\`\`\`sql
SELECT conname, conindid::regclass, convalidated, pg_get_constraintdef(oid)
FROM pg_constraint
WHERE conrelid = 'materia_listing'::regclass
  AND confrelid = 'active_listing'::regclass;

SELECT indexrelid::regclass, indisvalid, indisready, pg_get_indexdef(indexrelid)
FROM pg_index
WHERE indrelid IN ('active_listing'::regclass, 'notification_outbox'::regclass,
                   'plugin_delivery'::regclass);
\`\`\`

Exercise the lock, interruption, and rollback tests with a disposable database.

\`\`\`sh
MIGRATION_TEST_DATABASE_URL=postgres://localhost/ultros_scratch \
  cargo test --locked -p migration listing_and_delivery -- --ignored
\`\`\`

### Check listing refreshes and price charts

The listing replay and chart queue changes take effect on the market worker. They require no schema migration, reseed or change to the ClickHouse memory limit. The replay uses temporary disk space for aggregation. Check free space on the ClickHouse data volume and watch at least two 15-minute refresh cycles.

```sql
SELECT max(refreshed_at) FROM _listing_alive_refresh;

SELECT event_time, type, exception_code, query_duration_ms,
       formatReadableSize(memory_usage) AS peak_memory,
       formatReadableSize(ProfileEvents['ExternalAggregationCompressedBytes']) AS spilled
FROM system.query_log
WHERE event_date >= yesterday() AND query_kind = 'Insert'
  AND query LIKE '%INSERT INTO listing_alive%' AND type != 'QueryStart'
ORDER BY event_time DESC LIMIT 5;
```

Expect successful inserts and an advancing refresh marker. A repeated code 241 means the replay is still hitting a memory limit. Check the worker log for `listing_alive refresh failed` if the marker stops advancing.

On the web replicas, watch `ultros_http_requests_total` for price-series and density requests with status 503. On the market worker, use `ultros_json_cache_events_total{cache="price_charts"}` to distinguish bursts (`queued`), rejected or expired work (`queue_full`, `queue_timeout`), and loader failures (`loader_error`, `loader_timeout`, `loader_panic`). These counters track distinct loads. Multiple requests can share one load.

## Archive trial

For a direct PostgreSQL archive or a row-by-row comparison of an existing year, follow the [ClickHouse retirement plan](../plans/2026-12-14-retire-clickhouse.md). The procedure below starts from a ClickHouse export.

Run the importer offline in a fresh directory, one process at a time. Use the SQL printed by `export-sql` with the appropriate clients and a closed UTC year. Each input must be sorted by `(item_id, hq, world_id, sold_date, pg_id)`. The importer streams batches, validates fields and year, and creates a ZSTD Parquet file and SHA-256 manifest. It refuses to replace an existing year.

\`\`\`sh
cargo build --locked --release -p ultros-store --bin ultros-store-import
target/release/ultros-store-import export-sql --year 2024
# After exporting and recording independent source counts
target/release/ultros-store-import import-parquet --store-dir /srv/ultros-trial --year 2024 raw-sales-2024.parquet
target/release/ultros-store-import verify --store-dir /srv/ultros-trial
\`\`\`

Verification checks the local manifest, sizes, hashes and Parquet row counts. Run `reconcile-postgres` with a fresh source export for each expected year. Investigate late or missing events. Keep an independent backup and test a restore. Never infer source completeness from a matching checksum.

Publishing requires a separately reviewed directory on the web replicas. Private sales files include stable buyer and database IDs. Review or redact these fields before distributing any data. If approved, publish the final files and corresponding manifest together and set `ULTROS_ARCHIVE_DIR` to that directory. Only manifest-listed files are served. Published filenames have a one-year immutable cache policy.

## Experimental store

Use a staging worker running both ingest and market with a dedicated `ULTROS_STORE_DIR`. A file lock prevents a second store writer. The sales WAL uses CRC-framed records and flushes into daily Parquet. Window rollups hold output vectors in memory, while daily bars stream to generation-numbered memory-mapped files. The listing refresh groups active rows in memory and retains per-listing data. Measure peak RSS during refresh, startup, live ingest and worker replacement before sizing a VPS.

- `shadow` returns ClickHouse results and runs selected native comparisons inline. Watch latency and differences in row counts. Matching counts do not prove matching values. Measure request overhead with representative traffic.
- `native` is for isolated trials. Windowed listing snapshots, ingestion and existing background tasks still use ClickHouse. Live sales use a [separate transactional outbox](../plans/2026-12-14-retire-clickhouse.md#2-make-current-sales-recoverable) and delivery task. Floor changes and undercut history need independent seeding. Approximate quantiles, missing data, group boundaries and freshness require value-level checks.
- Return to `clickhouse` and restart the worker to stop native reads and refreshes. After registration the database continues queuing sales during a pause. Monitor disk and resume with the same persistent volume.

## Production baseline

Historical 72-hour ClickHouse query log sample. Figures describe the original production workload.

| Query Family | 72h Runs (Errs) | CH p50 | CH p95 | CH p99 | CH Max | CH Peak Mem |
|---|---:|---:|---:|---:|---:|---:|
| `price_series` | 86,214 (11) | 54 ms | 464.9 ms | 1,662.4 ms | 29,100 ms | 92 MiB |
| `deep_scan_batch` | 72,217 (0) | 37 ms | 202.4 ms | 920.2 ms | 28,914 ms | 941 MiB |
| `bulk_sale_stats` | 6,163 (2) | 70 ms | 428.6 ms | 1,389.7 ms | 15,968 ms | 1.20 GiB |
| `bulk_confidence` | 5,883 (0) | 54 ms | 128.0 ms | 205.0 ms | 2,037 ms | 140 MiB |
| `raw_sales` | 52,658 (2) | 42 ms | 123.0 ms | 246.0 ms | 9,001 ms | 74 MiB |
| `undercut_events` | 72,064 (1) | 39 ms | 118.0 ms | 290.5 ms | 11,614 ms | 75 MiB |
| `floor_load_changes` / `first_ts` / `anchors` | 271,537 (0) | 16 / 10 / 4 ms | 59 / 47 / 13 ms | 141 / 131 / 27 ms | 6,873 ms | 14 MiB |
| `top_movers` | 163 (0) | 100 ms | 300.9 ms | 529.6 ms | 4,083 ms | 121 MiB |
| `category_heat` | 96 (0) | 93 ms | 249.2 ms | 484.0 ms | 864 ms | 118 MiB |
| `sparklines` | 1,568 (0) | 39 ms | 187.6 ms | 476.2 ms | 1,209 ms | 136 MiB |
| `market_pulse` | 1,061 (0) | 17 ms | 54.0 ms | 173.4 ms | 1,636 ms | 16 MiB |
| `active_listing_count` / `bulk_listing_alive` | 217 (0) | 61 / 62 ms | 147 / 142 ms | 223 / 168 ms | 438 ms | 79 MiB |
| `price_min_max` + `price_density` | 292 (0) | 236 / 198 ms | 410 / 303 ms | 567 / 313 ms | 643 ms | 126 MiB |
| `rollup: item_stats_window` (90d) | ~384 (0) | ~5 s | ~55 s | — | 54,830 ms | 5.28 GiB |
| `rollup: listing_alive` | 0 ok (288 OOM) | OOM | OOM | OOM | 288,199 ms | 10.0 GiB |

## Synthetic benchmark

Run `cargo run --release -p ultros-store --example bench_vs_clickhouse`. These earlier measurements use generated fixtures and warmed local reads. They exclude network, live load, full archive refreshes, and HTTP serialization. The production columns are context only. A matched replay on the same hardware and data is still needed for an end-to-end comparison.

| Query Family | Live CH p50 | Live CH p95 | Live CH p99 | `ultros-store` p50 | `ultros-store` p95 | `ultros-store` p99 |
|---|---:|---:|---:|---:|---:|---:|
| `price_series` (4y monthly) | 54.0 ms | 464.9 ms | 1,662.4 ms | **0.482 ms** | **0.529 ms** | **0.604 ms** |
| `deep_scan_batch` (50 / 1.35M) | 37.0 ms | 202.4 ms | 920.2 ms | **0.029 ms** | **0.053 ms** | **0.156 ms** |
| `bulk_sale_stats` (1 world) | 70.0 ms | 428.6 ms | 1,389.7 ms | **0.721 ms** | **1.153 ms** | **1.274 ms** |
| `bulk_sale_stats` (8w DC scope) | 70.0 ms | 428.6 ms | 1,389.7 ms | **0.687 ms** | **0.940 ms** | **1.129 ms** |
| `bulk_sale_stats` (32w Region) | 70.0 ms | 428.6 ms | 1,389.7 ms | **0.668 ms** | **0.866 ms** | **1.025 ms** |
| `bulk_sale_stats` (ad-hoc 8w) | 70.0 ms | 428.6 ms | 1,389.7 ms | **18.340 ms** | **21.774 ms** | **22.597 ms** |
| `bulk_confidence` (1 world) | 54.0 ms | 128.0 ms | 205.0 ms | **0.041 ms** | **0.093 ms** | **0.124 ms** |
| `raw_sales` (7d Parquet Page-Index) | 42.0 ms | 123.0 ms | 246.0 ms | **2.339 ms** | **2.826 ms** | **3.174 ms** |
| `price_density` (single-pass) | 198.0 ms | 303.3 ms | 312.7 ms | **1.582 ms** | **2.238 ms** | **2.678 ms** |
| `floor_history` (baseline + 30d) | 16.0 ms | 59.0 ms | 140.5 ms | **0.017 ms** | **0.024 ms** | **0.029 ms** |
| `undercut_events` (pre-paired) | 39.0 ms | 118.0 ms | 290.5 ms | **0.005 ms** | **0.010 ms** | **0.013 ms** |
| `market_pulse` (32w Region) | 17.0 ms | 54.0 ms | 173.4 ms | **0.020 ms** | **0.035 ms** | **0.041 ms** |
| `active_listing_count` (Region) | 61.0 ms | 147.4 ms | 223.1 ms | **0.001 ms** | **0.001 ms** | **0.002 ms** |
| `bulk_listing_alive` (1 world) | 62.0 ms | 141.8 ms | 168.3 ms | **0.539 ms** | **1.909 ms** | **2.140 ms** |
| `top_movers` (1 world) | 100.0 ms | 300.9 ms | 529.6 ms | **0.299 ms** | **0.323 ms** | **0.527 ms** |
| `category_heat` (1 world, HQ-sep) | 93.0 ms | 249.2 ms | 484.0 ms | **0.157 ms** | **0.249 ms** | **0.478 ms** |
| `sparklines_batch` (50 items) | 39.0 ms | 187.6 ms | 476.2 ms | **0.104 ms** | **0.117 ms** | **0.155 ms** |
