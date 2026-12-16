//! Shared sales and listing columns. Query only feeds that a visible column,
//! hidden filter or sort key requires, before taking the requested page.
use super::*;
use crate::web::agent::{decode_market_json, shared_heavy_semaphore};
use futures::{StreamExt, stream};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use ultros_api_types::listing_stats::{
    BulkListingStats, BulkListingStatsColumnar, ItemListingStats,
};
use ultros_app::market_report::{Feed, Observation, field, fields};
use ultros_calc::pricing::StatsIndex;
use ultros_grid_core::{metrics::GridValue, units::Unit};

static EXTRA: LazyLock<Vec<(&'static str, String)>> = LazyLock::new(|| {
    fields()
        .map(|f| (f.id(), f.label()))
        .chain(ultros_app::market_report::visible_columns())
        .collect()
});
pub(super) fn columns() -> impl Iterator<Item = (&'static str, &'static str)> {
    EXTRA.iter().map(|(id, label)| (*id, label.as_str()))
}

// A tool picks its own quality, scope and price basis. In particular,
// exchange rewards are always NQ, even when an HQ listing costs less.
#[derive(Clone, Copy, Debug)]
pub(super) struct Subject {
    pub item_id: i32,
    pub hq: bool,
    pub world: Option<i32>,
    pub price: Option<i32>,
    pub prices_loaded: bool,
}

type ListingIndex = HashMap<(i32, bool), ItemListingStats>;
async fn listings(state: &WebState, name: &str, days: Option<u16>) -> Option<ListingIndex> {
    let response = state
        .market_client
        .listing_stats(name, days, Some("columnar"), &HeaderMap::new())
        .await
        .ok()?;
    let columns: BulkListingStatsColumnar = decode_market_json(response).await.ok()?;
    let count = columns.item_id.len();
    let stats = BulkListingStats::from(columns);
    if stats.stats.len() != count {
        return None;
    }
    Some(
        stats
            .stats
            .into_iter()
            .map(|s| ((s.item_id, s.hq), s))
            .collect(),
    )
}

fn required<'a>(keys: impl Iterator<Item = &'a str>, days: u16) -> HashSet<Feed> {
    keys.filter_map(field)
        .filter_map(|f| f.feed(days))
        .collect()
}

/// Share the names across rows, including the buying-area locations that
/// are independent of the market used for the sales report.
pub(super) type Locations = HashMap<i32, Arc<(String, String)>>;

pub(super) fn locations(state: &WebState) -> Locations {
    state
        .world_helper
        .world_data()
        .regions
        .iter()
        .flat_map(|r| &r.datacenters)
        .flat_map(|dc| {
            dc.worlds
                .iter()
                .map(move |w| (w.id, Arc::new((w.name.clone(), dc.name.clone()))))
        })
        .collect()
}

pub(super) struct Market {
    pub(super) name: String,
    pub(super) worlds: Locations,
    single: bool,
    days: u16,
    now: i64,
    sales: HashMap<u16, Arc<StatsIndex>>,
    listings: Option<ListingIndex>,
    unavailable: HashSet<Feed>,
}

impl Market {
    pub(super) async fn load<'b>(
        state: &WebState,
        name: &str,
        days: u16,
        keys: impl Iterator<Item = &'b str>,
    ) -> Option<Self> {
        let mut needed = required(keys, days);
        let mut result = Self {
            name: name.to_owned(),
            worlds: locations(state),
            single: state
                .world_helper
                .lookup_world_by_name(name)?
                .as_world()
                .is_some(),
            days,
            now: chrono::Utc::now().timestamp(),
            sales: HashMap::new(),
            listings: None,
            unavailable: HashSet::new(),
        };
        if needed.is_empty() {
            return Some(result);
        }
        // The windowed response already includes the current listing columns.
        // Bound both cross-request work and the number of windows in flight.
        let _permit = shared_heavy_semaphore()
            .clone()
            .acquire_owned()
            .await
            .ok()?;
        let history = needed.remove(&Feed::History(days));
        let current = needed.remove(&Feed::Listings);
        let sales = stream::iter(needed.into_iter().filter_map(|feed| match feed {
            Feed::Sales(days) => Some(days),
            _ => None,
        }))
        .map(|window| async move { (window, analysis::recipes::stats(state, name, window).await) })
        .buffer_unordered(2)
        .collect::<Vec<_>>();
        let book = async {
            if !history && !current {
                return None;
            }
            listings(state, name, history.then_some(days)).await
        };
        let (sales, book) = tokio::join!(sales, book);
        for (window, index) in sales {
            if let Some(index) = index {
                result.sales.insert(window, Arc::new(index));
            } else {
                result.unavailable.insert(Feed::Sales(window));
            }
        }
        result.listings = book;
        if history && result.listings.is_none() {
            result.unavailable.insert(Feed::History(days));
            if current {
                result.listings = listings(state, name, None).await;
            }
        }
        if current && result.listings.is_none() {
            result.unavailable.insert(Feed::Listings);
        }
        Some(result)
    }

    /// Recipes can reuse an already requested home/sales window and must
    /// not issue a second request if the first one failed.
    pub(super) fn sales(&self, days: u16) -> Option<Option<Arc<StatsIndex>>> {
        if self.unavailable.contains(&Feed::Sales(days)) {
            Some(None)
        } else {
            self.sales.get(&days).cloned().map(Some)
        }
    }
    pub(super) fn unavailable(&self, key: &str) -> bool {
        field(key)
            .and_then(|c| c.feed(self.days))
            .is_some_and(|f| self.unavailable.contains(&f))
    }
    pub(super) fn warnings(&self) -> Vec<String> {
        let mut notices: Vec<_> = self
            .unavailable
            .iter()
            .map(|feed| match feed {
                Feed::Sales(days) => format!("{days}d sales"),
                Feed::Listings => "current listings".into(),
                Feed::History(days) => format!("{days}d listing history"),
            })
            .collect();
        notices.sort();
        notices
    }
    pub(super) fn place(&self, id: Option<i32>) -> Option<&str> {
        id.and_then(|world| self.worlds.get(&world).map(|p| p.0.as_str()))
    }
    pub(super) fn measure(&self, row: Subject, id: &str) -> GridValue {
        let key = (row.item_id, row.hq);
        let place = row.world.and_then(|world| self.worlds.get(&world));
        let Some(column) = field(id) else {
            return GridValue::Missing;
        };
        let feed = column.feed(self.days);
        if feed.is_some_and(|f| self.unavailable.contains(&f))
            || (!row.prices_loaded && !matches!(id, "market-subject" | "market-scope"))
        {
            return GridValue::Unavailable;
        }
        let stats = match feed {
            Some(Feed::Sales(days)) => self.sales.get(&days).and_then(|s| s.get(&key)).copied(),
            _ => None,
        };
        column.value(Observation {
            name: item_name(row.item_id),
            market: &self.name,
            world: place.map(|p| p.0.as_str()),
            datacenter: place.map(|p| p.1.as_str()),
            trend_world: self
                .single
                .then_some(self.name.as_str())
                .or_else(|| place.map(|p| p.0.as_str())),
            hq: key.1,
            price: row.price,
            stats,
            listings: self.listings.as_ref().and_then(|s| s.get(&key)),
            fetched_unix: self.now,
        })
    }
    pub(super) fn format(&self, row: Subject, id: &str) -> (String, &'static str) {
        let Some(column) = field(id) else {
            return ("—".into(), "tc-dim");
        };
        let value = self.measure(row, id);
        let style = match &value {
            GridValue::Unavailable | GridValue::Missing | GridValue::Pending => "tc-dim",
            GridValue::Number(_) if column.unit() == Unit::Gil => "tc-gil",
            GridValue::Text(check)
                if id == "market-listing-assessment" && check == "suspicious" =>
            {
                "tc-loss"
            }
            _ => "",
        };
        (column.format(value), style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_simple_explorer_never_demands_statistics() {
        assert!(
            required(
                [
                    "name",
                    "ilvl",
                    "price",
                    "hq",
                    "world",
                    "vendor",
                    "market-quality"
                ]
                .into_iter(),
                7
            )
            .is_empty()
        );
        let keys = [
            "market-sale-median",
            "market-sale-avg-7",
            "market-sales-30",
            "market-last-sold",
            "market-alive",
            "market-floor-min",
        ];
        assert_eq!(
            required(keys.into_iter(), 7),
            HashSet::from([
                Feed::Sales(7),
                Feed::Sales(30),
                Feed::Listings,
                Feed::History(7)
            ])
        );
    }
}
