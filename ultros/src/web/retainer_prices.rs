//! Price only what this account has for sale. The browser used to download
//! an entire price table per world on every debounced listing event.
use super::{ApiError, AuthDiscordUser, UltrosDb};
use axum::{Json, extract::State, http::header, response::IntoResponse};
use std::collections::{BTreeSet, HashMap};
use ultros_api_types::{
    cheapest_listings::{CheapestListingData, PriceSummary},
    user::{RetainerListing, UserRetainerListings},
};
use ultros_app::api::{UndercutData, UndercutReport};

type Pair = (i32, i32);

#[derive(Default)]
pub(crate) struct RetainerPrices {
    pub(crate) owned: UserRetainerListings,
    /// Include listings that currently have the lowest price. They can be
    /// undercut between now and the next live event.
    pub(crate) listed: Vec<Pair>,
    prices: HashMap<Pair, PriceSummary>,
}

impl RetainerPrices {
    pub(crate) async fn read(db: &UltrosDb, owner: i64) -> Result<Self, ApiError> {
        let owned = db.website_retainer_listings(owner).await?;
        let listed: BTreeSet<Pair> = owned
            .retainers
            .iter()
            .flat_map(|(_, group)| group)
            .flat_map(|(_, offers)| offers)
            .map(|offer| (offer.world_id, offer.item_id))
            .collect();
        let worlds: Vec<i32> = listed
            .iter()
            .map(|p| p.0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let items: Vec<i32> = listed
            .iter()
            .map(|p| p.1)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut prices = HashMap::with_capacity(listed.len());
        // Usually one read, even with several characters. Keep an anomalous
        // import below PostgreSQL's bound-parameter limit.
        for batch in items.chunks(8192) {
            for row in db.cheapest_listings_for_items(&worlds, batch).await? {
                let key = (row.world_id, row.item_id);
                if !listed.contains(&key) {
                    continue;
                }
                let entry = prices
                    .entry(key)
                    .or_insert(PriceSummary { lq: None, hq: None });
                let quote = Some(CheapestListingData {
                    world_id: row.world_id,
                    price: row.price_per_unit,
                });
                if row.hq {
                    entry.hq = quote;
                } else {
                    entry.lq = quote;
                }
            }
        }
        Ok(Self {
            owned,
            listed: listed.into_iter().collect(),
            prices,
        })
    }

    pub(crate) fn cheapest(&self, offer: &RetainerListing) -> Option<i32> {
        competing_price(&self.prices, offer)
    }

    fn report(self) -> UndercutReport {
        let Self {
            owned,
            prices,
            listed,
        } = self;
        let undercuts = owned
            .retainers
            .into_iter()
            .map(|(character, group)| {
                let retainers = group
                    .into_iter()
                    .map(|(retainer, offers)| {
                        let rows = offers
                            .into_iter()
                            .filter_map(|current| {
                                let cheapest = competing_price(&prices, &current)?;
                                (current.price_per_unit > cheapest)
                                    .then_some(UndercutData { current, cheapest })
                            })
                            .collect();
                        (retainer, rows)
                    })
                    .collect();
                (character, retainers)
            })
            .collect();
        UndercutReport { undercuts, listed }
    }
}

// HQ listings compete only with other HQ listings. Someone looking to
// buy an NQ item can also choose a cheaper HQ one.
fn competing_price(prices: &HashMap<Pair, PriceSummary>, offer: &RetainerListing) -> Option<i32> {
    let summary = prices.get(&(offer.world_id, offer.item_id))?;
    if offer.hq {
        summary.hq.map(|l| l.price)
    } else {
        summary.lowest_gil()
    }
}

pub(crate) async fn undercuts(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    let result = RetainerPrices::read(&db, user.id as i64).await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(result.report()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::{retainer::Retainer, user::RetainerListingId};

    fn offer(hq: bool, price_per_unit: i32) -> RetainerListing {
        RetainerListing {
            id: RetainerListingId::InGame {
                revision: 2,
                slot: 1,
            },
            world_id: 63,
            retainer_id: 1,
            item_id: 5057,
            hq,
            price_per_unit,
            quantity: 3,
            timestamp: Default::default(),
        }
    }

    #[test]
    fn preserve_quality_world_ties_and_full_watch_set() {
        let mut data = RetainerPrices::default();
        let quote = |price| {
            Some(CheapestListingData {
                price,
                world_id: 63,
            })
        };
        data.prices.insert(
            (63, 5057),
            PriceSummary {
                lq: quote(91),
                hq: None,
            },
        );
        assert_eq!(data.cheapest(&offer(true, 104)), None);
        data.prices.insert(
            (63, 5057),
            PriceSummary {
                lq: quote(91),
                hq: quote(120),
            },
        );
        assert_eq!(data.cheapest(&offer(true, 104)), Some(120));
        data.prices.insert(
            (63, 5057),
            PriceSummary {
                lq: quote(91),
                hq: quote(88),
            },
        );
        assert_eq!(data.cheapest(&offer(false, 104)), Some(88));
        let other = RetainerListing {
            world_id: 73,
            ..offer(false, 200)
        };
        assert_eq!(data.cheapest(&other), None);
        data.listed = vec![(63, 5057), (73, 5057)];
        data.owned.retainers.push((
            None,
            vec![(
                Retainer::default(),
                vec![offer(true, 88), offer(false, 89), other],
            )],
        ));
        let report = data.report();
        assert_eq!(report.listed, [(63, 5057), (73, 5057)]);
        let rows = &report.undercuts[0].1[0].1;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cheapest, 88);
        assert_eq!(rows[0].current, offer(false, 89));
    }
}
