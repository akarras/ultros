//! Synchronous access to the grid's column definitions and calculations.
//! No signals, browser clock, localization context or per-row requests.
//! The server supplies an exact-quality observation for the selected scope.
use super::*;
pub use super::{ResolvedPrice, resolve_price};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field(MarketMetric);

/// These traces are calculated only for the rows on screen, so the catalog
/// must not use them to filter or sort a whole market.
pub fn visible_columns() -> impl Iterator<Item = (&'static str, String)> {
    visible_columns_in(crate::i18n::Locale::en)
}

/// Localized variant of [`visible_columns`].
pub fn visible_columns_in(
    locale: crate::i18n::Locale,
) -> impl Iterator<Item = (&'static str, String)> {
    market_metrics()
        .filter(|m| m.partial())
        .map(move |m| (m.id(), Field(m).label_in(locale)))
}
pub fn floor_batches(items: &[(i32, bool)], now: i64) -> impl Iterator<Item = FloorHistoryRequest> {
    floor_requests(items, now)
        .into_iter()
        .map(|(_, request)| request)
}
pub fn floor_points(series: &ItemFloorHistory) -> Vec<u32> {
    floor_spark(series).points
}

pub fn fields() -> impl Iterator<Item = Field> {
    market_metrics().filter(|m| !m.partial()).map(Field)
}

pub fn field(id: &str) -> Option<Field> {
    metric_by_id(id).filter(|m| !m.partial()).map(Field)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feed {
    Sales(u16),
    Listings,
    History(u16),
}

pub struct Observation<'a> {
    pub name: &'a str,
    pub market: &'a str,
    pub world: Option<&'a str>,
    pub datacenter: Option<&'a str>,
    pub trend_world: Option<&'a str>,
    pub hq: bool,
    pub price: Option<i32>,
    pub stats: Option<ItemSaleStats>,
    pub listings: Option<&'a ItemListingStats>,
    pub fetched_unix: i64,
}

impl Field {
    pub fn id(self) -> &'static str {
        self.0.id()
    }
    pub fn unit(self) -> Unit {
        self.0.unit()
    }
    pub fn is_text(self) -> bool {
        self.0.text()
    }
    pub fn feed(self, days: u16) -> Option<Feed> {
        let selected = Window::ALL.into_iter().find(|w| w.days() == days)?;
        match self.0 {
            MarketMetric::Listings(_) => Some(Feed::Listings),
            MarketMetric::ListingWindow(_) => Some(Feed::History(days)),
            m => m.window(selected).map(|w| Feed::Sales(w.days())),
        }
    }
    pub fn value(self, observation: Observation<'_>) -> GridValue {
        let o = observation;
        let text = |s: Option<&str>| {
            s.filter(|s| !s.is_empty())
                .map_or(GridValue::Missing, |s| GridValue::Text(s.to_string()))
        };
        match self.0 {
            MarketMetric::Subject => text(Some(o.name)),
            MarketMetric::Scope => text(Some(o.market)),
            MarketMetric::Quality => text(Some(if o.hq { "HQ" } else { "NQ" })),
            MarketMetric::World => text(o.world),
            MarketMetric::Datacenter => text(o.datacenter),
            MarketMetric::TrendWorld => text(o.trend_world),
            MarketMetric::Listing => number(o.price.filter(|v| *v > 0).map(f64::from)),
            MarketMetric::ListingAssessment => {
                listing_assessment(o.price, o.stats.map(|s| s.median_price))
            }
            MarketMetric::Listings(kind) => listing_value(kind, o.listings, o.fetched_unix),
            MarketMetric::ListingWindow(kind) => listing_window_value(kind, o.listings),
            metric => stats_value(metric, o.stats),
        }
    }

    pub fn format(self, value: GridValue) -> String {
        match value {
            GridValue::Text(s) => s,
            GridValue::Pending | GridValue::Unavailable | GridValue::Missing => "—".to_string(),
            value => display_value(self.0, value),
        }
    }

    /// Compact English labels for the server's table and column menu. A
    /// pinned column identifies its period even when the current one changes.
    pub fn label(self) -> String {
        self.label_in(crate::i18n::Locale::en)
    }

    /// Localized label for the server's table and column menu.
    /// Keeps the compact English strings verbatim for `Locale::en`.
    pub fn label_in(self, locale: crate::i18n::Locale) -> String {
        use crate::i18n::{Locale, td_string};
        if locale == Locale::en {
            let stat = |kind| match kind {
                StatKind::Min => "Lowest sale",
                StatKind::Median => "Median sale",
                StatKind::Average => "Mean sale",
                StatKind::SalesPerDay => "Sales/day",
                StatKind::Cadence => "Hours per sale",
                StatKind::Units => "Units sold",
                StatKind::Sales => "Sales",
                StatKind::Vwap => "Volume-weighted price",
                StatKind::GilVolume => "Gil traded",
            };
            return match self.0 {
                MarketMetric::Stat(kind, w) => format!("{} · {}d", stat(kind), w.days()),
                MarketMetric::Follow(kind) => stat(kind).to_string(),
                MarketMetric::Subject => "Market item".to_string(),
                MarketMetric::Scope => "Market".to_string(),
                MarketMetric::Quality => "Quality".to_string(),
                MarketMetric::World => "Listing world".to_string(),
                MarketMetric::Datacenter => "Data center".to_string(),
                MarketMetric::Listing => "Lowest listing".to_string(),
                MarketMetric::ListingAssessment => "Price check".to_string(),
                MarketMetric::LastSold => "Last sale · 7d".to_string(),
                MarketMetric::Confidence => "Confidence · 7d".to_string(),
                MarketMetric::TrendWorld => "Trend world".to_string(),
                MarketMetric::Listings(k) => match k {
                    ListingKind::Alive => "Listings",
                    ListingKind::AliveUnits => "Units listed",
                    ListingKind::Sellers => "Retainers",
                    ListingKind::MedianAge => "Median age",
                    ListingKind::OldestAge => "Oldest listing",
                }
                .to_string(),
                MarketMetric::ListingWindow(k) => match k {
                    ListingWindowKind::FloorMin => "Lowest floor",
                    ListingWindowKind::FloorMax => "Highest floor",
                    ListingWindowKind::Additions => "New listings",
                    ListingWindowKind::Removals => "Removed listings",
                    ListingWindowKind::TimeToSell => "Time to sell",
                    ListingWindowKind::DaysOfStock => "Days of stock",
                    ListingWindowKind::UndercutsPerDay => "Undercuts/day",
                    ListingWindowKind::UndercutMedian => "Median undercut",
                    ListingWindowKind::ListingHours => "Peak listing hour · UTC",
                    ListingWindowKind::UndercutHours => "Peak undercut hour · UTC",
                }
                .to_string(),
                MarketMetric::FloorTrend => "Listing floor · 30d".to_string(),
                MarketMetric::Trend7 => "Sales trend · 7d".to_string(),
                MarketMetric::Drift7 => "Change · 7d".to_string(),
            };
        }
        let stat = |kind| match kind {
            StatKind::Min => td_string!(locale, market_stat_sale_min),
            StatKind::Median => td_string!(locale, market_stat_sale_median),
            StatKind::Average => td_string!(locale, market_stat_sale_avg),
            StatKind::SalesPerDay => td_string!(locale, market_stat_sales_per_day),
            StatKind::Cadence => td_string!(locale, market_stat_cadence),
            StatKind::Units => td_string!(locale, market_stat_units),
            StatKind::Sales => td_string!(locale, market_stat_sales),
            StatKind::Vwap => td_string!(locale, market_stat_vwap),
            StatKind::GilVolume => td_string!(locale, market_stat_gil),
        };
        match self.0 {
            MarketMetric::Stat(kind, w) => {
                td_string!(
                    locale,
                    market_stat_window,
                    stat = stat(kind),
                    days = w.days()
                )
            }
            MarketMetric::Follow(kind) => stat(kind).to_string(),
            MarketMetric::Subject => td_string!(locale, market_subject).to_string(),
            MarketMetric::Scope => td_string!(locale, market_scope).to_string(),
            MarketMetric::Quality => td_string!(locale, market_quality).to_string(),
            MarketMetric::World => td_string!(locale, market_world).to_string(),
            MarketMetric::Datacenter => td_string!(locale, market_datacenter).to_string(),
            MarketMetric::Listing => td_string!(locale, market_listing).to_string(),
            MarketMetric::ListingAssessment => {
                td_string!(locale, market_listing_assessment).to_string()
            }
            MarketMetric::LastSold => td_string!(locale, market_last_sold).to_string(),
            MarketMetric::Confidence => td_string!(locale, market_confidence).to_string(),
            MarketMetric::TrendWorld => td_string!(locale, market_trend_world).to_string(),
            MarketMetric::Listings(k) => match k {
                ListingKind::Alive => td_string!(locale, market_alive),
                ListingKind::AliveUnits => td_string!(locale, market_alive_units),
                ListingKind::Sellers => td_string!(locale, market_sellers),
                ListingKind::MedianAge => td_string!(locale, market_listing_age),
                ListingKind::OldestAge => td_string!(locale, market_oldest_listing),
            }
            .to_string(),
            MarketMetric::ListingWindow(k) => match k {
                ListingWindowKind::FloorMin => td_string!(locale, market_floor_min),
                ListingWindowKind::FloorMax => td_string!(locale, market_floor_max),
                ListingWindowKind::Additions => td_string!(locale, market_listings_added),
                ListingWindowKind::Removals => td_string!(locale, market_listings_removed),
                ListingWindowKind::TimeToSell => td_string!(locale, market_time_to_sell),
                ListingWindowKind::DaysOfStock => td_string!(locale, market_days_of_stock),
                ListingWindowKind::UndercutsPerDay => td_string!(locale, market_undercuts),
                ListingWindowKind::UndercutMedian => td_string!(locale, market_undercut_pct),
                ListingWindowKind::ListingHours => td_string!(locale, market_listing_hours),
                ListingWindowKind::UndercutHours => td_string!(locale, market_undercut_hours),
            }
            .to_string(),
            MarketMetric::FloorTrend => td_string!(locale, market_floor_trend).to_string(),
            MarketMetric::Trend7 => td_string!(locale, market_trend_7).to_string(),
            MarketMetric::Drift7 => td_string!(locale, market_drift_7).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_columns_and_windows_follow_the_grid() {
        for f in fields() {
            assert_eq!(field(f.id()), Some(f));
            assert!(!f.label().is_empty());
        }
        assert_eq!(
            field("market-sale-median").unwrap().feed(90),
            Some(Feed::Sales(90))
        );
        assert_eq!(
            field("market-sale-median-1").unwrap().feed(90),
            Some(Feed::Sales(1))
        );
        assert_eq!(
            field("market-last-sold").unwrap().feed(30),
            Some(Feed::Sales(7))
        );
        assert_eq!(
            field("market-floor-min").unwrap().feed(30),
            Some(Feed::History(30))
        );
        assert_eq!(field("market-trend-7"), None);
        let charts = visible_columns().collect::<Vec<_>>();
        assert_eq!(charts.len(), 3);
        assert!(
            charts
                .iter()
                .all(|(id, label)| field(id).is_none() && !label.is_empty())
        );
    }
}
