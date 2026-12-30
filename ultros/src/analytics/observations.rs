//! Range reads and SQL-equivalent projections over immutable observation
//! blocks plus the captured WAL tail. All disk work runs on blocking threads.
use super::*;
use std::ops::{Range, RangeInclusive};
use ultros_api_types::market_event::{ListingAction, ListingSource, MarketEvent};
use ultros_clickhouse::{
    listing_history::{Identity, RetainedListing},
    rows::{ListingEventKind, ListingEventSource, SaleReceiptRow},
};
use ultros_store::{
    StoreError,
    events::{ANCHORS, EventFilter, EventSnapshot, FloorBase, LISTINGS, RECEIPTS},
};

/// One item's rows, at most. In December 2026 the busiest item had 1.85 million
/// listing events in 90 days across a region of 32 worlds.
const MAX_ROWS: usize = 4_000_000;
const MAX_DRAIN_AGE: i64 = 30;
/// Charts go on without the newest changes for as long as `native_health` does
/// not report delivery as stalled. A slow disk must not turn them into errors.
const MAX_CHART_DRAIN_AGE: i64 = 5 * 60;
/// A sale is received after it is made, so receipts before a window belong to
/// earlier sales. Allow a day for clocks that disagree. None of the first 105
/// million receipts needed it.
const RECEIPT_LEAD: i64 = 86_400;
/// An undercut is judged against listings seen this long before it.
const UNDERCUT_LOOKBACK: i64 = 600;

pub(super) fn unavailable(reason: impl std::fmt::Display) -> ClickHouseError {
    ClickHouseError::SnapshotUnavailable(reason.to_string())
}

pub(super) fn scope(worlds: &[i32]) -> Result<Vec<u16>, ClickHouseError> {
    let mut members = worlds
        .iter()
        .map(|&w| u16::try_from(w).map_err(unavailable))
        .collect::<Result<Vec<_>, _>>()?;
    members.sort_unstable();
    members.dedup();
    if members.is_empty() || members[0] == 0 {
        return Err(unavailable("invalid native world scope"));
    }
    Ok(members)
}

pub(super) fn need(
    snapshot: &EventSnapshot,
    streams: &[u8],
    members: &[u16],
    window: Range<i64>,
) -> Result<(), ClickHouseError> {
    snapshot
        .require(streams, members, window, MAX_DRAIN_AGE)
        .map_err(unavailable)
}

/// For charts, which start where our observations do and report it. Item pages
/// ask for all history, so refusing whatever we never saw would leave them empty.
fn covered(
    snapshot: &EventSnapshot,
    streams: &[u8],
    members: &[u16],
    window: Range<i64>,
) -> Result<i64, ClickHouseError> {
    snapshot
        .covered_from(streams, members, window, MAX_CHART_DRAIN_AGE)
        .map_err(unavailable)
}

pub(super) fn anchors(snapshot: &EventSnapshot, worlds: &[u16]) -> FloorAnchors {
    worlds
        .iter()
        .filter_map(|w| {
            snapshot
                .coverage
                .get(&(ANCHORS, *w))
                .map(|s| (i32::from(*w), i64::from(s.first)))
        })
        .collect()
}

pub(super) fn dates(t: i64) -> Result<DateTime<Utc>, StoreError> {
    DateTime::from_timestamp(t, 0)
        .ok_or_else(|| StoreError::CorruptTable("market timestamp".into()))
}

pub(super) fn load_listings(
    snapshot: &EventSnapshot,
    members: &[u16],
    items: RangeInclusive<i32>,
    hq: Option<bool>,
    window: Range<i64>,
) -> Result<Vec<RetainedListing>, StoreError> {
    let mut rows = Vec::new();
    snapshot.scan(
        &EventFilter {
            streams: &[LISTINGS],
            worlds: members,
            items,
            time: window,
        },
        |row| {
            if let Some(row) = row.listing()?
                && hq.is_none_or(|q| q == row.hq)
            {
                if rows.len() == MAX_ROWS {
                    return Err(StoreError::InvalidInput("listing batch too large".into()));
                }
                rows.push(RetainedListing {
                    item_id: row.item,
                    hq: row.hq,
                    world_id: row.world,
                    identity: Identity::new(row.listing_id, row.pg_id),
                    time: row.at,
                    kind: match row.action {
                        ListingAction::Added => ListingEventKind::Added,
                        ListingAction::Updated => ListingEventKind::Updated,
                        ListingAction::Removed => ListingEventKind::Removed,
                    },
                    source: match row.source {
                        ListingSource::Websocket => ListingEventSource::Websocket,
                        ListingSource::Catchup => ListingEventSource::Catchup,
                        ListingSource::Manual => ListingEventSource::Manual,
                        ListingSource::Snapshot => ListingEventSource::Snapshot,
                    },
                    named: !row.listing_id.is_empty(),
                    pg_listing_id: row.pg_id,
                    retainer_id: row.retainer,
                    price: row.price,
                    quantity: row.quantity,
                    prev_price: row.previous_price,
                    prev_quantity: row.previous_quantity,
                    reviewed_at: row.reviewed_at,
                });
            }
            Ok(())
        },
    )?;
    Ok(rows)
}

pub(super) fn load_receipts(
    snapshot: &EventSnapshot,
    members: &[u16],
    items: RangeInclusive<i32>,
    window: Range<i64>,
    received: &mut std::collections::HashSet<i32>,
) -> Result<Vec<SaleReceiptRow>, StoreError> {
    let mut rows = Vec::new();
    snapshot.scan(
        &EventFilter {
            streams: &[RECEIPTS],
            worlds: members,
            items,
            time: window.start - RECEIPT_LEAD..window.end,
        },
        |row| {
            if let MarketEvent::Receipt {
                at,
                world,
                item,
                hq,
                price,
                quantity,
                pg_id,
                sold_at,
            } = row.event()?
            {
                // A late receipt and its sale participate in different windows.
                if window.contains(&sold_at) {
                    received.insert(pg_id);
                }
                if at >= window.start - 600 {
                    if rows.len() == MAX_ROWS {
                        return Err(StoreError::InvalidInput("receipt batch too large".into()));
                    }
                    rows.push(SaleReceiptRow {
                        received_at: dates(at)?,
                        sold_at: dates(sold_at)?,
                        item_id: item,
                        world_id: world,
                        hq: u8::from(hq),
                        pg_id,
                        price_per_unit: price as u32,
                        quantity: quantity as u16,
                    });
                }
            }
            Ok(())
        },
    )?;
    Ok(rows)
}

/// Carry the last observation at or before the boundary with its original
/// timestamp.
pub(super) fn load_floors(
    snapshot: &EventSnapshot,
    base: Option<&FloorBase>,
    members: &[u16],
    items: RangeInclusive<i32>,
    hq: Option<bool>,
    window: Range<i64>,
) -> Result<(Option<i64>, Vec<WindowChange>), StoreError> {
    let mut first = None;
    let mut changes = HashMap::new();
    snapshot.scan_floors(base, members, items, window.end, |row| {
        if let MarketEvent::Floor {
            at,
            world,
            item,
            hq: quality,
            ..
        } = row.event()?
            && hq.is_none_or(|q| q == quality)
        {
            first = Some(first.map_or(at, |t: i64| t.min(at)));
            let key = (item, quality, world, at.max(window.start));
            let candidate = row.floor_order();
            let current = changes.entry(key).or_insert(candidate);
            *current = (*current).max(candidate);
            if changes.len() > MAX_ROWS {
                return Err(StoreError::InvalidInput("floor batch too large".into()));
            }
        }
        Ok(())
    })?;
    let rows = changes
        .into_iter()
        .map(
            |((item_id, quality, world_id, _), (timestamp, _, std::cmp::Reverse(price)))| {
                WindowChange {
                    item_id,
                    hq: u8::from(quality),
                    world_id,
                    timestamp: i64::from(timestamp),
                    price: price as u32,
                }
            },
        )
        .collect();
    Ok((first, rows))
}

impl AnalyticsBackend {
    pub(super) async fn native_floor_history(
        &self,
        item_id: i32,
        worlds: &[i32],
        hq: HqFilter,
        requested_from: i64,
        to: i64,
    ) -> Result<FloorHistory, ClickHouseError> {
        let snapshot = self.require_store()?.event_snapshot();
        let members = scope(worlds)?;
        let quality = Self::hq_opt(hq);
        disk_read(move || {
            let from = covered(&snapshot, &[ANCHORS], &members, requested_from..to)?;
            let (first, rows) = load_floors(
                &snapshot,
                None,
                &members,
                item_id..=item_id,
                quality,
                from..to,
            )
            .map_err(unavailable)?;
            Ok(ultros_clickhouse::floor_history::reduce_history(
                first, &rows, from, to,
            ))
        })
        .await
    }

    pub(super) async fn native_floor_history_batch(
        &self,
        worlds: &[i32],
        request: &FloorHistoryRequest,
    ) -> Result<FloorHistoryBatch, ClickHouseError> {
        let snapshot = self.require_store()?.event_snapshot();
        let members = scope(worlds)?;
        let worlds = worlds.to_vec();
        let request = request.clone();
        disk_read(move || {
            let from = covered(&snapshot, &[ANCHORS], &members, request.from..request.to)?;
            // The reducer reports everything before the anchors as unknown.
            let mut anchors = anchors(&snapshot, &members);
            if from > request.from {
                anchors.values_mut().for_each(|at| *at = from.max(*at));
            }
            let mut rows = Vec::new();
            for item in request
                .item_ids
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
            {
                let (_, changes) = load_floors(
                    &snapshot,
                    None,
                    &members,
                    item..=item,
                    request.hq,
                    from..request.to,
                )
                .map_err(unavailable)?;
                if rows.len() + changes.len() > MAX_ROWS {
                    return Err(unavailable("floor batch too large"));
                }
                rows.extend(changes);
            }
            Ok(ultros_clickhouse::floor_history::reduce_batch(
                &rows, &anchors, &worlds, &request,
            ))
        })
        .await
    }

    pub(super) fn native_floor_anchors(
        &self,
        worlds: &[i32],
    ) -> Result<FloorAnchors, ClickHouseError> {
        let snapshot = self.require_store()?.event_snapshot();
        let members = scope(worlds)?;
        let now = self.now();
        covered(&snapshot, &[ANCHORS], &members, now - 1..now)?;
        Ok(anchors(&snapshot, &members))
    }

    pub(super) async fn native_undercut_pressure(
        &self,
        item_id: i32,
        world_id: i32,
        hq: HqFilter,
        mut params: PressureParams,
    ) -> Result<UndercutPressure, ClickHouseError> {
        let snapshot = self.require_store()?.event_snapshot();
        let members = scope(&[world_id])?;
        let quality = Self::hq_opt(hq);
        disk_read(move || {
            let from = params.from.min(params.now - 86_400);
            let to = params.to.max(params.now);
            let read_from = from - UNDERCUT_LOOKBACK;
            let start = covered(&snapshot, &[LISTINGS, ANCHORS], &members, read_from..to)?;
            // The reducer reports everything before the anchor as unknown.
            if start > read_from {
                params.anchor = params.anchor.map(|at| at.max(start));
            }
            let rows = load_listings(&snapshot, &members, item_id..=item_id, quality, start..to)
                .map_err(unavailable)?;
            let cuts = ultros_clickhouse::listing_history::retained_undercuts(&rows, from, to);
            let (_, floors) = load_floors(
                &snapshot,
                None,
                &members,
                item_id..=item_id,
                quality,
                from.max(start)..to,
            )
            .map_err(unavailable)?;
            Ok(ultros_clickhouse::undercut_pressure::pressure(
                &cuts, &floors, &params,
            ))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_store::{StoreConfig, events::EventRecord};

    /// A slow disk delays delivery. Charts go on, a stored window must not.
    #[test]
    fn charts_outlast_a_slow_disk_but_stored_windows_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let now = 1_798_503_600;
        let anchor = MarketEvent::Anchor {
            at: now - 7_200,
            world: 40,
        };
        store
            .append_market(vec![EventRecord::new(1, &anchor).unwrap()])
            .unwrap();
        let ready = |behind: i64| {
            store.event_progress(now - 7_200, Some(now - behind));
            let snapshot = store.event_snapshot();
            let window = now - 3_600..now;
            (
                covered(&snapshot, &[ANCHORS], &[40], window.clone()).ok(),
                need(&snapshot, &[ANCHORS], &[40], window).is_ok(),
            )
        };
        assert_eq!(ready(30), (Some(now - 3_600), true));
        assert_eq!(ready(31), (Some(now - 3_600), false));
        assert_eq!(ready(300), (Some(now - 3_600), false));
        assert_eq!(ready(301), (None, false));
    }
}
