//! Rust equivalent of the listing SQL projections. Both engines use the
//! same matching, pinning, floor and coverage reducers after this point.
use super::*;
use crate::undercut_pressure::UndercutEvent;
use std::borrow::Cow;

#[derive(Default)]
pub struct RetainedBatch {
    pub listings: Vec<ListingEventRow>,
    pub receipts: Vec<SaleReceiptRow>,
    pub floors: Vec<floor_history::WindowChange>,
    pub missing: BTreeMap<(i32, bool), u64>,
}

type Cut = (i32, u8, UndercutEvent);

fn price_cuts(events: &[ListingEventRow], from: i64, to: i64) -> Vec<Cut> {
    let mut updates = Vec::new();
    let mut pairs = Vec::new();
    for e in events {
        let t = e.event_time.timestamp();
        if e.source == ListingEventSource::Snapshot || !(from - 600..to).contains(&t) {
            continue;
        }
        let key = (e.item_id, e.hq, e.world_id, e.listing_id.as_str());
        if e.kind == ListingEventKind::Updated {
            if t >= from && e.prev_price > e.price_per_unit {
                updates.push((key, t, e.retainer_id, e.prev_price, e.price_per_unit));
            }
        } else if !e.listing_id.is_empty() {
            pairs.push((
                key,
                t,
                e.kind == ListingEventKind::Added,
                e.retainer_id,
                e.price_per_unit,
            ));
        }
    }
    updates.sort_unstable();
    updates.dedup();
    let mut out = updates
        .into_iter()
        .map(|((item, hq, _, _), time, retainer_id, prev_price, price)| {
            (
                item,
                hq,
                UndercutEvent {
                    time,
                    retainer_id,
                    prev_price,
                    price,
                },
            )
        })
        .collect::<Vec<_>>();
    // false sorts before true: a removal precedes an addition in the same second.
    pairs.sort_unstable();
    pairs.dedup();
    for window in pairs.windows(2) {
        let (previous, before, was_add, _, prev_price) = window[0];
        let (key, time, added, retainer_id, price) = window[1];
        if previous == key
            && !was_add
            && added
            && time >= from
            && time - before <= 600
            && prev_price > price
        {
            out.push((
                key.0,
                key.1,
                UndercutEvent {
                    time,
                    retainer_id,
                    prev_price,
                    price,
                },
            ));
        }
    }
    out.sort_unstable_by_key(|(_, _, e)| e.time);
    out
}

/// Input has already been restricted to the pressure request's item, quality and world.
pub fn retained_undercuts(events: &[ListingEventRow], from: i64, to: i64) -> Vec<UndercutEvent> {
    price_cuts(events, from, to)
        .into_iter()
        .map(|(_, _, row)| row)
        .collect()
}

fn reprices(events: &[ListingEventRow], from: i64, to: i64) -> Vec<RepriceRow> {
    let mut grouped = BTreeMap::<_, (Vec<f64>, [u64; 24])>::new();
    for (item, hq, cut) in price_cuts(events, from, to) {
        let (values, hours) = grouped.entry((item, hq)).or_default();
        values.push(f64::from(cut.prev_price - cut.price) / f64::from(cut.prev_price));
        hours[utc_hour(cut.time)] += 1;
    }
    grouped
        .into_iter()
        .map(|((item_id, hq), (mut values, hours))| {
            let n = values.len();
            let median = *values.select_nth_unstable_by(n / 2, f64::total_cmp).1;
            RepriceRow {
                item_id,
                hq,
                undercuts: n as u64,
                undercut_median: median,
                undercut_hours: hours.into(),
            }
        })
        .collect()
}

fn new_listings(events: &[ListingEventRow], from: i64, to: i64) -> Vec<NewListing> {
    let mut sorted = Vec::new();
    for e in events {
        let time = e.event_time.timestamp();
        if e.source == ListingEventSource::Snapshot
            || e.kind == ListingEventKind::Updated
            || !(from - 600..to).contains(&time)
        {
            continue;
        }
        let id = if e.listing_id.is_empty() {
            Cow::Owned(e.pg_listing_id.to_string())
        } else {
            Cow::Borrowed(e.listing_id.as_str())
        };
        sorted.push((
            (e.item_id, e.hq, e.world_id, id),
            time,
            e.kind == ListingEventKind::Added,
            e.reviewed_at.timestamp(),
            e.pg_listing_id,
            e.listing_id.is_empty(),
        ));
    }
    sorted.sort_unstable();
    sorted.dedup();
    let mut previous = None;
    let mut result = Vec::new();
    for (key, time, added, reviewed, _, _) in sorted {
        if added
            && time >= from
            && !previous
                .as_ref()
                .is_some_and(|(k, t, add): &(_, i64, bool)| &key == k && !*add && time - *t <= 600)
        {
            result.push(NewListing {
                item_id: key.0,
                hq: key.1,
                world_id: key.2,
                seen: if reviewed > 0 {
                    time.min(reviewed)
                } else {
                    time
                },
            });
        }
        previous = Some((key, time, added));
    }
    result
}

/// Reduce a disjoint batch of items across the *entire* requested scope.
/// Call set_undercut_rates once after joining the batches.
pub async fn reduce_retained(
    worlds: &[i32],
    days: u16,
    to: i64,
    anchors: &floor_history::FloorAnchors,
    input: RetainedBatch,
) -> BTreeMap<(i32, bool), ListingWindowStats> {
    let from = to - i64::from(days) * 86_400;
    let RetainedBatch {
        mut listings,
        receipts,
        floors,
        missing,
    } = input;
    listings.sort_unstable();
    listings.dedup();
    let batch = Batch {
        reprices: reprices(&listings, from, to),
        new_listings: new_listings(&listings, from, to),
        events: listings.iter().map(WindowEvent::from).collect(),
        receipts,
        floors,
    };
    drop(listings);
    let mut output = reduce_batch(worlds, days, to, anchors, batch).await;
    for (key, n) in missing {
        output
            .entry(key)
            .or_insert_with(|| empty_window(days, from, to))
            .matches
            .sales_without_receipt = n;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::super::tests::event;
    use super::*;

    #[tokio::test]
    async fn new_and_repriced_listings_use_separate_sql_identities() {
        let from = 1_000_000;
        let mut removed = event(ListingEventKind::Removed, from, 10);
        removed.listing_id = "0001".into();
        removed.price_per_unit = 100;
        let mut added = removed.clone();
        added.kind = ListingEventKind::Added;
        added.price_per_unit = 85;
        let mut updated = added.clone();
        updated.prev_price = 100;
        updated.price_per_unit = 90;
        updated.kind = ListingEventKind::Updated;
        let mut snapshot = updated.clone();
        snapshot.source = ListingEventSource::Snapshot;
        let mut legacy = added.clone();
        legacy.listing_id.clear();
        legacy.pg_listing_id = -2;
        let mut new = added.clone();
        new.listing_id = "0002".into();
        let input = RetainedBatch {
            listings: vec![
                added.clone(),
                added,
                removed,
                updated.clone(),
                updated,
                snapshot,
                legacy,
                new,
            ],
            missing: BTreeMap::from([((99, true), 2)]),
            ..Default::default()
        };
        let key = (input.listings[0].item_id, input.listings[0].hq != 0);
        let world = input.listings[0].world_id;
        let rows = reduce_retained(&[world], 1, from + 86_400, &Default::default(), input).await;
        let stats = &rows[&key];
        assert_eq!(
            (
                stats.additions,
                stats.removals,
                stats.undercuts,
                stats.new_listings
            ),
            (3, 1, 2, 2)
        );
        assert_eq!(stats.undercut_median, Some(0.15));
        assert_eq!(rows[&(99, true)].matches.sales_without_receipt, 2);
    }

    #[test]
    fn only_the_same_nonempty_identity_can_pair_across_the_window_boundary() {
        let mut removed = event(ListingEventKind::Removed, 1000, 9);
        removed.listing_id = "x".into();
        removed.price_per_unit = 50;
        let mut added = removed.clone();
        added.kind = ListingEventKind::Added;
        added.price_per_unit = 40;
        added.event_time = chrono::DateTime::from_timestamp(1600, 0).unwrap();
        let mut events = vec![added, removed];
        assert_eq!(retained_undercuts(&events, 1600, 1700).len(), 1);
        events[1].event_time = chrono::DateTime::from_timestamp(999, 0).unwrap();
        assert!(retained_undercuts(&events, 1600, 1700).is_empty());
        events[1].event_time = events[0].event_time;
        for event in &mut events {
            event.listing_id.clear();
        }
        assert!(retained_undercuts(&events, 1600, 1700).is_empty());
    }
}
