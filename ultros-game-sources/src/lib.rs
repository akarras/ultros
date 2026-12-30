//! Game-data record sets shared by the pages that display them and the
//! search index that indexes them (`ultros-search/src/lib.rs`).
//!
//! Its own crate so the server's search index can use it without depending
//! on the Leptos app.
//!
//! Pure functions over `&xiv_gen::Data`, no Leptos: the indexer runs on the
//! server at startup and the pages run in the browser, and both must agree
//! on what a currency, a venture reward or a scrip turn-in *is*. The currency
//! search was wrong for a long time precisely because the indexer re-derived
//! the page's logic instead of calling it.

use std::sync::{Arc, LazyLock, RwLock};
use xiv_gen::{
    ClassJobCategoryId, Data, ENpcResidentId, ItemId, ItemUiCategoryId, LeveRewardItemGroupId,
    LeveRewardItemId, MapId, NpcPlacement, PlaceNameId, RetainerTaskId, RetainerTaskNormalId,
    TerritoryTypeId,
};

pub(crate) type CachedSliceByData<T> = LazyLock<RwLock<Vec<(usize, Arc<[T]>)>>>;

/// Fetch or build a derived slice for a leaked `&'static Data` pack.
///
/// Keying by address is sound because `'static` references point to immutable
/// data that lives for the rest of the process and can never be reused by
/// another allocation, while preserving independent entries per locale pack.
pub(crate) fn cached_slice_for_data<T: Send + Sync + 'static>(
    cache: &CachedSliceByData<T>,
    data: &'static Data,
    compute: fn(&Data) -> Vec<T>,
) -> Arc<[T]> {
    let key = std::ptr::from_ref(data).addr();
    if let Some((_, existing)) = cache
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, _)| *k == key)
    {
        return Arc::clone(existing);
    }
    let built: Arc<[T]> = compute(data).into();
    let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
    if let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key) {
        return Arc::clone(existing);
    }
    guard.push((key, Arc::clone(&built)));
    built
}

/// Probability-weighted value of the item rewards for one leve. The page
/// and API choose their own price signals and final rounding. Each group
/// contributes the sum of its listed rewards times the group probability.
pub fn leve_reward_value(
    data: &Data,
    reward_item_id: i32,
    mut price: impl FnMut(i32) -> i32,
) -> f64 {
    let Some(entry) = data
        .leve_reward_items
        .get(&LeveRewardItemId(reward_item_id))
    else {
        return 0.0;
    };
    let groups = [
        (entry.leve_reward_item_group_0, entry.probability_percent_0),
        (entry.leve_reward_item_group_1, entry.probability_percent_1),
        (entry.leve_reward_item_group_2, entry.probability_percent_2),
        (entry.leve_reward_item_group_3, entry.probability_percent_3),
        (entry.leve_reward_item_group_4, entry.probability_percent_4),
        (entry.leve_reward_item_group_5, entry.probability_percent_5),
        (entry.leve_reward_item_group_6, entry.probability_percent_6),
        (entry.leve_reward_item_group_7, entry.probability_percent_7),
    ];
    let mut expected = 0.0_f64;
    for (group_id, probability) in groups {
        if group_id == 0 || probability == 0 {
            continue;
        }
        let Some(group) = data
            .leve_reward_item_groups
            .get(&LeveRewardItemGroupId(group_id.into()))
        else {
            continue;
        };
        let group_items = [
            (group.item_0, group.count_0),
            (group.item_1, group.count_1),
            (group.item_2, group.count_2),
            (group.item_3, group.count_3),
            (group.item_4, group.count_4),
            (group.item_5, group.count_5),
            (group.item_6, group.count_6),
            (group.item_7, group.count_7),
            (group.item_8, group.count_8),
        ];
        for (item_id, count) in group_items {
            if item_id == 0 || count == 0 {
                continue;
            }
            let unit_price = price(item_id.into());
            expected += (unit_price as f64) * (count as f64) * (probability as f64 / 100.0);
        }
    }
    expected
}

/// `ItemUICategory` rows a special-shop cost can sit in and still count as a
/// currency: Currency = 100, Miscellany = 61, Other = 63. Row ids are stable
/// across game locales; the `name` column is not (GlitchTip #6849).
pub const CURRENCY_UI_CATEGORIES: [ItemUiCategoryId; 3] = [
    ItemUiCategoryId(100),
    ItemUiCategoryId(61),
    ItemUiCategoryId(63),
];

static EXCHANGE_CURRENCIES: CachedSliceByData<ItemId> = LazyLock::new(|| RwLock::new(Vec::new()));

fn compute_exchange_currencies(data: &Data) -> Vec<ItemId> {
    let marketable = |id: u16| {
        id != 0
            && data
                .items
                .get(&ItemId(id as i32))
                .is_some_and(|item| item.item_search_category != 0)
    };
    let mut currencies: Vec<ItemId> = data
        .special_shops
        .values()
        .flat_map(|shop| {
            (0..shop.item_receive_0.len()).flat_map(move |row| {
                let received = |items: &[u16], counts: &[u32]| {
                    items
                        .get(row)
                        .zip(counts.get(row))
                        .is_some_and(|(&id, &count)| count != 0 && marketable(id))
                };
                let sells_marketable = received(&shop.item_receive_0, &shop.count_receive_0)
                    || received(&shop.item_receive_1, &shop.count_receive_1);
                let costs = [
                    (shop.item_cost_0.get(row), shop.count_cost_0.get(row)),
                    (shop.item_cost_1.get(row), shop.count_cost_1.get(row)),
                    (shop.item_cost_2.get(row), shop.count_cost_2.get(row)),
                ];
                costs.into_iter().filter_map(move |(item, count)| {
                    let (&item, &count) = (item?, count?);
                    (sells_marketable && item != 0 && count != 0).then_some(ItemId(item as i32))
                })
            })
        })
        .filter(|id| {
            data.items.get(id).is_some_and(|item| {
                CURRENCY_UI_CATEGORIES.contains(&ItemUiCategoryId(item.item_ui_category))
                    && item.name != "Gil"
                    && item.name != "MGP"
            })
        })
        .collect();
    currencies.sort_by_key(|id| id.0);
    currencies.dedup();
    currencies
}

/// Items the special shops take as payment for something marketable — the
/// set the Currency Exchange landing page lists.
///
/// Walks every special-shop row, keeps rows whose *received* item is
/// marketable, and collects the *cost* items of those rows (three cost slots
/// per row). `SpecialShop.item` is the received item, not the cost — reading
/// it here is how the search index once listed received items as currencies
/// and never found "Wolf Mark".
pub fn exchange_currencies(data: &'static Data) -> Vec<ItemId> {
    cached_slice_for_data(&EXCHANGE_CURRENCIES, data, compute_exchange_currencies).to_vec()
}

pub mod exchange;
mod scrip;

pub use scrip::{ScripTurnIn, ScripType, scrip_turn_ins};

/// The scrip currency item for `scrip`, matched by name inside the Currency
/// UI category (the only place the exact name is unambiguous).
pub fn scrip_item(data: &Data, scrip: ScripType) -> Option<ItemId> {
    let name = scrip.item_name()?;
    data.items
        .values()
        .filter(|item| ItemUiCategoryId(item.item_ui_category) == ItemUiCategoryId(100))
        .find(|item| item.name == name)
        .map(|item| item.key_id)
}

/// One non-random retainer venture and what it brings back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VentureReward {
    pub task: RetainerTaskId,
    pub item: ItemId,
    /// Base quantity (`RetainerTaskNormal.Quantity[0]`).
    pub quantity: i32,
    pub level: u8,
    pub class_job_category: ClassJobCategoryId,
}

static VENTURE_REWARDS: CachedSliceByData<VentureReward> =
    LazyLock::new(|| RwLock::new(Vec::new()));

fn compute_venture_rewards(data: &Data) -> Vec<VentureReward> {
    let mut rewards: Vec<VentureReward> = data
        .retainer_tasks
        .iter()
        .filter(|(_, task)| !task.is_random)
        .filter_map(|(id, task)| {
            let normal = data
                .retainer_task_normals
                .get(&RetainerTaskNormalId(task.task))?;
            if normal.item == 0 || normal.quantity_0 == 0 {
                return None;
            }
            data.items.get(&ItemId(normal.item))?;
            Some(VentureReward {
                task: *id,
                item: ItemId(normal.item),
                quantity: normal.quantity_0,
                level: task.retainer_level,
                class_job_category: ClassJobCategoryId(task.class_job_category),
            })
        })
        .collect();
    rewards.sort_by_key(|r| r.task.0);
    rewards
}

/// Every fixed-reward venture, sorted by task id so callers and SSR agree on
/// order. Random ventures (quick explorations) have no fixed item and are
/// skipped, as are placeholder rows with no item or quantity.
pub fn venture_rewards(data: &'static Data) -> Vec<VentureReward> {
    cached_slice_for_data(&VENTURE_REWARDS, data, compute_venture_rewards).to_vec()
}

/// Every NPC `/npc/:id` has a page for — a gil shop, an exchange (special
/// shop) or a collectables counter, the same three indexes the sitemap
/// walks — sorted and deduplicated so callers and SSR agree on order.
pub fn shop_npcs(data: &Data) -> Vec<ENpcResidentId> {
    let mut ids: Vec<ENpcResidentId> = data
        .gil_shop_npcs
        .values()
        .chain(data.special_shop_npcs.values())
        .chain(data.collectables_shop_npcs.values())
        .flatten()
        .copied()
        .collect();
    ids.sort_by_key(|id| id.0);
    ids.dedup();
    ids
}

// Sort by NPC, then by item. A vendor can list the same item in several
// shops, including both a gil shop and a special shop.
static NPC_CATALOGS: CachedSliceByData<(i32, i32)> = LazyLock::new(|| RwLock::new(Vec::new()));

fn compute_npc_catalogs(data: &Data) -> Vec<(i32, i32)> {
    let mut catalog = Vec::new();
    let mut add = |npcs: &[ENpcResidentId], item: i32| {
        if item > 0 {
            catalog.extend(npcs.iter().map(|npc| (npc.0, item)));
        }
    };
    for (shop, npcs) in &data.gil_shop_npcs {
        if let Some(rows) = data.gil_shop_items.get(shop) {
            for row in rows {
                add(npcs, row.item);
            }
        }
    }
    for (shop, npcs) in &data.special_shop_npcs {
        if let Some(shop) = data.special_shops.get(shop) {
            for (item, _) in shop.entries().flat_map(|entry| entry.receive) {
                add(npcs, item.0);
            }
        }
    }
    catalog.sort_unstable();
    catalog.dedup();
    catalog
}

/// Distinct other items the NPC sells or gives in exchange. Look up the
/// vendor's range in the shared pack index even when several offers repeat it.
pub fn other_catalog_item_count(
    data: &'static Data,
    npc: ENpcResidentId,
    current: ItemId,
) -> usize {
    let catalog = cached_slice_for_data(&NPC_CATALOGS, data, compute_npc_catalogs);
    let start = catalog.partition_point(|&(id, _)| id < npc.0);
    let end = catalog.partition_point(|&(id, _)| id <= npc.0);
    let items = &catalog[start..end];
    items.len() - usize::from(items.binary_search(&(npc.0, current.0)).is_ok())
}

/// Zone label for a placement in the current locale: the territory's place
/// name, plus the map's sub-area when it has one (`Ul'dah - Steps of Thal ·
/// Merchant Strip`).
pub fn placement_label(data: &Data, placement: &NpcPlacement) -> String {
    let name = |id: i32| {
        data.place_names
            .get(&PlaceNameId(id))
            .map(|p| p.name.as_str())
            .filter(|n| !n.is_empty())
    };
    let zone = data
        .territory_types
        .get(&TerritoryTypeId(placement.territory.0))
        .and_then(|t| name(t.place_name))
        .or_else(|| {
            data.maps
                .get(&MapId(placement.map.0))
                .and_then(|m| name(m.place_name))
        });
    let sub = data
        .maps
        .get(&MapId(placement.map.0))
        .and_then(|m| name(m.place_name_sub));
    match (zone, sub) {
        (Some(zone), Some(sub)) if zone != sub => format!("{zone} · {sub}"),
        (Some(zone), _) => zone.to_string(),
        (None, Some(sub)) => sub.to_string(),
        (None, None) => String::new(),
    }
}

/// Zone of the NPC's first placement, as the NPC page labels it, or empty
/// when the client layout files place it nowhere.
pub fn npc_zone(data: &Data, npc: ENpcResidentId) -> String {
    data.npc_placements
        .get(&npc)
        .and_then(|placements| placements.first())
        .map(|placement| placement_label(data, placement))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> &'static Data {
        xiv_gen_db::data()
    }

    fn name(id: ItemId) -> &'static str {
        data().items.get(&id).map(|i| i.name.as_str()).unwrap_or("")
    }

    #[test]
    fn exchange_currencies_are_the_cost_side_not_the_received_side() {
        let currencies = exchange_currencies(data());
        let names: Vec<_> = currencies.iter().map(|id| name(*id)).collect();
        // Paid in special shops that sell marketable goods.
        assert!(names.contains(&"Wolf Mark"), "{names:?}");
        assert!(names.contains(&"Fae Fancy"), "{names:?}");
        // Received from a special shop and never spent in one: a mount from a
        // MGP shop is an item, not a currency, whatever category it sits in.
        assert!(!names.contains(&"Fenrir Horn"), "{names:?}");
    }

    #[test]
    fn exchange_currencies_exclude_gil_and_mgp_and_are_unique_sorted() {
        let currencies = exchange_currencies(data());
        let names: Vec<_> = currencies.iter().map(|id| name(*id)).collect();
        assert!(!names.contains(&"Gil"));
        assert!(!names.contains(&"MGP"));
        let mut sorted = currencies.clone();
        sorted.sort_by_key(|id| id.0);
        sorted.dedup();
        assert_eq!(currencies, sorted);
    }

    #[test]
    fn venture_rewards_skip_random_and_empty_tasks_and_are_sorted() {
        let rewards = venture_rewards(data());
        assert!(!rewards.is_empty());
        for reward in &rewards {
            let task = &data().retainer_tasks[&reward.task];
            assert!(!task.is_random, "random task {} listed", reward.task.0);
            assert!(reward.item.0 != 0 && reward.quantity != 0);
            assert!(data().items.contains_key(&reward.item));
        }
        let ids: Vec<_> = rewards.iter().map(|r| r.task.0).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted);
    }

    #[test]
    fn a_known_hunting_venture_is_listed() {
        // Aldgoat Skin is a classic hunting venture reward.
        let rewards = venture_rewards(data());
        assert!(rewards.iter().any(|r| name(r.item) == "Aldgoat Skin"));
    }

    #[test]
    fn filter_key_round_trips() {
        for scrip in [
            ScripType::OrangeCrafters,
            ScripType::OrangeGatherers,
            ScripType::PurpleCrafters,
            ScripType::PurpleGatherers,
            ScripType::WhiteCrafters,
            ScripType::WhiteGatherers,
        ] {
            let key = scrip.filter_key().expect("named scrip has a key");
            assert_eq!(ScripType::from_filter_key(key), Some(scrip));
        }
        assert_eq!(ScripType::Other(9).filter_key(), None);
    }

    #[test]
    fn every_live_crafter_scrip_resolves_to_one_currency_item() {
        for scrip in [ScripType::OrangeCrafters, ScripType::PurpleCrafters] {
            let id = scrip_item(data(), scrip).expect("scrip item exists");
            let item = &data().items[&id];
            assert_eq!(Some(item.name.as_str()), scrip.item_name());
            assert_eq!(item.item_ui_category, 100);
        }
        assert_eq!(scrip_item(data(), ScripType::Other(9)), None);
    }

    #[test]
    fn crafted_turn_ins_exist_and_gatherer_ones_are_marked() {
        let turn_ins = scrip_turn_ins(data());
        assert!(turn_ins.iter().any(|t| !t.scrip_type.is_gatherer()));
        assert!(turn_ins.iter().any(|t| t.scrip_type.is_gatherer()));
    }

    #[test]
    fn shop_npcs_are_unique_sorted_and_named() {
        let npcs = shop_npcs(data());
        assert!(!npcs.is_empty());
        let mut sorted = npcs.clone();
        sorted.sort_by_key(|id| id.0);
        sorted.dedup();
        assert_eq!(npcs, sorted);
        assert!(npcs.iter().any(|id| !npc_zone(data(), *id).is_empty()));
    }

    #[test]
    fn vendor_catalog_deduplicates_both_shop_types_before_excluding_the_current_item() {
        use xiv_gen::{
            GilShopId, GilShopItem, SpecialShopId, VendorAvailability, subrow_key::SubrowKey,
        };

        let npc = ENpcResidentId(1001617);
        let shop = SpecialShopId(1770488);
        let mut exchange = data().special_shops[&shop].clone();
        exchange.item_receive_0 = vec![39595, 39595, 0];
        exchange.item_receive_1 = vec![5057, 0, 0];
        let mut pack = Data::default();
        pack.special_shops.insert(shop, exchange);
        pack.special_shop_npcs.insert(shop, vec![npc]);
        let gil = GilShopId(1);
        let row = |item| GilShopItem {
            key_id: SubrowKey(gil, item),
            item,
            availability: VendorAvailability::Open,
        };
        pack.gil_shop_items
            .insert(gil, vec![row(5057), row(5111), row(0)]);
        pack.gil_shop_npcs.insert(gil, vec![npc, ENpcResidentId(2)]);
        let pack = Box::leak(Box::new(pack));
        assert_eq!(other_catalog_item_count(pack, npc, ItemId(39595)), 2);
        assert_eq!(other_catalog_item_count(pack, npc, ItemId(5057)), 2);
        assert_eq!(other_catalog_item_count(pack, npc, ItemId(1)), 3);
        assert_eq!(
            other_catalog_item_count(pack, ENpcResidentId(2), ItemId(5057)),
            1
        );
        assert_eq!(
            other_catalog_item_count(pack, ENpcResidentId(3), ItemId(5057)),
            0
        );
    }

    #[test]
    fn cached_exchange_currencies_and_venture_rewards_match_uncached_across_locales() {
        for lang in [
            xiv_gen::Language::En,
            xiv_gen::Language::Ja,
            xiv_gen::Language::De,
        ] {
            let locale_data = xiv_gen_db::data_for(lang);
            let expected_currencies = compute_exchange_currencies(locale_data);
            assert_eq!(
                exchange_currencies(locale_data),
                expected_currencies,
                "first currencies call mismatch for {lang:?}"
            );
            assert_eq!(
                exchange_currencies(locale_data),
                expected_currencies,
                "cached currencies call mismatch for {lang:?}"
            );

            let expected_ventures = compute_venture_rewards(locale_data);
            assert_eq!(
                venture_rewards(locale_data),
                expected_ventures,
                "first ventures call mismatch for {lang:?}"
            );
            assert_eq!(
                venture_rewards(locale_data),
                expected_ventures,
                "cached ventures call mismatch for {lang:?}"
            );
        }
    }
}
