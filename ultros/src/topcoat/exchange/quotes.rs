//! Index immutable shop data once. Distinguish otherwise identical offers
//! with different side costs or bonus rewards. Market snapshots stay local
//! to the request.
use super::*;
use crate::web::agent::{decode_market_json, prices_for_items, shared_heavy_semaphore};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{LazyLock, OnceLock};
use ultros_api_types::recent_sales::{RecentSalesColumnar, Sales};
use ultros_app::{ExchangeQuote, exchange_quote, i18n::Locale};
use xiv_gen::SpecialShopEntry;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Trade {
    pub item: i32,
    pub currency: u32,
    pub receives: u32,
    pub extras: Vec<(i32, u32)>,
    pub bonus: Vec<(i32, u32)>,
}

pub(super) struct Offer {
    pub trade: Trade,
    pub shops: String,
    pub vendors: Vec<(i32, &'static str)>,
}

fn merge(items: &[(ItemId, u32)]) -> Option<BTreeMap<i32, u32>> {
    let mut values = BTreeMap::<i32, u32>::new();
    for &(item, n) in items {
        if item.0 <= 0 || n == 0 {
            continue;
        }
        let amount = values.entry(item.0).or_default();
        *amount = amount.checked_add(n)?;
    }
    Some(values)
}

fn trade(row: &SpecialShopEntry, key: i32, marketable: impl Fn(ItemId) -> bool) -> Option<Trade> {
    let mut costs = merge(&row.cost)?;
    let currency = costs.remove(&key)?;
    // Use classic's first marketable reward as the revenue basis. Show other
    // outputs without adding speculative income a second time.
    let item = row
        .receive
        .iter()
        .find(|(id, count)| *count > 0 && marketable(*id))?
        .0
        .0;
    let mut rewards = merge(&row.receive)?;
    Some(Trade {
        item,
        currency,
        receives: rewards.remove(&item)?,
        extras: costs.into_iter().collect(),
        bonus: rewards.into_iter().collect(),
    })
}

#[derive(Default)]
struct Shops {
    titles: BTreeSet<&'static str>,
    vendors: BTreeSet<(i32, &'static str)>,
}

pub(super) static CURRENCIES: LazyLock<Vec<ItemId>> =
    LazyLock::new(|| ultros_game_sources::exchange_currencies(xiv_gen_db::data()));

static OFFERS_BY_LOCALE: [OnceLock<BTreeMap<i32, Vec<Offer>>>; 7] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];

pub(super) fn offers_for(locale: Locale) -> &'static BTreeMap<i32, Vec<Offer>> {
    OFFERS_BY_LOCALE[i18n::locale_index(locale)].get_or_init(|| build_offers(locale))
}

fn build_offers(locale: Locale) -> BTreeMap<i32, Vec<Offer>> {
    let data = i18n::data_for_locale(locale);
    let english = xiv_gen_db::data();
    let keys = CURRENCIES.iter().map(|k| k.0).collect::<HashSet<_>>();
    let mut index = BTreeMap::<i32, BTreeMap<Trade, Shops>>::new();
    for en_shop in english.special_shops.values() {
        let shop_title = data
            .special_shops
            .get(&en_shop.key_id)
            .map(|s| s.name.as_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(en_shop.name.as_str());
        for row in en_shop.entries() {
            for (key, count) in &row.cost {
                if *count == 0 || !keys.contains(&key.0) {
                    continue;
                }
                let Some(t) = trade(&row, key.0, |item| {
                    english
                        .items
                        .get(&item)
                        .is_some_and(|i| i.item_search_category > 0)
                }) else {
                    continue;
                };
                let shops = index.entry(key.0).or_default().entry(t).or_default();
                if !shop_title.is_empty() {
                    shops.titles.insert(shop_title);
                }
                for id in english
                    .special_shop_npcs
                    .get(&en_shop.key_id)
                    .into_iter()
                    .flatten()
                {
                    let npc_name = data
                        .e_npc_residents
                        .get(id)
                        .map(|npc| npc.singular.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| {
                            english
                                .e_npc_residents
                                .get(id)
                                .map(|npc| npc.singular.as_str())
                                .filter(|s| !s.trim().is_empty())
                        });
                    if let Some(name) = npc_name {
                        shops.vendors.insert((id.0, name));
                    }
                }
            }
        }
    }
    index
        .into_iter()
        .map(|(currency, offers)| {
            let rows = offers
                .into_iter()
                .map(|(trade, shops)| Offer {
                    trade,
                    shops: shops.titles.into_iter().collect::<Vec<_>>().join(" · "),
                    vendors: shops.vendors.into_iter().collect(),
                })
                .collect();
            (currency, rows)
        })
        .collect()
}

pub(super) struct Row {
    pub offer: &'static Offer,
    pub subject: report::Subject,
    pub quote: Option<ExchangeQuote>,
    pub trades: i32,
}

// Read only the NQ samples for these rewards. Avoid materializing every sale
// as a date or building a second whole-world map just to discard it.
fn selected_sales(
    batch: RecentSalesColumnar,
    needed: &HashSet<i32>,
) -> Option<HashMap<i32, Vec<Sales>>> {
    let RecentSalesColumnar {
        item_id,
        hq,
        count,
        price,
        sold_unix,
    } = batch;
    if item_id.len() != hq.len() || hq.len() != count.len() || price.len() != sold_unix.len() {
        return None;
    }
    let mut from = 0usize;
    let mut result = HashMap::new();
    for ((id, is_hq), n) in item_id.into_iter().zip(hq).zip(count) {
        let end = from.checked_add(n as usize)?;
        if end > price.len() {
            return None;
        }
        if !is_hq && needed.contains(&id) {
            let mut sample = Vec::with_capacity(n as usize);
            for i in from..end {
                sample.push(Sales {
                    price_per_unit: price[i],
                    sale_date: chrono::DateTime::from_timestamp(sold_unix[i], 0)?.naive_utc(),
                });
            }
            result.insert(id, sample);
        }
        from = end;
    }
    (from == price.len()).then_some(result)
}

async fn sales(
    state: &WebState,
    world: &str,
    ids: &HashSet<i32>,
) -> Option<HashMap<i32, Vec<Sales>>> {
    let _permit = shared_heavy_semaphore().acquire().await.ok()?;
    let response = state
        .market_client
        .recent_sales(world, Some("columnar"), &HeaderMap::new())
        .await
        .ok()?;
    selected_sales(decode_market_json(response).await.ok()?, ids)
}

pub(super) async fn load(
    state: &WebState,
    world: &str,
    currency: i32,
    amount: i32,
    locale: Locale,
) -> Option<Vec<Row>> {
    let offers = offers_for(locale).get(&currency)?;
    let ids = offers.iter().map(|o| o.trade.item).collect::<HashSet<_>>();
    let (samples, prices) = tokio::join!(
        sales(state, world, &ids),
        prices_for_items(state, world, ids.iter().copied().collect())
    );
    let samples = samples?;
    let prices = prices.ok()?;
    let now = chrono::Utc::now().naive_utc();
    let world = Some(
        state
            .world_helper
            .lookup_world_by_name(world)?
            .as_world()?
            .id,
    );
    Some(
        offers
            .iter()
            .map(|offer| {
                let t = &offer.trade;
                let price = prices.find_matching_listings(t.item).lq.map(|q| q.price);
                let quote = samples.get(&t.item).and_then(|sample| {
                    exchange_quote(amount, t.currency, t.receives, sample, price, now)
                });
                Row {
                    offer,
                    quote,
                    trades: (amount as u32 / t.currency) as i32,
                    subject: report::Subject {
                        item_id: t.item,
                        world,
                        price,
                        hq: false,
                        prices_loaded: true,
                    },
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_trades_show_all_other_costs_and_rewards_and_combine_repeated_slots() {
        let raw = SpecialShopEntry {
            slot: 0,
            cost: vec![(ItemId(50), 10), (ItemId(80), 7), (ItemId(50), 4)],
            receive: vec![(ItemId(90), 1), (ItemId(70), 3)],
        };
        let expected = Trade {
            item: 70,
            currency: 14,
            receives: 3,
            extras: vec![(80, 7)],
            bonus: vec![(90, 1)],
        };
        assert_eq!(trade(&raw, 50, |id| id.0 == 70), Some(expected));
        assert!(trade(&raw, 99, |_| true).is_none());
    }

    #[test]
    fn sales_keep_only_the_right_quality_for_requested_rewards_and_check_alignment() {
        let mut batch = RecentSalesColumnar {
            item_id: vec![1, 2, 2],
            hq: vec![false, true, false],
            count: vec![1, 1, 2],
            price: vec![3, 4, 10, 11],
            sold_unix: vec![120, 100, 80, 70],
        };
        let wanted = HashSet::from([2]);
        let results = selected_sales(batch.clone(), &wanted).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[&2][0].price_per_unit, 10);
        assert_eq!(results[&2][1].sale_date.and_utc().timestamp(), 70);
        batch.count[0] += 1;
        assert!(selected_sales(batch, &wanted).is_none());
    }

    #[test]
    fn exchange_index_covers_every_currency_on_the_landing_page() {
        let en = offers_for(Locale::en);
        let ja = offers_for(Locale::ja);
        assert!(!en.is_empty());
        assert_eq!(en.len(), ja.len());
        for key in CURRENCIES.iter() {
            assert!(
                en.get(&key.0).is_some_and(|rows| !rows.is_empty()),
                "{}",
                key.0
            );
            assert!(
                ja.get(&key.0).is_some_and(|rows| !rows.is_empty()),
                "ja {}",
                key.0
            );
        }
    }
}
