//! Rust equivalent of the listing SQL projections. Both engines use the
//! same matching, pinning, floor and coverage reducers after this point.
use super::*;
use crate::undercut_pressure::UndercutEvent;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub struct RetainedBatch {
    pub listings: Vec<RetainedListing>,
    pub receipts: Vec<SaleReceiptRow>,
    pub floors: Vec<floor_history::WindowChange>,
    pub missing: BTreeMap<(i32, bool), u64>,
}

/// Two events of the same listing have equal identities. A region's window
/// holds millions of events, so this is a 128-bit hash instead of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Identity([u64; 2]);

impl Identity {
    /// Rows from before the identity migration have only their PostgreSQL ID.
    pub fn new(listing_id: &str, pg_listing_id: i64) -> Self {
        let id = if listing_id.is_empty() {
            &pg_listing_id.to_string()
        } else {
            listing_id
        };
        Self([0u8, 1].map(|half| {
            let mut hasher = DefaultHasher::new();
            (half, id).hash(&mut hasher);
            hasher.finish()
        }))
    }
}

/// `ListingEventRow` without its allocation. The field order is the sort
/// order, which keeps one listing's events together and in time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RetainedListing {
    pub item_id: i32,
    pub hq: bool,
    pub world_id: u16,
    pub identity: Identity,
    pub time: u32,
    pub kind: ListingEventKind,
    pub source: ListingEventSource,
    /// Whether the listing had a Universalis ID.
    pub named: bool,
    pub pg_listing_id: i64,
    pub retainer_id: i32,
    pub price: u32,
    pub quantity: u16,
    pub prev_price: u32,
    pub prev_quantity: u16,
    pub reviewed_at: u32,
}

impl RetainedListing {
    fn key(&self) -> (i32, bool, u16, Identity) {
        (self.item_id, self.hq, self.world_id, self.identity)
    }
}

impl From<&RetainedListing> for WindowEvent {
    fn from(row: &RetainedListing) -> Self {
        let date = |t: u32| chrono::DateTime::from_timestamp(i64::from(t), 0).unwrap_or_default();
        Self {
            event_time: date(row.time),
            kind: row.kind,
            source: row.source,
            item_id: row.item_id,
            hq: u8::from(row.hq),
            world_id: i32::from(row.world_id),
            retainer_id: row.retainer_id,
            price_per_unit: row.price,
            quantity: row.quantity,
            prev_quantity: row.prev_quantity,
            reviewed_at: date(row.reviewed_at),
        }
    }
}

type Cut = (i32, bool, UndercutEvent);

fn price_cuts(events: &[RetainedListing], from: i64, to: i64) -> Vec<Cut> {
    let mut updates = Vec::new();
    let mut pairs = Vec::new();
    for e in events {
        let t = i64::from(e.time);
        if e.source == ListingEventSource::Snapshot || !(from - 600..to).contains(&t) {
            continue;
        }
        if e.kind == ListingEventKind::Updated {
            if t >= from && e.prev_price > e.price {
                let mut key = e.key();
                if !e.named {
                    // The SQL groups all of these under one empty ID.
                    key.3 = Identity::default();
                }
                updates.push((key, t, e.retainer_id, e.prev_price, e.price));
            }
        } else if e.named {
            pairs.push((
                e.key(),
                t,
                e.kind == ListingEventKind::Added,
                e.retainer_id,
                e.price,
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
pub fn retained_undercuts(events: &[RetainedListing], from: i64, to: i64) -> Vec<UndercutEvent> {
    price_cuts(events, from, to)
        .into_iter()
        .map(|(_, _, row)| row)
        .collect()
}

fn reprices(events: &[RetainedListing], from: i64, to: i64) -> Vec<RepriceRow> {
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
                hq: u8::from(hq),
                undercuts: n as u64,
                undercut_median: median,
                undercut_hours: hours.into(),
            }
        })
        .collect()
}

fn new_listings(events: &[RetainedListing], from: i64, to: i64) -> Vec<NewListing> {
    let mut sorted = Vec::new();
    for e in events {
        let time = i64::from(e.time);
        if e.source == ListingEventSource::Snapshot
            || e.kind == ListingEventKind::Updated
            || !(from - 600..to).contains(&time)
        {
            continue;
        }
        sorted.push((
            e.key(),
            time,
            e.kind == ListingEventKind::Added,
            i64::from(e.reviewed_at),
            e.pg_listing_id,
            e.named,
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
                .is_some_and(|(k, t, add): (_, i64, bool)| key == k && !add && time - t <= 600)
        {
            result.push(NewListing {
                item_id: key.0,
                hq: u8::from(key.1),
                world_id: i32::from(key.2),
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

    fn retained(rows: &[ListingEventRow]) -> Vec<RetainedListing> {
        rows.iter()
            .map(|r| RetainedListing {
                item_id: r.item_id,
                hq: r.hq != 0,
                world_id: r.world_id as u16,
                identity: Identity::new(&r.listing_id, r.pg_listing_id),
                time: r.event_time.timestamp() as u32,
                kind: r.kind,
                source: r.source,
                named: !r.listing_id.is_empty(),
                pg_listing_id: r.pg_listing_id,
                retainer_id: r.retainer_id,
                price: r.price_per_unit,
                quantity: r.quantity,
                prev_price: r.prev_price,
                prev_quantity: r.prev_quantity,
                reviewed_at: r.reviewed_at.timestamp() as u32,
            })
            .collect()
    }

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
            listings: retained(&[
                added.clone(),
                added,
                removed,
                updated.clone(),
                updated,
                snapshot,
                legacy,
                new,
            ]),
            missing: BTreeMap::from([((99, true), 2)]),
            ..Default::default()
        };
        let key = (input.listings[0].item_id, input.listings[0].hq);
        let world = i32::from(input.listings[0].world_id);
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
        assert_eq!(retained_undercuts(&retained(&events), 1600, 1700).len(), 1);
        events[1].event_time = chrono::DateTime::from_timestamp(999, 0).unwrap();
        assert!(retained_undercuts(&retained(&events), 1600, 1700).is_empty());
        events[1].event_time = events[0].event_time;
        for event in &mut events {
            event.listing_id.clear();
        }
        assert!(retained_undercuts(&retained(&events), 1600, 1700).is_empty());
    }
}
