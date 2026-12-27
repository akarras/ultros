//! Windowed observations. No receipt is invented for backfill or historical sales.
use crate::{
    ClickHouseClient, ClickHouseError, floor_history,
    rows::{ListingEventKind, ListingEventRow, ListingEventSource, SaleReceiptRow},
};
use clickhouse::Row;
use futures::{StreamExt, TryStreamExt};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use ultros_api_types::listing_stats::{HistoryCoverage, ListingWindowStats, MatchedSalesStats};

pub const WINDOWS: [u16; 4] = [1, 7, 30, 90];
const MATCH_SECS: i64 = 300;
pub(crate) const LIMITS: &str = " SETTINGS max_execution_time=10, max_result_rows=2000000, result_overflow_mode='throw', max_memory_usage=536870912";

pub fn coverage(times: impl Iterator<Item = i64>, from: i64, to: i64) -> HistoryCoverage {
    let mut result = HistoryCoverage::default();
    for time in times.filter(|t| *t < to) {
        result.first_observed_unix = Some(result.first_observed_unix.map_or(time, |v| v.min(time)));
        result.last_observed_unix = Some(result.last_observed_unix.map_or(time, |v| v.max(time)));
    }
    if let (Some(first), Some(last)) = (result.first_observed_unix, result.last_observed_unix) {
        result.observed_span_secs = (last - first.max(from)).max(0) as u64;
    }
    result
}

/// Discover item keys, then retain all worlds for each bounded item batch.
/// No per-world medians or floor extrema are merged: each item is reduced once
/// with its complete scope and matching context. Any failed batch fails the load.
pub async fn window(
    ch: &ClickHouseClient,
    worlds: &[i32],
    days: u16,
    to: i64,
) -> Result<BTreeMap<(i32, bool), ListingWindowStats>, ClickHouseError> {
    if !WINDOWS.contains(&days) || to < i64::from(days) * 86400 + 600 || to > i64::from(u32::MAX) {
        return Err(ClickHouseError::Backfill("invalid listing window".into()));
    }
    if worlds.is_empty() {
        return Ok(BTreeMap::new());
    }
    let from = to - i64::from(days) * 86400;
    let world_sql = worlds
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // No FINAL on `sales`: it merges every part of the window in memory and a
    // 90-day window went over the cap. The counts only size batches, so a sale
    // stored twice costs nothing, and `item_id` is in the sorting key, so the
    // items found are the same. `add_missing_receipts` does the exact count.
    let items = ch.client().query(&format!("/* listing_history_items */ SELECT item_id,sum(event_rows) AS events,sum(receipt_rows) AS receipts,sum(floor_rows) AS floors,sum(sale_rows) AS sales FROM (
        SELECT item_id,count() AS event_rows,toUInt64(0) AS receipt_rows,toUInt64(0) AS floor_rows,toUInt64(0) AS sale_rows FROM listing_events WHERE world_id IN ({world_sql}) AND event_time >= toDateTime({}) AND event_time < toDateTime({to}) GROUP BY item_id
        UNION ALL
        SELECT item_id,toUInt64(0),count(),toUInt64(0),toUInt64(0) FROM sale_receipts WHERE world_id IN ({world_sql}) AND received_at >= toDateTime({}) AND received_at < toDateTime({to}) GROUP BY item_id
        UNION ALL
        SELECT item_id,toUInt64(0),toUInt64(0),countIf(event_time > toDateTime({from})),toUInt64(0) FROM floor_changes WHERE world_id IN ({world_sql}) AND event_time < toDateTime({to}) GROUP BY item_id
        UNION ALL
        SELECT item_id,toUInt64(0),toUInt64(0),toUInt64(0),count() FROM sales WHERE world_id IN ({world_sql}) AND sold_date >= toDateTime({from}) AND sold_date < toDateTime({to}) GROUP BY item_id
        ) GROUP BY item_id ORDER BY item_id{LIMITS}", from-600, from-600))
        .fetch_all::<ItemCounts>().await?;
    if items.len() > 100_000 {
        return Err(ClickHouseError::Backfill(
            "listing snapshot item limit exceeded".into(),
        ));
    }
    let batches = item_batches(items, worlds.len());
    // Two in-flight batches overlap SQL with local reduction without spawning
    // detached work. Dropping this stream cancels both on the cache deadline.
    let mut pending = futures::stream::iter(batches)
        .map(|items| async move { window_items(ch, worlds, days, to, &items).await })
        .buffer_unordered(2);
    let mut output = BTreeMap::new();
    while let Some(batch) = pending.try_next().await? {
        output.extend(batch);
    }
    set_undercut_rates(&mut output, from, to);
    Ok(output)
}

/// A key the scope knows about (a sale, a reprice) without any listing
/// observation of its own: the floor is unknown for the whole window.
fn empty_window(days: u16, from: i64, to: i64) -> ListingWindowStats {
    ListingWindowStats {
        window_days: days,
        from,
        to,
        floor_unknown_secs: (to - from) as u64,
        matches: MatchedSalesStats {
            settled_through_unix: to - 601,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// `undercuts` per day of scope-wide listing coverage. One denominator for
/// every key: an item's own span measures its activity, not ingestion
/// coverage (two undercuts three hours apart would read as 16/day), and a
/// 30/90-day window that history has not filled yet needs the real span.
/// Observations before `from` come from the reducer's `from - 600` read and
/// do not count; the span is floored to one day and capped at the window.
pub fn set_undercut_rates(
    output: &mut BTreeMap<(i32, bool), ListingWindowStats>,
    from: i64,
    to: i64,
) {
    let mut first: Option<i64> = None;
    let mut last: Option<i64> = None;
    for stats in output.values() {
        if let Some(f) = stats.listing_coverage.first_observed_unix {
            first = Some(first.map_or(f, |v| v.min(f)));
        }
        if let Some(l) = stats.listing_coverage.last_observed_unix {
            last = Some(last.map_or(l, |v| v.max(l)));
        }
    }
    let (Some(first), Some(last)) = (first, last) else {
        return;
    };
    let span = (last - first.max(from)).clamp(86400, (to - from).max(86400));
    let days = span as f64 / 86400.0;
    for stats in output.values_mut() {
        stats.undercuts_per_day = Some(stats.undercuts as f64 / days);
    }
}

/// Every same-listing price drop in `[from, to)`, one row per event, paired
/// in ClickHouse so no listing id string reaches Rust. Shared by the grid's
/// undercut columns and the item page's pressure pane so they cannot drift.
/// `DISTINCT` mirrors the events read: a retried writer batch stores every
/// row twice. The first row of a partition has no predecessor; `lagInFrame`
/// yields the type default (0) and the `prev_removed = 1` test rejects it.
/// `event_time` has only second resolution and a remove-then-add reprice
/// commonly arrives as two websocket messages within the same second, so the
/// window orders by `event_time, kind = 'added'` to break same-second ties
/// with `removed` first — without it, ties are undefined and a pair can
/// silently sort `added` before `removed` and get dropped. For a pair,
/// `retainer_id` is the `added` row's (the retainer that cut).
pub(crate) fn reprice_events_sql(item_sql: &str, world_sql: &str, from: i64, to: i64) -> String {
    format!(
        "SELECT item_id, hq, world_id, event_time, retainer_id, prev_price, price_per_unit
        FROM (SELECT DISTINCT item_id, hq, world_id, listing_id, retainer_id, event_time, price_per_unit, prev_price FROM listing_events
              WHERE kind = 'updated' AND source != 'snapshot' AND item_id IN ({item_sql}) AND world_id IN ({world_sql})
                AND event_time >= toDateTime({from}) AND event_time < toDateTime({to}))
        WHERE prev_price > price_per_unit
        UNION ALL
        SELECT item_id, hq, world_id, event_time, retainer_id, prev_price, price_per_unit
        FROM (SELECT item_id, hq, world_id, kind, event_time, retainer_id, price_per_unit,
                     lagInFrame(kind = 'removed') OVER w AS prev_removed,
                     lagInFrame(price_per_unit) OVER w AS prev_price,
                     lagInFrame(event_time) OVER w AS prev_time
              FROM (SELECT DISTINCT item_id, hq, world_id, listing_id, retainer_id, kind, event_time, price_per_unit FROM listing_events
                    WHERE kind IN ('removed', 'added') AND source != 'snapshot' AND listing_id != ''
                      AND item_id IN ({item_sql}) AND world_id IN ({world_sql})
                      AND event_time >= toDateTime({}) AND event_time < toDateTime({to}))
              WINDOW w AS (PARTITION BY item_id, hq, world_id, listing_id ORDER BY event_time, kind = 'added' ROWS BETWEEN 1 PRECEDING AND CURRENT ROW))
        WHERE kind = 'added' AND prev_removed = 1 AND event_time >= toDateTime({from})
          AND dateDiff('second', prev_time, event_time) <= 600 AND prev_price > price_per_unit",
        from - 600
    )
}

fn reprice_sql(item_sql: &str, world_sql: &str, from: i64, to: i64) -> String {
    format!(
        "SELECT item_id, hq, count() AS undercuts,
        quantileExact(0.5)((prev_price - price_per_unit) / prev_price) AS undercut_median,
        sumForEach(arrayMap(h -> toUInt64(h = {UTC_HOUR}), range(24))) AS undercut_hours
        FROM ({}) GROUP BY item_id, hq{LIMITS}",
        reprice_events_sql(item_sql, world_sql, from, to)
    )
}

/// UTC hour of day of `event_time`, independent of the server's zone.
const UTC_HOUR: &str = "intDiv(toUnixTimestamp(event_time) % 86400, 3600)";

#[derive(Row, Deserialize)]
struct RepriceRow {
    item_id: i32,
    hq: u8,
    undercuts: u64,
    undercut_median: f64,
    undercut_hours: Vec<u64>,
}

/// Every listing first seen in `[from, to)`, one row per listing: an `added`
/// event that is not the add half of a remove-then-add reprice (the same
/// pairing as [`reprice_events_sql`], keyed on listing identity with the
/// legacy `pg_listing_id` fallback). `seen` is the earlier of our
/// observation and the uploader's review time, which Dalamud stamps with the
/// moment its client read the board.
fn new_listings_sql(item_sql: &str, world_sql: &str, from: i64, to: i64) -> String {
    format!(
        "SELECT item_id, hq, world_id,
            if(toInt64(reviewed_at) > 0, least(toInt64(event_time), toInt64(reviewed_at)), toInt64(event_time)) AS seen
        FROM (SELECT item_id, hq, world_id, kind, event_time, reviewed_at,
                     lagInFrame(kind = 'removed') OVER w AS prev_removed,
                     lagInFrame(event_time) OVER w AS prev_time
              FROM (SELECT DISTINCT item_id, hq, world_id, listing_id, pg_listing_id, kind, event_time, reviewed_at FROM listing_events
                    WHERE kind IN ('removed', 'added') AND source != 'snapshot'
                      AND item_id IN ({item_sql}) AND world_id IN ({world_sql})
                      AND event_time >= toDateTime({}) AND event_time < toDateTime({to}))
              WINDOW w AS (PARTITION BY item_id, hq, world_id, if(listing_id != '', listing_id, toString(pg_listing_id))
                           ORDER BY event_time, kind = 'added' ROWS BETWEEN 1 PRECEDING AND CURRENT ROW))
        WHERE kind = 'added' AND event_time >= toDateTime({from})
          AND NOT (prev_removed = 1 AND dateDiff('second', prev_time, event_time) <= 600){LIMITS}",
        from - 600
    )
}

#[derive(Row, Deserialize, Debug, Clone, Copy, PartialEq)]
struct NewListing {
    item_id: i32,
    hq: u8,
    world_id: i32,
    seen: i64,
}

/// A new listing is pinned when its board was observed at most this long
/// before it was first seen.
const PIN_SECS: i64 = 3600;
/// Rows of the listing's own upload batch land within a few seconds of it;
/// they are not an earlier look at the board.
const SAME_UPLOAD_SECS: i64 = 5;

#[derive(Debug, Default, PartialEq)]
struct NewListingHours {
    total: u64,
    pinned: u64,
    hours: [u32; 24],
}

fn utc_hour(unix: i64) -> usize {
    (unix.rem_euclid(86_400) / 3_600) as usize
}

/// Bins each new listing by the UTC hour it was first seen and counts how
/// many are pinned. `observed` holds every event time per `(item, world)`,
/// either quality, sorted ascending.
fn bin_new_listings(
    listings: &[NewListing],
    observed: &HashMap<(i32, i32), Vec<i64>>,
) -> BTreeMap<(i32, bool), NewListingHours> {
    let mut out: BTreeMap<(i32, bool), NewListingHours> = BTreeMap::new();
    for listing in listings {
        let before = listing.seen - SAME_UPLOAD_SECS;
        let pinned = observed
            .get(&(listing.item_id, listing.world_id))
            .and_then(|times| {
                let earlier = times.partition_point(|t| *t < before);
                earlier.checked_sub(1).map(|i| times[i])
            })
            .is_some_and(|prev| listing.seen - prev <= PIN_SECS);
        let entry = out.entry((listing.item_id, listing.hq != 0)).or_default();
        entry.total += 1;
        entry.pinned += u64::from(pinned);
        entry.hours[utc_hour(listing.seen)] += 1;
    }
    out
}

// Reconcile authoritative sales in the SAME bounded item batches as the
// observation read, including sales-only keys. A whole-scope FINAL/NOT IN read
// exceeded the query memory cap even with only a few days of live history.
async fn add_missing_receipts(
    ch: &ClickHouseClient,
    output: &mut BTreeMap<(i32, bool), ListingWindowStats>,
    world_sql: &str,
    item_sql: &str,
    days: u16,
    from: i64,
    to: i64,
) -> Result<(), ClickHouseError> {
    #[derive(Row, Deserialize)]
    struct Missing {
        item_id: i32,
        hq: u8,
        n: u64,
    }
    let missing = ch.client().query(&format!("SELECT item_id, hq, count() AS n FROM sales FINAL
        WHERE item_id IN ({item_sql}) AND world_id IN ({world_sql}) AND sold_date >= toDateTime({from}) AND sold_date < toDateTime({to})
        AND pg_id NOT IN (SELECT pg_id FROM sale_receipts WHERE item_id IN ({item_sql}) AND world_id IN ({world_sql}) AND sold_at >= toDateTime({from}) AND sold_at < toDateTime({to}) AND received_at < toDateTime({to}))
        GROUP BY item_id, hq{LIMITS}")).fetch_all::<Missing>().await?;
    for row in missing {
        output
            .entry((row.item_id, row.hq != 0))
            .or_insert_with(|| empty_window(days, from, to))
            .matches
            .sales_without_receipt = row.n;
    }
    Ok(())
}

#[derive(Row, Deserialize)]
struct ItemCounts {
    item_id: i32,
    events: u64,
    receipts: u64,
    floors: u64,
    sales: u64,
}

fn item_batches(items: Vec<ItemCounts>, worlds: usize) -> Vec<Vec<i32>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut rows: u64 = 0;
    for item in items {
        // A floor query also returns at most one pre-window baseline per world
        // and quality. Counts only plan batches; actual SQL limits still throw.
        let size = item
            .events
            .max(item.receipts)
            .max(item.sales)
            .max(item.floors.saturating_add(worlds as u64 * 2));
        if !batch.is_empty() && (batch.len() == 128 || rows.saturating_add(size) > 500_000) {
            batches.push(std::mem::take(&mut batch));
            rows = 0;
        }
        batch.push(item.item_id);
        rows = rows.saturating_add(size);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

async fn window_items(
    ch: &ClickHouseClient,
    worlds: &[i32],
    days: u16,
    to: i64,
    items: &[i32],
) -> Result<BTreeMap<(i32, bool), ListingWindowStats>, ClickHouseError> {
    let from = to - i64::from(days) * 86400;
    let world_sql = worlds
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let item_sql = items
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Ambiguous insert acknowledgements can make the writer retry a complete
    // batch. Deduplicate stored observations before the compact projection:
    // distinct listing identities can otherwise share every WindowEvent field.
    let events = ch.client().query(&format!("SELECT ?fields FROM (SELECT DISTINCT * FROM listing_events WHERE item_id IN ({item_sql}) AND world_id IN ({world_sql}) AND event_time >= toDateTime({}) AND event_time < toDateTime({to})){LIMITS}", from-600)).fetch_all::<WindowEvent>().await?;
    // Deduplicate receipts by stable PG identity, preserving the earliest actual
    // observation. An old sale replay cannot acquire a fresh matching timestamp.
    let receipts = ch.client().query(&format!("SELECT ?fields FROM sale_receipts WHERE item_id IN ({item_sql}) AND world_id IN ({world_sql}) AND received_at >= toDateTime({}) AND received_at < toDateTime({to}){LIMITS}", from-600)).fetch_all::<SaleReceiptRow>().await?;
    let reprices = ch
        .client()
        .query(&reprice_sql(&item_sql, &world_sql, from, to))
        .fetch_all::<RepriceRow>()
        .await?;
    let new_listings = ch
        .client()
        .query(&new_listings_sql(&item_sql, &world_sql, from, to))
        .fetch_all::<NewListing>()
        .await?;
    let floors = floor_history::window_changes(ch, items, worlds, from, to).await?;
    let anchors = floor_history::anchors(ch, worlds).await?;
    let mut output = reduce_batch(
        worlds,
        days,
        to,
        &anchors,
        Batch {
            events,
            receipts,
            reprices,
            new_listings,
            floors,
        },
    )
    .await;
    add_missing_receipts(ch, &mut output, &world_sql, &item_sql, days, from, to).await?;
    Ok(output)
}

mod retained;
pub use retained::{Identity, RetainedBatch, RetainedListing, reduce_retained, retained_undercuts};

struct Batch {
    events: Vec<WindowEvent>,
    receipts: Vec<SaleReceiptRow>,
    reprices: Vec<RepriceRow>,
    new_listings: Vec<NewListing>,
    floors: Vec<floor_history::WindowChange>,
}

async fn reduce_batch(
    worlds: &[i32],
    days: u16,
    to: i64,
    anchors: &floor_history::FloorAnchors,
    input: Batch,
) -> BTreeMap<(i32, bool), ListingWindowStats> {
    let from = to - i64::from(days) * 86400;
    let Batch {
        mut events,
        receipts,
        reprices,
        new_listings,
        floors,
    } = input;
    let mut unique = HashMap::<(i32, i32), SaleReceiptRow>::new();
    for (index, receipt) in receipts.into_iter().enumerate() {
        if index.is_multiple_of(4096) {
            tokio::task::yield_now().await;
        }
        unique
            .entry((receipt.world_id, receipt.pg_id))
            .and_modify(|old| {
                if receipt.received_at < old.received_at {
                    *old = receipt.clone();
                }
            })
            .or_insert(receipt);
    }
    let receipts = unique.into_values().collect::<Vec<_>>();
    let mut grouped_receipts: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut grouped_floors: BTreeMap<_, Vec<_>> = BTreeMap::new();
    // A bounded SQL result can still take seconds to process locally. Let the
    // enclosing StatsCache deadline and other requests run during large loads.
    let mut observed: HashMap<(i32, i32), Vec<i64>> = HashMap::new();
    for (index, event) in events.iter().enumerate() {
        if index.is_multiple_of(4096) {
            tokio::task::yield_now().await;
        }
        observed
            .entry((event.item_id, event.world_id))
            .or_default()
            .push(event.event_time.timestamp());
    }
    // Group in place. Events are the largest part of a batch.
    events.sort_by_key(|e| (e.item_id, e.hq != 0));
    let grouped_events = events
        .chunk_by(|a, b| (a.item_id, a.hq != 0) == (b.item_id, b.hq != 0))
        .map(|rows| ((rows[0].item_id, rows[0].hq != 0), rows))
        .collect::<BTreeMap<_, _>>();
    for (index, receipt) in receipts.into_iter().enumerate() {
        if index.is_multiple_of(4096) {
            tokio::task::yield_now().await;
        }
        grouped_receipts
            .entry((receipt.item_id, receipt.hq != 0))
            .or_default()
            .push(receipt);
    }
    for (index, floor) in floors.into_iter().enumerate() {
        if index.is_multiple_of(4096) {
            tokio::task::yield_now().await;
        }
        grouped_floors
            .entry((floor.item_id, floor.hq != 0))
            .or_default()
            .push(floor);
    }
    let keys = grouped_events
        .keys()
        .chain(grouped_receipts.keys())
        .chain(grouped_floors.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let mut output = BTreeMap::new();
    for key in keys {
        tokio::task::yield_now().await;
        let events = grouped_events.get(&key).copied().unwrap_or_default();
        let receipts = grouped_receipts.remove(&key).unwrap_or_default();
        let floors = grouped_floors.remove(&key).unwrap_or_default();
        let floors = floor_history::seeded(&floors, worlds, anchors);
        let floor = floor_history::bounds(&floors, worlds, from, to);
        let relevant = |e: &&WindowEvent| {
            e.event_time.timestamp() >= from && e.source != ListingEventSource::Snapshot
        };
        output.insert(
            key,
            ListingWindowStats {
                window_days: days,
                from,
                to,
                additions: events
                    .iter()
                    .filter(relevant)
                    .filter(|e| e.kind == ListingEventKind::Added)
                    .count() as u64,
                removals: events
                    .iter()
                    .filter(relevant)
                    .filter(|e| e.kind == ListingEventKind::Removed)
                    .count() as u64,
                listing_coverage: coverage(
                    events.iter().map(|e| e.event_time.timestamp()),
                    from,
                    to,
                ),
                floor_min: floor.min,
                floor_max: floor.max,
                floor_known_secs: floor.known_secs,
                floor_empty_secs: floor.empty_secs,
                floor_unknown_secs: floor.unknown_secs,
                matches: match_observations(events, &receipts, from, to),
                ..Default::default()
            },
        );
    }
    // A reprice always has its add/update event in the same read, so the key
    // exists; merge defensively anyway.
    for row in reprices {
        let stats = output
            .entry((row.item_id, row.hq != 0))
            .or_insert_with(|| empty_window(days, from, to));
        stats.undercuts = row.undercuts;
        stats.undercut_median = (row.undercuts > 0).then_some(row.undercut_median);
        for (slot, n) in stats.undercut_hours.iter_mut().zip(&row.undercut_hours) {
            *slot = u32::try_from(*n).unwrap_or(u32::MAX);
        }
    }
    for times in observed.values_mut() {
        times.sort_unstable();
    }
    for (key, binned) in bin_new_listings(&new_listings, &observed) {
        // Every new listing has its own `added` row in the events read.
        let stats = output
            .entry(key)
            .or_insert_with(|| empty_window(days, from, to));
        stats.new_listings = binned.total;
        stats.new_listings_pinned = binned.pinned;
        stats.new_listing_hours = binned.hours;
    }
    output
}

/// Only fields used by turnover, coverage and conservative matching. The stored
/// event identity remains untouched; this read projection avoids unused strings.
#[derive(Row, Deserialize)]
struct WindowEvent {
    #[serde(with = "clickhouse::serde::chrono::datetime")]
    event_time: chrono::DateTime<chrono::Utc>,
    kind: ListingEventKind,
    source: ListingEventSource,
    item_id: i32,
    hq: u8,
    world_id: i32,
    retainer_id: i32,
    price_per_unit: u32,
    quantity: u16,
    prev_quantity: u16,
    #[serde(with = "clickhouse::serde::chrono::datetime")]
    reviewed_at: chrono::DateTime<chrono::Utc>,
}

impl From<&ListingEventRow> for WindowEvent {
    fn from(row: &ListingEventRow) -> Self {
        Self {
            event_time: row.event_time,
            kind: row.kind,
            source: row.source,
            item_id: row.item_id,
            hq: row.hq,
            world_id: row.world_id,
            retainer_id: row.retainer_id,
            price_per_unit: row.price_per_unit,
            quantity: row.quantity,
            prev_quantity: row.prev_quantity,
            reviewed_at: row.reviewed_at,
        }
    }
}

// Key includes quality and world even though callers group by item/quality.
type Key = (i32, i32, u8, u32, u16);
/// World, item, quality, quantity and retainer. A seller who puts the same
/// stack back up has only changed its price.
type Relist = (i32, i32, u8, u16, i32);
fn event_key(e: &WindowEvent) -> Key {
    (e.world_id, e.item_id, e.hq, e.price_per_unit, e.quantity)
}
fn sale_key(s: &SaleReceiptRow) -> Key {
    (s.world_id, s.item_id, s.hq, s.price_per_unit, s.quantity)
}

pub fn match_sales(
    events: &[ListingEventRow],
    receipts: &[SaleReceiptRow],
    from: i64,
    to: i64,
) -> MatchedSalesStats {
    let events = events.iter().map(WindowEvent::from).collect::<Vec<_>>();
    match_observations(&events, receipts, from, to)
}

fn match_observations(
    events: &[WindowEvent],
    receipts: &[SaleReceiptRow],
    from: i64,
    to: i64,
) -> MatchedSalesStats {
    let settled = to - 2 * MATCH_SECS - 1;
    let mut result = MatchedSalesStats {
        settled_through_unix: settled,
        received_sales: receipts
            .iter()
            .filter(|s| s.received_at.timestamp() >= from && s.received_at.timestamp() < to)
            .count() as u64,
        receipt_coverage: coverage(receipts.iter().map(|s| s.received_at.timestamp()), from, to),
        ..Default::default()
    };
    // Sorted arrays, not maps. A busy item has a million events at hundreds of
    // thousands of prices, and each map entry would need its own allocation.
    let mut removals: Vec<&WindowEvent> = Vec::new();
    let mut adds: Vec<(Relist, i64)> = Vec::new();
    for event in events
        .iter()
        .filter(|e| e.source != ListingEventSource::Snapshot)
    {
        match event.kind {
            ListingEventKind::Removed => removals.push(event),
            ListingEventKind::Added | ListingEventKind::Updated => {
                let mut add = |quantity| {
                    let key = (
                        event.world_id,
                        event.item_id,
                        event.hq,
                        quantity,
                        event.retainer_id,
                    );
                    adds.push((key, event.event_time.timestamp()));
                };
                add(event.quantity);
                if event.kind == ListingEventKind::Updated {
                    add(event.prev_quantity);
                }
            }
        }
    }
    let mut sales = receipts.iter().collect::<Vec<_>>();
    removals.sort_unstable_by_key(|e| (event_key(e), e.event_time));
    sales.sort_unstable_by_key(|s| (sale_key(s), s.received_at));
    adds.sort_unstable();
    let mut ages = Vec::new();
    for candidates in removals.chunk_by(|a, b| event_key(a) == event_key(b)) {
        let key = event_key(candidates[0]);
        let first = sales.partition_point(|s| sale_key(s) < key);
        let bucket = &sales[first..];
        let bucket = &bucket[..bucket.partition_point(|s| sale_key(s) == key)];
        for removal in candidates
            .iter()
            .filter(|e| e.event_time.timestamp() >= from && e.event_time.timestamp() < to)
        {
            let time = removal.event_time.timestamp();
            if time > settled {
                result.pending += 1;
                continue;
            }
            let seller = (key.0, key.1, key.2, key.4, removal.retainer_id);
            if adds
                .get(adds.partition_point(|add| *add < (seller, time - MATCH_SECS)))
                .is_some_and(|add| *add <= (seller, time + MATCH_SECS))
            {
                result.repriced += 1;
                continue;
            }
            // Only actual websocket removals are eligible. Catch-up/manual
            // snapshots can describe much older board changes.
            if removal.source != ListingEventSource::Websocket {
                result.unmatched += 1;
                continue;
            }
            let lo = bucket.partition_point(|s| s.received_at.timestamp() < time - MATCH_SECS);
            let hi = bucket.partition_point(|s| s.received_at.timestamp() <= time + MATCH_SECS);
            let possible = &bucket[lo..hi];
            if possible.is_empty() {
                result.unmatched += 1;
                continue;
            }
            let receipt_time = possible[0].received_at.timestamp();
            let lo = candidates
                .partition_point(|r| r.event_time.timestamp() < receipt_time - MATCH_SECS);
            let hi = candidates
                .partition_point(|r| r.event_time.timestamp() <= receipt_time + MATCH_SECS);
            if possible.len() != 1 || hi - lo != 1 {
                result.ambiguous += 1;
                continue;
            }
            let sale = possible[0];
            let age = sale.sold_at.timestamp() - removal.reviewed_at.timestamp();
            let receipt_age = sale.received_at.timestamp() - sale.sold_at.timestamp();
            if key.3 == 0
                || key.4 == 0
                || removal.reviewed_at.timestamp() <= 0
                || age < -60
                || !(-60..=86400).contains(&receipt_age)
            {
                result.unmatched += 1;
                continue;
            }
            ages.push(age.max(0) as u64);
            result.matched += 1;
        }
    }
    ages.sort_unstable();
    if !ages.is_empty() {
        result.median_time_to_sell_secs =
            Some((ages[(ages.len() - 1) / 2] + ages[ages.len() / 2]) / 2);
    }
    result
}

/// A ratio of scope totals, with missing world snapshots distinct from zero sales.
/// A delayed refresh can temporarily make stock unavailable. Never reuse a
/// vanished rolling-window group's old positive snapshot indefinitely.
///
/// `board_ready` says whether another store has a current and complete board.
/// Pass `None` to judge by `listing_alive` here.
pub async fn stock(
    ch: &ClickHouseClient,
    worlds: &[i32],
    days: u16,
    to: i64,
    board_ready: Option<bool>,
) -> Result<HashMap<(i32, bool), Option<u64>>, ClickHouseError> {
    use crate::rollups::{
        LISTING_ALIVE_REFRESH_SECS, SALE_STATS_1D_REFRESH_SECS, SALE_STATS_7D_REFRESH_SECS,
        SALE_STATS_LONG_REFRESH_SECS,
    };
    let sale_cadence = match days {
        1 => SALE_STATS_1D_REFRESH_SECS,
        7 => SALE_STATS_7D_REFRESH_SECS,
        30 | 90 => SALE_STATS_LONG_REFRESH_SECS,
        _ => return Err(ClickHouseError::Backfill("invalid stock window".into())),
    };
    if to < i64::from(days) * 86400 + 600 || to > i64::from(u32::MAX) {
        return Err(ClickHouseError::Backfill("invalid stock window".into()));
    }
    let from = to - i64::from(days) * 86400;
    let sale_cutoff = to - sale_cadence as i64;
    let alive_cutoff = to - LISTING_ALIVE_REFRESH_SECS as i64;
    #[derive(Row, Deserialize)]
    struct Row {
        item_id: i32,
        hq: u8,
        worlds: u64,
        units: u64,
    }
    if worlds.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = worlds
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let rows = ch
        .client()
        .query(&format!(
            "SELECT item_id, hq,
        uniqExactIf(world_id,
            computed_at >= toDateTime({sale_cutoff}) AND computed_at <= toDateTime({to})
            AND (units_sold = 0 OR (last_sold_unix >= {from} AND last_sold_unix < {to}))) AS worlds,
        sum(units_sold) AS units
        FROM sale_stats_window FINAL WHERE world_id IN ({ids}) AND window_days = {days}
        GROUP BY item_id, hq{LIMITS}"
        ))
        .fetch_all::<Row>()
        .await?;
    let expected = worlds
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len() as u64;
    #[derive(Row, Deserialize)]
    struct Alive {
        item_id: i32,
        hq: u8,
        worlds: u64,
    }
    let alive = if board_ready.is_some() {
        Vec::new()
    } else {
        ch.client().query(&format!("SELECT item_id, hq,
        uniqExactIf(world_id, computed_at >= toDateTime({alive_cutoff}) AND computed_at <= toDateTime({to})) AS worlds
        FROM listing_alive FINAL WHERE world_id IN ({ids}) GROUP BY item_id,hq{LIMITS}")).fetch_all::<Alive>().await?
    };
    let alive = alive
        .into_iter()
        .map(|r| ((r.item_id, r.hq != 0), r.worlds))
        .collect::<HashMap<_, _>>();
    Ok(rows
        .into_iter()
        .map(|r| {
            let key = (r.item_id, r.hq != 0);
            let board_ready = board_ready.unwrap_or_else(|| alive.get(&key) == Some(&expected));
            (
                key,
                (r.worlds == expected && board_ready).then_some(r.units),
            )
        })
        .collect())
}

pub fn set_stock(stats: &mut ListingWindowStats, alive_units: u64, sold_units: Option<u64>) {
    use ultros_api_types::listing_stats::StockStatus;
    stats.stock_status = match sold_units {
        None => StockStatus::Unavailable,
        Some(0) => StockStatus::NoSales,
        Some(_) => StockStatus::Estimated,
    };
    stats.days_of_stock = sold_units
        .filter(|units| *units > 0)
        .map(|units| alive_units as f64 * f64::from(stats.window_days) / units as f64);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    pub(super) fn event(kind: ListingEventKind, time: i64, retainer: i32) -> ListingEventRow {
        ListingEventRow {
            event_time: Utc.timestamp_opt(time, 0).unwrap(),
            kind,
            source: ListingEventSource::Websocket,
            item_id: 1,
            hq: 0,
            world_id: 1,
            listing_id: retainer.to_string(),
            pg_listing_id: retainer.into(),
            retainer_id: retainer,
            price_per_unit: 100,
            quantity: 2,
            prev_price: 0,
            prev_quantity: 0,
            reviewed_at: Utc.timestamp_opt(1000, 0).unwrap(),
        }
    }
    fn sale(time: i64) -> SaleReceiptRow {
        SaleReceiptRow {
            pg_id: 1,
            received_at: Utc.timestamp_opt(time, 0).unwrap(),
            sold_at: Utc.timestamp_opt(2000, 0).unwrap(),
            item_id: 1,
            hq: 0,
            world_id: 1,
            price_per_unit: 100,
            quantity: 2,
        }
    }
    #[test]
    fn receipt_matching_is_conservative_and_defines_age_origin() {
        let removed = event(ListingEventKind::Removed, 2100, 1);
        let stats = match_sales(std::slice::from_ref(&removed), &[sale(2101)], 1500, 3000);
        assert_eq!(stats.matched, 1);
        assert_eq!(stats.median_time_to_sell_secs, Some(1000));
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[sale(2401)], 1500, 3100).unmatched,
            1
        );
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[sale(2400)], 1500, 3100).matched,
            1
        );
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[sale(1800)], 1500, 3100).unmatched,
            1,
            "future game timestamp exceeds skew"
        );
        let mut readd = event(ListingEventKind::Added, 2200, 1);
        readd.price_per_unit = 80;
        assert_eq!(
            match_sales(&[removed.clone(), readd], &[sale(2101)], 1500, 3000).repriced,
            1
        );
        let other = event(ListingEventKind::Removed, 2102, 2);
        assert_eq!(
            match_sales(&[removed.clone(), other], &[sale(2101)], 1500, 3000).ambiguous,
            2
        );
        let mut other_sale = sale(2102);
        other_sale.pg_id = 2;
        assert_eq!(
            match_sales(
                std::slice::from_ref(&removed),
                &[sale(2101), other_sale],
                1500,
                3000
            )
            .ambiguous,
            1
        );
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[sale(2101)], 1500, 2500).pending,
            1
        );
        let mut snapshot = removed.clone();
        snapshot.source = ListingEventSource::Snapshot;
        assert_eq!(
            match_sales(&[snapshot], &[sale(2101)], 1500, 3000).matched,
            0
        );
        let mut other_world = sale(2101);
        other_world.world_id = 2;
        assert_eq!(
            match_sales(&[removed], &[other_world], 1500, 3000).matched,
            0
        );
    }
    #[test]
    fn age_skew_quality_quantity_and_backfill_age_are_not_guessed() {
        let removed = event(ListingEventKind::Removed, 2100, 1);
        let mut before = sale(1800);
        before.sold_at = Utc.timestamp_opt(1700, 0).unwrap();
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[before], 1500, 3100).matched,
            1
        );
        let mut skew = sale(2101);
        skew.sold_at = Utc.timestamp_opt(940, 0).unwrap();
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[skew.clone()], 1500, 3100)
                .median_time_to_sell_secs,
            Some(0)
        );
        skew.sold_at = Utc.timestamp_opt(939, 0).unwrap();
        assert_eq!(
            match_sales(std::slice::from_ref(&removed), &[skew], 1500, 3100).unmatched,
            1
        );
        let mut hq = sale(2101);
        hq.hq = 1;
        let mut quantity = sale(2101);
        quantity.quantity = 1;
        let mut price = sale(2101);
        price.price_per_unit = 101;
        for mismatch in [hq, quantity, price] {
            assert_eq!(
                match_sales(std::slice::from_ref(&removed), &[mismatch], 1500, 3100).unmatched,
                1
            );
        }
        let late = event(ListingEventKind::Removed, 90000, 1);
        let mut backfill = sale(90000);
        backfill.sold_at = Utc.timestamp_opt(3599, 0).unwrap();
        assert_eq!(match_sales(&[late], &[backfill], 89000, 91000).unmatched, 1);
        let mut unknown_review = removed;
        unknown_review.reviewed_at = Utc.timestamp_opt(0, 0).unwrap();
        assert_eq!(
            match_sales(&[unknown_review], &[sale(2101)], 1500, 3100).unmatched,
            1
        );
    }

    #[test]
    fn coverage_and_stock_do_not_invent_samples_or_infinity() {
        let c = coverage([1000, 2000].into_iter(), 0, 90 * 86400);
        assert_eq!(c.observed_span_secs, 1000);
        assert!(!c.continuity_verified);
        let mut stats = ListingWindowStats {
            window_days: 7,
            ..Default::default()
        };
        set_stock(&mut stats, 100, None);
        assert_eq!(
            stats.stock_status,
            ultros_api_types::listing_stats::StockStatus::Unavailable
        );
        set_stock(&mut stats, 100, Some(0));
        assert_eq!(
            stats.stock_status,
            ultros_api_types::listing_stats::StockStatus::NoSales
        );
        assert!(stats.days_of_stock.is_none());
        set_stock(&mut stats, 100, Some(350));
        assert_eq!(stats.days_of_stock, Some(2.0));
        set_stock(&mut stats, 0, Some(350));
        assert_eq!(stats.days_of_stock, Some(0.0));
    }

    #[test]
    fn undercut_rate_uses_scope_coverage_with_a_day_floor_and_window_cap() {
        let key = |i: i32| (i, false);
        let with = |undercuts: u64, first: Option<i64>, last: Option<i64>| ListingWindowStats {
            undercuts,
            listing_coverage: HistoryCoverage {
                first_observed_unix: first,
                last_observed_unix: last,
                ..Default::default()
            },
            ..Default::default()
        };
        // No key observed anything: the rate stays unknown, never zero.
        let mut none = BTreeMap::from([(key(1), with(2, None, None))]);
        set_undercut_rates(&mut none, 0, 7 * 86400);
        assert_eq!(none[&key(1)].undercuts_per_day, None);
        // A five-minute scope span is floored to one day; a key without its
        // own observations still gets the scope's denominator.
        let mut short = BTreeMap::from([
            (key(1), with(4, Some(1000), Some(1300))),
            (key(2), with(0, None, None)),
        ]);
        set_undercut_rates(&mut short, 0, 7 * 86400);
        assert_eq!(short[&key(1)].undercuts_per_day, Some(4.0));
        assert_eq!(short[&key(2)].undercuts_per_day, Some(0.0));
        // Observations before `from` (the reducer reads from - 600) do not
        // stretch the span; a span longer than the window is capped.
        let from = 100 * 86400;
        let to = from + 30 * 86400;
        let mut long = BTreeMap::from([
            (key(1), with(30, Some(from - 600), Some(to - 1))),
            (
                key(2),
                with(15, Some(from - 40 * 86400), Some(from + 10 * 86400)),
            ),
        ]);
        set_undercut_rates(&mut long, from, to);
        let rate = long[&key(1)].undercuts_per_day.unwrap();
        assert!((rate - 1.0).abs() < 1e-3, "{rate}");
        assert!((long[&key(2)].undercuts_per_day.unwrap() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn reprice_columns_and_pane_share_one_event_query() {
        let events = reprice_events_sql("7", "34", 1000, 2000);
        assert!(
            !events.contains("SETTINGS"),
            "subquery must stay composable"
        );
        assert!(events.contains("retainer_id"));
        assert!(
            events.contains("toDateTime(400)"),
            "pair branch reads 600 s before from"
        );
        let grouped = reprice_sql("7", "34", 1000, 2000);
        assert!(
            grouped.contains(&events),
            "grid column must aggregate the shared events"
        );
        assert!(grouped.ends_with(LIMITS));
    }

    #[test]
    fn new_listings_skip_the_seed_and_reprice_readds() {
        let sql = new_listings_sql("7", "34", 1000, 2000);
        assert!(sql.contains("source != 'snapshot'"));
        assert!(sql.contains("toDateTime(400)"), "reads 600 s before from");
        assert!(sql.contains("if(listing_id != '', listing_id, toString(pg_listing_id))"));
        assert!(sql.contains(
            "NOT (prev_removed = 1 AND dateDiff('second', prev_time, event_time) <= 600)"
        ));
        assert!(sql.ends_with(LIMITS));
    }

    fn new(item_id: i32, hq: u8, world_id: i32, seen: i64) -> NewListing {
        NewListing {
            item_id,
            hq,
            world_id,
            seen,
        }
    }

    #[test]
    fn new_listings_bin_by_utc_hour_and_pin_on_a_recent_look() {
        let day = 20_000 * 86_400;
        let at = |h: i64, m: i64| day + h * 3_600 + m * 60;
        let observed: HashMap<(i32, i32), Vec<i64>> = [
            // World 1 was looked at 20 minutes before; world 2 two hours before.
            ((7, 1), vec![at(20, 40), at(21, 0)]),
            ((7, 2), vec![at(19, 0), at(21, 0)]),
        ]
        .into();
        let binned = bin_new_listings(
            &[
                new(7, 0, 1, at(21, 0)),
                new(7, 0, 2, at(21, 0)),
                // Only its own upload batch precedes it: not pinned.
                new(7, 1, 3, at(3, 0)),
            ],
            &observed,
        );
        let nq = &binned[&(7, false)];
        assert_eq!((nq.total, nq.pinned), (2, 1));
        assert_eq!(nq.hours[21], 2);
        let hq = &binned[&(7, true)];
        assert_eq!((hq.total, hq.pinned), (1, 0));
        assert_eq!(hq.hours[3], 1);
    }

    #[test]
    fn the_listing_s_own_upload_batch_is_not_an_earlier_look() {
        let observed: HashMap<(i32, i32), Vec<i64>> = [((7, 1), vec![1_000, 1_003])].into();
        let binned = bin_new_listings(&[new(7, 0, 1, 1_004)], &observed);
        assert_eq!(binned[&(7, false)].pinned, 0);
        let binned = bin_new_listings(&[new(7, 0, 1, 1_010)], &observed);
        assert_eq!(binned[&(7, false)].pinned, 1);
    }

    #[test]
    fn utc_hour_ignores_negative_and_day_offsets() {
        assert_eq!(utc_hour(0), 0);
        assert_eq!(utc_hour(86_400 + 3 * 3_600 + 59), 3);
        assert_eq!(utc_hour(-1), 23);
    }
}
