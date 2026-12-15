# Ingest observability

Market-data ingest fails silently by default. The app keeps serving, requests
keep returning 200, and the numbers simply stop moving — serving stale data is
not an error, so nothing in the request path can notice. These metrics exist to
turn each of those silent modes into something alertable. They are exported on
the Prometheus endpoint at `:9091/metrics` (see `ultros/src/web_metrics.rs`).

## Metrics

| Metric | Type | Labels | What it means |
| --- | --- | --- | --- |
| `ultros_world_ingest_staleness_seconds` | gauge | `world` | Seconds since the newest `listing_last_updated` row for that world. The single best "is ingest alive" signal. |
| `ultros_worlds_never_ingested` | gauge | — | Worlds in `WorldCache` with no `listing_last_updated` rows at all. |
| `ultros_analyzer_bus_lagged_total` | counter | `bus` | Events the analyzer's broadcast receiver was too slow to read, and the channel discarded. Nonzero means the in-RAM caches and ClickHouse have drifted from Postgres. **Analyzer-only**: the other bus consumers (the discord alert loops and the `/alerts/websocket` fan-out) still swallow lag silently, so this counter is a floor, not the whole picture. |
| `ultros_analyzer_skipped_events_total` | counter | `op`, `reason` | Listing/sale events dropped because a world, datacenter or region was missing from the analyzer's maps. |
| `ultros_analyzer_snapshot_rejected_total` | counter | `reason` | Startup snapshots refused (`too_old`, `unparseable_name`, `future_dated`), causing a fall back to the Postgres reload. |
| `ultros_analyzer_snapshot_age_seconds` | gauge | — | Age of the snapshot this process booted from. Set exactly once, at startup, and only when a snapshot restore succeeded — it does not tick upward afterwards, and a process that reloaded from Postgres has no sample at all. |
| `ultros_websocket_liveness_timeouts_total` | counter | — | Websocket connections torn down for delivering no frames within the liveness deadline. |
| `ultros_clickhouse_writer_*` | (existing) | `table` | Every writer metric now carries `table` = `sales`, `listing_events` or `floor_changes`; one bounded writer per table. |
| `ultros_listing_events_seed_failures_total` | counter | — | The one-time `listing_events` seed failed and will retry in 10 minutes. Runs on the rollup leader. |
| `ultros_floor_changes_bulk_failures_total` | counter | `reason` | A floor resync diff could not be bulk-inserted (`writer_not_ready`, `insert_failed`). Rows are dropped; the next resync re-derives them. |
| `ultros_universalis_requests_total` | counter | `endpoint`, `status` | Every outbound REST call to universalis.app, by route family (`current`, `aggregated`, `recently_updated`, `history`, `worlds`, `data_centers`) and HTTP status (`transport` when no response came back). The catch-up sweep's `current` calls carry up to 100 items each, so this is the request count the recovered-items panel cannot give you. A rising `status="429"` line means Universalis is shedding our load. |
| `ultros_universalis_request_duration_seconds` | histogram | `endpoint` | Round-trip time of those calls. |
| `ultros_listing_stats_cache_total` | counter | `disposition` | `/api/v1/listing_stats/{scope}` cache behaviour (`fresh`, `loaded`, `stale`), the same contract as `ultros_sale_stats_cache_total`. `loaded` tracking request rate means the cache is not holding; `stale` with no `loaded` means ClickHouse stopped answering. |

Pre-existing and still useful alongside these:
`ultros_websocket_rx{WorldId}`, `ultros_catchup_items_recovered{world}`,
`ultros_catchup_window_saturated{world}`.

## Observing Universalis item updates

Set `ULTROS_OBSERVE_ITEM_UPDATES=true` on the ingest process and restart it.
The default is off. The existing websocket disable and test isolation switches
take precedence. The startup log includes `observe_item_updates`. Unset the
variable and restart to stop comparisons.

The extra `item/update` subscription reports uploads, including unchanged
boards. Summaries bypass the delta write queue and `ultros_websocket_rx`.
The observer only reads Postgres. It leaves ingest markers, review timestamps,
alerts, ClickHouse, REST traffic and reconciliation schedules alone.

For each world and item, the observer keeps the newest complete listing
summary and the latest reported sale time. Missing listing fields are unknown.
An explicit zero minimum means that quality has no stock. A local sale at or
after the reported second satisfies the sale check. Matching aggregates cannot
prove row equality or complete sales history.

Comparisons wait one second for related deltas to settle, including any
admitted writes. A mismatch gets one more read five seconds later. A new
delta after the settling window supersedes the old sample. Disconnections
and decode errors discard pending observations. The worker checks up to 100
boards per batch every 250 ms, with one read at a time under the ingest
connection budget and a three-second timeout. It holds at most 4,096 pending
boards and expires observations after 30 seconds.

| Metric | What to look for |
| --- | --- |
| `ultros_item_update_received_total{summary}` | Incoming shapes are `both`, `listings`, `sale` and `none`. |
| `ultros_item_update_checks_total{phase,result}` | Compare `match` and `mismatch` counts for `initial` and `recheck`. A recheck match means the difference cleared. |
| `ultros_item_update_mismatches_total{phase,field}` | Each differing field counts once per check. One board can contribute several fields. |
| `ultros_item_update_skipped_total{reason}` | `coalesced`, `superseded`, `gap`, `capacity`, `expired` or `read_failed`. Check these before interpreting recheck rates. |
| `ultros_item_update_pending` | Boards awaiting comparison or recheck. |
| `ultros_item_update_read_seconds` | Batch latency including time waiting for the ingest budget. |

To see which differences persisted over the last hour, use
`sum by (field) (increase(ultros_item_update_mismatches_total{phase="recheck"}[1h]))`.
Enable `ultros_ingest::item_observer=debug` for individual recheck mismatches
with board IDs and both summaries. A difference warrants investigation.
Updates and deltas have no shared sequence number, and the upstream deletion
path can emit a removal without another summary.

## Listing history rollups

`listing_alive` (ClickHouse, refreshed every 15 minutes by the rollup leader)
replays `listing_events` from the seed onwards into the alive listing set per
`(world, item, hq)` — count, units, distinct retainers, oldest and median age,
floor — and is what `GET /api/v1/listing_stats/{scope}` serves. A key whose
board empties is rewritten as a zero row rather than left stale, so
`SELECT count() FROM listing_alive FINAL WHERE alive_count > 0` is the "boards
with stock" figure, and that number no longer moving between refreshes is the
failure to look for. The read side is `ultros_listing_stats_cache_total`
(above); the refresh itself has no metric yet, only the leader's
`listing_alive refresh done` / `listing_alive refresh failed` log lines.

## Suggested alerts

`ultros_world_ingest_staleness_seconds` is the one to page on. Everything else
explains *why* it went up.

- **A world went silent** — `max_over_time(ultros_world_ingest_staleness_seconds[15m]) > 3600`.
  Quiet worlds do go an hour without a listing change; a whole datacenter going
  quiet at once does not.
- **Every world went silent** — the same expression firing across most series at
  once points at the websocket or the process, not the market. Correlate with
  `ultros_websocket_liveness_timeouts_total`. On a QA/staging deploy, check
  `ULTROS_DISABLE_UNIVERSALIS_WEBSOCKET` first — that flag turns the ingest off
  on purpose, and the startup log says so.
- **Silent data loss** — `increase(ultros_analyzer_bus_lagged_total[1h]) > 0` or
  `increase(ultros_analyzer_skipped_events_total[1h]) > 0`. Neither should ever
  be nonzero in steady state. Sustained `bus_lagged` means the ring sizes in
  `ultros-server-core/src/event.rs` need revisiting; sustained `skipped_events` with
  `reason="unknown_world"` means `WorldCache` is missing a world (see below).
- **Booted on stale data** — `increase(ultros_analyzer_snapshot_rejected_total{reason="too_old"}[1h]) > 0`
  is informational: the guard did its job, but the process was down long enough
  to matter.

## Known gap: `WorldCache` never refreshes

`WorldCache` is built exactly once, in `main.rs`, after startup world initialization
has completed. The previous cold-start race is fixed. A world added later is absent
from the analyzer's maps for the lifetime of the process, and every event for
that world is dropped — visible as
`ultros_analyzer_skipped_events_total{reason="unknown_world"}` climbing steadily.

Until a refresh path exists, the fix is a restart once the world table is
populated. Before this change these lookups panicked instead, which killed live
sale ingestion and the ClickHouse dual-write outright while the process kept
serving.

## Database budget for market ingest

Websocket writes, catch-up/manual board reconciliation, sale acceptance, and
pre-fetch revision reads share one budget on the cloned `UltrosDb`. It admits
`min(16, max(1, pool_max / 2))` operations. Each operation resolves metadata
before opening its board transaction and issues batches sequentially, holding at
most one connection. A pool larger than one therefore reserves at least half its
ceiling for other work; a one-connection pool cannot reserve headroom. This is a
per-process limit, not a replacement for budgeting Postgres across replicas.

`ultros_ingest_database_budget_wait_seconds` measures time waiting for admission.
Rising waits with healthy web latency mean the budget is absorbing ingest load.
Listings, changed retainers, and missing buyers are written in chunks of at most
500 rows. Do not add nested budget acquisitions inside an admitted operation or
perform metadata lookups through the pool while holding its transaction.


## Tuning

| Env var | Default | Effect |
| --- | --- | --- |
| `UNIVERSALIS_WEBSOCKET_LIVENESS_TIMEOUT_SECS` | `150` | Silence tolerated on the Universalis websocket before reconnecting. 2.5× the 60s ping interval. |
| `UNIVERSALIS_WEBSOCKET_COOLDOWN_SECS` | `2` | Wait between reconnect attempts. |

Compile-time constants worth knowing about, all documented at their definitions:
`LISTINGS_BUS_SIZE` / `HISTORY_BUS_SIZE` (`ultros-server-core/src/event.rs`),
`MAX_SNAPSHOT_AGE` (`ultros-analyzer/src/analyzer_service.rs`), and `REFRESH_INTERVAL`
(`ultros-ingest/src/ingest_health.rs`).

## Repairing missing ClickHouse sales

Postgres `sale_history` is the repair source after a history-bus lag, writer
queue overflow, failed shutdown drain, or process crash. Resuming the normal
backfill skips sealed months, so use **replay** for a gap in an already backfilled
month. Bound the work to the affected sale months and worlds when known:

```bash
cargo run --release -p ultros-clickhouse --bin clickhouse_backfill -- \
  --replay --from 2026-08 --through 2026-09 --world 40
```

The endpoints are inclusive months; omit `--world` to repair all known worlds,
or repeat it for several. Use the same `DATABASE_URL` and `CLICKHOUSE_*`
configuration as the server. This streams Postgres in one world/month chunk at a
time, uses the original Postgres IDs, and never deletes ClickHouse rows. Queries
against `sales FINAL` deduplicate replayed rows, including overlap with live
writes. A failed chunk is safe to retry; completed replay chunks are not skipped.
The active month is always revisited even in normal resume mode and is never
marked complete. Old active-month markers are ignored.

Choose the range by **sale date**, not the time an alert fired: a delayed upstream
payload can contain old sales. If the affected dates are unknown, replay the full
retained history. This is an operator repair tool, not a durable delivery queue;
monitor the loss counters and run it after incidents. Normal rollup refreshes
pick up repaired raw sales; derived tables may remain stale until then. Use
`clickhouse_parity_check` to check counts and quantities against Postgres.

This cannot reconstruct `listing_events`, `floor_changes`, or original receipt
times from current Postgres state. Their lost transitions require a durable
outbox upstream of the broadcast bus; sale replay must not be described as
repairing those tables or the analyzer's in-memory recent-sale cache.

The replay regression uses only explicitly named disposable databases (it does
not read `.env`):

```bash
ULTROS_PLUGIN_TEST_DATABASE_URL=postgres://ultros_plugin@127.0.0.1:5432/ultros_plugin_test \
CLICKHOUSE_URL=http://127.0.0.1:8123 CLICKHOUSE_DATABASE=ultros_audit \
CLICKHOUSE_USER=ultros_audit CLICKHOUSE_PASSWORD=local-test \
cargo test -p ultros-clickhouse --lib replay_repairs_sealed_months_and_resume_revisits_active_months -- --ignored --nocapture
```
