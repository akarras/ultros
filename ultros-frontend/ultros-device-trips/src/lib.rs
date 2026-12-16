//! Run the account-list solver in a dedicated browser worker. No device identity,
//! quantities, exclusions, receipts or list document leave the browser.
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use ultros_api_types::{ActiveListing, list::ListItem};
use ultros_calc::{list_routes, list_travel::TravelPolicy};
use wasm_bindgen::prelude::*;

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
    let Input {
        items,
        listings,
        home,
        centers,
        limit,
        excluded,
        skipped,
    } = serde_json::from_str(input).map_err(|_| "Invalid trip data")?;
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
    let quote = list_routes::compare_cart(&items, &book, home, &policy.datacenters)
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
    Ok(json!({"units":quote.units,"estimate":quote.estimate.to_string(),"missing":quote.missing,"plans":plans}).to_string())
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
