//! Run the account-list solver in a dedicated browser worker. No device identity,
//! quantities, exclusions, receipts or list document leave the browser.
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use ultros_api_types::{ActiveListing, list::ListItem};
use ultros_calc::{list_routes, list_travel::TravelPolicy};
use wasm_bindgen::prelude::*;

// Room for the public tuples, decimal receipt IDs and private order rows.
// Bound deserialization even if a malformed message bypasses the JS checks.
const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct Input {
    items: Vec<ListItem>,
    listings: Vec<(String, i32, i32, i32, i32, bool)>,
    home: Option<i32>,
    centers: BTreeMap<i32, i32>,
    limit: String,
    excluded: BTreeSet<i32>,
    skipped: Vec<String>,
}

#[wasm_bindgen]
pub fn compare_trips(input: &str) -> Result<String, String> {
    if input.len() > MAX_INPUT_BYTES {
        return Err("Trip data too large".into());
    }
    let Input {
        items,
        listings,
        home,
        centers,
        limit,
        excluded,
        skipped,
    } = serde_json::from_str(input).map_err(|_| "Invalid trip data")?;
    // Apply the transfer budget before private exclusions can hide stacks.
    if items.len() > 3 * list_routes::MAX_WORKER_ITEMS
        || listings.len() > list_routes::MAX_WORKER_STACKS
        || skipped.len() > list_routes::MAX_WORKER_STACKS
    {
        return Err("Narrow your market or compare fewer items.".into());
    }
    let policy = TravelPolicy {
        home_world: home,
        metadata_missing: centers.is_empty(),
        datacenters: centers,
        limit: limit.parse()?,
        excluded_worlds: excluded,
        ..Default::default()
    };
    if policy.blocked().is_some() {
        return Err("Choose a home world or use the whole market.".into());
    }
    let skipped = skipped
        .iter()
        .map(|s| s.parse::<i64>())
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| "Invalid listing id")?;
    let mut book = BTreeMap::<i32, Vec<ActiveListing>>::new();
    for (key, world_id, item_id, price_per_unit, quantity, hq) in listings {
        let id = key.parse::<i64>().map_err(|_| "Invalid listing id")?;
        if !policy.allows_world(world_id) || skipped.contains(&id) {
            continue;
        }
        book.entry(item_id).or_default().push(ActiveListing {
            id,
            world_id,
            item_id,
            price_per_unit,
            quantity,
            hq,
            retainer_id: 0,
            timestamp: Default::default(),
        });
    }
    let home = home.unwrap_or_default();
    let quote = list_routes::compare_worker_cart(&items, &book, home, &policy.datacenters)
        .ok_or("Narrow your market or compare fewer items.")?;
    let plans = quote
        .plans
        .iter()
        .rev()
        .filter_map(|plan| {
            let totals = list_routes::trip_totals(plan);
            if totals.stops == 0 {
                return None;
            }
            let stops = list_routes::stops(plan, home)
                .into_iter()
                .map(|(world, offers)| {
                    let stacks = offers
                        .into_iter()
                        .map(|(index, offer)| {
                            (
                                items[index as usize].id,
                                offer.id.to_string(),
                                offer.price,
                                offer.quantity,
                                quote.qualities[&offer.id],
                            )
                        })
                        .collect::<Vec<_>>();
                    (world, stacks)
                })
                .collect::<Vec<_>>();
            let short = plan
                .purchases
                .iter()
                .filter(|(_, purchase)| purchase.missing() > 0)
                .map(|(index, purchase)| (items[*index as usize].id, purchase.missing()))
                .collect::<Vec<_>>();
            Some(
                json!({"stops":stops,"short":short,"cost":totals.cost.to_string(),
            "missing":totals.missing,"extra":totals.surplus,"approximate":plan.approximate}),
            )
        })
        .collect::<Vec<_>>();
    Ok(json!({"book":quote.book_version,"units":quote.units,"estimate":quote.estimate.to_string(),"missing":quote.missing,"plans":plans}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn input() -> Value {
        json!({"items":[ListItem{id:1,item_id:5056,quantity:Some(5),..Default::default()}],
            "listings":[["9007199254740992",1,5056,12,3,false],["9007199254740993",2,5056,10,2,true]],
            "home":1, "centers":{"1":1,"2":2},"limit":"scope","excluded":[], "skipped":[]})
    }
    fn result(input: &Value) -> Value {
        serde_json::from_str(&compare_trips(&input.to_string()).unwrap()).unwrap()
    }

    fn orders(count: i32) -> Vec<ListItem> {
        (1..=count)
            .map(|id| ListItem {
                id,
                item_id: id,
                quantity: Some(1),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn large_device_trip_prices_the_last_order_after_private_exclusions() {
        for (count, size) in [(257, 25_000), (513, 50_000)] {
            let mut data = input();
            data["items"] = json!(orders(count));
            let mut listings = (1..=size)
                .map(|id: i32| json!([id.to_string(), 1, id.min(count), 10, 1, false]))
                .collect::<Vec<_>>();
            listings.push(json!(["9007199254740992", 1, count, 1, 1, false]));
            listings.push(json!(["9007199254740993", 1, count, 2, 1, true]));
            data["listings"] = Value::Array(listings);
            data["skipped"] = json!(["9007199254740992"]);
            let quote = result(&data);
            let total = ((count - 1) * 10 + 2).to_string();
            assert_eq!(quote["units"], count);
            assert_eq!(quote["estimate"], total);
            let best = &quote["plans"][0];
            assert_eq!(best["cost"], total);
            assert_eq!(best["missing"], 0);
            let stacks = best["stops"][0][1].as_array().unwrap();
            assert_eq!(stacks.len(), count as usize);
            assert_eq!(
                stacks.last().unwrap(),
                &json!([count, "9007199254740993", 2, 1, true])
            );
        }
    }

    #[test]
    fn oversized_device_order_is_rejected_before_pricing() {
        let mut data = input();
        data["items"] = json!(orders(list_routes::MAX_WORKER_ITEMS as i32 + 1));
        assert!(compare_trips(&data.to_string()).is_err());
    }

    #[test]
    fn worker_rejects_duplicate_orders_stacks_and_overflow() {
        let mut data = input();
        data["items"] = json!([data["items"][0], data["items"][0]]);
        assert!(compare_trips(&data.to_string()).is_err());
        let mut data = input();
        data["listings"] = json!([data["listings"][0], data["listings"][0]]);
        assert!(compare_trips(&data.to_string()).is_err());
        data["listings"] = Value::Array(
            (1..=3)
                .map(|id: i32| json!([id.to_string(), 1, 5056, i32::MAX, i32::MAX, false]))
                .collect(),
        );
        assert!(compare_trips(&data.to_string()).is_err());
    }

    #[test]
    fn home_first_and_receipts_use_lossless_ids() {
        let mut data = input();
        let quote = result(&data);
        assert_eq!(quote["estimate"], "56");
        let first = &quote["plans"][0];
        assert_eq!(first["cost"], "56");
        assert_eq!(
            first["stops"][0],
            json!([1, [[1, "9007199254740992", 12, 3, false]]])
        );
        data["skipped"] = json!(["9007199254740992"]);
        data["items"][0]["acquired"] = json!(3);
        let remaining = result(&data);
        assert_eq!(remaining["estimate"], "20");
        assert_eq!(
            remaining["plans"][0]["stops"],
            json!([[2, [[1, "9007199254740993", 10, 2, true]]]])
        );
    }
    #[test]
    fn travel_limits_intersect_exclusions_and_no_supply_is_explicit() {
        let mut data = input();
        data["limit"] = json!("dc");
        let limited = result(&data);
        assert_eq!(limited["missing"], 2);
        assert_eq!(limited["plans"][0]["cost"], "36");
        data["excluded"] = json!([1]);
        let empty = result(&data);
        assert_eq!(empty["plans"], json!([]));
        assert_eq!(empty["missing"], 5);
        data["home"] = Value::Null;
        assert!(compare_trips(&data.to_string()).is_err());
    }
}
