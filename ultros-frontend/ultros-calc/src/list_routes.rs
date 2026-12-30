//! Whole-stack trips for both account and device shopping. Borrow the
//! listing books so repeated qualities and the home-only comparison do not
//! need separate copies of the underlying market.
use crate::list_estimate::{LineRequest, estimate_cart};
use crate::recipe_planner::{
    self as planner, Material, Offer, Purchase, RouteContext, ShoppingPlan,
};
use std::collections::{BTreeMap, BTreeSet};
use ultros_api_types::{ActiveListing, list::ListItem};

/// Server admission limits, including authenticated trip reviews.
pub const MAX_PENDING: usize = 512;
/// Count the full book once per unfinished row, including overlapping HQ/NQ/Any
/// orders. A single public stack response can contain this many listings.
pub const MAX_REFERENCES: usize = 50_000;

/// The cancellable worker can make eight sequential public lookups of up to
/// 128 distinct item IDs each. Its transfer limit counts physical stacks.
pub const MAX_WORKER_ITEMS: usize = 8 * 128;
pub const MAX_WORKER_STACKS: usize = 75_000;

pub fn fits(items: &[ListItem]) -> bool {
    items
        .iter()
        .map(LineRequest::from)
        .filter(|row| row.remaining() > 0)
        .take(MAX_PENDING + 1)
        .count()
        <= MAX_PENDING
}

pub struct CartTrips {
    pub book_version: String,
    pub units: i64,
    pub estimate: i64,
    pub missing: i64,
    pub qualities: BTreeMap<i64, bool>,
    pub plans: Vec<ShoppingPlan>,
}

// Classic rechecks every offer when replacing a locked trip. Carry a compact
// change detector across the rendering boundary, including stacks that did
// not win a place in any route. Listing order and ingest timestamps can vary.
fn book_version(book: &BTreeMap<i32, Vec<ActiveListing>>) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut rows = book
        .values()
        .flatten()
        .map(|s| {
            (
                s.id,
                s.item_id,
                s.world_id,
                s.hq,
                s.quantity,
                s.price_per_unit,
            )
        })
        .collect::<Vec<_>>();
    rows.sort_unstable();
    let mut state = DefaultHasher::new();
    rows.hash(&mut state);
    format!("{:016x}", state.finish())
}

/// The unit estimate and every trip must see the same available listings.
/// The caller has already removed out-of-scope and spent physical stacks.
pub fn compare_cart(
    items: &[ListItem],
    book: &BTreeMap<i32, Vec<ActiveListing>>,
    home: i32,
    centers: &BTreeMap<i32, i32>,
) -> Option<CartTrips> {
    if !fits(items) {
        return None;
    }
    compare_book(items, book, home, centers, MAX_REFERENCES)
}

/// The worker receives only outstanding orders. One item can have three
/// requests (HQ, NQ and Any), all borrowing the same downloaded book.
/// Validate that shape before expanding any offers in the global solver.
pub fn compare_worker_cart(
    items: &[ListItem],
    book: &BTreeMap<i32, Vec<ActiveListing>>,
    home: i32,
    centers: &BTreeMap<i32, i32>,
) -> Option<CartTrips> {
    if items.len() > 3 * MAX_WORKER_ITEMS
        || book.values().map(Vec::len).sum::<usize>() > MAX_WORKER_STACKS
    {
        return None;
    }
    let mut orders = BTreeMap::new();
    for item in items {
        let slots = orders.entry(item.item_id).or_insert([false; 3]);
        if std::mem::replace(&mut slots[slot(item.hq)], true) {
            return None;
        }
    }
    if orders.len() > MAX_WORKER_ITEMS {
        return None;
    }
    compare_book(items, book, home, centers, 3 * MAX_WORKER_STACKS)
}

fn compare_book(
    items: &[ListItem],
    book: &BTreeMap<i32, Vec<ActiveListing>>,
    home: i32,
    centers: &BTreeMap<i32, i32>,
    max_references: usize,
) -> Option<CartTrips> {
    let rows = items
        .iter()
        .map(|item| RouteRow {
            item_id: item.item_id,
            hq: item.hq,
            remaining: i64::from(LineRequest::from(item).remaining()),
            listings: book.get(&item.item_id).map_or(&[][..], Vec::as_slice),
        })
        .collect::<Vec<_>>();
    let pending = rows.iter().filter(|row| row.remaining > 0);
    if pending.clone().map(|row| row.listings.len()).sum::<usize>() > max_references {
        return None;
    }
    let mut qualities = BTreeMap::new();
    // No itinerary can cost more than all eligible stacks together.
    let mut maximum = 0i64;
    for listing in book
        .values()
        .flatten()
        .filter(|l| l.price_per_unit > 0 && l.quantity > 0)
    {
        maximum =
            maximum.checked_add(i64::from(listing.quantity) * i64::from(listing.price_per_unit))?;
        if qualities.insert(listing.id, listing.hq).is_some() {
            return None;
        }
    }
    // A completed sibling still has its original index for receipts, but
    // should never walk a large shared book again for the unit estimate.
    let estimate = estimate_cart(
        items
            .iter()
            .zip(&rows)
            .filter(|(_, row)| row.remaining > 0)
            .map(|(item, row)| (LineRequest::from(item), row.listings)),
    );
    Some(CartTrips {
        book_version: book_version(book),
        units: pending.map(|row| row.remaining).sum(),
        estimate: estimate.total,
        missing: estimate.unpriced_units,
        qualities,
        plans: compare(&rows, home, centers, &BTreeSet::new()),
    })
}

#[derive(Clone, Copy)]
pub struct RouteRow<'a> {
    pub item_id: i32,
    pub hq: Option<bool>,
    pub remaining: i64,
    /// Already restricted to the list's market and this trip's travel settings.
    pub listings: &'a [ActiveListing],
}

/// Whole-stack accounting for one plan: the parts of a trip total that the
/// Build estimate cannot see.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TripTotals {
    pub cost: i64,
    pub surplus: i64,
    pub missing: i64,
    pub stops: usize,
}

pub fn trip_totals(plan: &ShoppingPlan) -> TripTotals {
    TripTotals {
        cost: plan.cost,
        surplus: plan
            .purchases
            .values()
            .map(|purchase| (purchase.quantity - purchase.needed).max(0))
            .sum(),
        missing: plan.missing,
        stops: plan
            .purchases
            .values()
            .flat_map(|purchase| &purchase.offers)
            .map(|offer| offer.world)
            .collect::<BTreeSet<_>>()
            .len(),
    }
}

/// The "Cheapest" badge goes to the most complete card only when no other
/// card costs less, so a cheap partial route never reads as the bargain.
pub fn cheapest_index(plans: &[ShoppingPlan]) -> Option<usize> {
    let i = plans.len().checked_sub(1)?;
    let cost = plans[i].cost;
    plans
        .iter()
        .enumerate()
        .all(|(j, p)| j == i || cost <= p.cost)
        .then_some(i)
}

/// Start at home only if it has a purchase. Stable order matters for
/// associating receipts with split purchases in the interactive editor.
pub fn stops(plan: &ShoppingPlan, home_world: i32) -> Vec<(i32, Vec<(i32, Offer)>)> {
    let mut stops = planner::itinerary(plan);
    let home = stops.remove(&home_world);
    home.into_iter()
        .map(|offers| (home_world, offers))
        .chain(stops)
        .collect()
}

// One row per quality is the canonical list representation. A physical
// listing may fill a specific order OR the flexible one, never both. Picking
// the cheapest specific stack first can strand the flexible row even when
// buying the very same stacks in a different assignment fills both orders.
const ANY: usize = 2;
// Cap reachable-state visits per assignment and across all travel choices.
const MAX_JOINT_STATES: usize = 16_384;
const JOINT_SEARCH_BUDGET: usize = planner::PURCHASE_BUDGET * 3;

fn slot(hq: Option<bool>) -> usize {
    hq.map(usize::from).unwrap_or(ANY)
}

type Allocation = Vec<(i32, Purchase)>;

struct SharedBook {
    rows: Vec<i32>,
    worlds: BTreeSet<i32>,
    // Only a change in the worlds selling this item can alter its assignment.
    cache: BTreeMap<Vec<i32>, Allocation>,
}

fn proximity(offer: &Offer, ctx: &RouteContext) -> (bool, bool, i32, i64, i64, i64) {
    (
        offer.world != ctx.home,
        ctx.dc_of(offer.world) != ctx.dc_of(ctx.home),
        offer.world,
        offer.price,
        offer.quantity,
        offer.id,
    )
}

fn joint_purchase(
    indices: &[i32],
    rows: &[RouteRow<'_>],
    market: &BTreeMap<i32, Vec<Offer>>,
    allowed: &BTreeSet<i32>,
    ctx: &RouteContext,
    budget: &mut usize,
) -> Option<Allocation> {
    // Store only reachable combinations. A need in the millions should not
    // force a large array for a market with only two or three stacks.
    if *budget == 0 {
        return None;
    }
    let mut need = [0i64; 3];
    let mut by_id = BTreeMap::new();
    for &index in indices {
        let row = &rows[index as usize];
        let q = slot(row.hq);
        if need[q] != 0 {
            return None;
        }
        need[q] = row.remaining;
        for offer in market[&index].iter().filter(|o| allowed.contains(&o.world)) {
            by_id.entry(offer.id).or_insert((offer, [false; 3])).1[q] = true;
        }
    }
    let mut stacks: Vec<_> = by_id.into_values().collect();
    stacks.sort_unstable_by_key(|(offer, _)| proximity(offer, ctx));
    // Each step reads the previous states once, so a stack cannot be reused.
    // Predecessors stay immutable when a cheaper path replaces a state.
    let mut states = BTreeMap::from([(need, (0i64, None))]);
    let mut paths = Vec::new();
    let mut work = 0;
    let mut previous = Vec::new();
    for (i, (stack, accepts)) in stacks.iter().enumerate() {
        work += states.len();
        if work > MAX_JOINT_STATES || states.len() > *budget {
            return None;
        }
        *budget -= states.len();
        previous.clear();
        previous.extend(states.iter().map(|(&n, &entry)| (n, entry)));
        for &(left, (paid, path)) in &previous {
            for q in 0..3 {
                if !accepts[q] || left[q] == 0 {
                    continue;
                }
                let mut after = left;
                after[q] = (after[q] - stack.quantity).max(0);
                let cost = paid.checked_add(stack.quantity * stack.price)?;
                if states
                    .get(&after)
                    .is_none_or(|&(previous, _)| cost < previous)
                {
                    states.insert(after, (cost, Some(paths.len())));
                    paths.push((i, q, path));
                }
            }
        }
    }
    // Preserve quality priority even when supply is incomplete, then cover as
    // many flexible units as possible before comparing whole-stack outlay.
    let (_, &(_, mut path)) = states
        .iter()
        .min_by_key(|(left, (cost, _))| (left[0] + left[1], left[ANY], *cost))?;
    let mut assigned = [Vec::new(), Vec::new(), Vec::new()];
    while let Some(p) = path {
        let (i, q, previous) = paths[p];
        assigned[q].push(stacks[i].0.clone());
        path = previous;
    }
    Some(
        indices
            .iter()
            .map(|&index| {
                let q = slot(rows[index as usize].hq);
                let offers = std::mem::take(&mut assigned[q]);
                (index, planner::finish(need[q], offers, None, false))
            })
            .collect(),
    )
}

// When the joint search would be too expensive, reserve specific orders first
// and tell the caller that this is a best-found assignment.
fn reserve_in_order(
    indices: &[i32],
    rows: &[RouteRow<'_>],
    market: &BTreeMap<i32, Vec<Offer>>,
    allowed: &BTreeSet<i32>,
) -> Allocation {
    let mut used = BTreeSet::new();
    let mut result = Vec::with_capacity(indices.len());
    for &index in indices {
        let offers = market[&index]
            .iter()
            .filter(|o| allowed.contains(&o.world) && !used.contains(&o.id))
            .cloned()
            .collect::<Vec<_>>();
        let mut purchase = planner::purchase(rows[index as usize].remaining, &offers, None);
        purchase.approximate = true;
        used.extend(purchase.offers.iter().map(|o| o.id));
        result.push((index, purchase));
    }
    result
}

/// Plans are keyed by the original row index, including when some rows are
/// complete. The world search is bounded, so trips are best-found estimates.
pub fn compare(
    rows: &[RouteRow<'_>],
    home_world: i32,
    datacenters: &BTreeMap<i32, i32>,
    unavailable: &BTreeSet<i64>,
) -> Vec<ShoppingPlan> {
    let ctx = RouteContext {
        home: home_world,
        datacenters: datacenters.clone(),
        ..Default::default()
    };
    let mut materials = Vec::new();
    let mut market = BTreeMap::new();
    let mut groups = BTreeMap::<i32, Vec<i32>>::new();
    for (index, row) in rows.iter().enumerate().filter(|(_, row)| row.remaining > 0) {
        let index = index as i32;
        materials.push(Material {
            item: index,
            needed: row.remaining,
            ..Default::default()
        });
        groups.entry(row.item_id).or_default().push(index);
        let mut offers = row
            .listings
            .iter()
            .filter(|l| l.item_id == row.item_id && l.price_per_unit > 0 && l.quantity > 0)
            .filter(|l| row.hq.is_none_or(|hq| hq == l.hq) && !unavailable.contains(&l.id))
            .map(|l| Offer {
                id: l.id,
                world: l.world_id,
                quantity: i64::from(l.quantity),
                price: i64::from(l.price_per_unit),
            })
            .collect::<Vec<_>>();
        // SQL and live updates can return tied listings in different orders.
        offers.sort_unstable_by_key(|o| proximity(o, &ctx));
        market.insert(index, offers);
    }
    let mut shared = Vec::new();
    for mut indices in groups.into_values() {
        if indices.len() == 1
            || (indices.len() == 2
                && matches!(
                    (rows[indices[0] as usize].hq,rows[indices[1] as usize].hq),
                    (Some(a),Some(b)) if a != b
                ))
        {
            continue;
        }
        indices.sort_by_key(|&i| (rows[i as usize].hq.is_none(), i));
        let worlds = indices
            .iter()
            .flat_map(|index| market[index].iter().map(|o| o.world))
            .collect();
        shared.push(SharedBook {
            rows: indices,
            worlds,
            cache: BTreeMap::new(),
        });
    }
    // Reserve work for the full market before trying individual stops, so a
    // long list of possible journeys does not starve the full-supply estimate.
    let mut budget = JOINT_SEARCH_BUDGET;
    let mut solve = |indices: &[i32], allowed: &BTreeSet<i32>| {
        joint_purchase(indices, rows, &market, allowed, &ctx, &mut budget)
            .unwrap_or_else(|| reserve_in_order(indices, rows, &market, allowed))
    };
    for book in &mut shared {
        let result = solve(&book.rows, &book.worlds);
        book.cache
            .insert(book.worlds.iter().copied().collect(), result);
    }
    planner::compare_routes_with_allocations(
        &materials,
        &market,
        &BTreeMap::new(),
        &ctx,
        |allowed| {
            let mut assigned = BTreeMap::new();
            for book in &mut shared {
                let key = book.worlds.intersection(allowed).copied().collect();
                let purchases = book
                    .cache
                    .entry(key)
                    .or_insert_with(|| solve(&book.rows, allowed));
                assigned.extend(purchases.iter().cloned());
            }
            assigned
        },
    )
    .cards
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(
        id: i64,
        world_id: i32,
        hq: bool,
        quantity: i32,
        price_per_unit: i32,
    ) -> ActiveListing {
        ActiveListing {
            id,
            world_id,
            item_id: 5056,
            retainer_id: 1,
            price_per_unit,
            quantity,
            hq,
            timestamp: "2026-09-10T12:00:00".parse().unwrap(),
        }
    }

    #[test]
    fn trip_review_detects_other_offers_but_ignores_feed_order() {
        let mut offers = vec![stack(1, 10, false, 3, 80), stack(2, 11, false, 3, 60)];
        let version =
            |rows: &[ActiveListing]| book_version(&BTreeMap::from([(5056, rows.to_vec())]));
        let previous = version(&offers);
        offers.reverse();
        assert_eq!(previous, version(&offers));
        offers[0].price_per_unit = 30;
        assert_ne!(previous, version(&offers));
    }

    fn line(listings: &[ActiveListing], hq: Option<bool>, remaining: i64) -> RouteRow<'_> {
        RouteRow {
            item_id: 5056,
            hq,
            remaining,
            listings,
        }
    }

    fn markets() -> BTreeMap<i32, i32> {
        BTreeMap::from([(10, 1), (11, 1), (12, 2)])
    }

    fn classic_frontier(
        items: &[ListItem],
        book: &BTreeMap<i32, Vec<ActiveListing>>,
    ) -> Vec<ShoppingPlan> {
        let rows = items
            .iter()
            .map(|item| RouteRow {
                item_id: item.item_id,
                hq: item.hq,
                remaining: i64::from(item.quantity.unwrap() - item.acquired.unwrap_or(0)),
                listings: book.get(&item.item_id).map_or(&[][..], Vec::as_slice),
            })
            .collect::<Vec<_>>();
        compare(&rows, 10, &markets(), &BTreeSet::new())
    }

    #[test]
    fn large_cart_matches_classic_frontier_and_counts_reused_books() {
        // Two orders on opposite sides of the old row cutoff compete for
        // the same HQ stock. The completed sibling keeps its original index.
        let mut items = (1..=258)
            .map(|id| ListItem {
                id,
                item_id: id,
                quantity: Some(1),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        for index in [0, 1, 257] {
            items[index].item_id = 5056;
        }
        items[1].hq = Some(false);
        items[1].acquired = Some(1);
        items[257].hq = Some(true);
        let mut listings = (1..=25_000)
            .map(|id| stack(id, 10, true, 1, 10))
            .collect::<Vec<_>>();
        listings[24_999] = stack(25_000, 11, false, 1, 1);
        let mut book = BTreeMap::from([(5056, listings)]);
        let quote = compare_cart(&items, &book, 10, &markets()).unwrap();
        assert_eq!(quote.plans, classic_frontier(&items, &book));
        assert_eq!((quote.units, quote.estimate, quote.missing), (257, 11, 255));
        let best = quote.plans.last().unwrap();
        assert_eq!(best.purchases[&0].offers[0].id, 25_000);
        assert!(!best.purchases.contains_key(&1));
        assert_eq!(best.purchases[&257].offers[0].world, 10);
        // The next physical stack is reference 50,001, even though the
        // distinct stack count remains well below the transport limit.
        book.insert(
            3,
            vec![ActiveListing {
                item_id: 3,
                ..stack(25_001, 10, false, 1, 1)
            }],
        );
        assert!(compare_cart(&items, &book, 10, &markets()).is_none());
        // The browser already has these physical stacks. Move the HQ row
        // past the server row limit and verify that it still shares supply
        // with the first order in every candidate, including approximations.
        items.remove(1);
        let hq = items.pop().unwrap();
        items.extend((259..=514).map(|id| ListItem {
            id,
            item_id: id,
            quantity: Some(1),
            ..Default::default()
        }));
        items.push(hq);
        assert_eq!(items.len(), 513);
        assert!(!fits(&items));
        let worker = compare_worker_cart(&items, &book, 10, &markets()).unwrap();
        assert_eq!(worker.plans, classic_frontier(&items, &book));
        assert_eq!(
            (worker.units, worker.estimate, worker.missing),
            (513, 12, 510)
        );
        let best = worker.plans.last().unwrap();
        assert_eq!(best.purchases[&0].offers[0].id, 25_000);
        assert_eq!(best.purchases[&512].offers[0].world, 10);
    }

    #[test]
    fn overlap_claims_specific_stacks_once_and_accounts_for_surplus() {
        let market = [
            stack(1, 10, false, 2, 10),
            stack(2, 10, true, 2, 20),
            stack(3, 11, false, 3, 12),
            stack(4, 12, true, 4, 25),
        ];
        let rows = [
            line(&market, None, 4),
            line(&market, Some(true), 2),
            line(&market, Some(false), 2),
        ];
        let plans = compare(&rows, 11, &markets(), &BTreeSet::new());
        let best = plans.last().unwrap();
        assert_eq!(
            trip_totals(best),
            TripTotals {
                cost: 160,
                surplus: 0,
                missing: 0,
                stops: 2
            }
        );
        assert_eq!(best.purchases[&0].offers[0].id, 4);
        let offers = best
            .purchases
            .values()
            .flat_map(|p| &p.offers)
            .map(|o| o.id)
            .collect::<Vec<_>>();
        assert_eq!(offers.len(), offers.iter().collect::<BTreeSet<_>>().len());
        assert!(
            cheapest_index(&plans).is_none(),
            "partial supply cannot compete on cost"
        );
        let without = compare(&rows, 11, &markets(), &BTreeSet::from([4]));
        assert_eq!(
            trip_totals(without.last().unwrap()),
            TripTotals {
                cost: 96,
                missing: 1,
                surplus: 0,
                stops: 2
            }
        );
    }

    #[test]
    fn acquired_sibling_does_not_hide_intermediate_world_and_home_is_first() {
        let book = [
            stack(1, 10, false, 5, 8),
            stack(2, 11, false, 4, 20),
            stack(3, 12, false, 4, 6),
        ];
        let plans = compare(
            &[line(&book, Some(false), 4), line(&book, None, 0)],
            11,
            &markets(),
            &BTreeSet::new(),
        );
        assert_eq!(
            plans.iter().map(|p| p.cost).collect::<Vec<_>>(),
            [80, 40, 24]
        );
        assert_eq!(trip_totals(&plans[1]).surplus, 1);
        assert_eq!(cheapest_index(&plans), Some(2));
        let plans = compare(
            &[line(&book, None, 9)],
            11,
            &markets(),
            &BTreeSet::from([3]),
        );
        let plan = plans.last().unwrap();
        assert_eq!(
            stops(plan, 11)
                .into_iter()
                .map(|(world, _)| world)
                .collect::<Vec<_>>(),
            [11, 10]
        );
        assert_eq!(plan.cost, 120);
    }

    #[test]
    fn order_of_equal_stacks_does_not_move_trips_or_change_receipts() {
        let mut book = [
            stack(1, 10, true, 1, 5),
            stack(3, 11, true, 1, 5),
            stack(2, 11, true, 1, 5),
        ];
        let plan = |book: &[ActiveListing]| {
            compare(
                &[line(book, Some(true), 1), line(book, None, 1)],
                11,
                &markets(),
                &BTreeSet::new(),
            )
        };
        let a = plan(&book);
        book.reverse();
        assert_eq!(a, plan(&book));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].purchases[&0].offers[0].id, 2);
        assert_eq!(a[0].purchases[&1].offers[0].id, 3);
    }

    #[test]
    fn reserves_quality_without_stranding_the_flexible_order() {
        // The 7-stack is cheaper for the NQ order in isolation, but only the
        // 3-stack leaves enough units to cover the flexible order as well.
        let book = [
            stack(1, 10, false, 7, 2),
            stack(2, 11, false, 3, 15),
            stack(3, 11, true, 6, 18),
        ];
        let rows = [
            line(&book, Some(false), 3),
            line(&book, Some(true), 4),
            line(&book, None, 6),
        ];
        let plans = compare(&rows, 11, &markets(), &BTreeSet::new());
        let best = plans.last().unwrap();
        assert_eq!((best.missing, best.cost), (0, 167));
        assert_eq!(best.purchases[&0].offers[0].id, 2);
        assert_eq!(best.purchases[&2].offers[0].id, 1);
        assert_eq!(
            plans.first().unwrap().missing,
            6,
            "home still prioritizes both quality orders"
        );

        // Without the separate HQ order we can also save gil at this coverage.
        let plans = compare(&[rows[2], rows[0]], 11, &markets(), &BTreeSet::new());
        let best = plans.last().unwrap();
        assert_eq!((best.missing, best.cost), (0, 59));
        assert_eq!(best.purchases[&0].offers[0].id, 1);
        assert_eq!(best.purchases[&1].offers[0].id, 2);
    }

    #[test]
    fn mixed_orders_reconsider_supply_at_every_stop() {
        let book = [
            stack(1, 11, true, 1, 90),
            stack(2, 11, false, 1, 90),
            stack(3, 10, true, 1, 40),
            stack(4, 10, false, 1, 40),
            stack(5, 12, true, 1, 15),
            stack(6, 12, false, 1, 15),
        ];
        let rows = [line(&book, Some(true), 1), line(&book, None, 1)];
        let plans = compare(&rows, 11, &markets(), &BTreeSet::new());
        assert_eq!(
            plans.iter().map(|p| p.cost).collect::<Vec<_>>(),
            [180, 80, 30]
        );
        assert!(plans.iter().all(|p| !p.approximate && p.missing == 0));
        let revised = compare(&rows, 11, &markets(), &BTreeSet::from([5, 6]));
        assert_eq!(revised.last().unwrap().cost, 80);
    }

    #[test]
    fn joint_search_matches_enumerating_small_books() {
        // Independent reference: leave this stack alone, give it to its
        // quality row, or give it to the flexible row. Never split a stack.
        fn reference(book: &[ActiveListing], need: [i64; 3], cost: i64) -> (i64, i64, i64) {
            let Some((item, rest)) = book.split_first() else {
                return (need[0] + need[1], need[2], cost);
            };
            let mut best = reference(rest, need, cost);
            for q in [usize::from(item.hq), 2] {
                if need[q] > 0 {
                    let mut next = need;
                    next[q] = (next[q] - i64::from(item.quantity)).max(0);
                    let paid = i64::from(item.quantity) * i64::from(item.price_per_unit);
                    best = best.min(reference(rest, next, cost + paid));
                }
            }
            best
        }
        let markets = markets();
        for mask in 0..16 {
            let book = [
                stack(1, 11, mask & 1 != 0, 1, 10),
                stack(2, 10, mask & 2 != 0, 3, 7),
                stack(3, 11, mask & 4 != 0, 2, 16),
                stack(4, 10, mask & 8 != 0, 5, 3),
            ];
            for need in [[1, 2, 1], [2, 0, 3], [2, 2, 4], [4, 1, 5], [3, 5, 6]] {
                let rows = [
                    line(&book, Some(false), need[0]),
                    line(&book, Some(true), need[1]),
                    line(&book, None, need[2]),
                ];
                let plans = compare(&rows, 11, &markets, &BTreeSet::new());
                let best = plans.last().unwrap();
                let flexible = best.purchases[&2].missing();
                assert_eq!(
                    (best.missing - flexible, flexible, best.cost),
                    reference(&book, need, 0),
                    "quality mask {mask}, need {need:?}"
                );
                for plan in &plans {
                    let mut paid = BTreeSet::new();
                    for (&index, purchase) in &plan.purchases {
                        for offer in &purchase.offers {
                            assert!(paid.insert(offer.id));
                            assert!(
                                rows[index as usize]
                                    .hq
                                    .is_none_or(|q| q == book[offer.id as usize - 1].hq)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn large_joint_search_marks_approximate_and_does_not_reuse_stacks() {
        let book = (1..=120)
            .map(|n| stack(n, 10, true, 1, 1))
            .collect::<Vec<_>>();
        let rows = [line(&book, Some(true), 64), line(&book, None, 64)];
        let plans = compare(&rows, 10, &markets(), &BTreeSet::new());
        let best = plans.last().unwrap();
        assert!(best.approximate);
        assert_eq!((best.missing, best.cost), (8, 120));
        assert_eq!(best.purchases[&0].quantity, 64);
        let ids = best
            .purchases
            .values()
            .flat_map(|p| p.offers.iter().map(|o| o.id))
            .collect::<BTreeSet<_>>();
        assert_eq!(ids.len(), 120);
    }

    #[test]
    fn missing_price_or_quality_is_never_a_free_purchase() {
        let book = [stack(1, 10, false, 1, 0), stack(2, 11, true, 3, 15)];
        let plans = compare(
            &[line(&book, Some(false), 1)],
            0,
            &markets(),
            &BTreeSet::new(),
        );
        assert_eq!(plans.len(), 1);
        assert_eq!(
            trip_totals(&plans[0]),
            TripTotals {
                missing: 1,
                ..Default::default()
            }
        );
        assert!(stops(&plans[0], 0).is_empty());
    }
}
