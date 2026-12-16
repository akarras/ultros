use super::analyzer::ITEM_COLUMN_WIDTH;
use crate::analysis::{SaleSummary, format_duration_short, roi_badge_class};
use crate::analyzer_kit::calculation::{Calculation, CalculationStrip, CalculationTerm};
use crate::analyzer_kit::filters::{
    category_id_token, duration_value, price_control, register_filters, toggle_control,
};
use crate::analyzer_kit::{
    formula::PriceSignal,
    market::{MarketGrid, MarketSubject, use_market_data},
    signals::{StatsIndex, stat_only},
};
use crate::columnar_wire::columnar_resource;
use crate::components::app_link::use_query_map_or_default;
use crate::components::item_actions::ItemActions;
use crate::components::term_badge::TermRole;
use crate::components::virtual_grid::metrics::FilterOp;
use crate::components::virtual_grid::metrics::{GridMetric, GridValue};
use crate::components::virtual_grid::registry::FilterAlias;
use crate::components::virtual_grid::saved_views::{GridPresetView, GridSavedViews};
use crate::components::virtual_grid::{metrics::with_units, units::Unit};
use crate::global_state::xiv_data::tracked_data;
use crate::query_defaults::query_signal;
use crate::{
    api::{get_cheapest_listings, get_recent_sales_for_world},
    components::{
        control_bar::ControlBar,
        gil::*,
        icon::Icon,
        item_icon::*,
        meta::*,
        realtime_status::RealtimeStatus,
        skeleton::BoxSkeleton,
        sort_header::{SortColumn, SortDir, SortHeader, cmp_none_last},
        tool_help::*,
        virtual_grid::{ColumnFilter, GridColumn},
        world_picker::*,
    },
    error::AppError,
    global_state::LocalWorldData,
    i18n::*,
    query_defaults::{filter_query_signal, seed_analyzer_default_view},
    routes::world_nav::world_nav_url,
    ws::realtime::use_realtime,
};
use chrono::{Duration, Utc};
use humantime::parse_duration;
use icondata as i;
use leptos::{either::Either, prelude::*};
use leptos_router::{
    NavigateOptions,
    hooks::{use_location, use_navigate, use_params_map},
};
use std::{collections::HashMap, str::FromStr, sync::Arc};
use thousands::Separable;
use ultros_api_types::{
    cheapest_listings::CheapestListings,
    recent_sales::{RecentSales, SaleData},
};
use xiv_gen::ItemId;

#[derive(Hash, Clone, Debug, PartialEq, Eq)]
struct VendorProfitKey {
    item_id: i32,
    hq: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct VendorProfitData {
    item_id: i32,
    vendor_price: i32,
    market_world_id: i32,
    listing_price: Option<i32>,
    market_price: i32,
    sale_summary: Option<SaleSummary>,
}

/// Loading a selected statistic cannot reject a candidate using a temporary fallback.
#[cfg(test)]
fn passes_financial_floor(value: i32, floor: Option<i32>, pending: bool) -> bool {
    pending || floor.is_none_or(|floor| value > floor)
}

/// Resolve the chosen revenue input while preserving actual purchase/listing data.
fn with_revenue_basis(
    data: &Arc<VendorProfitData>,
    basis: PriceSignal,
    stats: Option<&StatsIndex>,
) -> (Arc<VendorProfitData>, bool) {
    let selected = basis
        .sale_stat()
        .and_then(|stat| stats.and_then(|index| stat_only(index, data.item_id, false, stat)));
    let fallback = basis.sale_stat().is_some() && selected.is_none();
    let repriced = if let Some(price) = selected {
        let mut row = (**data).clone();
        row.market_price = price;
        Arc::new(row)
    } else {
        data.clone()
    };
    (repriced, fallback)
}

#[derive(Clone, Debug, PartialEq)]
struct CalculatedVendorProfitData {
    inner: Arc<VendorProfitData>,
    profit: i32,
    return_on_investment: i32,
    price_fallback: bool,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SortMode {
    Roi,
    Profit,
    VendorPrice,
    MarketPrice,
    SaleTime,
}

#[derive(Clone, Debug)]
struct VendorProfitTable(Vec<Arc<VendorProfitData>>);

/// Match the displayed margin exactly, including truncation of both the sale
/// proceeds and the final percentage. Shared by the grid and SSR reports.
pub fn resale_margin(price: i32, vendor_price: i32, include_tax: bool) -> (i32, i32) {
    let profit = ultros_calc::analysis::flip_profit(price, vendor_price, include_tax);
    let roi = if vendor_price > 0 {
        (i64::from(profit) * 100 / i64::from(vendor_price))
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    } else {
        0
    };
    (profit, roi)
}

/// A gil-shop entry alone does not mean the item can be sold on the board.
/// Validate the item as well as the availability of the particular shop.
pub fn resale_vendor_price(item: &xiv_gen::Item) -> Option<i32> {
    let price = i32::try_from(item.price_mid).ok()?;
    (item.item_search_category != 0 && price > 0).then_some(price)
}

#[cfg(feature = "ssr")]
pub fn resale_summary(sale: Option<&SaleData>, market_price: i32) -> (Option<SaleSummary>, bool) {
    let summary = sale.filter(|s| !s.sales.is_empty()).map(compute_summary);
    let flagged = is_suspicious_market_price(market_price, summary.as_ref());
    (summary, flagged)
}

#[cfg(feature = "ssr")]
pub fn sale_interval(raw: &str) -> Option<f64> {
    parse_duration(raw).ok().map(|d| d.as_secs_f64())
}

fn compute_summary(sale: &SaleData) -> SaleSummary {
    let now = Utc::now().naive_utc();
    let SaleData {
        item_id,
        hq,
        ref sales,
    } = *sale;
    let min_price = sales
        .iter()
        .map(|price| price.price_per_unit)
        .min()
        .unwrap_or_default();
    let max_price = sales
        .iter()
        .map(|price| price.price_per_unit)
        .max()
        .unwrap_or_default();
    let avg_price = (sales
        .iter()
        .map(|price| price.price_per_unit as i64)
        .sum::<i64>()
        / sales.len() as i64) as i32;
    let t = sales
        .last()
        .map(|last| (last.sale_date - now).num_milliseconds().abs() / sales.len() as i64);
    let avg_sale_duration = t.map(Duration::milliseconds);
    let days_since_last_sale = sales
        .first()
        .map(|first| Duration::milliseconds((now - first.sale_date).num_milliseconds().max(0)));
    let mut prices = sales
        .iter()
        .map(|price| price.price_per_unit)
        .collect::<Vec<_>>();
    // ⚡ Bolt: Optimization: Use select_nth_unstable instead of sort_unstable for median calculation.
    let median_price = match prices.as_mut_slice() {
        [] => 0,
        values if values.len() % 2 == 1 => {
            let len = values.len();
            let (_, &mut median, _) = values.select_nth_unstable(len / 2);
            median
        }
        values => {
            let mid = values.len() / 2;
            let (left, &mut mid_val, _) = values.select_nth_unstable(mid);
            let mid_left_val = *left.iter().max().unwrap();
            ((mid_val as i64 + mid_left_val as i64) / 2) as i32
        }
    };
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

/// Ratio of a current market listing to the item's own median recent sale
/// price above which that listing is treated as unachievable.
///
/// This page ranks by ROI against the cheapest *listing*, but a listing only
/// pays out if somebody actually buys it. Gil-trader and troll listings sit
/// orders of magnitude above what an item really clears for, and because they
/// inflate ROI the most they sort straight to the top.
///
/// Measured against a live Gilgamesh snapshot (10,289 NQ items holding both a
/// cheapest listing and recent sales): the median listing sits at 0.99x the
/// item's median recent sale and the 95th percentile at 10.2x, but the 99th is
/// 433x and the 99.9th is 83,091x — a clearly separate population. 50x leaves
/// five times normal variation intact while dropping 2.1% of rows, and the
/// junk actually observed on the page ran 1,000x-150,000x.
const SUSPICIOUS_PRICE_MULTIPLE: i64 = 50;

// --- Filter registry -------------------------------------------------------
// Each id is the `filter_query_signal` key it drives, so the list doubles as
// the URL contract (mirrors the analyzer/currency-exchange convention).
const FILTER_PROFIT: &str = "profit";
const FILTER_ROI: &str = "roi";
const FILTER_SALES: &str = "sales";
fn vendor_filter_aliases() -> Vec<FilterAlias> {
    vec![
        FilterAlias::integer("profit", "profit", FilterOp::Gte),
        FilterAlias::integer("roi", "roi", FilterOp::Gte),
        FilterAlias {
            convert: |raw| {
                parse_duration(raw)
                    .ok()
                    .map(|d| d.as_secs_f64().to_string())
            },
            display: crate::components::virtual_grid::registry::seconds_as_duration,
            ..FilterAlias::new("next-sale", "sale-time", FilterOp::Lt)
        },
    ]
}

const FILTER_NEXT_SALE: &str = "next-sale";
const FILTER_CATEGORY: &str = "category";
const FILTER_TAX: &str = "tax";
const FILTER_SUSPICIOUS: &str = "show-suspicious";

/// Filters the `+ Filter` menu can add, in the old toolbar's left-to-right
/// order.
#[cfg(test)]
const LEGACY_PRESET_FILTER_KEYS: &[&str] = &[
    FILTER_PROFIT,
    FILTER_ROI,
    FILTER_SALES,
    FILTER_NEXT_SALE,
    FILTER_CATEGORY,
    FILTER_TAX,
    FILTER_SUSPICIOUS,
];

/// The page's built-in views, formerly the preset buttons above the table.
///
/// Queries only: the labels live in [`vendor_resale_presets`] because
/// `t_string!` needs a literal key. Keep each one a clean query string with no
/// trailing separator — `sort=profit` is meaningful here because
/// `SortMode::fallback()` is ROI, not profit.
const PRESET_QUERIES: [&str; 3] = [
    "?next-sale=7d&roi=100&profit=1000&sort=profit&show-suspicious=false",
    "?next-sale=1M&roi=500&profit=5000&show-suspicious=false",
    "?profit=50000&show-suspicious=false",
];

pub(crate) fn vendor_resale_presets(locale: Locale) -> Vec<GridPresetView> {
    [
        td_string!(locale, vendor_resale_preset_100_roi).to_string(),
        td_string!(locale, vendor_resale_preset_500_roi).to_string(),
        td_string!(locale, vendor_resale_preset_50k_profit).to_string(),
    ]
    .into_iter()
    .zip(PRESET_QUERIES)
    .map(|(label, query)| GridPresetView {
        label,
        query: query.to_string(),
    })
    .collect()
}

/// Whether a row's market price is implausible relative to what the item
/// actually sells for.
///
/// Rows we cannot judge — no recent sales, or a degenerate median — are
/// *kept*, matching the server-side `ResaleQualityFilter` rule that a row
/// without enrichment is shown rather than penalized. The page's existing
/// "Sales (min)" filter is the control for requiring sale history outright.
fn is_suspicious_market_price(market_price: i32, sale_summary: Option<&SaleSummary>) -> bool {
    let Some(summary) = sale_summary else {
        return false;
    };
    if summary.num_sold == 0 || summary.median_price <= 0 {
        return false;
    }
    market_price as i64 > summary.median_price as i64 * SUSPICIOUS_PRICE_MULTIPLE
}

fn passes_suspicious_filter(
    show_suspicious: Option<bool>,
    market_price: i32,
    sale_summary: Option<&SaleSummary>,
) -> bool {
    show_suspicious.unwrap_or(true) || !is_suspicious_market_price(market_price, sale_summary)
}

// Add FromStr and ToString implementations for SortMode
impl FromStr for SortMode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "roi" => Ok(SortMode::Roi),
            "profit" => Ok(SortMode::Profit),
            "vendor-price" => Ok(SortMode::VendorPrice),
            "market-price" => Ok(SortMode::MarketPrice),
            "sale-time" => Ok(SortMode::SaleTime),
            _ => Err(()),
        }
    }
}

impl std::fmt::Display for SortMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let val = match self {
            SortMode::Roi => "roi",
            SortMode::Profit => "profit",
            SortMode::VendorPrice => "vendor-price",
            SortMode::MarketPrice => "market-price",
            SortMode::SaleTime => "sale-time",
        };
        f.write_str(val)
    }
}

/// Profit, ROI and market price read best-first descending — the biggest
/// margin, return, or payout. Vendor price is a cost and avg sale time a
/// wait, so a fresh click on those starts ascending: cheapest to buy in,
/// fastest to move out.
impl SortColumn for SortMode {
    fn fallback() -> Self {
        SortMode::Roi
    }

    fn default_dir(self) -> SortDir {
        match self {
            SortMode::Roi | SortMode::Profit | SortMode::MarketPrice => SortDir::Desc,
            SortMode::VendorPrice | SortMode::SaleTime => SortDir::Asc,
        }
    }
}

/// Sort rows in place. Extracted from the `sorted_data` memo so the ordering
/// is unit-testable without a reactive runtime. Rows without sale history
/// sort last under Avg Sale Time in both directions.
fn sort_rows(rows: &mut [CalculatedVendorProfitData], mode: SortMode, dir: SortDir) {
    rows.sort_by(|a, b| {
        let ord = |x: i32, y: i32| match dir {
            SortDir::Asc => x.cmp(&y),
            SortDir::Desc => y.cmp(&x),
        };
        match mode {
            SortMode::Roi => ord(a.return_on_investment, b.return_on_investment),
            SortMode::Profit => ord(a.profit, b.profit),
            SortMode::VendorPrice => ord(a.inner.vendor_price, b.inner.vendor_price),
            SortMode::MarketPrice => ord(a.inner.market_price, b.inner.market_price),
            SortMode::SaleTime => {
                let dur = |d: &CalculatedVendorProfitData| {
                    d.inner
                        .sale_summary
                        .as_ref()
                        .and_then(|s| s.avg_sale_duration)
                };
                cmp_none_last(dur(a), dur(b), dir, Ord::cmp)
            }
        }
        .then_with(|| a.inner.item_id.cmp(&b.inner.item_id))
    });
}

impl VendorProfitTable {
    fn new(sales: RecentSales, world_cheapest_listings: CheapestListings) -> Self {
        let data = tracked_data();

        // Build map of vendor items: ItemId -> VendorPrice
        // We only care about base items, HQ doesn't exist for vendors usually (or is same price)
        //
        // Rows behind a seasonal event are skipped. The whole premise of this
        // page is "buy it from the NPC, sell it on the board", which fails if
        // the NPC only appears during Heavensturn or only serves players who
        // did that year's event quest — the item then shows an enormous ROI
        // against a price nobody can pay (#1362). An item survives as long as
        // one of its rows is reachable.
        let mut vendor_prices = HashMap::new();
        for items in data.gil_shop_items.values() {
            for shop_item in items {
                if !shop_item.availability.is_obtainable() {
                    continue;
                }
                if let Some(price) = data
                    .items
                    .get(&ItemId(shop_item.item))
                    .and_then(resale_vendor_price)
                {
                    vendor_prices.insert(shop_item.item, price);
                }
            }
        }

        Self::from_catalog(sales, world_cheapest_listings, vendor_prices)
    }

    fn from_catalog(
        sales: RecentSales,
        listings: CheapestListings,
        mut vendor_prices: HashMap<i32, i32>,
    ) -> Self {
        let mut sales_map: HashMap<_, _> = sales
            .sales
            .into_iter()
            .filter(|sale| !sale.hq && !sale.sales.is_empty())
            .map(|sale| {
                (
                    VendorProfitKey {
                        item_id: sale.item_id,
                        hq: false,
                    },
                    compute_summary(&sale),
                )
            })
            .collect();
        let mut table = Vec::new();
        for listing in listings
            .cheapest_listings
            .into_iter()
            .filter(|listing| !listing.hq)
        {
            let Some(vendor_price) = vendor_prices.remove(&listing.item_id) else {
                continue;
            };
            table.push(Arc::new(VendorProfitData {
                item_id: listing.item_id,
                vendor_price,
                market_price: listing.cheapest_price,
                market_world_id: listing.world_id,
                listing_price: Some(listing.cheapest_price),
                sale_summary: sales_map.remove(&VendorProfitKey {
                    item_id: listing.item_id,
                    hq: false,
                }),
            }));
        }
        // Keep the remaining vendor catalog available for statistics-based
        // pricing without inventing a listing or a listing location.
        let mut unlisted: Vec<_> = vendor_prices.into_iter().collect();
        unlisted.sort_unstable_by_key(|(item_id, _)| *item_id);
        table.extend(unlisted.into_iter().map(|(item_id, vendor_price)| {
            Arc::new(VendorProfitData {
                item_id,
                vendor_price,
                market_price: 0,
                market_world_id: 0,
                listing_price: None,
                sale_summary: sales_map.remove(&VendorProfitKey { item_id, hq: false }),
            })
        }));
        Self(table)
    }

    fn candidates(
        &self,
        basis: PriceSignal,
        stats: Option<&StatsIndex>,
    ) -> Vec<Arc<VendorProfitData>> {
        self.0
            .iter()
            .filter(|row| {
                row.listing_price.is_some()
                    || basis
                        .sale_stat()
                        .and_then(|stat| {
                            stats.and_then(|index| stat_only(index, row.item_id, false, stat))
                        })
                        .is_some()
            })
            .cloned()
            .collect()
    }
}

#[component]
fn VendorResaleTable(
    sales: RecentSales,
    world_cheapest_listings: CheapestListings,
    world: Signal<String>,
) -> impl IntoView {
    let i18n = use_i18n();
    let market = use_market_data(world);
    let (revenue_basis, _set_revenue_basis) = filter_query_signal::<PriceSignal>("revenue");
    market.require_price_basis(Signal::derive(move || {
        revenue_basis.get().unwrap_or_default()
    }));
    let selected_revenue = Signal::derive(move || revenue_basis().unwrap_or_default());
    let revenue_pending = Signal::derive(move || {
        selected_revenue.get().sale_stat().is_some() && market.selected_stats().is_none()
    });
    let realtime = use_realtime();
    let rt_status = realtime.clone();
    let realtime_status = Signal::derive(move || {
        rt_status
            .as_ref()
            .map(|r| r.status.get())
            .unwrap_or_else(|| "offline".to_string())
    });
    let rt_update = realtime;
    let last_update = Signal::derive(move || rt_update.as_ref().and_then(|r| r.last_update.get()));
    let profits = VendorProfitTable::new(sales, world_cheapest_listings);

    let items = &tracked_data().items;
    let (sort_mode, _set_sort_mode) = query_signal::<SortMode>("sort");
    let (sort_dir, _set_sort_dir) = query_signal::<SortDir>("dir");
    let (tax_enabled, _set_tax_enabled) = filter_query_signal::<bool>(FILTER_TAX);
    let (minimum_sales, _set_minimum_sales) = filter_query_signal::<usize>(FILTER_SALES);
    let (category_filter, _set_category_filter) = filter_query_signal::<i32>(FILTER_CATEGORY);
    // Recommended and built-in views explicitly hide suspicious prices.
    // Removing that visible filter restores the unrestricted candidate set.
    let (show_suspicious, _set_show_suspicious) = filter_query_signal::<bool>(FILTER_SUSPICIOUS);

    let sorted_data = Memo::new(move |_| {
        let include_tax = tax_enabled().unwrap_or(true);
        let mut sorted_data = profits
            .candidates(selected_revenue.get(), market.selected_stats().as_deref())
            .iter()
            .map(|data| {
                let (data, price_fallback) = with_revenue_basis(
                    data,
                    selected_revenue.get(),
                    market.selected_stats().as_deref(),
                );
                let (profit, return_on_investment) =
                    resale_margin(data.market_price, data.vendor_price, include_tax);
                CalculatedVendorProfitData {
                    inner: data.clone(),
                    profit,
                    return_on_investment,
                    price_fallback,
                }
            })
            .filter(move |data| {
                minimum_sales()
                    .map(|sales| {
                        data.inner
                            .sale_summary
                            .as_ref()
                            .map(|s| s.num_sold >= sales)
                            .unwrap_or(false)
                    })
                    .unwrap_or(true)
            })
            .filter(move |data| {
                category_filter()
                    .map(|cat_id| {
                        items
                            .get(&ItemId(data.inner.item_id))
                            .map(|item| item.item_search_category == cat_id)
                            .unwrap_or(false)
                    })
                    .unwrap_or(true)
            })
            .filter(move |data| {
                revenue_pending.get()
                    || passes_suspicious_filter(
                        show_suspicious(),
                        data.inner.market_price,
                        data.inner.sale_summary.as_ref(),
                    )
            })
            .collect::<Vec<_>>();

        // `?dir=` used to be ignored here while the header hardcoded a
        // descending arrow, so the one direction the table could produce was
        // also the only one it claimed. The shared header can now reach `asc`.
        let mode = sort_mode().unwrap_or_else(SortMode::fallback);
        let sort_pending = revenue_pending.get()
            && matches!(
                mode,
                SortMode::Profit | SortMode::Roi | SortMode::MarketPrice
            );
        if !sort_pending {
            sort_rows(
                &mut sorted_data,
                mode,
                sort_dir().unwrap_or_else(|| mode.default_dir()),
            );
        }
        sorted_data
            .into_iter()
            .enumerate()
            .collect::<Vec<(usize, CalculatedVendorProfitData)>>()
    });

    let category_options = move || {
        let mut categories = tracked_data()
            .item_search_categorys
            .iter()
            .filter(|(_, cat)| !cat.name.is_empty())
            .map(|(id, cat)| (id.0, cat.name.clone()))
            .collect::<Vec<_>>();
        categories.sort_by(|a, b| a.1.cmp(&b.1));
        categories
            .into_iter()
            .map(|(id, name)| (category_id_token(id), name))
            .collect::<Vec<_>>()
    };

    // Menu label for a filter: the long, explanatory label the old toolbar
    // fields carried.
    let filter_label = move |id: &str| -> String {
        match id {
            FILTER_PROFIT => t_string!(i18n, vendor_resale_filter_profit_min_label).to_string(),
            FILTER_ROI => t_string!(i18n, vendor_resale_filter_roi_min_label).to_string(),
            FILTER_SALES => t_string!(i18n, vendor_resale_filter_sales_min_label).to_string(),
            FILTER_NEXT_SALE => {
                t_string!(i18n, vendor_resale_filter_max_sale_time_label).to_string()
            }
            FILTER_CATEGORY => t_string!(i18n, vendor_resale_filter_category_label).to_string(),
            FILTER_TAX => t_string!(i18n, vendor_resale_filter_prices_label).to_string(),
            FILTER_SUSPICIOUS => t_string!(i18n, vendor_resale_suspicious_label).to_string(),
            _ => String::new(),
        }
    };

    let queried_count = RwSignal::new(0usize);
    type Row = (usize, CalculatedVendorProfitData);
    let native_metrics = vec![
        GridMetric::text("item", move |(_, d): &Row| {
            GridValue::Text(
                items
                    .get(&ItemId(d.inner.item_id))
                    .map(|i| i.name.clone())
                    .unwrap_or_default(),
            )
        }),
        GridMetric::text("hq", |_: &Row| GridValue::Text("NQ".into())),
        GridMetric::number("profit", move |(_, d): &Row| {
            if revenue_pending.get() {
                GridValue::Pending
            } else {
                GridValue::Number(d.profit as f64)
            }
        }),
        GridMetric::number("roi", move |(_, d): &Row| {
            if revenue_pending.get() {
                GridValue::Pending
            } else {
                GridValue::Number(d.return_on_investment as f64)
            }
        }),
        GridMetric::number("vendor-price", |(_, d): &Row| {
            GridValue::Number(d.inner.vendor_price as f64)
        }),
        GridMetric::number("market-price", move |(_, d): &Row| {
            if revenue_pending.get() {
                GridValue::Pending
            } else {
                GridValue::Number(d.inner.market_price as f64)
            }
        }),
        GridMetric::number("sale-time", |(_, d): &Row| {
            duration_value(
                d.inner
                    .sale_summary
                    .as_ref()
                    .and_then(|s| s.avg_sale_duration),
            )
        }),
    ];

    // Built here, not inside `ControlBar`'s `actions` closure: that closure
    // runs in a render effect, and `t_string!` is tracked, so resolving the
    // labels there would subscribe the whole slot to the locale and rebuild
    // `RealtimeStatus` and this menu on every language switch.
    let filters = register_filters(
        vendor_filter_aliases(),
        Signal::derive(move || {
            vec![
                price_control(
                    "revenue",
                    t_string!(i18n, market_sale_estimate).to_string(),
                    market.window,
                    t_string!(i18n, market_listing_basis).to_string(),
                ),
                crate::analyzer_kit::filters::tax_control(FILTER_TAX),
                toggle_control(FILTER_SUSPICIOUS, filter_label(FILTER_SUSPICIOUS)),
                ColumnFilter::new(FILTER_SALES, filter_label(FILTER_SALES), true),
                {
                    let mut f =
                        ColumnFilter::new(FILTER_CATEGORY, filter_label(FILTER_CATEGORY), false);
                    f.options = category_options();
                    f
                },
            ]
        }),
    );

    let presets = Signal::derive(move || vendor_resale_presets(i18n.get_locale()));

    let calculation = Calculation::provide(
        filters,
        vec![
            CalculationTerm::fixed(
                TermRole::Result,
                t_string!(i18n, vendor_resale_profit).to_string(),
                Some("profit"),
            ),
            CalculationTerm::input(TermRole::Revenue, "revenue", "market-price"),
            CalculationTerm::input(TermRole::Tax, "tax", "tax"),
            CalculationTerm::fixed(
                TermRole::Cost,
                t_string!(i18n, vendor_resale_vendor_price).to_string(),
                Some("vendor-price"),
            ),
        ],
        Some("revenue"),
    );

    view! {
        <div class="flex flex-col gap-6">
            <div class="flex flex-wrap items-start gap-3">
                <CalculationStrip calculation window=market.window />

            </div>
            {move || (revenue_pending.get()).then(|| view! { <p role="status" class="text-xs text-[color:var(--color-text-muted)]">{t!(i18n, market_loading_prices)}</p> })}

            <ControlBar sticky=false
                summary=move || {
                    view! {
                        <span class="text-sm font-semibold text-[color:var(--color-text)] whitespace-nowrap truncate">
                            {move || t!(i18n, vendor_resale_results_count, n = move || queried_count.get())}
                        </span>
                    }
                    .into_any()
                }
                actions=move || {
                    view! {
                            <RealtimeStatus status=realtime_status last_update=last_update />
                            <GridSavedViews id="vendor-resale-grid" presets=presets />
                        }
                        .into_any()
                }

                empty_label=Signal::derive(move || {
                    t_string!(i18n, no_active_filters).to_string()
                })
                />

            // Results table
            <div>
                <MarketGrid show_saved_views=false id="vendor-resale-grid" label=t_string!(i18n, vendor_resale_hq).to_string()
 row_height=40.0
 columns=Signal::derive(move || vec![GridColumn::new("hq",t_string!(i18n, vendor_resale_hq).to_string(), 60.0, true, true),
GridColumn::new("item",t_string!(i18n, vendor_resale_item).to_string(), ITEM_COLUMN_WIDTH, false, true).fixed_width(),
{ let mut col = GridColumn::new("profit",t_string!(i18n, vendor_resale_profit).to_string(), 130.0, true, true).native_sort("profit", false).sorted(sort_mode.get().unwrap_or_else(SortMode::fallback) == SortMode::Profit, sort_dir.get().unwrap_or_else(||SortMode::Profit.default_dir()) == SortDir::Asc); col },
{ let mut col = GridColumn::new("roi",t_string!(i18n, vendor_resale_roi).to_string(), 100.0, true, true).native_sort("roi", false).sorted(sort_mode.get().unwrap_or_else(SortMode::fallback) == SortMode::Roi, sort_dir.get().unwrap_or_else(||SortMode::Roi.default_dir()) == SortDir::Asc); col },
GridColumn::new("vendor-price",t_string!(i18n, vendor_resale_vendor_price).to_string(), 130.0, true, true).native_sort("vendor-price", true).sorted(sort_mode.get().unwrap_or_else(SortMode::fallback) == SortMode::VendorPrice, sort_dir.get().unwrap_or_else(||SortMode::VendorPrice.default_dir()) == SortDir::Asc),
GridColumn::new("market-price",t_string!(i18n, vendor_resale_market_price).to_string(), 130.0, true, true).native_sort("market-price", false).sorted(sort_mode.get().unwrap_or_else(SortMode::fallback) == SortMode::MarketPrice, sort_dir.get().unwrap_or_else(||SortMode::MarketPrice.default_dir()) == SortDir::Asc),
{ let mut col = GridColumn::new("sale-time",t_string!(i18n, vendor_resale_avg_sale_time).to_string(), 130.0, true, true).native_sort("sale-time", true).sorted(sort_mode.get().unwrap_or_else(SortMode::fallback) == SortMode::SaleTime, sort_dir.get().unwrap_or_else(||SortMode::SaleTime.default_dir()) == SortDir::Asc); col }])
 header=move |id| {match id {"hq" => view! {<div  class="text-center w-full min-w-0">
                                    {t!(i18n, vendor_resale_hq)}
                                </div>}.into_any(),
"item" => view! {<div  class="w-full min-w-0">
                                    {t!(i18n, vendor_resale_item)}
                                </div>}.into_any(),
"profit" => view! {<div  class="w-full min-w-0">
                                    <SortHeader
                                        mode=SortMode::Profit
                                        label=t_string!(i18n, vendor_resale_profit).to_string()
                                        sort_mode
                                        sort_dir
                                    />
                                </div>}.into_any(),
"roi" => view! {<div  class="w-full min-w-0">
                                    <SortHeader
                                        mode=SortMode::Roi
                                        label=t_string!(i18n, vendor_resale_roi).to_string()
                                        sort_mode
                                        sort_dir
                                    />
                                </div>}.into_any(),
"vendor-price" => view! {<div  class="w-full min-w-0">
                                    <SortHeader
                                        mode=SortMode::VendorPrice
                                        label=t_string!(i18n, vendor_resale_vendor_price).to_string()
                                        sort_mode
                                        sort_dir
                                    />
                                </div>}.into_any(),
"market-price" => view! {<div  class="w-full min-w-0">
                                    <SortHeader
                                        mode=SortMode::MarketPrice
                                        label=t_string!(i18n, vendor_resale_market_price).to_string()
                                        sort_mode
                                        sort_dir
                                    />
                                </div>}.into_any(),
"sale-time" => view! {<div  class="w-full min-w-0">
                                    <SortHeader
                                        mode=SortMode::SaleTime
                                        label=t_string!(i18n, vendor_resale_avg_sale_time).to_string()
                                        sort_mode
                                        sort_dir
                                    />
                                </div>}.into_any(), _ => ().into_any()}}
 market
 on_rows=Callback::new(move |rows: Vec<(usize, CalculatedVendorProfitData)>| queried_count.set(rows.len()))
 metrics=with_units(native_metrics, &[("profit", Unit::Gil), ("roi", Unit::Percent), ("vendor-price", Unit::Gil), ("market-price", Unit::Gil), ("sale-time", Unit::Seconds)])
 subject=Arc::new(move |(_, data): &(usize, CalculatedVendorProfitData)| { let mut subject = MarketSubject::new(data.inner.item_id, false, data.inner.market_world_id); subject.listing_price = data.inner.listing_price; subject })
 each=sorted_data
                        key=move |(_, data): &(usize, CalculatedVendorProfitData)| data.inner.item_id

 measure=move |(_, data): &(usize, CalculatedVendorProfitData), id| {match id {"hq" => (String::new(), 42.0),
"item" => (items.get(&ItemId(data.inner.item_id)).map(|i|i.name.as_str()).unwrap_or_default().to_string(), 110.0),
"profit" => (data.profit.separate_with_commas(), 42.0),
"roi" => (format!("{}%",data.return_on_investment), 30.0),
"vendor-price" => (data.inner.vendor_price.separate_with_commas(), 42.0),
"market-price" => (data.inner.market_price.separate_with_commas(), 42.0),
"sale-time" => (data.inner.sale_summary.as_ref().and_then(|s|s.avg_sale_duration).and_then(|d|d.to_std().ok()).map(|d|format_duration_short(d.as_secs())).unwrap_or_default(), 42.0), _ => (String::new(), 0.0)}}
 view=move |(index, data): (usize, CalculatedVendorProfitData), id| {
                            let world = Signal::derive(move || world().to_string());
                            let item_id = data.inner.item_id;
                            let item = items
                                .get(&ItemId(item_id))
                                .map(|item| item.name.as_str())
                                .unwrap_or_default();
                            let icon_loading = if index < 20 { "eager" } else { "" };

 let _ = index;
 match id {"hq" => view! {<div  class="flex items-center justify-center w-full min-w-0">
                                        // Vendor items are always NQ effectively
                                    </div>}.into_any(),
"item" => view! {<div  class="flex flex-row items-center gap-2 w-full min-w-0">
                                        <a
                                            class="flex flex-row items-center gap-2 hover:text-brand-300 transition-colors truncate overflow-x-clip min-w-0"
                                            href=format!("/item/{}/{item_id}", world())
                                        >
                                            <div class="shrink-0">
                                                <ItemIcon item_id icon_size=IconSize::Small loading=icon_loading />
                                            </div>
                                            {item}
                                        </a>
                                        <ItemActions item_id item_name=item hq=false />
                                    </div>}.into_any(),
"profit" => view! {<div  class="text-right flex items-center justify-end w-full min-w-0">
                                        <Gil amount=data.profit />
                                    </div>}.into_any(),
"roi" => view! {<div  class="text-right flex items-center justify-end w-full min-w-0">
                                        <span class={roi_badge_class(data.return_on_investment)}>
                                            {format!("{}%", data.return_on_investment)}
                                        </span>
                                    </div>}.into_any(),
"vendor-price" => view! {<div  class="text-right flex items-center justify-end w-full min-w-0">
                                        <Gil amount=data.inner.vendor_price />
                                    </div>}.into_any(),
"market-price" => view! {<div  class="text-right flex items-center justify-end w-full min-w-0">
                                        <Gil amount=data.inner.market_price />{data.price_fallback.then(|| t_string!(i18n, market_listing_fallback_badge).to_string())}
                                    </div>}.into_any(),
"sale-time" => view! {<div  class="truncate text-right flex items-center justify-end w-full min-w-0">
                                        {data.inner
                                            .sale_summary
                                            .as_ref()
                                            .and_then(|s| s.avg_sale_duration)
                                            .and_then(|duration| duration.to_std().ok())
                                            .map(|duration| format_duration_short(duration.as_secs()))
                                            .unwrap_or_else(|| "---".to_string())}
                                    </div>}.into_any(), _ => ().into_any()}}
 />
            </div>
        </div>
    }.into_any()
}

#[component]
pub fn VendorWorldView() -> impl IntoView {
    crate::components::virtual_grid::saved_views::provide_grid_saved_views("vendor-resale-grid");
    let i18n = use_i18n();
    // Seeded here rather than in VendorResaleTable: that lives inside the
    // Suspense closure and remounts on every market refetch, which would keep
    // undoing a filter the user had cleared.
    seed_analyzer_default_view("vendor-resale");
    let params = use_params_map();
    let world = Signal::derive(move || params.with(|p| p.get("world").clone()).unwrap_or_default());

    // We fetch sales for better estimation, even though we are comparing to vendor prices
    let sales = columnar_resource(
        move || params.with(|p| p.get("world").clone()),
        move |world| async move {
            get_recent_sales_for_world(&world.ok_or(AppError::ParamMissing)?).await
        },
    );

    let world_cheapest_listings = columnar_resource(
        move || params.with(|p| p.get("world").clone()),
        move |world| async move {
            let world = world.ok_or(AppError::ParamMissing)?;
            get_cheapest_listings(&world).await
        },
    );

    view! {
        <div class="main-content p-2 sm:p-6">
            <crate::components::meta::MetaCanonical href=move || crate::components::meta::canonical_tool_href("/vendor-resale", Some(&world())) />
            <MetaTitle title=move || format!("{} - {}", t_string!(i18n, vendor_resale_title), world()) />
            <MetaDescription text=move || {
                t_string!(i18n, vendor_resale_meta_desc).to_string().replace("%world%", &world())
            } />
            <div class="flex flex-col gap-4">
                <ToolHeader
                    title=t_string!(i18n, vendor_resale).to_string()
                    summary=t_string!(i18n, vendor_resale_tool_summary_v2).to_string()
                    context=t_string!(i18n, vendor_resale_tool_context).to_string()
                    help_href="/help/vendor-resale"
                    help_body=t_string!(i18n, vendor_resale_tool_help).to_string()
                    calculation=ToolCalculation::new(
                        t_string!(i18n, vendor_resale_calc_title).to_string(),
                        t_string!(i18n, vendor_resale_calc_formula).to_string(),
                        t_string!(i18n, vendor_resale_calc_details).to_string(),
                    )
                    assumptions=vec![
                        t_string!(i18n, vendor_resale_assumption_nq_purchase).to_string(),
                        t_string!(i18n, vendor_resale_assumption_hq_excluded).to_string(),
                        t_string!(i18n, vendor_resale_assumption_no_vendor_names).to_string(),
                    ]
                >
                    // In the header's controls slot, like every other
                    // analyzer, and outside `Suspense` so it survives loading.
                    <VendorWorldNavigator />
                </ToolHeader>

                // Main Content
                <div class="min-h-screen">
                    <Suspense fallback=move || view! { <BoxSkeleton /> }>
                        {move || {
                            let world_cheapest = world_cheapest_listings.get();
                            let sales = sales.get();
                            match (world_cheapest, sales) {
                                (Some(Ok(w)), Some(Ok(s))) => {
                                    Either::Left(
                                        view! {
                                            <VendorResaleTable
                                                sales=s
                                                world_cheapest_listings=w
                                                world=world
                                            />
                                        },
                                    )
                                }
                                _ => {
                                    Either::Right(
                                        view! {
                                            <div class="text-xl text-[color:var(--color-text)] text-center p-8
                                            bg-brand-900/20 rounded-2xl border border-white/10">
                                                {t!(i18n, vendor_resale_loading_data)}
                                            </div>
                                        },
                                    )
                                }
                            }
                        }}
                    </Suspense>
                </div>
            </div>
        </div>
    }
}

#[component]
fn VendorWorldNavigator() -> impl IntoView {
    let i18n = use_i18n();
    let nav = use_navigate();
    let params = use_params_map();
    let worlds = use_context::<LocalWorldData>()
        .expect("Should always have local world data")
        .0
        .unwrap();

    let initial_world = params.with_untracked(|p| {
        let world = p.get_str("world").unwrap_or_default();
        worlds
            .lookup_world_by_name(world)
            .and_then(|w| w.as_world().cloned())
    });

    let (current_world, set_current_world) = signal(initial_world);
    let query = use_query_map_or_default();
    let location = use_location();

    Effect::new(move |_| {
        if let Some(world) = current_world() {
            let url = world_nav_url(
                "/vendor-resale",
                &world.name,
                &location.pathname.get_untracked(),
                &query.get_untracked(),
            );
            if let Some(url) = url {
                nav(
                    &url,
                    NavigateOptions {
                        scroll: false,
                        ..Default::default()
                    },
                );
            }
        }
    });

    view! {
        <div class="flex flex-col md:flex-row items-center gap-2">
            <label class="text-[color:var(--brand-fg)] font-semibold">{t!(i18n, select_world)}</label>
            <div class="w-full md:w-auto">
                <WorldOnlyPicker
                    current_world=current_world.into()
                    set_current_world=set_current_world.into()
                />
            </div>
        </div>
    }
}

#[component]
pub fn VendorResale() -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <crate::components::meta::MetaCanonical href="https://ultros.app/vendor-resale" />
        <MetaTitle title=t_string!(i18n, vendor_resale_meta_title_ultros) />
        <MetaDescription text=t_string!(i18n, vendor_resale_meta_desc_default) />

        <div class="main-content p-2 sm:p-6">
            <div class="flex flex-col gap-8">
                // Hero Section
                <div class="panel p-4 sm:p-8 rounded-2xl">
                    <h1 class="text-3xl font-bold text-[color:var(--brand-fg)] mb-4">
                        {t!(i18n, vendor_resale_tool_title)}
                    </h1>
                    <p class="text-xl text-[color:var(--color-text)] leading-relaxed mb-6">
                        {t!(i18n, vendor_resale_tool_desc)}
                    </p>
                    <p class="text-lg text-[color:var(--color-text)]/90 mb-8">
                        {t!(i18n, vendor_resale_tool_select_world)}
                    </p>

                    // World Selection
                    <div class="panel p-6 rounded-xl">
                        <h2 class="text-xl font-semibold text-[color:var(--brand-fg)] mb-4">
                            {t!(i18n, vendor_resale_choose_world)}
                        </h2>
                        <VendorWorldNavigator />
                    </div>
                </div>

                // Features Grid
                <div class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-6">
                    <div class="panel p-6">
                        <Icon
                            attr:class="text-brand-300 mb-4"
                            width="2.5em"
                            height="2.5em"
                            icon=i::FaMoneyBillTrendUpSolid
                        />
                        <h3 class="text-xl font-bold text-brand-300 mb-2">{t!(i18n, vendor_resale_arbitrage)}</h3>
                        <p class="text-gray-300">
                            {t!(i18n, vendor_resale_arbitrage_desc)}
                        </p>
                    </div>

                    <div class="panel p-6">
                        <Icon
                            attr:class="text-brand-300 mb-4"
                            width="2.5em"
                            height="2.5em"
                            icon=i::FaShopSolid
                        />
                        <h3 class="text-xl font-bold text-brand-300 mb-2">{t!(i18n, vendor_resale_vendor_data)}</h3>
                        <p class="text-gray-300">
                            {t!(i18n, vendor_resale_vendor_data_desc)}
                        </p>
                    </div>

                    <div class="panel p-6">
                        <Icon
                            attr:class="text-brand-300 mb-4"
                            width="2.5em"
                            height="2.5em"
                            icon=i::FaFilterSolid
                        />
                        <h3 class="text-xl font-bold text-brand-300 mb-2">{t!(i18n, vendor_resale_filters)}</h3>
                        <p class="text-gray-300">
                            {t!(i18n, vendor_resale_filters_desc)}
                        </p>
                    </div>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resale_uses_whole_gil_and_truncates_return_only_once() {
        assert_eq!(resale_margin(153, 100, false), (53, 53));
        assert_eq!(resale_margin(129, 100, false), (29, 29));
        assert_eq!(resale_margin(21, 30, true), (-11, -36));
        assert_eq!(resale_margin(1, 1, true), (-1, -100));
        assert_eq!(resale_margin(999_999_999, 1, true), (949_999_998, i32::MAX));
        assert_eq!(resale_margin(100, 0, true), (95, 0));
    }

    #[test]
    fn duration_bookmarks_keep_strict_bounds_and_canonical_precedence() {
        use crate::components::virtual_grid::registry::{canonical_query, resolve_filters};
        let aliases = vendor_filter_aliases();
        let mut query = leptos_router::params::ParamsMap::new();
        query.insert("next-sale", "1.5s".into());
        let filter = resolve_filters(&query, &aliases)
            .remove("sale-time")
            .unwrap();
        assert_eq!(filter.op, FilterOp::Lt);
        for (seconds, expected) in [(1.49, true), (1.5, false), (1.51, false)] {
            assert_eq!(
                filter.matches(&GridValue::Number(seconds), false),
                Some(expected)
            );
        }
        assert_eq!(filter.matches(&GridValue::Missing, false), Some(false));
        query.insert("gf", r#"{"sale-time":{"op":"gte","value":"2"}}"#.into());
        let canonical = canonical_query(&query, &aliases);
        assert_eq!(canonical.get("next-sale").as_deref(), Some(""));
        assert_eq!(
            resolve_filters(&canonical, &aliases)["sale-time"].op,
            FilterOp::Gte
        );
    }

    /// A preset is applied by rebuilding the URL from its query, so a stray
    /// separator or an empty pair would ship straight into the address bar.
    #[test]
    fn every_preset_query_is_a_clean_query_string() {
        for query in PRESET_QUERIES {
            assert!(query.starts_with('?'), "{query}");
            assert!(!query.ends_with('&'), "{query}");
            assert!(!query.contains("&&"), "{query}");
            for pair in query.trim_start_matches('?').split('&') {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                assert!(!key.is_empty(), "{query}");
                assert!(!value.is_empty(), "{query}");
            }
        }
    }

    /// Renaming a sort token or retiring a filter would otherwise leave a
    /// built-in view quietly pointing at nothing.
    #[test]
    fn preset_queries_only_use_keys_this_page_still_reads() {
        for query in PRESET_QUERIES {
            for pair in query.trim_start_matches('?').split('&') {
                let (key, value) = pair.split_once('=').expect("key=value");
                match key {
                    "sort" => assert!(SortMode::from_str(value).is_ok(), "{query}"),
                    "dir" => assert!(SortDir::from_str(value).is_ok(), "{query}"),
                    other => assert!(LEGACY_PRESET_FILTER_KEYS.contains(&other), "{query}"),
                }
            }
        }
    }

    #[test]
    fn sale_basis_includes_vendor_history_without_inventing_a_listing() {
        use ultros_api_types::{cheapest_listings::CheapestListingItem, sale_stats::ItemSaleStats};
        let table = VendorProfitTable::from_catalog(
            RecentSales { sales: Vec::new() },
            CheapestListings {
                cheapest_listings: vec![CheapestListingItem {
                    item_id: 1,
                    hq: false,
                    cheapest_price: 100,
                    world_id: 42,
                }],
            },
            [(1, 10), (2, 20), (3, 30), (4, 40)].into_iter().collect(),
        );
        let stats: StatsIndex = [
            (
                (2, false),
                ItemSaleStats {
                    item_id: 2,
                    median_price: 150,
                    min_price: 120,
                    avg_price: 175,
                    ..Default::default()
                },
            ),
            (
                (3, true),
                ItemSaleStats {
                    item_id: 3,
                    hq: true,
                    median_price: 999,
                    ..Default::default()
                },
            ),
        ]
        .into_iter()
        .collect();
        let defaults = table.candidates(PriceSignal::ListingMin, Some(&stats));
        assert_eq!(
            defaults.iter().map(|row| row.item_id).collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(table.candidates(PriceSignal::SaleMedian, None).len(), 1);
        for (basis, expected) in [
            (PriceSignal::SaleMedian, 150),
            (PriceSignal::SaleMin, 120),
            (PriceSignal::SaleAvg, 175),
        ] {
            let rows = table.candidates(basis, Some(&stats));
            assert_eq!(
                rows.iter().map(|row| row.item_id).collect::<Vec<_>>(),
                vec![1, 2]
            );
            let (history_only, fallback) = with_revenue_basis(&rows[1], basis, Some(&stats));
            assert_eq!(history_only.market_price, expected);
            assert_eq!(history_only.vendor_price, 20);
            assert_eq!(history_only.listing_price, None);
            assert_eq!(history_only.market_world_id, 0);
            assert!(!fallback);
        }
    }

    #[test]
    fn pending_revenue_does_not_filter_using_temporary_fallback_prices() {
        // The provisional listing fails the floor, but the eventual selected
        // sale estimate passes it. It must stay eligible throughout loading.
        assert!(passes_financial_floor(20, Some(100), true));
        assert!(passes_financial_floor(120, Some(100), false));
        assert!(!passes_financial_floor(20, Some(100), false));
        assert!(passes_financial_floor(-10, None, false));
    }

    #[test]
    fn selected_revenue_keeps_vendor_cost_and_actual_listing_context() {
        use ultros_api_types::sale_stats::ItemSaleStats;
        let original = calc(40, 100, None).inner;
        let stats = [
            (
                (1, false),
                ItemSaleStats {
                    item_id: 1,
                    median_price: 75,
                    min_price: 50,
                    avg_price: 90,
                    ..Default::default()
                },
            ),
            (
                (1, true),
                ItemSaleStats {
                    item_id: 1,
                    hq: true,
                    median_price: 999,
                    ..Default::default()
                },
            ),
        ]
        .into_iter()
        .collect::<StatsIndex>();
        for (basis, expected) in [
            (PriceSignal::SaleMedian, 75),
            (PriceSignal::SaleMin, 50),
            (PriceSignal::SaleAvg, 90),
        ] {
            let (priced, fallback) = with_revenue_basis(&original, basis, Some(&stats));
            assert_eq!(priced.market_price, expected);
            assert_eq!(priced.vendor_price, 40);
            assert_eq!(priced.listing_price, Some(100));
            assert!(!fallback);
        }
        let (priced, fallback) = with_revenue_basis(&original, PriceSignal::SaleMedian, None);
        assert_eq!(priced.market_price, 100);
        assert!(fallback);
        let (priced, fallback) =
            with_revenue_basis(&original, PriceSignal::ListingMin, Some(&stats));
        assert!(Arc::ptr_eq(&priced, &original));
        assert!(!fallback);
    }

    use std::str::FromStr;

    #[test]
    fn test_sort_mode_from_str() {
        // Valid states matching URL query parameters
        assert_eq!(SortMode::from_str("roi"), Ok(SortMode::Roi));
        assert_eq!(SortMode::from_str("profit"), Ok(SortMode::Profit));
        assert_eq!(
            SortMode::from_str("vendor-price"),
            Ok(SortMode::VendorPrice)
        );
        assert_eq!(
            SortMode::from_str("market-price"),
            Ok(SortMode::MarketPrice)
        );
        assert_eq!(SortMode::from_str("sale-time"), Ok(SortMode::SaleTime));
        // Verify invalid options trigger fallback/error paths instead of parsing panic
        assert_eq!(SortMode::from_str("unknown"), Err(()));
        assert_eq!(SortMode::from_str(""), Err(()));
    }

    #[test]
    fn every_sort_token_round_trips_through_display() {
        // Display must emit exactly the token FromStr parses — that round
        // trip through `?sort=` is the whole mechanism of the shared header.
        for mode in [
            SortMode::Roi,
            SortMode::Profit,
            SortMode::VendorPrice,
            SortMode::MarketPrice,
            SortMode::SaleTime,
        ] {
            assert_eq!(SortMode::from_str(&mode.to_string()), Ok(mode));
        }
    }

    #[test]
    fn sort_defaults_keep_old_links_meaning() {
        // The shared header omits `dir` when it matches the column's default,
        // so bookmarked `?sort=` links resolve through these. Flipping one
        // silently changes what old links mean.
        for mode in [SortMode::Roi, SortMode::Profit, SortMode::MarketPrice] {
            assert_eq!(mode.default_dir(), SortDir::Desc, "{mode}");
        }
        for mode in [SortMode::VendorPrice, SortMode::SaleTime] {
            assert_eq!(mode.default_dir(), SortDir::Asc, "{mode}");
        }
        assert_eq!(<SortMode as SortColumn>::fallback(), SortMode::Roi);
    }

    fn calc(
        vendor_price: i32,
        market_price: i32,
        avg_secs: Option<i64>,
    ) -> CalculatedVendorProfitData {
        CalculatedVendorProfitData {
            inner: Arc::new(VendorProfitData {
                item_id: 1,
                vendor_price,
                market_price,
                market_world_id: 0,
                listing_price: Some(market_price),
                sale_summary: avg_secs.map(|secs| SaleSummary {
                    item_id: 1,
                    hq: false,
                    num_sold: 6,
                    avg_sale_duration: Some(Duration::seconds(secs)),
                    days_since_last_sale: None,
                    max_price: 0,
                    avg_price: 0,
                    median_price: 0,
                    min_price: 0,
                }),
            }),
            profit: market_price - vendor_price,
            return_on_investment: 0,
            price_fallback: false,
        }
    }

    #[test]
    fn vendor_price_sorts_cheapest_first_by_default() {
        let mut rows = vec![calc(30, 0, None), calc(10, 0, None), calc(20, 0, None)];
        sort_rows(
            &mut rows,
            SortMode::VendorPrice,
            SortMode::VendorPrice.default_dir(),
        );
        assert_eq!(
            rows.iter()
                .map(|r| r.inner.vendor_price)
                .collect::<Vec<_>>(),
            vec![10, 20, 30]
        );
    }

    #[test]
    fn market_price_sorts_both_directions() {
        let mut rows = vec![calc(0, 10, None), calc(0, 30, None), calc(0, 20, None)];
        sort_rows(&mut rows, SortMode::MarketPrice, SortDir::Desc);
        assert_eq!(
            rows.iter()
                .map(|r| r.inner.market_price)
                .collect::<Vec<_>>(),
            vec![30, 20, 10]
        );
        sort_rows(&mut rows, SortMode::MarketPrice, SortDir::Asc);
        assert_eq!(
            rows.iter()
                .map(|r| r.inner.market_price)
                .collect::<Vec<_>>(),
            vec![10, 20, 30]
        );
    }

    #[test]
    fn sale_time_sorts_rows_without_history_last_in_both_directions() {
        // A row with no sales has no avg sale time; whichever direction is
        // asked for, it must never displace a row that has real data.
        let mut rows = vec![
            calc(0, 0, Some(300)),
            calc(0, 0, None),
            calc(0, 0, Some(100)),
        ];
        sort_rows(&mut rows, SortMode::SaleTime, SortDir::Asc);
        let times = |rows: &[CalculatedVendorProfitData]| {
            rows.iter()
                .map(|r| {
                    r.inner
                        .sale_summary
                        .as_ref()
                        .and_then(|s| s.avg_sale_duration)
                        .map(|d| d.num_seconds())
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(times(&rows), vec![Some(100), Some(300), None]);
        sort_rows(&mut rows, SortMode::SaleTime, SortDir::Desc);
        assert_eq!(times(&rows), vec![Some(300), Some(100), None]);
    }

    /// Builds just the fields `is_suspicious_market_price` reads.
    fn summary(num_sold: usize, median_price: i32) -> SaleSummary {
        SaleSummary {
            item_id: 1,
            hq: false,
            num_sold,
            avg_sale_duration: None,
            days_since_last_sale: None,
            max_price: median_price,
            avg_price: median_price,
            median_price,
            min_price: median_price,
        }
    }

    #[test]
    fn recommended_suspicious_filter_is_explicit_and_can_be_cleared() {
        use ultros_ui_grid::view_policy::{explicit_query, parse_query, recommended_query};

        let recommended = parse_query(&recommended_query("vendor-resale"));
        let setting = recommended
            .get(FILTER_SUSPICIOUS)
            .and_then(|value| value.parse().ok());
        assert_eq!(setting, Some(false));
        let recent = summary(6, 1_000);
        assert!(!passes_suspicious_filter(setting, 50_001, Some(&recent)));
        assert!(passes_suspicious_filter(setting, 50_000, Some(&recent)));
        assert!(passes_suspicious_filter(setting, 999_999_999, None));
        assert!(passes_suspicious_filter(
            setting,
            999_999_999,
            Some(&summary(0, 0))
        ));

        let unrestricted = parse_query(&explicit_query("vendor-resale", ""));
        let cleared = unrestricted
            .get(FILTER_SUSPICIOUS)
            .and_then(|value| value.parse().ok());
        assert_eq!(cleared, None);
        assert!(passes_suspicious_filter(cleared, 50_001, Some(&recent)));
        assert!(passes_suspicious_filter(Some(true), 50_001, Some(&recent)));
    }

    /// The eight rows that filled the top of `/vendor-resale/Gilgamesh` on a
    /// live load, with each item's real median recent sale price. Every one is
    /// a listing nobody will ever buy, and because ROI is computed off the
    /// listing they sorted above every genuine opportunity.
    #[test]
    fn real_gilgamesh_top_rows_are_all_suspicious() {
        // (item name, listed market price, median of the item's recent sales
        // as `compute_summary` computes it from the live API response)
        let observed = [
            ("Sweet Rice Cake", 18_999_996, 6_249),
            ("Copper Wristlets", 150_000_000, 849),
            ("Hyuran Longboots", 9_999_999, 9_999),
            ("Steel Jig", 71_428_571, 295),
            ("Leather Crakows", 20_000_000, 9_000),
            ("Goatskin Eyepatch", 100_000_000, 11_504),
            ("Horn Ring", 150_000_000, 12_747),
        ];
        for (name, market_price, median) in observed {
            assert!(
                is_suspicious_market_price(market_price, Some(&summary(6, median))),
                "{name}: listing {market_price} vs median sale {median} should be suspicious",
            );
        }
    }

    /// A listing at or near what the item actually clears for is the whole
    /// point of the page and must survive the filter. 0.99x is the measured
    /// median listing/sale ratio and 10.2x the 95th percentile.
    #[test]
    fn ordinary_listings_are_kept() {
        for (market_price, median) in [(990, 1_000), (1_000, 1_000), (10_200, 1_000)] {
            assert!(
                !is_suspicious_market_price(market_price, Some(&summary(6, median))),
                "listing {market_price} vs median sale {median} must be kept",
            );
        }
    }

    /// Exactly at the multiple is kept; one gil past it is not.
    #[test]
    fn threshold_boundary_is_exclusive() {
        let median = 1_000;
        let at = (median as i64 * SUSPICIOUS_PRICE_MULTIPLE) as i32;
        assert!(!is_suspicious_market_price(at, Some(&summary(6, median))));
        assert!(is_suspicious_market_price(
            at + 1,
            Some(&summary(6, median))
        ));
    }

    /// Rows we cannot judge are kept rather than penalized — same rule the
    /// server-side quality filter uses for rows without ClickHouse coverage.
    /// Without this, every item lacking recent sales would silently vanish.
    #[test]
    fn unjudgeable_rows_are_kept() {
        assert!(
            !is_suspicious_market_price(150_000_000, None),
            "no sale summary at all must not be filtered"
        );
        assert!(
            !is_suspicious_market_price(150_000_000, Some(&summary(0, 0))),
            "zero recorded sales must not be filtered"
        );
        assert!(
            !is_suspicious_market_price(150_000_000, Some(&summary(6, 0))),
            "a degenerate zero median must not be filtered"
        );
    }

    /// The largest price FFXIV allows against the smallest possible median
    /// must not overflow the multiplication.
    #[test]
    fn extreme_prices_do_not_overflow() {
        assert!(is_suspicious_market_price(
            999_999_999,
            Some(&summary(6, 1))
        ));
        assert!(!is_suspicious_market_price(
            999_999_999,
            Some(&summary(6, i32::MAX))
        ));
    }
}
