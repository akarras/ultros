//! A price can come from the home world, the ingredient market or the
//! reference sale market. Overlapping scopes and windows share a snapshot.
use super::*;
use crate::web::agent::{db_selector, snapshot_cheapest_map};
use futures::{StreamExt, stream};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use ultros_api_types::cheapest_listings::CheapestListingsMap;
use ultros_calc::{formula::BuyScope, pricing::StatsIndex};

pub(super) struct Demand {
    books: HashSet<BuyScope>,
    history: HashSet<(BuyScope, u16)>,
}

impl Demand {
    pub fn new(buy: BuyScope, revenue: BuyScope) -> Self {
        Self {
            books: HashSet::from([BuyScope::World, buy, revenue]),
            history: HashSet::new(),
        }
    }

    pub fn require(&mut self, scope: BuyScope, days: u16) {
        self.history.insert((scope, days));
    }

    pub async fn fetch(mut self, state: &WebState, q: &market::Scan, world: &str) -> Option<Feeds> {
        let home = state.world_helper.lookup_world_by_name(world)?;
        let dc = state
            .world_helper
            .get_datacenters(&home)
            .into_iter()
            .next()?
            .name
            .as_str();
        let region = state.world_helper.get_region(home).name.as_str();
        let name = move |scope| match scope {
            BuyScope::World => world,
            BuyScope::Datacenter => dc,
            BuyScope::Region => region,
        };
        // Seven-day context can fall back to the recent feed. Any other
        // window that fails is reported to the caller, which downgrades
        // sale prices to listings the same way the classic grid does.
        let context = (BuyScope::World, 7);
        let required = !self.history.insert(context);
        let prices = stream::iter(self.books)
            .map(|scope| async move {
                let selected = state.world_helper.lookup_world_by_name(name(scope))?;
                let book = snapshot_cheapest_map(state, &db_selector(&selected))
                    .await
                    .ok()?;
                Some((scope, book))
            })
            .buffer_unordered(2)
            .collect::<Vec<_>>();
        let stats = stream::iter(self.history)
            .map(|(scope, days)| async move {
                let existing = if scope == BuyScope::World {
                    q.snapshot.as_ref().and_then(|m| m.sales(days))
                } else {
                    None
                };
                let values = match existing {
                    Some(sales) => sales,
                    None => recipes::stats(state, name(scope), days).await.map(Arc::new),
                };
                ((scope, days), values)
            })
            .buffer_unordered(2)
            .collect::<Vec<_>>();
        let (prices, stats) = futures::join!(prices, stats);
        let books = prices.into_iter().collect::<Option<HashMap<_, _>>>()?;
        let mut history = HashMap::new();
        let mut unavailable = false;
        for (window, index) in stats {
            if let Some(index) = index {
                history.insert(window, index);
            } else if window != context || required {
                unavailable = true;
            }
        }
        Some(Feeds {
            books,
            history,
            unavailable,
        })
    }
}

pub(super) struct Feeds {
    pub books: HashMap<BuyScope, CheapestListingsMap>,
    history: HashMap<(BuyScope, u16), Arc<StatsIndex>>,
    /// A requested sale history window failed. Only the optional seven-day
    /// context is exempt: it has its own recent-sales fallback and note.
    unavailable: bool,
}

impl Feeds {
    pub fn stats(&self, scope: BuyScope, days: u16) -> Option<&StatsIndex> {
        self.history.get(&(scope, days)).map(Arc::as_ref)
    }

    pub fn history_unavailable(&self) -> bool {
        self.unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use BuyScope::*;
    #[test]
    fn every_overlap_is_loaded_once_per_scope_and_window() {
        for buy in [World, Datacenter, Region] {
            for sell in [World, Datacenter, Region] {
                let mut d = Demand::new(buy, sell);
                for scope in [buy, sell, World] {
                    d.require(scope, 7);
                    d.require(scope, 7);
                    d.require(scope, 30);
                }
                assert_eq!(
                    d.books.len(),
                    1 + usize::from(buy != World) + usize::from(sell != World && sell != buy)
                );
                assert_eq!(d.history.len(), 2 * d.books.len());
            }
        }
    }
}
