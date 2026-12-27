//! Scheduled rollup refreshers.
//!
//! Two refreshers run on independent schedules:
//!
//! - [`refresh_window`] populates `item_stats_window` for a given window size
//!   (1, 7, 30, or 90 days). The analyzer's deep-scan reads from this table.
//! - [`refresh_quality_scores`] derives the trustworthiness `item_quality_score`
//!   row from the latest `item_stats_window` data.
//!
//! ## Noise filter
//!
//! Both layers documented in `docs/superpowers/plans/2026-05-15-clickhouse-analyzer-rebuild.md`:
//!
//! - **Layer 1 (statistical)**: drop sales where `|price - p50| > 5 × MAD`,
//!   where MAD is the median absolute deviation computed on the
//!   heuristic-clean subset.
//! - **Layer 2 (heuristic)**: drop sales where `quantity = 1` and price is
//!   either `> 10×` or `< 0.1×` the per-item median. Catches the most common
//!   currency-transfer launder shape (single-unit, off-market price).
//!
//! Filters are query-time only — no flags stored on the raw `sales` table.
//! This keeps the source data faithful and lets us re-tune the filter without
//! a backfill.

use std::{
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use clickhouse::Client;
use tracing::{info, instrument};

use crate::{
    ClickHouseClient, ClickHouseError, ClickHouseErrorKind,
    integrity::{INTEGRITY_CHECK_SECS, IntegrityMonitor},
    schema::{LISTING_ALIVE_REFRESH_MARKER_TABLE, LISTING_EVENTS_SEED_MARKER_TABLE},
};

// Consumers use the same cadence to distinguish a current snapshot from an
// abandoned ReplacingMergeTree key when a rolling-window group disappears.
pub(crate) const SALE_STATS_1D_REFRESH_SECS: u64 = 15 * 60;
pub(crate) const SALE_STATS_7D_REFRESH_SECS: u64 = 60 * 60;
pub(crate) const SALE_STATS_LONG_REFRESH_SECS: u64 = 6 * 60 * 60;
pub(crate) const LISTING_ALIVE_REFRESH_SECS: u64 = 15 * 60;

/// Name prefix of the tables [`refresh_listing_alive`] builds each snapshot
/// in. The rest of the name is `{unix_secs}_{nanos}_{sequence}`, so two
/// refreshes never share one, even from different processes.
pub const LISTING_ALIVE_STAGING_PREFIX: &str = "listing_alive_staging_";

/// A staging table older than this belongs to a refresh that died before it
/// could drop it (a refresh takes minutes). The next refresh drops it.
const LISTING_ALIVE_STAGING_MAX_AGE_SECS: u64 = 60 * 60;

/// Pause before retrying a refresh that hit corrupted data. Short enough not
/// to matter to a schedule measured in minutes.
const CORRUPTION_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Settings for a refresh that groups `sales` by its own sort order,
/// `(item_id, hq, world_id)`. ClickHouse then finishes one market at a time
/// instead of holding every market until the last sale is read. The server
/// default of 16 threads would only multiply the read buffers, and small blocks
/// keep few markets in flight.
const IN_ORDER: &str =
    "SETTINGS optimize_aggregation_in_order = 1, max_threads = 6, max_block_size = 4096";

/// Run `refresh`, and run it once more if ClickHouse rejected a block as
/// corrupted.
///
/// A checksum failure that does not repeat is a bit flipped while the block
/// was being read or decompressed, and the same read succeeds a moment
/// later. Without the
/// retry a single flip costs a whole cadence: on 2026-12-17 one in a `sales`
/// read failed the 90-day refresh at startup, which then waited six hours for
/// its next tick. A failure that does repeat is a damaged part on disk; the
/// second attempt fails the same way and the caller logs it as before. Either
/// way [`crate::integrity`] reports the server-side count, so retrying hides
/// nothing.
///
/// Every refresh here writes a complete replacement for the keys it covers,
/// so whatever a failed attempt managed to insert is superseded by the retry.
async fn retrying_corruption<T, F, Fut>(what: &str, mut refresh: F) -> Result<T, ClickHouseError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ClickHouseError>>,
{
    match refresh().await {
        Err(error) if error.kind() == ClickHouseErrorKind::Corruption => {
            tracing::warn!(
                ?error,
                what,
                "rollup refresh hit corrupted data; retrying once"
            );
            tokio::time::sleep(CORRUPTION_RETRY_DELAY).await;
            refresh().await
        }
        other => other,
    }
}

/// Refresh `item_stats_window` for a single window size.
///
/// Strategy:
/// 1. Gather each (item, hq, world)'s sales in the window and take their p50.
/// 2. Apply Layer 2 (heuristic) filter — flags single-unit obvious outliers.
/// 3. Compute MAD on the Layer-2-clean subset.
/// 4. Apply Layer 1 (statistical) filter — flags `> 5×MAD` outliers.
/// 5. Compute final aggregates on the doubly-clean subset and insert.
///
/// All five steps run as a single `INSERT ... SELECT` that reads `sales` once.
#[instrument(skip(ch))]
pub async fn refresh_window(
    ch: &ClickHouseClient,
    window_days: u16,
) -> Result<u64, ClickHouseError> {
    let sql = build_refresh_sql(window_days);
    ch.timed_query(&sql).execute().await?;

    // ReplacingMergeTree keeps both old and new rows until a merge runs.
    // For an accurate "how many (item, world) tuples did we just refresh?"
    // count, look at the latest computed_at per key. This is informational
    // only — the actual refresh succeeded once execute() returned Ok.
    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Count {
        n: u64,
    }
    let count: Count = ch
        .timed_query(
            "SELECT count() AS n FROM item_stats_window FINAL \
             WHERE window_days = ?",
        )
        .bind(window_days)
        .fetch_one()
        .await?;
    info!(
        window_days,
        refreshed_tuples = count.n,
        "rollup refresh done"
    );
    Ok(count.n)
}

/// Build the refresh SQL for a window. Extracted for testability.
fn build_refresh_sql(window_days: u16) -> String {
    // `sales` is read once. The first step gathers each market's sales into
    // arrays, and every later step is arithmetic on that one row. ClickHouse
    // expands a CTE at each place it is used, so the earlier version, which
    // joined the raw sales back to their medians, read the window about ten
    // times: 50 GiB, 5.2 GiB of memory and 1,160 CPU seconds for 90 days in
    // production. This one needs 4 GiB, 0.8 GiB and 80 seconds, and returned
    // the same 1.78 million rows bit for bit. Keep each step used only once.
    //
    // We use `quantileExact` (not `quantileTDigest`) because the windows are
    // small enough that exactness is cheap and we want the filter thresholds
    // to be deterministic across runs.
    //
    // Notes on the math:
    //   - VWAP = sum(quantity * price) / sum(quantity).
    //   - MAD is computed on the Layer-2-clean subset and applied as the
    //     Layer-1 filter. This avoids cyclic dependencies (computing MAD on
    //     data that includes obvious launder rows would inflate the MAD and
    //     defeat the statistical filter).
    //   - A market whose every sale is excluded gets no row.
    format!(
        r#"
        INSERT INTO item_stats_window
        WITH
            markets AS (
                SELECT item_id, hq, world_id,
                       groupArray(price_per_item) AS prices,
                       groupArray(quantity) AS quantities,
                       groupArray(buying_character_id) AS buyers,
                       arrayReduce('quantileExact(0.5)', prices) AS p50_raw
                FROM sales FINAL
                WHERE sold_date > now() - INTERVAL {window_days} DAY
                -- The sort order of `sales`, so that a market is finished, and
                -- its memory freed, as soon as the next one starts.
                GROUP BY item_id, hq, world_id
            ),
            suspects AS (
                SELECT m.item_id AS item_id, m.hq AS hq, m.world_id AS world_id,
                       prices, quantities, buyers, p50_raw,
                       -- Layer 2 (heuristic): single-unit launder catch.
                       -- Three independent tripwires, OR'd together:
                       --   (a) >10x the item's own p50 (relative)
                       --   (b) <0.1x the item's own p50 (relative, inverse)
                       --   (c) >100x the in-game NPC vendor price (absolute).
                       -- (c) is the strongest signal — anchored to game
                       -- ground truth, so it works even when (a)/(b) get
                       -- defeated by a sale history that's >50% laundered.
                       -- 100x leaves room for legitimate convenience
                       -- premiums on housing items where the NPC vendor
                       -- is obscure. v.vendor_price = 0 (missing or LEFT-
                       -- JOIN miss) makes (c) a no-op for that row.
                       arrayMap((price, units) -> units = 1 AND (
                               price > 10 * p50_raw
                               OR price * 10 < p50_raw
                               OR (v.vendor_price > 0 AND price > 100 * v.vendor_price)
                           ), prices, quantities) AS l2_excluded
                FROM markets m
                LEFT JOIN (SELECT item_id, vendor_price FROM item_vendor_price FINAL) v
                    ON m.item_id = v.item_id
            ),
            spreads AS (
                SELECT *,
                       arrayReduce('quantileExact(0.5)', arrayFilter(
                           (deviation, excluded) -> NOT excluded,
                           arrayMap(price -> abs(toInt64(price) - toInt64(p50_raw)), prices),
                           l2_excluded)) AS mad_raw
                FROM suspects
            ),
            verdicts AS (
                -- Layer 1 (statistical): > 5×MAD outlier.
                -- mad_raw = 0 means the market is too sparse to filter
                -- statistically; in that case we trust Layer 2 only.
                SELECT *,
                       arrayMap((price, excluded) -> NOT excluded AND NOT (
                               mad_raw > 0
                               AND abs(toInt64(price) - toInt64(p50_raw)) > 5 * mad_raw
                           ), prices, l2_excluded) AS kept
                FROM spreads
            ),
            clean AS (
                SELECT item_id, hq, world_id,
                       length(prices) AS sample_size,
                       arrayFilter((price, keep) -> keep, prices, kept) AS clean_prices,
                       arrayFilter((units, keep) -> keep, quantities, kept) AS clean_quantities,
                       arrayReduce('uniqExact',
                           arrayFilter((buyer, keep) -> keep, buyers, kept)) AS clean_buyers
                FROM verdicts
            ),
            totals AS (
                SELECT *,
                       length(clean_prices) AS clean_size,
                       arrayReduce('quantilesExact(0.10, 0.25, 0.50, 0.75, 0.90)', clean_prices)
                           AS percentiles,
                       toUInt64(arraySum(clean_quantities)) AS units,
                       toUInt64(arraySum(arrayMap(
                           (price, n) -> toUInt64(price) * toUInt64(n),
                           clean_prices, clean_quantities))) AS gil
                FROM clean
                WHERE notEmpty(clean_prices)
            )
        SELECT
            item_id, hq, world_id,
            toUInt16({window_days}) AS window_days,
            now() AS computed_at,
            toUInt32(sample_size) AS sample_size,
            toUInt32(clean_size) AS cleaned_sample_size,
            toUInt32(totals.sample_size - clean_size) AS excluded_count,
            toUInt32(gil / greatest(units, 1)) AS vwap,
            toUInt32(percentiles[1]) AS p10,
            toUInt32(percentiles[2]) AS p25,
            toUInt32(percentiles[3]) AS p50,
            toUInt32(percentiles[4]) AS p75,
            toUInt32(percentiles[5]) AS p90,
            toUInt32(arrayReduce('quantileExact(0.5)', arrayMap(
                price -> abs(toInt64(price) - toInt64(percentiles[3])), clean_prices)))
                AS median_abs_deviation,
            units AS unit_volume,
            gil AS gil_volume,
            toUInt32(clean_size) AS sale_count,
            toUInt32(clean_buyers) AS unique_buyers
        FROM totals
        {IN_ORDER}
        "#
    )
}

/// Refresh `item_quality_score` from the latest `item_stats_window` rows.
///
/// Score is a weighted combination of:
///   - Sample size (more = better, capped at 100)
///   - Buyer diversity ratio (unique_buyers / sale_count)
///   - Launder suspicion (excluded_count / sample_size, inverted)
///
/// Bands:
///   - high     : score >= 75
///   - medium   : score 40-74
///   - low      : score 15-39
///   - unusable : score < 15
///
/// Tuning lives here so it's adjustable without touching the analyzer code.
#[instrument(skip(ch))]
pub async fn refresh_quality_scores(ch: &ClickHouseClient) -> Result<u64, ClickHouseError> {
    ch.timed_query(
        r#"
            INSERT INTO item_quality_score
            WITH stats_30 AS (
                SELECT item_id, hq, world_id, sample_size, cleaned_sample_size,
                       excluded_count, unique_buyers, sale_count
                FROM item_stats_window FINAL
                WHERE window_days = 30
            )
            SELECT
                item_id, hq, world_id,
                now() AS computed_at,
                -- Component scores in 0-100 each, then averaged with weights.
                -- sample: log-scaled cap at 100 samples = full marks
                -- diversity: unique_buyers / sale_count, scaled
                -- cleanliness: 1 - excluded/sample, scaled
                toUInt8(least(100,
                    0.40 * least(100, sample_size)                    -- sample_size component
                    + 0.30 * if(sale_count > 0,
                                100.0 * unique_buyers / sale_count,
                                0)                                     -- diversity
                    + 0.30 * if(sample_size > 0,
                                100.0 * (sample_size - excluded_count) / sample_size,
                                0)                                     -- cleanliness
                )) AS quality_score,
                -- Confidence band derivation. `quality_score` rarely
                -- bottoms below 15 in practice (even thin items get ~30
                -- from buyer-diversity + cleanliness), so we also gate
                -- on launder rate: anything where the filter dropped
                -- 50%+ of samples is unusable regardless of score.
                multiIf(
                    sample_size > 0 AND excluded_count >= sample_size / 2,
                        CAST('unusable' AS Enum8('high'=1,'medium'=2,'low'=3,'unusable'=4)),
                    quality_score >= 75,
                        CAST('high' AS Enum8('high'=1,'medium'=2,'low'=3,'unusable'=4)),
                    quality_score >= 40,
                        CAST('medium' AS Enum8('high'=1,'medium'=2,'low'=3,'unusable'=4)),
                    quality_score >= 15,
                        CAST('low' AS Enum8('high'=1,'medium'=2,'low'=3,'unusable'=4)),
                        CAST('unusable' AS Enum8('high'=1,'medium'=2,'low'=3,'unusable'=4))
                ) AS confidence_band,
                sample_size AS sample_size_30d,
                if(sample_size > 0,
                   toFloat32(excluded_count) / toFloat32(sample_size),
                   toFloat32(0)) AS launder_suspicion_pct
            FROM stats_30
            "#,
    )
    .execute()
    .await?;
    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Count {
        n: u64,
    }
    let count: Count = ch
        .timed_query("SELECT count() AS n FROM item_quality_score FINAL")
        .fetch_one()
        .await?;
    info!(refreshed = count.n, "quality score refresh done");
    Ok(count.n)
}

/// Refresh `world_kpi_5min` for the trailing 50 hours.
///
/// 50 hours covers "yesterday" (24-48h ago) plus "today" (0-24h ago) plus a
/// small buffer in case the refresh schedule slips. We rebuild rather than
/// upsert because:
///   - The latest bucket is always still filling — a strict "only new
///     buckets" approach would freeze in-progress numbers.
///   - The cost is trivial: one GROUP BY toStartOfInterval over ~60k sales
///     (typical for 50h on the dev corpus) is sub-100ms.
///
/// Older buckets remain immutable in the table — only the trailing window
/// gets recomputed. The ReplacingMergeTree engine handles the dedup on
/// merge.
#[instrument(skip(ch))]
pub async fn refresh_world_kpi_5min(ch: &ClickHouseClient) -> Result<u64, ClickHouseError> {
    let sql = r#"
        INSERT INTO world_kpi_5min
        SELECT
            world_id,
            toStartOfInterval(sold_date, INTERVAL 5 MINUTE) AS bucket,
            now() AS computed_at,
            toUInt32(count()) AS sale_count,
            sum(quantity) AS unit_volume,
            sum(total_gil) AS gil_volume,
            toUInt32(uniqExact(item_id)) AS unique_items,
            toUInt32(uniqExact(buying_character_id)) AS unique_buyers
        FROM sales FINAL
        WHERE sold_date > now() - INTERVAL 50 HOUR
        GROUP BY world_id, bucket
    "#;
    ch.timed_query(sql).execute().await?;

    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Count {
        n: u64,
    }
    let count: Count = ch
        .timed_query(
            "SELECT count() AS n FROM world_kpi_5min FINAL \
             WHERE bucket > now() - INTERVAL 50 HOUR",
        )
        .fetch_one()
        .await?;
    tracing::info!(buckets = count.n, "world_kpi_5min refresh done");
    Ok(count.n)
}

/// Refresh `sales_hourly` for the trailing 30 hours.
///
/// 30 hours covers the 24h sparkline plus a small buffer so the trailing
/// edge is always populated. We rebuild rather than upsert because the
/// most-recent hour is always still filling and ReplacingMergeTree merges
/// duplicates by `computed_at` anyway.
#[instrument(skip(ch))]
pub async fn refresh_sales_hourly(ch: &ClickHouseClient) -> Result<u64, ClickHouseError> {
    let sql = r#"
        INSERT INTO sales_hourly
        SELECT
            item_id, hq, world_id,
            toStartOfInterval(sold_date, INTERVAL 1 HOUR) AS bucket,
            now() AS computed_at,
            toUInt32(count()) AS sale_count,
            toUInt32(sum(quantity)) AS unit_volume,
            toUInt32(sum(total_gil) / greatest(sum(quantity), 1)) AS vwap,
            toUInt32(min(price_per_item)) AS min_price,
            toUInt32(max(price_per_item)) AS max_price
        FROM sales FINAL
        WHERE sold_date > now() - INTERVAL 30 HOUR
        GROUP BY item_id, hq, world_id, bucket
    "#;
    ch.timed_query(sql).execute().await?;

    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Count {
        n: u64,
    }
    let count: Count = ch
        .timed_query(
            "SELECT count() AS n FROM sales_hourly FINAL \
             WHERE bucket > now() - INTERVAL 30 HOUR",
        )
        .fetch_one()
        .await?;
    tracing::info!(rows = count.n, "sales_hourly refresh done");
    Ok(count.n)
}

/// Refresh the mergeable whole-market sale-stat snapshot for one supported
/// trailing window.
///
/// This is deliberately a scheduled raw-sales scan, not a request-time scan.
/// The cost is therefore fixed by the four refresh cadences rather than by
/// page traffic. The t-digest state remains mergeable across worlds, allowing
/// one small table to serve world, datacenter, and region selectors.
#[instrument(skip(ch))]
pub async fn refresh_sale_stats_window(
    ch: &ClickHouseClient,
    window_days: u16,
) -> Result<u64, ClickHouseError> {
    let sql = build_sale_stats_refresh_sql(window_days);
    ch.timed_query(&sql).execute().await?;

    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Count {
        n: u64,
    }
    let count: Count = ch
        .timed_query(
            "SELECT count() AS n FROM sale_stats_window FINAL \
             WHERE window_days = ?",
        )
        .bind(window_days)
        .fetch_one()
        .await?;
    tracing::info!(
        window_days,
        rows = count.n,
        "sale_stats_window refresh done"
    );
    Ok(count.n)
}

fn build_sale_stats_refresh_sql(window_days: u16) -> String {
    format!(
        r#"
        INSERT INTO sale_stats_window
        SELECT
            world_id,
            toUInt16({window_days}) AS window_days,
            item_id,
            hq,
            now() AS computed_at,
            toUInt32(min(price_per_item)) AS min_price,
            quantileTDigestState(0.5)(price_per_item) AS price_quantile,
            toUInt64(sum(toUInt64(price_per_item))) AS price_sum,
            toUInt64(count()) AS sale_count,
            toInt64(max(toUnixTimestamp(sold_date))) AS last_sold_unix,
            toUInt64(sum(quantity)) AS units_sold,
            toUInt64(sum(total_gil)) AS gil_volume
        FROM sales FINAL
        WHERE sold_date >= now() - INTERVAL {window_days} DAY
        GROUP BY item_id, hq, world_id
        {IN_ORDER}
        "#
    )
}

/// Refresh `listing_alive`: replay `listing_events` into the current alive
/// listing set for every `(world, item, hq)`.
///
/// A listing's identity is its Universalis `listing_id`, falling back to the
/// Postgres row id for rows recorded before the identity migration (an empty
/// `listing_id`); without the fallback every legacy listing would collapse
/// into one. Its state is the event with the greatest
/// `(event_time, pg_listing_id, kind)`. `event_time` has second resolution
/// and a reprice arrives as `removed` + `added` on one `listing_id` inside the
/// same second, so a tie goes to the higher Postgres row id (the re-added row
/// is the newer one) and, at an equal row id, to the larger `kind` — `removed`
/// is a row's final state, and `updated` carries a newer price than the
/// `added` it followed. A listing is alive when that last event is not
/// `removed`.
///
/// Only events from the seed onwards count: anything older may be an `added`
/// whose removal was never recorded. The seed's snapshot rows carry the time
/// the stream *started* while the marker is stamped when it ends, so the
/// cutoff is the snapshot's own time — a removal observed mid-stream must not
/// be dropped, or its listing stays alive forever. A database that has never
/// been seeded replays everything it has.
///
/// ## Build, then swap
///
/// Each refresh is a complete snapshot, so it is built in a fresh staging
/// table (`CREATE TABLE … AS listing_alive`) and swapped in with one atomic
/// `EXCHANGE TABLES`; the previous snapshot is then dropped whole. Readers
/// never see a half-written refresh, and a key that stops being emitted is
/// simply absent, with no need to carry the previous snapshot forward as zero
/// rows.
///
/// It also means old snapshots cannot pile up. Until December 2026 refreshes
/// appended to one `ReplacingMergeTree` and relied on background merges to
/// discard superseded rows. One damaged block in an October part made every
/// merge that included it fail, so for weeks the table carried a dozen
/// overlapping snapshots, every `FINAL` read merged them all, and the server
/// burned a core retrying the merge. Now any part, damaged or not, is gone
/// within one cadence.
///
/// Staging names are unique per call, so overlapping refreshes (the post-seed
/// refresh racing a scheduled one, or a lease handover) each swap in their own
/// complete snapshot and the last one wins. A staging table left behind by a
/// process that died mid-refresh is dropped by a later refresh.
///
/// One `INSERT ... SELECT`. Every alias differs from the columns it reads:
/// ClickHouse resolves a same-scope alias in preference to the column, so
/// reusing a column name nests aggregates at runtime (see
/// [`crate::queries::bulk_sale_stats`]).
#[instrument(skip(ch))]
pub async fn refresh_listing_alive(ch: &ClickHouseClient) -> Result<u64, ClickHouseError> {
    drop_abandoned_listing_alive_staging(ch).await;
    let staging = listing_alive_staging_name();
    ch.timed_query(&format!("CREATE TABLE {staging} AS listing_alive"))
        .execute()
        .await?;
    let swapped = async {
        ch.timed_query(&build_listing_alive_refresh_sql(&staging))
            .execute()
            .await?;
        ch.timed_query(&format!("EXCHANGE TABLES listing_alive AND {staging}"))
            .execute()
            .await?;
        Ok::<_, ClickHouseError>(())
    }
    .await;
    // `staging` now holds either the previous snapshot (after the swap) or a
    // partial one (after a failure). Neither is wanted. A failed drop leaves
    // it for the abandoned-staging sweep.
    if let Err(error) = ch
        .timed_query(&format!("DROP TABLE IF EXISTS {staging}"))
        .execute()
        .await
    {
        tracing::warn!(?error, %staging, "could not drop listing_alive staging table");
    }
    swapped?;
    ch.timed_query(&format!(
        "INSERT INTO {LISTING_ALIVE_REFRESH_MARKER_TABLE} (refreshed_at) VALUES (now())"
    ))
    .execute()
    .await?;

    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Count {
        n: u64,
    }
    let count: Count = ch
        .timed_query("SELECT count() AS n FROM listing_alive WHERE alive_count > 0")
        .fetch_one()
        .await?;
    tracing::info!(keys_with_stock = count.n, "listing_alive refresh done");
    Ok(count.n)
}

fn listing_alive_staging_name() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{LISTING_ALIVE_STAGING_PREFIX}{}_{}_{}",
        now.as_secs(),
        now.subsec_nanos(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

/// The creation time encoded in a staging table's name, if it is one.
fn listing_alive_staging_created_at(name: &str) -> Option<u64> {
    name.strip_prefix(LISTING_ALIVE_STAGING_PREFIX)?
        .split('_')
        .next()?
        .parse()
        .ok()
}

/// Drop staging tables whose refresh died more than an hour ago. Best effort:
/// a failure here must not stop the refresh itself.
async fn drop_abandoned_listing_alive_staging(ch: &ClickHouseClient) {
    #[derive(clickhouse::Row, serde::Deserialize)]
    struct Table {
        name: String,
    }
    let tables = match ch
        .timed_query(
            "SELECT name FROM system.tables \
             WHERE database = currentDatabase() AND startsWith(name, ?)",
        )
        .bind(LISTING_ALIVE_STAGING_PREFIX)
        .fetch_all::<Table>()
        .await
    {
        Ok(tables) => tables,
        Err(error) => {
            tracing::warn!(?error, "could not list listing_alive staging tables");
            return;
        }
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for table in tables {
        let Some(created) = listing_alive_staging_created_at(&table.name) else {
            continue;
        };
        if now.saturating_sub(created) < LISTING_ALIVE_STAGING_MAX_AGE_SECS {
            continue;
        }
        match ch
            .timed_query(&format!("DROP TABLE IF EXISTS {}", table.name))
            .execute()
            .await
        {
            Ok(()) => {
                tracing::info!(table = %table.name, "dropped abandoned listing_alive staging table")
            }
            Err(error) => {
                tracing::warn!(?error, table = %table.name, "could not drop abandoned listing_alive staging table")
            }
        }
    }
}

fn build_listing_alive_refresh_sql(target: &str) -> String {
    // Stream the identity replay in listing_events sort order. ClickHouse
    // can finalize a board (item_id, hq, world_id) as soon as the prefix
    // changes. A single tuple argMax also keeps the winning row together.
    // The outer aggregate still has millions of boards to merge. Spill it at
    // 1 GiB, leave headroom for merging, and bound read/insert buffers. These
    // settings apply only to this replay.
    format!(
        r#"
        INSERT INTO {target}
        SELECT
            world_id,
            item_id,
            hq,
            now() AS computed_at,
            toUInt32(countIf(is_alive)) AS alive_count,
            toUInt64(sumIf(last_quantity, is_alive)) AS alive_units,
            toUInt32(uniqExactIf(last_retainer_id, is_alive)) AS distinct_retainers,
            minIf(last_reviewed_at, is_alive) AS oldest_reviewed_at,
            quantileTDigestStateIf(0.5)(age_secs, is_alive) AS age_quantile,
            toUInt32(minIf(last_price, is_alive)) AS floor_alive
        FROM
        (
            SELECT
                world_id,
                item_id,
                hq,
                latest.1 != 'removed' AS is_alive,
                latest.2 AS last_quantity,
                latest.3 AS last_retainer_id,
                latest.4 AS last_reviewed_at,
                toUInt32(greatest(0, toInt64(now()) - toInt64(latest.4))) AS age_secs,
                latest.5 AS last_price
            FROM
            (
                SELECT
                    world_id,
                    item_id,
                    hq,
                    if(listing_id != '', listing_id, toString(pg_listing_id)) AS listing_key,
                    argMax((kind, quantity, retainer_id, reviewed_at, price_per_unit), ord) AS latest
                FROM
                (
                    SELECT
                        world_id, item_id, hq, listing_id, pg_listing_id, kind,
                        quantity, retainer_id, reviewed_at, price_per_unit,
                        (event_time, pg_listing_id, kind) AS ord
                    FROM listing_events
                    WHERE event_time >= (
                        SELECT if(count() > 0, min(event_time),
                                  (SELECT max(seeded_at) FROM {LISTING_EVENTS_SEED_MARKER_TABLE}))
                        FROM listing_events
                        WHERE source = 'snapshot'
                    )
                )
                GROUP BY item_id, hq, world_id, listing_key
            )
        )
        GROUP BY world_id, item_id, hq
        SETTINGS
            optimize_aggregation_in_order = 1,
            aggregation_in_order_max_block_bytes = 4194304,
            max_threads = 6,
            max_insert_threads = 1,
            max_block_size = 16384,
            max_bytes_before_external_group_by = 1073741824,
            aggregation_memory_efficient_merge_threads = 2,
            min_insert_block_size_rows = 262144,
            min_insert_block_size_bytes = 67108864
        "#
    )
}

use ultros_api_types::market_heat::market_heat_category;

/// Refresh `item_category_map` from xiv-gen.
///
/// Map each item to its Market Heat band (1=Weapons, 2=Tools, 3=Armor,
/// 4=Items, 5=Housing).
/// Items with category=0 (uncategorized) are skipped — they'd just add
/// noise to the heat band.
///
/// Idempotent and runs once at startup; static-per-patch data.
pub async fn refresh_item_category_map(ch: &ClickHouseClient) -> Result<u64, ClickHouseError> {
    let data = xiv_gen_db::data_for(xiv_gen::Language::En);

    #[derive(serde::Serialize, clickhouse::Row)]
    struct MapRow {
        item_id: i32,
        category_id: u8,
    }

    let mut insert = ch.client().insert::<MapRow>("item_category_map").await?;
    let mut n: u64 = 0;
    for (item_id, item) in &data.items {
        if item.item_search_category == 0 {
            continue;
        }
        let category = data
            .item_search_categorys
            .get(&xiv_gen::ItemSearchCategoryId(item.item_search_category))
            .and_then(|c| market_heat_category(c.category, c.key_id.0));
        let Some(category) = category else { continue };
        insert
            .write(&MapRow {
                item_id: item_id.0,
                category_id: category,
            })
            .await?;
        n += 1;
    }
    insert.end().await?;
    tracing::info!(rows = n, "item_category_map refreshed from xiv-gen");
    Ok(n)
}

/// Refresh `item_vendor_price` from xiv-gen.
///
/// xiv-gen ships with the game's Item table baked in; `Item.PriceMid` is
/// the in-game NPC vendor sell price. We pull every item with
/// `price_mid > 0` and stream them into the lookup table.
///
/// Idempotent and cheap (~thousands of rows, one bulk insert). Runs once
/// on web-server startup before the first rollup refresh; doesn't need to
/// run on a schedule because the data only changes when the game patches.
pub async fn refresh_vendor_prices(ch: &ClickHouseClient) -> Result<u64, ClickHouseError> {
    let data = xiv_gen_db::data_for(xiv_gen::Language::En);
    #[derive(serde::Serialize, clickhouse::Row)]
    struct VendorRow {
        item_id: i32,
        vendor_price: u32,
    }

    let mut insert = ch.client().insert::<VendorRow>("item_vendor_price").await?;
    let mut n: u64 = 0;
    for (item_id, item) in &data.items {
        if item.price_mid == 0 {
            continue;
        }
        insert
            .write(&VendorRow {
                item_id: item_id.0,
                vendor_price: item.price_mid,
            })
            .await?;
        n += 1;
    }
    insert.end().await?;
    tracing::info!(rows = n, "item_vendor_price refreshed from xiv-gen");
    Ok(n)
}

/// Refresh all standard windows once, then quality scores. Used by tests and
/// by the initial-seed run on every scheduler start.
///
/// One failing refresh no longer cancels the rest: each is attempted (with
/// [`retrying_corruption`]), failures are logged, and the first is returned
/// once everything has had its turn. Before, a single checksum failure in the
/// 90-day window skipped quality scores, KPIs, the hourly series and
/// `listing_alive` until their own ticks came round.
pub async fn refresh_all(
    ch: &ClickHouseClient,
    with_listing_alive: bool,
) -> Result<(), ClickHouseError> {
    // Vendor prices first — the window refresh's noise filter references
    // them. Skipping or failing this leaves the table empty, in which case
    // the LEFT JOIN inside build_refresh_sql makes the vendor-anchored
    // rule a no-op for every item.
    if let Err(e) = refresh_vendor_prices(ch).await {
        tracing::warn!(error = ?e, "vendor-price refresh failed; rollups will skip the vendor-anchored rule");
    }
    if let Err(e) = refresh_item_category_map(ch).await {
        tracing::warn!(error = ?e, "category map refresh failed; Market Heat will show no data");
    }
    let mut first_error = None;
    for w in [1u16, 7, 30, 90] {
        if let Err(e) = retrying_corruption("item_stats_window", || refresh_window(ch, w)).await {
            tracing::warn!(error = ?e, window_days = w, "rollup window refresh failed");
            first_error.get_or_insert(e);
        }
        if let Err(e) =
            retrying_corruption("sale_stats_window", || refresh_sale_stats_window(ch, w)).await
        {
            tracing::warn!(error = ?e, window_days = w, "sale-stats window refresh failed");
            first_error.get_or_insert(e);
        }
    }
    if let Err(e) = retrying_corruption("item_quality_score", || refresh_quality_scores(ch)).await {
        tracing::warn!(error = ?e, "quality score refresh failed");
        first_error.get_or_insert(e);
    }
    if let Err(e) = retrying_corruption("world_kpi_5min", || refresh_world_kpi_5min(ch)).await {
        tracing::warn!(error = ?e, "world_kpi_5min refresh failed");
    }
    if let Err(e) = retrying_corruption("sales_hourly", || refresh_sales_hourly(ch)).await {
        tracing::warn!(error = ?e, "sales_hourly refresh failed");
    }
    if with_listing_alive {
        refresh_listing_alive_if_seeded(ch).await;
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Run [`refresh_listing_alive`] only once `_listing_events_seed` exists so a
/// scheduled refresh racing an in-flight seed stream cannot materialize a
/// partial `listing_alive` snapshot.
async fn refresh_listing_alive_if_seeded(ch: &ClickHouseClient) {
    match crate::listing_seed::already_seeded(ch).await {
        Ok(true) => {
            if let Err(e) = retrying_corruption("listing_alive", || refresh_listing_alive(ch)).await
            {
                tracing::warn!(error = ?e, "listing_alive refresh failed");
            }
        }
        Ok(false) => {
            tracing::info!(
                "skipping listing_alive refresh while initial listing_events seed is pending"
            );
        }
        Err(e) => {
            tracing::warn!(error = ?e, "could not check listing_events seed marker before listing_alive refresh");
        }
    }
}

// Convenience re-export so callers can pass &Client directly if they have
// one (e.g. in tests that already hold a clickhouse::Client).
pub async fn refresh_window_with(client: &Client, window_days: u16) -> Result<(), ClickHouseError> {
    let sql = build_refresh_sql(window_days);
    client.query(&sql).execute().await?;
    Ok(())
}

/// Run the background scheduler that keeps `item_stats_window`,
/// `sale_stats_window`, and `item_quality_score` fresh on independent cadences:
///
/// - 1-day window:  every 15 minutes (cheap, drives the hottest dashboards)
/// - 7-day window:  every 60 minutes
/// - 30-day window: every 6 hours
/// - 90-day window: every 6 hours
/// - Quality score: every 60 minutes (depends on the 30d window)
/// - `listing_alive`: every 15 minutes (a listing-event replay, independent
///   of the sale windows)
/// - [`crate::integrity`] check: every 5 minutes, starting right after the
///   seed pass. Server-wide, so it belongs to the single leader too.
///
/// Every refresh gets one retry when ClickHouse rejects a block as corrupted
/// (see [`retrying_corruption`]).
///
/// All four window refreshers share a single tokio task with a `select!`
/// over named intervals, so there's no resource contention between cadences
/// and one stuck refresh can't block the others.
///
/// Does an immediate seed-refresh of all windows before entering the schedule
/// loop. The caller must ensure only one process runs this future at a time;
/// the web binary holds a Postgres advisory lock for its lifetime so adding
/// replicas cannot multiply the raw-sales scans.
///
/// Shutdown does not wait for a refresh. One can outlast the whole shutdown
/// budget, and every refresh is made to be run again by the next process.
///
/// Leave out `with_listing_alive` once the native store answers for the current
/// board. Replaying every listing event is by far the most expensive refresh.
pub async fn run_scheduler(
    ch: ClickHouseClient,
    with_listing_alive: bool,
    token: tokio_util::sync::CancellationToken,
) {
    token
        .run_until_cancelled(schedule(ch, with_listing_alive))
        .await;
    tracing::info!("rollup scheduler exiting");
}

async fn schedule(ch: ClickHouseClient, with_listing_alive: bool) {
    // Seed: do one pass of everything before entering the schedule. If this
    // fails (e.g. CH unreachable), log and continue — scheduled ticks retry.
    if let Err(e) = refresh_all(&ch, with_listing_alive).await {
        tracing::warn!(error = ?e, "initial rollup seed failed");
    } else {
        tracing::info!("initial rollup seed complete");
    }

    let mut tick_1d =
        tokio::time::interval(std::time::Duration::from_secs(SALE_STATS_1D_REFRESH_SECS));
    let mut tick_7d =
        tokio::time::interval(std::time::Duration::from_secs(SALE_STATS_7D_REFRESH_SECS));
    let mut tick_30d_90d =
        tokio::time::interval(std::time::Duration::from_secs(SALE_STATS_LONG_REFRESH_SECS));
    let mut tick_quality = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
    let mut tick_kpi = tokio::time::interval(std::time::Duration::from_secs(5 * 60));
    // sales_hourly drives the home-page sparklines + Market Movers, so
    // it wants to be reasonably fresh. 15 min is the same cadence as the
    // 1-day rollup window and stays well ahead of the 60s browser cache
    // on the consuming endpoint.
    let mut tick_hourly = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
    // listing_alive feeds "how long has this sat on the board"; 15 min keeps
    // it inside the consuming endpoint's 5 min fresh / 30 min stale window
    // without a second full replay of listing_events per cadence.
    let mut tick_listing_alive =
        tokio::time::interval(std::time::Duration::from_secs(LISTING_ALIVE_REFRESH_SECS));
    // Not burned below: the first check runs as soon as the seed pass is done.
    let mut tick_integrity =
        tokio::time::interval(std::time::Duration::from_secs(INTEGRITY_CHECK_SECS));
    let mut integrity = IntegrityMonitor::new();

    // All intervals fire immediately on first .tick() — burn those since
    // we already seeded above.
    tick_1d.tick().await;
    tick_7d.tick().await;
    tick_30d_90d.tick().await;
    tick_quality.tick().await;
    tick_kpi.tick().await;
    tick_hourly.tick().await;
    tick_listing_alive.tick().await;

    // If we miss a deadline (e.g. CH was slow), delay the next tick rather
    // than firing back-to-back catch-up ticks.
    tick_1d.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_7d.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_30d_90d.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_quality.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_kpi.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_hourly.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_listing_alive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick_integrity.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
                biased;
                _ = tick_1d.tick() => {
                    if let Err(e) = retrying_corruption("item_stats_window", || refresh_window(&ch, 1)).await {
                        tracing::warn!(error = ?e, "1d rollup refresh failed");
                    }
                    if let Err(e) = retrying_corruption("sale_stats_window", || refresh_sale_stats_window(&ch, 1)).await {
                        tracing::warn!(error = ?e, "1d sale-stats refresh failed");
                    }
                }
                _ = tick_7d.tick() => {
                    if let Err(e) = retrying_corruption("item_stats_window", || refresh_window(&ch, 7)).await {
                        tracing::warn!(error = ?e, "7d rollup refresh failed");
                    }
                    if let Err(e) = retrying_corruption("sale_stats_window", || refresh_sale_stats_window(&ch, 7)).await {
                        tracing::warn!(error = ?e, "7d sale-stats refresh failed");
                    }
                }
                _ = tick_30d_90d.tick() => {
                    if let Err(e) = retrying_corruption("item_stats_window", || refresh_window(&ch, 30)).await {
                        tracing::warn!(error = ?e, "30d rollup refresh failed");
                    }
                    if let Err(e) = retrying_corruption("sale_stats_window", || refresh_sale_stats_window(&ch, 30)).await {
                        tracing::warn!(error = ?e, "30d sale-stats refresh failed");
                    }
                    if let Err(e) = retrying_corruption("item_stats_window", || refresh_window(&ch, 90)).await {
                        tracing::warn!(error = ?e, "90d rollup refresh failed");
                    }
                    if let Err(e) = retrying_corruption("sale_stats_window", || refresh_sale_stats_window(&ch, 90)).await {
                        tracing::warn!(error = ?e, "90d sale-stats refresh failed");
                    }
                }
                _ = tick_quality.tick() => {
                    if let Err(e) = retrying_corruption("item_quality_score", || refresh_quality_scores(&ch)).await {
                        tracing::warn!(error = ?e, "quality score refresh failed");
                    }
                }
                _ = tick_kpi.tick() => {
                    if let Err(e) = retrying_corruption("world_kpi_5min", || refresh_world_kpi_5min(&ch)).await {
                        tracing::warn!(error = ?e, "world_kpi_5min refresh failed");
                    }
                }
                _ = tick_hourly.tick() => {
                    if let Err(e) = retrying_corruption("sales_hourly", || refresh_sales_hourly(&ch)).await {
                        tracing::warn!(error = ?e, "sales_hourly refresh failed");
                    }
                }
                _ = tick_listing_alive.tick(), if with_listing_alive => {
                    refresh_listing_alive_if_seeded(&ch).await;
                }
                _ = tick_integrity.tick() => {
                    crate::integrity::check(&ch, &mut integrity).await;
                }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_does_not_wait_for_a_refresh() {
        // Accepts a query and never answers it.
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let ch = ClickHouseClient::from_client(Client::default().with_url(url));
        let token = tokio_util::sync::CancellationToken::new();
        let scheduler = tokio::spawn(run_scheduler(ch, true, token.clone()));
        let _query = server.accept().await.unwrap();
        token.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(5), scheduler)
            .await
            .expect("the scheduler waited for its query")
            .unwrap();
    }

    #[test]
    fn market_heat_groups_match_the_shipped_catalog() {
        let game = xiv_gen_db::data_for(xiv_gen::Language::En);
        let groups = &game.item_search_categorys;
        let at = |id| {
            let row = groups
                .get(&xiv_gen::ItemSearchCategoryId(id))
                .expect("known category");
            market_heat_category(row.category, row.key_id.0)
        };
        for id in [9, 10, 11, 77, 83, 92] {
            assert_eq!(at(id), Some(1));
        }
        for id in 19..=30 {
            let row = groups
                .get(&xiv_gen::ItemSearchCategoryId(id))
                .expect("known category");
            assert!(
                row.name.ends_with("Tools") || row.name == "Fishing Tackle",
                "Review tool group for {id}"
            );
            assert_eq!(at(id), Some(2));
        }
        for id in [17, 31, 42] {
            assert_eq!(at(id), Some(3));
        }
        for id in [43, 48, 57, 80] {
            assert_eq!(at(id), Some(4));
        }
        for id in [56, 65, 82] {
            assert_eq!(at(id), Some(5));
        }
        assert_eq!(market_heat_category(0, 0), None);
    }

    /// ClickHouse expands a CTE wherever it is used. A second use of any step
    /// would read the window again and multiply the refresh's memory.
    #[test]
    fn window_refresh_reads_sales_once() {
        let sql = build_refresh_sql(90);
        assert!(sql.contains("INTERVAL 90 DAY"));
        assert!(sql.contains("toUInt16(90) AS window_days"));
        assert!(sql.contains("GROUP BY item_id, hq, world_id\n"));
        assert!(sql.contains("optimize_aggregation_in_order = 1"));
        for source in [
            "sales", "markets", "suspects", "spreads", "verdicts", "clean", "totals",
        ] {
            let uses = sql
                .split_whitespace()
                .zip(sql.split_whitespace().skip(1))
                .filter(|(keyword, name)| ["FROM", "JOIN"].contains(keyword) && *name == source)
                .count();
            assert_eq!(uses, 1, "{source}");
        }
    }

    #[test]
    fn sale_stats_refresh_is_scope_first_and_window_bounded() {
        let sql = build_sale_stats_refresh_sql(7);
        assert!(sql.contains("INTERVAL 7 DAY"));
        assert!(sql.contains("GROUP BY item_id, hq, world_id\n"));
        assert!(sql.contains("optimize_aggregation_in_order = 1"));
        assert!(sql.contains("quantileTDigestState(0.5)(price_per_item)"));
        assert!(sql.contains("toUInt16(7) AS window_days"));
    }

    /// The shape the smoke test then proves against a server: scope-first
    /// key, the seed cutoff read from the snapshot rows with the marker as
    /// fallback, the legacy identity fallback, the deterministic tie-break,
    /// and a mergeable age state rather than a finalized median.
    #[test]
    fn listing_alive_refresh_replays_from_the_seed_with_a_deterministic_tie_break() {
        let sql = build_listing_alive_refresh_sql("listing_alive_staging_1_2_3");
        assert!(sql.contains("INSERT INTO listing_alive_staging_1_2_3\n"));
        // A fresh table per refresh: nothing is read back from the live one.
        assert!(!sql.contains("FROM listing_alive"));
        assert!(sql.contains("GROUP BY world_id, item_id, hq\n"));
        assert!(sql.contains("WHERE source = 'snapshot'"));
        assert!(sql.contains("SELECT max(seeded_at) FROM _listing_events_seed"));
        assert!(
            sql.contains(
                "if(listing_id != '', listing_id, toString(pg_listing_id)) AS listing_key"
            )
        );
        assert!(sql.contains("(event_time, pg_listing_id, kind) AS ord"));
        assert!(sql.contains(
            "argMax((kind, quantity, retainer_id, reviewed_at, price_per_unit), ord) AS latest"
        ));
        assert!(sql.contains("latest.1 != 'removed' AS is_alive"));
        assert!(sql.contains("GROUP BY item_id, hq, world_id, listing_key"));
        assert!(sql.contains("optimize_aggregation_in_order = 1"));
        assert!(sql.contains("max_bytes_before_external_group_by = 1073741824"));
        assert!(!sql.contains("max_memory_usage"));
        assert!(sql.contains("quantileTDigestStateIf(0.5)(age_secs, is_alive) AS age_quantile"));
        // `-StateIf`, never `-IfState`: the latter's state type is
        // `quantileTDigestIf`, which the column would refuse.
        assert!(!sql.contains("IfState"));
    }

    #[test]
    fn staging_names_are_unique_and_carry_their_age() {
        let a = listing_alive_staging_name();
        let b = listing_alive_staging_name();
        assert_ne!(a, b);
        assert!(a.starts_with(LISTING_ALIVE_STAGING_PREFIX));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let created = listing_alive_staging_created_at(&a).expect("parses");
        assert!(now.abs_diff(created) <= 1);
        assert_eq!(
            listing_alive_staging_created_at("listing_alive_staging_1797400000_5_0"),
            Some(1_797_400_000)
        );
        assert_eq!(listing_alive_staging_created_at("listing_alive"), None);
        assert_eq!(
            listing_alive_staging_created_at("listing_alive_staging_x_1_2"),
            None
        );
    }

    #[tokio::test(start_paused = true)]
    async fn corruption_is_retried_once_and_nothing_else_is() {
        use std::sync::atomic::AtomicUsize;

        fn server_error(text: &str) -> ClickHouseError {
            ClickHouseError::Client(clickhouse::error::Error::BadResponse(text.into()))
        }
        let checksum = "Code: 40. DB::Exception: Checksum doesn't match: corrupted data";

        // A one-off flip: the retry succeeds.
        let calls = AtomicUsize::new(0);
        let result = retrying_corruption("t", || async {
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Err(server_error(checksum)),
                _ => Ok(7),
            }
        })
        .await;
        assert_eq!(result.unwrap(), 7);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // A damaged part: both attempts fail, and the error comes back.
        let calls = AtomicUsize::new(0);
        let result: Result<(), _> = retrying_corruption("t", || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(server_error(checksum))
        })
        .await;
        assert_eq!(result.unwrap_err().kind(), ClickHouseErrorKind::Corruption);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Anything else is not retried here.
        let calls = AtomicUsize::new(0);
        let result: Result<(), _> = retrying_corruption("t", || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(server_error(
                "Code: 241. DB::Exception: memory limit exceeded",
            ))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
