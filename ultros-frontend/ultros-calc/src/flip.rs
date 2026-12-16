//! Flip Finder pricing shared by the browser and the server. Match each
//! recent-sales bucket with the cheapest purchase of the same quality.
use crate::{
    analysis::{
        DerivedConfidence, SaleSummary, flip_estimated_sale_price, flip_profit, flip_sale_prices,
        is_troll_listing, median_in_place_i32, profit_per_day_from_rate, return_on_investment,
        velocity_per_day,
    },
    formula::PriceSignal,
    math::filter_outliers_iqr_in_place,
    pricing::{StatsIndex, stat_only},
};
use chrono::{Duration, Utc};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};
use ultros_api_types::{
    cheapest_listings::CheapestListings,
    recent_sales::{RecentSales, SaleData},
    trends::ConfidenceBand,
};

#[derive(Hash, Clone, Debug, PartialEq, Eq)]
struct ProfitKey {
    item_id: i32,
    hq: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProfitData {
    pub estimated_sale_price: i32,
    pub cheapest_price: i32,
    pub cheapest_world_id: i32,
    /// Raw sale prices in the API's newest-first order, captured before
    /// `compute_summary` sorts its own copy. `price_drift_pct` needs the
    /// chronological order; every other consumer wants the sorted one.
    pub prices: Vec<i32>,
    pub sale_summary: SaleSummary,
}

/// Resolve the chosen revenue input while preserving actual purchase/listing data.
pub fn with_revenue_basis(
    data: &Arc<ProfitData>,
    basis: PriceSignal,
    stats: Option<&StatsIndex>,
) -> (Arc<ProfitData>, bool) {
    let selected = basis.sale_stat().and_then(|stat| {
        stats.and_then(|index| {
            stat_only(index, data.sale_summary.item_id, data.sale_summary.hq, stat)
        })
    });
    let fallback = basis.sale_stat().is_some() && selected.is_none();
    let repriced = if let Some(price) = selected {
        let mut row = (**data).clone();
        row.estimated_sale_price = price;
        Arc::new(row)
    } else {
        data.clone()
    };
    (repriced, fallback)
}

#[derive(Clone, Debug, PartialEq)]
pub struct CalculatedProfitData {
    pub inner: Arc<ProfitData>,
    pub profit: i32,
    pub return_on_investment: i32,
    pub profit_per_day: i32,
    pub price_fallback: bool,
}

impl ProfitData {
    /// The cadence shown in the grid and the one used for profit per day
    /// must agree, including the recent-sales fallback for thin markets.
    pub fn daily_sales(&self, seven_days: Option<&StatsIndex>) -> Option<f32> {
        let key = (self.sale_summary.item_id, self.sale_summary.hq);
        seven_days
            .and_then(|stats| stats.get(&key).map(|s| s.sales_per_day))
            .or_else(|| velocity_per_day(&self.sale_summary))
    }

    pub fn calculate(
        self: &Arc<Self>,
        basis: PriceSignal,
        stats: Option<&StatsIndex>,
        seven_days: Option<&StatsIndex>,
        include_tax: bool,
    ) -> CalculatedProfitData {
        let (inner, price_fallback) = with_revenue_basis(self, basis, stats);
        let profit = flip_profit(
            inner.estimated_sale_price,
            inner.cheapest_price,
            include_tax,
        );
        let return_on_investment = return_on_investment(profit, inner.cheapest_price);
        let profit_per_day = inner
            .daily_sales(seven_days)
            .map(|rate| profit_per_day_from_rate(profit, rate))
            .unwrap_or_default();
        CalculatedProfitData {
            inner,
            profit,
            return_on_investment,
            profit_per_day,
            price_fallback,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProfitTable(pub Vec<Arc<ProfitData>>);

fn listings_to_map(listings: CheapestListings) -> HashMap<ProfitKey, (i32, i32)> {
    listings
        .cheapest_listings
        .into_iter()
        .map(|listing| {
            (
                ProfitKey {
                    item_id: listing.item_id,
                    hq: listing.hq,
                },
                (listing.cheapest_price, listing.world_id),
            )
        })
        .collect()
}

/// `vendor_price` is the item's NPC gil-shop price when an NPC sells it (see
/// [`drop_laundering`](crate::analysis::drop_laundering)). When every sale is
/// laundering the price fields come back 0 — no credible price exists.
pub fn compute_summary(
    sale: SaleData,
    filter_outliers: bool,
    vendor_price: Option<i32>,
) -> SaleSummary {
    let now = Utc::now().naive_utc();
    let SaleData { item_id, hq, sales } = sale;

    if sales.is_empty() {
        return SaleSummary {
            item_id,
            hq,
            num_sold: 0,
            avg_sale_duration: None,
            days_since_last_sale: None,
            max_price: 0,
            avg_price: 0,
            median_price: 0,
            min_price: 0,
        };
    }

    // 1 & 2. Drop laundering, then sniper-clamp: drop sales priced below 10%
    // of the raw median, unless that would remove everything.
    let mut clamped = flip_sale_prices(
        sales.iter().map(|s| s.price_per_unit).collect(),
        vendor_price,
    );
    let min_price = clamped.iter().copied().min().unwrap_or(0);
    let max_price = clamped.iter().copied().max().unwrap_or(0);
    let median_price = median_in_place_i32(&mut clamped);

    // 3. Average price respects the existing IQR filter-outliers toggle.
    let avg_price = if filter_outliers {
        let mut prices = clamped;
        let filtered = filter_outliers_iqr_in_place(&mut prices);
        if filtered.is_empty() {
            0
        } else {
            (filtered.iter().map(|&p| p as i64).sum::<i64>() / filtered.len() as i64) as i32
        }
    } else if clamped.is_empty() {
        0
    } else {
        (clamped.iter().map(|&p| p as i64).sum::<i64>() / clamped.len() as i64) as i32
    };

    // 4. Velocity. Newest first in the API's response.
    let newest = sales.first().map(|s| s.sale_date);
    let oldest = sales.last().map(|s| s.sale_date);
    let avg_sale_duration = oldest.map(|last| {
        let ms = (last - now).num_milliseconds().abs() / sales.len() as i64;
        Duration::milliseconds(ms)
    });
    let days_since_last_sale =
        newest.map(|n| Duration::milliseconds((now - n).num_milliseconds().max(0)));

    SaleSummary {
        item_id,
        hq,
        num_sold: sales.len(),
        avg_sale_duration,
        days_since_last_sale,
        max_price,
        avg_price,
        median_price,
        min_price,
    }
}

impl ProfitTable {
    /// `vendor_prices` maps item id to NPC gil-shop price for the items an
    /// NPC actually sells (`vendor_price_map`); it anchors the laundering
    /// guard in [`compute_summary`].
    pub fn new(
        sales: RecentSales,
        global_cheapest_listings: CheapestListings,
        world_cheapest_listings: CheapestListings,
        cross_region: Vec<CheapestListings>,
        filter_outliers: bool,
        vendor_prices: &HashMap<i32, i32>,
    ) -> Self {
        let mut region_cheapest = listings_to_map(global_cheapest_listings);
        let world_cheapest = listings_to_map(world_cheapest_listings);

        for cross in cross_region.into_iter().map(listings_to_map) {
            for (key, (new_price, world_id)) in cross {
                match region_cheapest.entry(key) {
                    Entry::Occupied(mut entry) => {
                        let (current_price, _) = entry.get();
                        if *current_price > new_price {
                            entry.insert((new_price, world_id));
                        }
                    }
                    Entry::Vacant(e) => {
                        e.insert((new_price, world_id));
                    }
                }
            }
        }

        let table = sales
            .sales
            .into_iter()
            .flat_map(|sale| {
                let item_id = sale.item_id;
                let hq = sale.hq;
                let key = ProfitKey { item_id, hq };
                let (raw_region_price, region_world_id) = *region_cheapest.get(&key)?;
                // Capture the wire-order prices before `compute_summary` consumes
                // the SaleData — the Drift column reads them newest-first.
                let prices: Vec<i32> = sale.sales.iter().map(|s| s.price_per_unit).collect();
                let summary =
                    compute_summary(sale, filter_outliers, vendor_prices.get(&item_id).copied());

                // Every recent sale was laundering: there is no price to
                // estimate a flip from.
                if summary.median_price <= 0 {
                    return None;
                }

                // Troll-listing guard: if the region floor is implausibly high vs the median,
                // drop the row entirely — the displayed "deal" would be fictional.
                if is_troll_listing(raw_region_price, summary.median_price) {
                    return None;
                }

                // Same guard on the local world floor — if it's a troll, ignore it and fall
                // through to the median as the estimate.
                let estimated_sale_price = flip_estimated_sale_price(
                    summary.median_price,
                    world_cheapest.get(&key).map(|(price, _)| *price),
                );

                Some(ProfitData {
                    estimated_sale_price,
                    prices,
                    sale_summary: summary,
                    cheapest_world_id: region_world_id,
                    cheapest_price: raw_region_price,
                })
            })
            .map(Arc::new)
            .collect();

        ProfitTable(table)
    }
}

/// Bands on one scale: Unusable=0 < Low=1 < Medium=2 < High=3. The CH
/// `Unknown` variant is "no deep scan yet", not a verdict, so it defers to
/// the derived band — the same preference the Confidence column renders.
pub fn confidence_rank(ch: Option<ConfidenceBand>, derived: DerivedConfidence) -> u8 {
    match ch {
        Some(ConfidenceBand::High) => 3,
        Some(ConfidenceBand::Medium) => 2,
        Some(ConfidenceBand::Low) => 1,
        Some(ConfidenceBand::Unusable) => 0,
        Some(ConfidenceBand::Unknown) | None => match derived {
            DerivedConfidence::High => 3,
            DerivedConfidence::Medium => 2,
            DerivedConfidence::Low => 1,
        },
    }
}
