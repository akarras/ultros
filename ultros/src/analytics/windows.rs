//! The request path only reads committed, bounded generations. A single
//! background worker coalesces demand and builds each scope in disjoint item
//! ranges. No SQL fallback, even on a cold or damaged cache.
use super::observations::{
    anchors, load_floors, load_listings, load_receipts, need, scope, unavailable,
};
use super::*;
use std::collections::HashSet;
use ultros_clickhouse::{
    listing_history::{RetainedBatch, reduce_retained, set_undercut_rates},
    listing_snapshots::{Key, Queue, cadence},
};
use ultros_store::{
    events::{ANCHORS, FLOORS, LISTINGS, RECEIPTS},
    listing_snapshots::ListingWindow,
};

type Stock = HashMap<(i32, bool), Option<u64>>;
const STREAMS: &[u8] = &[LISTINGS, RECEIPTS, ANCHORS];

impl AnalyticsBackend {
    pub(super) async fn native_listing_snapshot(
        &self,
        worlds: &[i32],
        days: u16,
        now: i64,
    ) -> Result<(i64, ListingWindow, Stock), ClickHouseError> {
        let key = Key::new(worlds, days)?;
        let members = scope(&key.worlds)?;
        let store = self.require_store()?;
        self.native_windows.request(key.clone());
        disk_read(move || {
            let ttl = cadence(days).ok_or_else(|| unavailable("invalid listing window"))? as i64;
            let (to, rows) = store
                .read_listing_window(&key.worlds, days, now, ttl)
                .map_err(unavailable)?
                .ok_or_else(|| unavailable("native listing snapshot not ready"))?;
            if !store.sales_ready(to - i64::from(days) * 86_400, now) {
                return Err(unavailable("listing snapshot sale coverage incomplete"));
            }
            let snapshot = store.event_snapshot();
            need(
                &snapshot,
                STREAMS,
                &members,
                to - i64::from(days) * 86_400 - 600..to,
            )?;
            if snapshot.capture_start.is_some() && snapshot.drained_at.is_none_or(|t| t < now - 30)
            {
                return Err(unavailable("native observation delivery is stale"));
            }
            let units = store
                .stock_units(&members, days, now, ttl, 900)
                .map_err(unavailable)?;
            Ok((to, rows, units))
        })
        .await
    }
}

pub(super) async fn run(queue: Arc<Queue>, store: Arc<UltrosStore>, token: CancellationToken) {
    while let Some(key) = queue.wait_next(&token).await {
        let start = Instant::now();
        let worker = store.clone();
        let request = key.clone();
        let stop = token.clone();
        let result = tokio::task::spawn_blocking(move || {
            generate(&worker, &request, Utc::now().timestamp(), &stop)
        })
        .await
        .map_err(unavailable)
        .and_then(|r| r);
        queue.finish(&key, result.is_ok());
        metrics::histogram!("ultros_native_listing_snapshot_seconds", "days" => key.days.to_string())
            .record(start.elapsed().as_secs_f64());
        match result {
            Ok(count) => info!(
                count,
                days = key.days,
                worlds = key.worlds.len(),
                "native listing snapshot published"
            ),
            Err(e) => {
                metrics::counter!("ultros_native_listing_snapshot_failures_total").increment(1);
                warn!(error=?e, days=key.days, worlds=key.worlds.len(), "native listing snapshot unavailable");
            }
        }
    }
}

/// One captured event view and one sorted authoritative sale pass. Receipt
/// absence cannot be inferred from an event count or the sale timestamp.
pub(super) fn generate(
    store: &UltrosStore,
    key: &Key,
    to: i64,
    token: &CancellationToken,
) -> Result<usize, ClickHouseError> {
    let from = to - i64::from(key.days) * 86_400;
    if from < 600 || to > i64::from(u32::MAX) || cadence(key.days).is_none() {
        return Err(unavailable("invalid native snapshot range"));
    }
    if !store.sales_ready(from, to) {
        return Err(unavailable(
            "cannot build listing window with missing sales",
        ));
    }
    let snapshot = store.event_snapshot();
    let members = scope(&key.worlds)?;
    need(&snapshot, STREAMS, &members, from - 600..to)?;
    let anchors = anchors(&snapshot, &members);
    let allowed: HashSet<_> = members.iter().copied().collect();
    let mut sales = store
        .sales_for_window(from as u32, to as u32)
        .map_err(unavailable)?;
    let mut next = sales.next_record().map_err(unavailable)?;
    let mut output = ListingWindow::new();
    let mut received = HashSet::new();
    let mut visited = 0usize;
    let base = store
        .floor_base(&snapshot, key.days, from)
        .map_err(unavailable)?;
    let base = base.as_deref();
    let streams = [LISTINGS, RECEIPTS, FLOORS];
    for items in snapshot.item_ranges(&streams, &members, from - 600, to, base) {
        if token.is_cancelled() {
            return Err(unavailable("listing worker stopped"));
        }
        let listings = load_listings(&snapshot, &members, items.clone(), None, from - 600..to)
            .map_err(unavailable)?;
        received.clear();
        let receipts = load_receipts(&snapshot, &members, items.clone(), from..to, &mut received)
            .map_err(unavailable)?;
        let (_, floors) = load_floors(&snapshot, base, &members, items.clone(), None, from..to)
            .inspect_err(|_| {
                if let Err(e) = store.discard_floor_bases() {
                    warn!(error=?e, "could not remove the floor cache");
                }
            })
            .map_err(unavailable)?;
        let mut missing = BTreeMap::new();
        while let Some(sale) = next
            && sale.item_key.item_id() <= *items.end()
        {
            visited += 1;
            if visited.is_multiple_of(16_384) && token.is_cancelled() {
                return Err(unavailable("listing worker stopped"));
            }
            if allowed.contains(&sale.world_id) && !received.contains(&sale.pg_id) {
                let k = (sale.item_key.item_id(), sale.item_key.hq());
                *missing.entry(k).or_default() += 1;
            }
            next = sales.next_record().map_err(unavailable)?;
        }
        let input = RetainedBatch {
            listings,
            receipts,
            floors,
            missing,
        };
        // The shared reducer cooperatively yields for async SQL callers.
        // Here it runs entirely on the dedicated blocking worker.
        output.extend(futures::executor::block_on(reduce_retained(
            &key.worlds,
            key.days,
            to,
            &anchors,
            input,
        )));
        if output.len() > 200_000 {
            return Err(unavailable("native listing item limit exceeded"));
        }
    }
    if token.is_cancelled() {
        return Err(unavailable("listing worker stopped"));
    }
    set_undercut_rates(&mut output, from, to);
    let count = output.len();
    store
        .publish_listing_window(&key.worlds, key.days, to, output)
        .map_err(unavailable)?;
    Ok(count)
}
