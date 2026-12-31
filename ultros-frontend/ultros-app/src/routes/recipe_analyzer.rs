mod breakdown;
#[cfg(feature = "ssr")]
pub mod market_report;

use super::world_nav::use_analyzer_world;
use crate::analyzer_kit::cells::{CellNote, CellValue, Enrich};
use crate::analyzer_kit::columns::{
    CellCtx, ColumnKind, ColumnSpec, Layer, LazyFeed, PickerContext, PickerGroup, Sortability,
    ToolColumnMeta, default_dir_for, grouped_picker_options, sort_from_token, sort_token,
    sortability_for,
};
use crate::analyzer_kit::enrichment::{
    DEBOUNCE_MS, EnrichmentConfig, PREFETCH_MARGIN, SparkKey, SparkStore, SparkValue,
    use_visible_enrichment,
};
use crate::analyzer_kit::filters::{register_filters, toggle_control};
use crate::analyzer_kit::formula::{
    FormulaMarks, PriceSignal, ProfitFormula, ProfitLine, Scope, SellScope, per_unit_cost,
    profit_line,
};
use crate::analyzer_kit::grid::{
    AnalyzerGrid, AnalyzerRow, CustomCell, HeaderExtra, HeaderExtras, HeaderLine2, HeaderPill,
    MarkLabels,
};
use crate::analyzer_kit::hop::{HopGain, WorldsToVisit, hop_gain, worlds_to_visit};
use crate::analyzer_kit::market::{MarketData, MarketSubject, use_market_data_with};
use crate::analyzer_kit::needed::{
    BodyRole, NeededSignals, RecipeNeeds, SALE_STATS_WINDOW_DAYS, STATS_30_WINDOW_DAYS,
    SignalWants, needed_bodies, needed_signals,
};
use crate::analyzer_kit::signals::{
    LateStats, PriceLookup, SignalView, StatsIndex, stat_only_cheapest, stat_price, stats_index,
};
use crate::analyzer_kit::stat_columns::{StatKind, Window, stat_label, window_label};
use crate::analyzer_kit::strip::{FormulaStrip, StripSelect, StripTerm};
use crate::analyzer_kit::window::{MarketWindow, MarketWindowControl};
use crate::columnar_wire::columnar_resource;
use crate::components::crafting_cost::{
    CostBreakdown, CraftingCostOptions, ShardsMode, compute_cost, vendor_price_map,
};
use crate::components::item_actions::ItemActions;
use crate::components::meta::{MetaCanonical, MetaDescription, MetaTitle, canonical_tool_href};
use crate::components::on_hand_input::{ActiveListBanner, OnHandMap, on_hand_ready};
use crate::components::related_items::shard_item_ids;
use crate::components::term_badge::TermRole;
use crate::components::virtual_grid::ColumnFilter;
use crate::components::virtual_grid::metrics::{FilterOp, GridValue};
use crate::components::virtual_grid::registry::{
    FilterAlias, FilterRegistry, column_query, resolve_filters,
};
use crate::components::virtual_grid::saved_views::{
    GridPresetView, GridSavedViews, provide_grid_saved_views,
};
use crate::global_state::craft_options::{self, CraftOptions};
use crate::global_state::region_for_world::use_datacenter_for_world;
use crate::global_state::xiv_data::tracked_data;
use crate::i18n::*;
use crate::price_basis::{BuyScope, CostBasis, RevenueMetric};
use crate::query_defaults::{filter_query_signal, seed_analyzer_default_view};
use crate::ws::realtime::use_realtime;
use crate::{
    analysis::{
        SalesStats, VS_MEDIAN_DISPLAY_CEILING_PCT, analyze_sales, first_to_last_pct,
        is_troll_listing, profit_per_day_from_rate,
    },
    api::{get_cheapest_listings, get_recent_sales_for_world, get_sale_stats, post_sparklines},
    components::{
        add_recipe_to_list::AddRecipeToList,
        control_bar::{ControlBar, parse_visible_cols},
        crafter_settings::CrafterSettings,
        gil::*,
        icon::Icon,
        item_icon::*,
        query_button::QueryButton,
        realtime_status::RealtimeStatus,
        skeleton::{BoxSkeleton, InlineStatusSkeleton},
        sort_header::{SortColumn, SortDir, cmp_none_last},
        tool_help::*,
        tooltip::Tooltip,
        world_picker::WorldOnlyPicker,
    },
    global_state::{
        LocalWorldData, cookies::Cookies, crafter_levels::CrafterLevels,
        region_for_world::use_region_for_world,
    },
};
use breakdown::{BreakdownToggle, RecipeBreakdownDrawer};
use icondata as i;
use leptos::prelude::*;
use leptos_i18n::I18nContext;
use leptos_router::{NavigateOptions, hooks::use_navigate};
use leptos_use::{UseIntervalReturn, use_interval};
use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;
use std::{cmp::Ordering, collections::HashMap, fmt::Display, str::FromStr, sync::Arc};
use thousands::Separable;
use ultros_api_types::{
    cheapest_listings::{CheapestListings, CheapestListingsMap},
    recent_sales::{RecentSales, SaleData},
    sale_stats::{BulkSaleStats, ItemSaleStats},
    sparklines::{SparklineSeries, SparklinesRequest},
    trends::ConfidenceBand,
};
use xiv_gen::{ItemId, Recipe, RecipeLevelTableId};

use crate::components::app_link::use_query_map_or_default;
use crate::query_defaults::query_signal;

#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct StatFailures {
    buy: bool,
    sell: bool,
    revenue: bool,
}

/// Where the row's revenue came from. `Unpriced` is a value the cells
/// render as "—", not a zero sentinel: a sale-statistic revenue with no
/// sale row for the window on the sell place. No listing stands in for
/// it — the 2026-09-18 Gilgamesh row was a 24,999,999 listing on another
/// world wearing a "sale median" heading.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Revenue {
    Priced {
        price: i32,
        /// `price` is not the selected signal on the sell world: the
        /// listing fell back to the buy scope.
        fell_back: bool,
    },
    Unpriced,
}

/// Evidence about the listing actually used for revenue. Missing or mismatched
/// history cannot establish that a listing is suspicious (or trustworthy).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ListingAssessment {
    NotListing,
    Unverified,
    Supported,
    Suspicious,
}

fn assess_listing(
    signal: PriceSignal,
    price: i32,
    matching_listing: Option<i32>,
    median: Option<i32>,
) -> ListingAssessment {
    if signal != PriceSignal::ListingMin {
        return ListingAssessment::NotListing;
    }
    match median.filter(|median| *median > 0) {
        Some(median) if matching_listing == Some(price) => {
            if is_troll_listing(price, median) {
                ListingAssessment::Suspicious
            } else {
                ListingAssessment::Supported
            }
        }
        _ => ListingAssessment::Unverified,
    }
}

fn listing_visible(assessment: ListingAssessment, hide_suspicious: bool) -> bool {
    !hide_suspicious || assessment != ListingAssessment::Suspicious
}

/// These canonical native sorts always have settled query values (Missing is
/// settled), so QueryGrid will run the exact domain comparator. Keep the native
/// fallback for provider-backed sorts that QueryGrid can suspend while loading.
fn grid_owns_settled_recipe_sort(token: Option<&str>) -> bool {
    matches!(
        token,
        Some("grid:profit" | "grid:roi" | "grid:cost" | "grid:price")
    )
}

/// Shared market columns describe the home world's exact output quality,
/// even when the recipe values revenue across a datacenter or region.
fn recipe_market_subject(
    row: &RecipeProfitData,
    home_listings: Option<&CheapestListingsMap>,
) -> MarketSubject {
    let listing = home_listings.and_then(|listings| {
        let matches = listings.find_matching_listings(row.recipe.item_result);
        if row.stat_hq { matches.hq } else { matches.lq }
    });
    let mut subject = MarketSubject::new(
        row.recipe.item_result,
        row.stat_hq,
        listing.map_or(0, |listing| listing.world_id),
    );
    subject.listing_price = listing.map(|listing| listing.price);
    subject
}

impl RecipeProfitData {
    fn price(&self) -> Option<i32> {
        match self.revenue {
            Revenue::Priced { price, .. } => Some(price),
            Revenue::Unpriced => None,
        }
    }
    fn fell_back(&self) -> bool {
        matches!(
            self.revenue,
            Revenue::Priced {
                fell_back: true,
                ..
            }
        )
    }
    fn profit(&self) -> Option<i32> {
        self.line.map(|l| l.profit)
    }
    fn roi(&self) -> Option<i32> {
        self.line.map(|l| l.roi)
    }
    fn tax(&self) -> Option<i32> {
        self.line.map(|l| l.tax)
    }
}

/// The Profit column's query value: the number, or `Missing` for an
/// unpriced row so a threshold hides it rather than ranking it at zero.
fn profit_query_value(r: &RecipeProfitData) -> GridValue {
    r.profit()
        .map(|p| GridValue::Number(f64::from(p)))
        .unwrap_or(GridValue::Missing)
}

#[derive(Clone, Debug, PartialEq)]
struct RecipeProfitData {
    listing_assessment: ListingAssessment,
    stats_failed: StatFailures,
    recipe: &'static Recipe,
    /// The selected revenue signal at the sell place, or nothing.
    revenue: Revenue,
    /// The ledger line under the selected formula; `None` exactly when
    /// `revenue` is `Unpriced`.
    line: Option<ProfitLine>,
    cost: i32,
    cheapest_world_id: i32,
    /// The selected cost signal's full run, kept for the cost breakdown
    /// drawer and the sub-craft badge. Moved in, never cloned: one
    /// allocation per row, and the alternative signals' runs are still
    /// dropped once `cost_alt` has read them.
    breakdown: Arc<CostBreakdown>,
    daily_sales: f32,
    avg_price: i32,
    total_sales: usize,
    required_level: i32,
    // Sell-world market context, from the widened sale stats. All zero /
    // `Unknown` when the stats aren't fetched (no stats-backed column
    // visible and a listing revenue basis) or the item had no sales.
    last_sold_unix: i64,
    units_sold: u64,
    /// Presence of the selected-quality seven-day row; zero units and absent
    /// history must remain different values for shared column filters.
    has_sell_stats: bool,
    /// The evidence the Sold in window row filter was applied against: the
    /// output sold at least once in the page window on the revenue body.
    /// The filter reads its own local binding in `price_rows`, not this
    /// field — it is recorded here so tests (and a future column) can see
    /// what the pass decided.
    sold_in_window: bool,
    /// The evidence the Last sold within row filter was applied against:
    /// the newest sale of either quality in that same body; `None` = no
    /// sale in the window. Recorded for the same reason as
    /// `sold_in_window`.
    window_last_sold_unix: Option<i64>,
    vwap: i32,
    /// Current sell price vs the window VWAP, as a percent. `None` when
    /// there is no VWAP to compare against.
    vwap_pct: Option<f32>,
    confidence: ConfidenceBand,
    /// Quality of the selected revenue price. All quality-specific market
    /// context, including the lazy feeds, uses this exact quality. Requiring
    /// HQ ingredients does not change which output price wins.
    stat_hq: bool,
    /// Per-unit cost under each cost signal that was run, by
    /// `PriceSignal::index`; `None` = not run (not needed, capped, or a
    /// sale signal with no buy-scope body).
    cost_alt: [Option<i32>; 4],
    /// The bare sell-world statistic (or listing) per revenue signal, no
    /// fallback; `None` = no row.
    rev_alt: [Option<i32>; 4],
    /// The sell world's 7-day median for the revenue price's quality.
    /// Missing same-quality history means no comparison; the other quality
    /// can trade at a very different price and is not a substitute.
    ///
    /// Deliberately NOT `rev_alt[SaleMedian]`: that one is
    /// `stat_only_cheapest`, the cheaper of NQ and HQ, which is the right
    /// meaning for the "Sale median (7d)" *alternative revenue* column and
    /// the wrong one for a comparison against this row's own price. Prod
    /// showed the cost of confusing them: an HQ price measured against an
    /// NQ median read "vs median +399900%", in green.
    sell_median: Option<i32>,
    /// Marketable ingredient lines no listing priced, under the selected
    /// signal. They cost 0 here (row membership unchanged) and are said so.
    unpriced: u16,
    /// `None` when Hop gain was not wanted, or there is no sell-world
    /// listing body to price the home side against.
    hop: Option<HopGain>,
    /// `None` when Worlds to visit was not wanted, or Buy from = This world.
    worlds: Option<WorldsToVisit>,
    /// Scope vs home's state for this row: `Off` unless the column was
    /// asked for at a wider sell scope, then the two places' figures under
    /// the selected revenue signal, or `Unavailable` when either place has
    /// none. The column renders `place − home`.
    scope_vs_home: ScopeVsHome,
    /// Whether median and VWAP comparisons use the same market as the price.
    price_is_sell_world: bool,
    /// Gil traded of the output at the revenue place over the page window,
    /// for the priced quality; `None` = no row (or a zero from an old
    /// server, which is unknown rather than a free market).
    rev_gil: Option<u64>,
    /// The thinnest ingredient market: the smallest gil traded over the
    /// page window among the ingredient lines the cost pass bought on the
    /// buy scope. `None` = no market-bought line, or no buy-scope body.
    cost_gil: Option<u64>,
    /// World of the listing the price was read from, when the price IS a
    /// listing — including a listing that fell back to the buy scope. 0
    /// when the price came from a sell-place statistic instead: the
    /// statistic's own world is not what this field answers, and no
    /// listing (same world or not) stands in for it.
    revenue_world_id: i32,
}

/// The page window every sale signal reads, from the context the page
/// provides; seven days wherever no page has (tests, other hosts), which
/// is what every label said before the window existed.
fn selected_window() -> Window {
    use_context::<MarketWindow>()
        .map(|w| w.selected.get())
        .unwrap_or(Window::D7)
}

/// Current sell price vs the window VWAP, as a percent. `None` when there
/// is no VWAP to compare against (no sales in the window, or an old
/// server that doesn't serve the column).
fn vwap_pct(market_price: i32, vwap: i32) -> Option<f32> {
    (vwap > 0).then(|| (market_price - vwap) as f32 / vwap as f32 * 100.0)
}

/// Collapse the NQ/HQ rows from the 7-day rollup into the sale summary used
/// by the always-visible velocity and average-price columns. The rollup is the
/// default source so the analyzer does not need a second recent-sales payload;
/// raw samples remain available when the user explicitly enables outlier
/// filtering.
fn sales_stats_from_rollup(
    stats: &HashMap<(i32, bool), ItemSaleStats>,
    item_id: i32,
) -> Option<SalesStats> {
    let rows = [false, true]
        .into_iter()
        .filter_map(|hq| stats.get(&(item_id, hq)))
        .filter(|row| row.num_sold > 0)
        .collect::<Vec<_>>();
    let total_sales = rows.iter().map(|row| row.num_sold).sum::<i64>();
    if total_sales <= 0 {
        return None;
    }
    let price_total = rows
        .iter()
        .map(|row| i128::from(row.avg_price) * i128::from(row.num_sold))
        .sum::<i128>();

    Some(SalesStats {
        daily_sales: total_sales as f32 / f32::from(SALE_STATS_WINDOW_DAYS),
        avg_price: (price_total / i128::from(total_sales)) as i32,
        total_sales: usize::try_from(total_sales).unwrap_or(usize::MAX),
    })
}

/// Sort ordinal for the confidence band: better bands sort higher, and
/// rows without deep-scan data (`Unknown`) sort below everything so a
/// descending confidence sort surfaces trustworthy rows first.
fn confidence_rank(band: ConfidenceBand) -> u8 {
    match band {
        ConfidenceBand::Unknown => 0,
        ConfidenceBand::Unusable => 1,
        ConfidenceBand::Low => 2,
        ConfidenceBand::Medium => 3,
        ConfidenceBand::High => 4,
    }
}

/// Acronym for a `Recipe::craft_type`, matching the `CraftType` sheet order.
/// Empty for anything outside the eight crafters.
fn craft_type_acronym(craft_type: i32) -> &'static str {
    match craft_type {
        0 => "CRP",
        1 => "BSM",
        2 => "ARM",
        3 => "GSM",
        4 => "LTW",
        5 => "WVR",
        6 => "ALC",
        7 => "CUL",
        _ => "",
    }
}

/// The user's level for a job acronym, or `None` if the acronym isn't a
/// crafter. Shares one table with the recipe filter so the per-job empty state
/// can never disagree with the rows the filter actually kept.
fn level_for_job_code(levels: &CrafterLevels, code: &str) -> Option<i32> {
    Some(match code {
        "CRP" => levels.carpenter,
        "BSM" => levels.blacksmith,
        "ARM" => levels.armorer,
        "GSM" => levels.goldsmith,
        "LTW" => levels.leatherworker,
        "WVR" => levels.weaver,
        "ALC" => levels.alchemist,
        "CUL" => levels.culinarian,
        _ => return None,
    })
}

/// Every crafter acronym, in `CraftType` order.
const JOB_CODES: [&str; 8] = ["CRP", "BSM", "ARM", "GSM", "LTW", "WVR", "ALC", "CUL"];

// --- Pricing methodology options -------------------------------------------
// (token, localized label) pairs for the three pricing selects. Free
// functions rather than closures inside the page component because both the
// chip row and [`RecipePriceControls`] render them.

fn cost_basis_options(
    i18n: I18nContext<Locale, I18nKeys>,
    window: Window,
) -> Vec<(&'static str, String)> {
    vec![
        (
            "listing-min",
            t_string!(i18n, price_basis_listing_min).to_string(),
        ),
        ("sale-median", stat_label(StatKind::Median, window)),
        ("sale-min", stat_label(StatKind::Min, window)),
        ("sale-avg", stat_label(StatKind::Average, window)),
    ]
}

fn buy_scope_options(i18n: I18nContext<Locale, I18nKeys>) -> Vec<(&'static str, String)> {
    vec![
        ("world", t_string!(i18n, buy_scope_home_world).to_string()),
        ("datacenter", t_string!(i18n, datacenter).to_string()),
        ("region", t_string!(i18n, region).to_string()),
    ]
}

/// Which market the sale price is READ from. The same three tokens the buy
/// side uses, with their own "this world" label: the buy side's reads "This
/// world only" in a buying sentence, and this one sits in a chip about
/// where a price comes from. Datacenter and Region reuse the shared nouns.
fn sell_scope_options(i18n: I18nContext<Locale, I18nKeys>) -> Vec<(&'static str, String)> {
    vec![
        ("world", t_string!(i18n, sell_scope_this_world).to_string()),
        ("datacenter", t_string!(i18n, datacenter).to_string()),
        ("region", t_string!(i18n, region).to_string()),
    ]
}

/// The header sub-labels for one set of marks: each priced side names the
/// signal *and* the place it was read from, and the result column carries
/// the tool's own sub-line. Built key by key and never iterated, so no
/// `HashMap` ordering can reach the DOM.
fn mark_labels(
    m: &FormulaMarks,
    cost_short: &str,
    revenue_short: &str,
    profit_sub: &str,
) -> MarkLabels {
    MarkLabels {
        labels: [
            (TermRole::Result, profit_sub.to_string()),
            (
                TermRole::Revenue,
                format!("{revenue_short} · {}", m.sell_place),
            ),
            (TermRole::Cost, format!("{cost_short} · {}", m.buy_place)),
        ]
        .into_iter()
        .collect(),
    }
}

/// The short name a header sub-label or a strip chip uses for a signal
/// ("listing", "30d median"), as opposed to the long picker labels in
/// [`cost_basis_options`].
fn short_signal(i18n: I18nContext<Locale, I18nKeys>, s: PriceSignal, window: Window) -> String {
    let days = window.days().to_string();
    match s {
        PriceSignal::ListingMin => t_string!(i18n, signal_short_listing_min).to_string(),
        PriceSignal::SaleMin => t_string!(i18n, signal_short_sale_min, days = days).to_string(),
        PriceSignal::SaleMedian => {
            t_string!(i18n, signal_short_sale_median, days = days).to_string()
        }
        PriceSignal::SaleAvg => t_string!(i18n, signal_short_sale_avg, days = days).to_string(),
    }
}

/// Price assumptions stay visible above the results toolbar, with the
/// window every sale signal reads beside them.
#[component]
fn RecipePriceControls(terms: Callback<(), Vec<StripTerm>>, window: MarketWindow) -> impl IntoView {
    let i18n = use_i18n();
    let expanded = RwSignal::new(false);
    view! {
        <div class="flex flex-wrap items-center gap-2" data-analyzer-price-controls>
            <div class="analyzer-assumptions">
                <p class="sm:hidden text-sm text-[color:var(--color-text-muted)]">{move || terms.run(()).into_iter().map(|term| {
                    let mut parts = vec![term.label.get()];
                    if let Some(select) = term.select { let value = select.value.get(); parts.extend(select.options.into_iter().filter(|(key, _)| *key == value).map(|(_, label)| label)); }
                    if let Some(place) = term.place { parts.push(place.get()); }
                    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
                }).collect::<Vec<_>>().join(" · ")}</p>
                <button type="button" class="btn-secondary sm:hidden" aria-expanded=move || expanded.get().to_string() on:click=move |_| expanded.update(|value| *value = !*value)>{t!(i18n, a11y_assumptions)}</button>
                <div class=move || if expanded.get() { "block" } else { "hidden sm:block" }><FormulaStrip terms=terms.run(()) /></div>
            </div>
            <MarketWindowControl window=window />
        </div>
    }
}

// --- Filter registry -------------------------------------------------------
// Each id is the `filter_query_signal` key it drives, so the list doubles as
// the URL contract (mirrors the analyzer/currency-exchange convention).
const FILTER_PROFIT: &str = "profit";
const FILTER_ROI: &str = "roi";
const FILTER_MIN_SALES: &str = "min-sales";
const FILTER_JOB: &str = "job";
const FILTER_COST_BASIS: &str = "cost-basis";
const FILTER_REVENUE: &str = "revenue";
const FILTER_BUY_SCOPE: &str = "buy-scope";
const FILTER_SELL_SCOPE: &str = "sell-scope";
// Set by clicking a world/DC name in the cheapest-listing columns (same
// `QueryButton` flow as the flip finder), not from the `+ Filter` menu —
// hence not in `ADDABLE_FILTERS`. `world`/`datacenter` are taken by the
// sell-world picker and legacy params on this route, so these get their
// own keys.
const FILTER_LISTING_WORLD: &str = "listing-world";
const FILTER_LISTING_DC: &str = "listing-dc";
const FILTER_SUBCRAFTS: &str = "subcrafts";
const FILTER_REQUIRE_HQ: &str = "require-hq";
const FILTER_OUTLIERS: &str = "filter-outliers";
const FILTER_HIDE_SUSPICIOUS: &str = "hide-suspicious";
const FILTER_EXCLUDE_SHARDS: &str = "shards-exclude";
const FILTER_USE_ON_HAND: &str = "on-hand";
/// Row filters over the sell place's sale evidence at the page window.
/// Applied by the pricing pass like the job filter, not by the grid: the
/// Last sold column is pinned to the seven-day context body, so a grid
/// metric over it would read "never" for everything at a wider window.
const FILTER_SOLD: &str = "sold";
/// Last sold within: a humantime duration (`90d`, `1d 12h`), the same
/// grammar the flip finder's `last-sold` key uses. Inclusive.
const FILTER_LAST_SOLD: &str = "last-sold";

/// The page's built-in views, offered above the reader's own saved ones.
///
/// Queries only: the labels live in [`recipe_analyzer_presets`] because `td_string!`
/// needs a literal key. Every key used here is pinned by a test below.
const PRESET_QUERIES: [&str; 3] = [
    "?min-sales=1&roi=30&sort=profit",
    "?min-sales=0.5&profit=100000&sort=profit",
    "?min-sales=5&sort=velocity",
];

pub(crate) fn recipe_analyzer_presets(locale: Locale) -> Vec<GridPresetView> {
    [
        td_string!(locale, recipe_analyzer_preset_realistic).to_string(),
        td_string!(locale, recipe_analyzer_preset_big_ticket).to_string(),
        td_string!(locale, recipe_analyzer_preset_volume).to_string(),
    ]
    .into_iter()
    .zip(PRESET_QUERIES)
    .map(|(label, query)| GridPresetView {
        label,
        query: query.to_string(),
    })
    .collect()
}

/// The row filters that were once this page's own predicates, read as
/// aliases of the grid's metric filters on the columns they always
/// measured (#1351). An explicit `gf` entry for the column wins; an edit
/// canonicalizes the old key. The keys stay a bookmark contract.
///
/// Everything else the `+ Filter` menu offers is a calculation control
/// (a basis, a scope, a toggle the pricing pass reads) and is registered
/// as such by the page, never as a filter on an already computed value.
fn recipe_filter_aliases() -> Vec<FilterAlias> {
    vec![
        FilterAlias::integer(FILTER_PROFIT, "profit", FilterOp::Gte),
        FilterAlias::integer(FILTER_ROI, "roi", FilterOp::Gte),
        FilterAlias {
            convert: |raw| {
                raw.parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| (v as f64).to_string())
            },
            ..FilterAlias::new(FILTER_MIN_SALES, "daily-sales", FilterOp::Gte)
        },
        FilterAlias::new(FILTER_LISTING_WORLD, COL_LISTING_WORLD, FilterOp::Eq),
        FilterAlias::new(FILTER_LISTING_DC, COL_LISTING_DC, FilterOp::Eq),
    ]
}

/// The calculation controls, in the order the `+ Filter` menu lists them.
/// Each writes the URL key the pricing pass reads. The bases and scopes
/// carry their default and survive Clear all, as the kit's price controls
/// do; the toggles clear with the row filters.
fn recipe_filter_controls(
    i18n: I18nContext<Locale, I18nKeys>,
    window: Window,
) -> Vec<ColumnFilter> {
    let select = |key: &'static str, label: String, default: &'static str, options| {
        let mut f = ColumnFilter::new(key, label, false);
        f.default_value = Some(default.into());
        f.clear_with_filters = false;
        f.calculation = true;
        f.options = options;
        f
    };
    let mut job = ColumnFilter::new(
        FILTER_JOB,
        t_string!(i18n, recipe_analyzer_filter_job_label).to_string(),
        false,
    );
    job.options = JOB_CODES
        .iter()
        .map(|code| (*code, job_name(i18n, code)))
        .collect();
    vec![
        job,
        select(
            FILTER_COST_BASIS,
            t_string!(i18n, recipe_analyzer_cost_basis_label).to_string(),
            "listing-min",
            cost_basis_options(i18n, window),
        ),
        select(
            FILTER_REVENUE,
            t_string!(i18n, recipe_analyzer_revenue_label).to_string(),
            "listing-min",
            cost_basis_options(i18n, window),
        ),
        select(
            FILTER_BUY_SCOPE,
            t_string!(i18n, recipe_analyzer_buy_from_label).to_string(),
            "datacenter",
            buy_scope_options(i18n),
        ),
        select(
            FILTER_SELL_SCOPE,
            t_string!(i18n, recipe_analyzer_sell_scope_label).to_string(),
            "world",
            sell_scope_options(i18n),
        ),
        toggle_control(
            FILTER_SUBCRAFTS,
            t_string!(i18n, recipe_analyzer_filter_subcrafts_label).to_string(),
        ),
        toggle_control(
            FILTER_REQUIRE_HQ,
            t_string!(i18n, recipe_analyzer_filter_require_hq_label).to_string(),
        ),
        toggle_control(
            FILTER_OUTLIERS,
            t_string!(i18n, filter_outliers).to_string(),
        ),
        toggle_control(
            FILTER_HIDE_SUSPICIOUS,
            t_string!(i18n, analyzer_listing_hide_suspicious).to_string(),
        ),
        toggle_control(
            FILTER_EXCLUDE_SHARDS,
            t_string!(i18n, recipe_analyzer_filter_exclude_crystals_label).to_string(),
        ),
        toggle_control(
            FILTER_USE_ON_HAND,
            t_string!(i18n, recipe_analyzer_filter_use_on_hand_label).to_string(),
        ),
        toggle_control(
            FILTER_SOLD,
            t_string!(i18n, recipe_analyzer_filter_sold_label).to_string(),
        ),
        ColumnFilter::new(
            FILTER_LAST_SOLD,
            t_string!(i18n, analyzer_last_sold_within).to_string(),
            false,
        ),
    ]
}

/// Localized display name for a job acronym.
fn job_name(i18n: I18nContext<Locale, I18nKeys>, code: &str) -> String {
    match code {
        "CRP" => t_string!(i18n, carpenter).to_string(),
        "BSM" => t_string!(i18n, blacksmith).to_string(),
        "ARM" => t_string!(i18n, armorer).to_string(),
        "GSM" => t_string!(i18n, goldsmith).to_string(),
        "LTW" => t_string!(i18n, leatherworker).to_string(),
        "WVR" => t_string!(i18n, weaver).to_string(),
        "ALC" => t_string!(i18n, alchemist).to_string(),
        "CUL" => t_string!(i18n, culinarian).to_string(),
        other => other.to_string(),
    }
}

/// Keep fetch planning and the pricing pass on the same sale-price market.
fn seat_sell_scope(f: ProfitFormula, param: Option<SellScope>) -> ProfitFormula {
    match param {
        Some(s) => f.with_sell_scope(s),
        None => f,
    }
}

/// The name revenue is priced at: the sell world under the default sell
/// scope, its datacenter or the region otherwise. `sell_place` stays the
/// sell **world**, and the difference is load-bearing — the market columns'
/// "7d · ‹place›" sub-labels, the sparkline feed, the 30-day body and Hop
/// gain's home run all read the sell world's own data at every sell scope
/// (spec §4), so naming the scope there would be a lie.
fn revenue_place_for(
    param: Option<SellScope>,
    sell_world: &str,
    datacenter: Option<&str>,
    region: &str,
) -> String {
    match param.map(SellScope::scope).unwrap_or(Scope::World) {
        Scope::World => sell_world.to_string(),
        // No datacenter resolved yet: the region is the honest wider name,
        // and it is what the fetch key uses too — `sell_scope_key` is handed
        // this very string, so the body fetched and the place named on the
        // strip cannot be two different markets.
        Scope::Datacenter => datacenter.unwrap_or(region).to_string(),
        Scope::Region => region.to_string(),
    }
}

/// What `sell_place` reads before a sell world resolves — a first paint
/// with no `?world=` and no home-world cookie. Named because two other
/// places have to recognise it: it is not a market, so it is neither
/// fetchable nor comparable.
const UNRESOLVED_PLACE: &str = "…";

/// A place name that can be sent to the API and compared against another.
///
/// The comparison half is the load-bearing one — in fact it is the only
/// half that ever fires. `sell_scope_is_buy_scope` is a raw name equality,
/// and an unresolved name equal to another unresolved name would answer
/// `true`; the dedupe would then reuse a buy-scope body that
/// `needed_bodies` never put in the set, which is the shape that leaves a
/// revenue cell permanently showing a dash.
///
/// The fetch half, `sell_scope_key`'s guard, is belt and braces rather
/// than a live check: `use_region_for_world` always yields a real name
/// (`DEFAULT_REGION` when nothing resolves), so `revenue_place_for`
/// returns `UNRESOLVED_PLACE` only for `Scope::World` — where there is no
/// sell-scope body to key in the first place. Harmless there too, since
/// `buy_scope_name` resolves to the same default and the dedupe covers it.
/// Kept because "…" must never reach a URL if either resolver changes.
fn place_resolved(name: &str) -> bool {
    !name.is_empty() && name != UNRESOLVED_PLACE
}

// --- Optional columns ------------------------------------------------------
// `?cols=` namespace, distinct from the filter registry above. Order here is
// the columns-picker + serialization order.
const COL_CONFIDENCE: &str = "confidence";
const COL_LAST_SOLD: &str = "last-sold";
const COL_VOLUME: &str = "volume";
const COL_VWAP: &str = "vwap";
const COL_TAX: &str = "tax";
const COL_LISTING_WORLD: &str = "listing-world";
const COL_LISTING_DC: &str = "listing-dc";
// Price comparisons are appended after the seven
// above so every serialized old URL stays byte-identical.
const COL_REV_LISTING_MIN: &str = "rev-listing-min";
const COL_REV_SALE_MIN: &str = "rev-sale-min";
const COL_REV_SALE_MEDIAN: &str = "rev-sale-median";
const COL_REV_SALE_AVG: &str = "rev-sale-avg";
const COL_COST_LISTING_MIN: &str = "cost-listing-min";
const COL_COST_SALE_MIN: &str = "cost-sale-min";
const COL_COST_SALE_MEDIAN: &str = "cost-sale-median";
const COL_COST_SALE_AVG: &str = "cost-sale-avg";
const COL_HOP_GAIN: &str = "hop-gain";
const COL_HOP_WORLDS: &str = "hop-worlds";
// Phase E2's market columns, appended after the ten above for the same
// reason: an old serialized `?cols=` must round-trip byte-identically.
const COL_PROFIT_PER_DAY: &str = "profit-per-day";
const COL_TREND: &str = "trend";
const COL_DRIFT: &str = "drift";
const COL_VOLUME_30D: &str = "volume-30d";
const COL_VWAP_30D: &str = "vwap-30d";
/// Phase F, appended for the same reason: an old serialized `?cols=` must
/// round-trip byte-identically.
const COL_SCOPE_VS_HOME: &str = "scope-vs-home";
/// The gil-traded pair (#1331), appended for the same reason.
const COL_REV_GIL: &str = "rev-gil";
const COL_COST_GIL: &str = "cost-gil";

/// The lazy feed the Trend and Drift columns share: 168 hourly points, one
/// request per visible window. `RECIPE_TREND_FEED.hours()` is what the
/// fetch sends, so the column table and the request can never disagree.
const RECIPE_TREND_FEED: LazyFeed = LazyFeed::Sparklines { hours: 168 };

/// `?cols=` order, derived from the table so the URL contract has one
/// source: the picker, the grid and the serializer cannot disagree.
static OPTIONAL_COLUMN_ORDER: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    RECIPE_COLUMNS
        .iter()
        .filter(|c| !c.id.is_empty())
        .map(|c| c.id)
        .collect()
});
/// Default-visible optional columns, derived from `default_on`. Sales/day
/// is already an always-on column; the confidence chip joins it by default
/// so stale or manipulated sell-world markets don't silently top the
/// ranking.
static DEFAULT_COLS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    RECIPE_COLUMNS
        .iter()
        .filter(|c| !c.id.is_empty() && c.default_on)
        .map(|c| c.id)
        .collect()
});

// --- The column table ------------------------------------------------------
// One `static` describes every column: its `?cols=` token, its `?sort=`
// token and default direction, the classes it renders with, and how to pull
// its value off a row. `SortMode`'s context-free `FromStr`/`Display` and the
// `&'static` slices `parse_visible_cols` needs both read it.

type RecipeRow = Arc<RecipeProfitData>;

/// Hidden query targets still need their providers. Keep this dependency set
/// separate from the layout so filtering never makes a hidden column visible.
fn recipe_query_columns(
    mut visible: HashSet<&'static str>,
    active: &HashSet<String>,
    sort: Option<&str>,
) -> HashSet<&'static str> {
    let sort = sort.and_then(|token| token.strip_prefix("grid:"));
    for column in &RECIPE_COLUMNS {
        if !column.id.is_empty() && (active.contains(column.id) || sort == Some(column.id)) {
            visible.insert(column.id);
        }
    }
    visible
}

impl AnalyzerRow for RecipeRow {
    type Key = i32;
    fn key(&self) -> Self::Key {
        self.recipe.key_id.0
    }
}

/// The page-level handles E2's market columns read and write. Page-level,
/// not table-level, because the table remounts whenever one of its
/// resources changes — a cost-basis switch does — and the store, the hook's
/// claim set and the 30-day body all have to survive that. Only a sell-world
/// change resets them, which is exactly the hook's own rule.
///
/// Both signals are handed to every `CellCtx` this page builds, on the
/// server as well as the client. That is deliberate: `spark_with` reads a
/// `None` handle as `Loading` while `late_30` reads it as `Missing`, and
/// `CellValue::LateCount` renders those two with different *text*, so a
/// handle that existed only on the client would be an SSR text-node
/// mismatch. Present on both sides, both stores are empty on both sides,
/// and every lazy cell paints its loading shape either way.
#[derive(Copy, Clone)]
struct MarketHandles {
    /// Filled by `use_visible_enrichment`, called at page level.
    sparklines: RwSignal<SparkStore>,
    /// Mirrors the sell world's 30-day slot of the shared loader
    /// (`MarketData`), for the two pinned 30-day columns; `None` until it
    /// lands.
    stats_30: LateStats,
    stats_30_unavailable: RwSignal<bool>,
    /// Written by the scroller through the grid's `visible_range` prop.
    visible_range: RwSignal<(usize, usize)>,
    /// Sorted rows for the visible-window Trend and Drift requests.
    rows: RwSignal<Vec<(usize, RecipeRow)>>,
}

/// Invalidate measured widths when external data or header context changes.
/// Tracking providers does not clone their stores or walk the candidate rows;
/// same-key updates still invalidate even when store sizes remain unchanged.
fn recipe_measure_version(
    market: MarketHandles,
    ctx: Signal<CellCtx>,
    extras: Memo<HeaderExtras>,
    marks: Memo<Option<MarkLabels>>,
) -> Memo<u64> {
    Memo::new(move |previous: Option<&u64>| {
        market.sparklines.track();
        market.stats_30.track();
        market.stats_30_unavailable.track();
        ctx.with(|_| {});
        extras.with(|_| {});
        marks.with(|_| {});
        previous.map_or(0, |version| version.wrapping_add(1))
    })
}

/// The enrichment key: the item and the quality its statistics came from,
/// so one request serves Trend and Drift and both agree with the 7-day
/// numbers beside them.
fn recipe_spark_key((_, row): &(usize, RecipeRow)) -> SparkKey {
    (row.recipe.item_result, row.stat_hq)
}

/// One wire series to one stored value. The colour driver is computed here
/// (both ends are on the wire), so no cell ever scans the points.
fn spark_entry(s: SparklineSeries) -> (SparkKey, SparkValue) {
    (
        (s.item_id, s.hq),
        SparkValue {
            // Before `points`: the key and this field must be read while
            // `s` is whole, and `points` moves it.
            delta_pct: first_to_last_pct(s.first_price, s.last_price),
            points: s.points,
        },
    )
}

/// The visible window's sparkline fetch. A world that has not resolved yet
/// and a failed request both yield nothing; the hook settles every
/// requested key either way, so a cell goes loading → "—" rather than
/// shimmering forever. Only ever called from the hook's client-side effect.
async fn fetch_recipe_sparklines(
    world: Option<String>,
    keys: Vec<SparkKey>,
) -> Result<Vec<(SparkKey, SparkValue)>, ()> {
    let Some(world) = world else {
        return Err(());
    };
    match post_sparklines(
        &world,
        SparklinesRequest {
            items: keys,
            hours: Some(RECIPE_TREND_FEED.hours()),
        },
    )
    .await
    {
        Ok(res) => Ok(res.series.into_iter().map(spark_entry).collect()),
        Err(_) => Err(()),
    }
}

const RECIPE_ENRICHMENT: EnrichmentConfig = EnrichmentConfig {
    prefetch_margin: PREFETCH_MARGIN,
    debounce_ms: DEBOUNCE_MS,
    // The sparklines endpoint rejects a request above 200 keys.
    max_keys_per_request: 200,
};

const RECIPE_ROW_HEIGHT: f64 = 80.0;

// Labels: one fn per column so the table can be a `static`.
fn label_item(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, item).to_string()
}
fn label_profit(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, profit).to_string()
}
fn label_roi(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, roi).to_string()
}
fn label_cost(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_col_cost_per_unit).to_string()
}
fn label_price(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, price).to_string()
}
fn label_daily(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_native_sales).to_string()
}
fn label_avg(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_native_average).to_string()
}
fn label_confidence(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_confidence).to_string()
}
fn label_last_sold(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_last_sold).to_string()
}
fn label_volume(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_col_volume).to_string()
}
fn label_vwap(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_col_vwap).to_string()
}
fn label_tax(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_tax).to_string()
}
fn label_world(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_world).to_string()
}
fn label_dc(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_datacenter).to_string()
}
fn label_listing_min(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, price_basis_listing_min).to_string()
}
// The sale-signal labels follow the page window ("Sale median (30d)"): a
// `fn` cannot take the window, so it reads the page's context.
fn label_sale_min(_: I18nContext<Locale, I18nKeys>) -> String {
    stat_label(StatKind::Min, selected_window())
}
fn label_sale_median(_: I18nContext<Locale, I18nKeys>) -> String {
    stat_label(StatKind::Median, selected_window())
}
fn label_sale_avg(_: I18nContext<Locale, I18nKeys>) -> String {
    stat_label(StatKind::Average, selected_window())
}
fn label_rev_gil(_: I18nContext<Locale, I18nKeys>) -> String {
    stat_label(StatKind::GilVolume, selected_window())
}
fn label_cost_gil(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(
        i18n,
        recipe_analyzer_col_cost_gil,
        days = selected_window().days().to_string()
    )
    .to_string()
}
fn label_hop_gain(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_hop_gain).to_string()
}
fn label_hop_worlds(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_hop_worlds).to_string()
}
fn label_profit_per_day(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_profit_per_day).to_string()
}
fn label_trend(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_spark).to_string()
}
/// The recipe analyzer's own Drift label, *not* the flip finder's
/// `analyzer_col_drift`: fr and de translate that key and
/// `analyzer_col_spark` to the same word, which would put two
/// identically-labelled columns side by side here and two identical
/// checkboxes in the Market picker group.
fn label_drift(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_col_drift).to_string()
}
fn label_volume_30d(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_col_volume_30d).to_string()
}
fn label_vwap_30d(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, recipe_analyzer_col_vwap_30d).to_string()
}
fn label_scope_vs_home(i18n: I18nContext<Locale, I18nKeys>) -> String {
    t_string!(i18n, analyzer_col_scope_vs_home).to_string()
}

static SPEC_ITEM: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Item,
    label: label_item,
    group: PickerGroup::Other,
};
static SPEC_PROFIT: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Profit,
    label: label_profit,
    group: PickerGroup::Other,
};
static SPEC_ROI: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Roi,
    label: label_roi,
    group: PickerGroup::Other,
};
static SPEC_COST: ColumnSpec = ColumnSpec {
    kind: ColumnKind::CostSlot,
    label: label_cost,
    group: PickerGroup::Other,
};
static SPEC_PRICE: ColumnSpec = ColumnSpec {
    kind: ColumnKind::RevenueSlot,
    label: label_price,
    group: PickerGroup::Other,
};
static SPEC_DAILY: ColumnSpec = ColumnSpec {
    kind: ColumnKind::SalesPerDay7,
    label: label_daily,
    group: PickerGroup::Other,
};
static SPEC_AVG: ColumnSpec = ColumnSpec {
    kind: ColumnKind::AvgPrice,
    label: label_avg,
    group: PickerGroup::Other,
};
static SPEC_CONFIDENCE: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Confidence,
    label: label_confidence,
    group: PickerGroup::Market,
};
static SPEC_LAST_SOLD: ColumnSpec = ColumnSpec {
    kind: ColumnKind::LastSold,
    label: label_last_sold,
    group: PickerGroup::Market,
};
static SPEC_VOLUME: ColumnSpec = ColumnSpec {
    kind: ColumnKind::VolumeUnits7,
    label: label_volume,
    group: PickerGroup::Market,
};
static SPEC_VWAP: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Vwap7,
    label: label_vwap,
    group: PickerGroup::Market,
};
static SPEC_TAX: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Tax,
    label: label_tax,
    group: PickerGroup::Market,
};
static SPEC_WORLD: ColumnSpec = ColumnSpec {
    kind: ColumnKind::ListingWorld,
    label: label_world,
    group: PickerGroup::Location,
};
static SPEC_DC: ColumnSpec = ColumnSpec {
    kind: ColumnKind::ListingDc,
    label: label_dc,
    group: PickerGroup::Location,
};

static SPEC_REV_LISTING_MIN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::RevSignal(PriceSignal::ListingMin),
    label: label_listing_min,
    group: PickerGroup::Revenue,
};
static SPEC_REV_SALE_MIN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::RevSignal(PriceSignal::SaleMin),
    label: label_sale_min,
    group: PickerGroup::Revenue,
};
static SPEC_REV_SALE_MEDIAN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::RevSignal(PriceSignal::SaleMedian),
    label: label_sale_median,
    group: PickerGroup::Revenue,
};
static SPEC_REV_SALE_AVG: ColumnSpec = ColumnSpec {
    kind: ColumnKind::RevSignal(PriceSignal::SaleAvg),
    label: label_sale_avg,
    group: PickerGroup::Revenue,
};
static SPEC_COST_LISTING_MIN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::CostSignal(PriceSignal::ListingMin),
    label: label_listing_min,
    group: PickerGroup::Cost,
};
static SPEC_COST_SALE_MIN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::CostSignal(PriceSignal::SaleMin),
    label: label_sale_min,
    group: PickerGroup::Cost,
};
static SPEC_COST_SALE_MEDIAN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::CostSignal(PriceSignal::SaleMedian),
    label: label_sale_median,
    group: PickerGroup::Cost,
};
static SPEC_COST_SALE_AVG: ColumnSpec = ColumnSpec {
    kind: ColumnKind::CostSignal(PriceSignal::SaleAvg),
    label: label_sale_avg,
    group: PickerGroup::Cost,
};
static SPEC_HOP_GAIN: ColumnSpec = ColumnSpec {
    kind: ColumnKind::HopGain,
    label: label_hop_gain,
    group: PickerGroup::Travel,
};
static SPEC_HOP_WORLDS: ColumnSpec = ColumnSpec {
    kind: ColumnKind::HopWorlds,
    label: label_hop_worlds,
    group: PickerGroup::Travel,
};
static SPEC_PROFIT_PER_DAY: ColumnSpec = ColumnSpec {
    kind: ColumnKind::ProfitPerDay,
    label: label_profit_per_day,
    group: PickerGroup::Market,
};
static SPEC_TREND: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Trend,
    label: label_trend,
    group: PickerGroup::Market,
};
static SPEC_DRIFT: ColumnSpec = ColumnSpec {
    kind: ColumnKind::DriftSpark,
    label: label_drift,
    group: PickerGroup::Market,
};
static SPEC_VOLUME_30D: ColumnSpec = ColumnSpec {
    kind: ColumnKind::VolumeUnits30,
    label: label_volume_30d,
    group: PickerGroup::Market,
};
static SPEC_VWAP_30D: ColumnSpec = ColumnSpec {
    kind: ColumnKind::Vwap30,
    label: label_vwap_30d,
    group: PickerGroup::Market,
};
static SPEC_SCOPE_VS_HOME: ColumnSpec = ColumnSpec {
    kind: ColumnKind::ScopeVsHome,
    label: label_scope_vs_home,
    // Travel, beside Hop gain: it answers the same question from the other
    // side of the ledger.
    group: PickerGroup::Travel,
};
static SPEC_REV_GIL: ColumnSpec = ColumnSpec {
    kind: ColumnKind::RevGil,
    label: label_rev_gil,
    group: PickerGroup::Revenue,
};
static SPEC_COST_GIL: ColumnSpec = ColumnSpec {
    kind: ColumnKind::CostGil,
    label: label_cost_gil,
    group: PickerGroup::Cost,
};

// Cell extractors. `Custom` = the page renders it (needs context the row
// does not carry: item names, the world link, the on-hand list button).
fn cell_custom(_: &RecipeRow, _: &CellCtx) -> CellValue {
    CellValue::Custom
}
fn cell_roi(r: &RecipeRow, _: &CellCtx) -> CellValue {
    CellValue::RoiBadge(r.roi())
}
/// Compare the expected price with the same-quality sell-world median.
fn cell_price(r: &RecipeRow, _: &CellCtx) -> CellValue {
    match r.price() {
        Some(price) => CellValue::GilWithNote {
            amount: Some(price),
            note: price_note(price, r.sell_median, r.fell_back()),
        },
        None => CellValue::GilWithNote {
            amount: None,
            note: CellNote::NoSales,
        },
    }
}

/// The Price sub-line, given the row's price and the 7-day median of the
/// *same quality* (`RecipeProfitData::sell_median`).
///
/// `alt` = the price, `input` = the median: this line sits under Price and
/// reads "this price is n% above/below the 7-day median" — the opposite
/// orientation from `rev_alt_cell`, where the alternative is what the cell
/// renders. So a price of 138 against a median of 100 is `+38%` (green) and
/// a price of 75 against the same median is `-25%` (red): the suspiciously
/// cheap listing is the one that reads as a warning, not as good news.
/// `delta_pct` still yields `None` when the median is unpriced *or* equal to
/// the price, so the median basis never shows itself "+0%".
///
/// Two guards keep "above the median" from reading as unbounded good news,
/// which is what shipped in #1264 and what prod showed:
///
/// * At [`is_troll_listing`] — 50x the median, the multiple the rest of this
///   codebase already refuses to price against — the percentage is dropped
///   for a warning. Painting a listing emerald that `flip_estimated_sale_price`
///   discards as unreal tells the user the opposite of what the tool believes.
/// * Below that, the figure is clamped to
///   [`VS_MEDIAN_DISPLAY_CEILING_PCT`], for the same reason ROI is clamped:
///   past it the exact number carries no decision value.
fn price_note(price: i32, median: Option<i32>, listing: bool) -> CellNote {
    if median.is_some_and(|m| is_troll_listing(price, m)) {
        return CellNote::Troll { listing };
    }
    match median.and_then(|m| delta_pct(Some(price), m)) {
        Some(pct) => CellNote::VsMedian {
            listing,
            pct: pct.min(VS_MEDIAN_DISPLAY_CEILING_PCT),
        },
        None if listing => CellNote::ListingFallback,
        None => CellNote::None,
    }
}
fn cell_avg(r: &RecipeRow, _: &CellCtx) -> CellValue {
    if r.stats_failed.sell {
        CellValue::LateGilWithPct(Enrich::Unavailable)
    } else if r.total_sales == 0 {
        CellValue::LateGilWithPct(Enrich::Missing)
    } else {
        CellValue::Gil(r.avg_price)
    }
}
fn cell_confidence(r: &RecipeRow, _: &CellCtx) -> CellValue {
    if r.stats_failed.sell {
        CellValue::LateCount(Enrich::Unavailable)
    } else {
        CellValue::Confidence(r.confidence)
    }
}
fn cell_last_sold(r: &RecipeRow, _: &CellCtx) -> CellValue {
    if r.stats_failed.sell {
        CellValue::LateCount(Enrich::Unavailable)
    } else {
        CellValue::LastSoldUnix(r.last_sold_unix)
    }
}
fn cell_volume(r: &RecipeRow, _: &CellCtx) -> CellValue {
    if r.stats_failed.sell {
        CellValue::LateCount(Enrich::Unavailable)
    } else if r.has_sell_stats {
        CellValue::Count(r.units_sold)
    } else {
        CellValue::LateCount(Enrich::Missing)
    }
}
fn cell_vwap(r: &RecipeRow, _: &CellCtx) -> CellValue {
    if r.stats_failed.sell {
        return CellValue::LateGilWithPct(Enrich::Unavailable);
    }
    CellValue::GilWithPct {
        amount: r.vwap,
        pct: r.vwap_pct,
    }
}
fn cell_tax(r: &RecipeRow, _: &CellCtx) -> CellValue {
    match r.tax() {
        Some(tax) => CellValue::Gil(tax),
        None => CellValue::GilWithNote {
            amount: None,
            note: CellNote::NoSales,
        },
    }
}

/// Percent of an alternative against the same-side formula input; `None`
/// when either is unpriced, or when they are equal (the selected signal's
/// own duplicate column shows no "+0%").
fn delta_pct(alt: Option<i32>, input: i32) -> Option<f32> {
    let alt = alt.filter(|a| *a > 0)?;
    (input > 0 && alt != input).then(|| (alt - input) as f32 / input as f32 * 100.0)
}

fn cost_alt_cell(r: &RecipeRow, ctx: &CellCtx, s: PriceSignal) -> CellValue {
    if s.sale_stat().is_some() && r.stats_failed.buy {
        return CellValue::LateGilWithPct(Enrich::Unavailable);
    }
    let alt = r.cost_alt[s.index()];
    CellValue::MutedGil {
        amount: alt,
        pct: delta_pct(alt, r.cost),
        side: TermRole::Cost,
        capped: ctx.capped_cost[s.index()],
    }
}
fn rev_alt_cell(r: &RecipeRow, s: PriceSignal) -> CellValue {
    if s.sale_stat().is_some() && r.stats_failed.revenue {
        return CellValue::LateGilWithPct(Enrich::Unavailable);
    }
    let alt = r.rev_alt[s.index()];
    CellValue::MutedGil {
        amount: alt,
        pct: delta_pct(alt, r.price().unwrap_or(0)),
        side: TermRole::Revenue,
        capped: false,
    }
}
// One `fn` per column: the table needs fn pointers, not closures.
fn cell_rev_listing_min(r: &RecipeRow, _: &CellCtx) -> CellValue {
    rev_alt_cell(r, PriceSignal::ListingMin)
}
fn cell_rev_sale_min(r: &RecipeRow, _: &CellCtx) -> CellValue {
    rev_alt_cell(r, PriceSignal::SaleMin)
}
fn cell_rev_sale_median(r: &RecipeRow, _: &CellCtx) -> CellValue {
    rev_alt_cell(r, PriceSignal::SaleMedian)
}
fn cell_rev_sale_avg(r: &RecipeRow, _: &CellCtx) -> CellValue {
    rev_alt_cell(r, PriceSignal::SaleAvg)
}
fn cell_cost_listing_min(r: &RecipeRow, c: &CellCtx) -> CellValue {
    cost_alt_cell(r, c, PriceSignal::ListingMin)
}
fn cell_cost_sale_min(r: &RecipeRow, c: &CellCtx) -> CellValue {
    cost_alt_cell(r, c, PriceSignal::SaleMin)
}
fn cell_cost_sale_median(r: &RecipeRow, c: &CellCtx) -> CellValue {
    cost_alt_cell(r, c, PriceSignal::SaleMedian)
}
fn cell_cost_sale_avg(r: &RecipeRow, c: &CellCtx) -> CellValue {
    cost_alt_cell(r, c, PriceSignal::SaleAvg)
}
/// Gil traded of the output at the revenue place: a market-size figure
/// from the same body a sale revenue signal reads, so a failed body is
/// "unavailable" and an absent row is "—".
fn cell_rev_gil(r: &RecipeRow, _: &CellCtx) -> CellValue {
    CellValue::LateCount(if r.stats_failed.revenue {
        Enrich::Unavailable
    } else {
        r.rev_gil.map_or(Enrich::Missing, Enrich::Ready)
    })
}
/// The thinnest ingredient market, from the buy scope's body.
fn cell_cost_gil(r: &RecipeRow, _: &CellCtx) -> CellValue {
    CellValue::LateCount(if r.stats_failed.buy {
        Enrich::Unavailable
    } else {
        r.cost_gil.map_or(Enrich::Missing, Enrich::Ready)
    })
}
fn cell_hop_gain(r: &RecipeRow, _: &CellCtx) -> CellValue {
    CellValue::Hop {
        gain: r.hop.unwrap_or(HopGain::Unavailable),
        daily_sales: r.daily_sales,
    }
}

/// The delta the cell renders and the comparator sorts by: one function, so
/// a header click can never order rows by a number the cell does not show.
fn scope_vs_home_delta(r: &RecipeProfitData) -> Option<i32> {
    match r.scope_vs_home {
        ScopeVsHome::Pair { place, home, .. } => Some(place - home),
        _ => None,
    }
}

/// The percentage under the delta, against the HOME value: "the wider
/// market is 10% below your world".
///
/// `None` — which `signed_delta_class` renders as no colour at all — in the
/// two cases where a coloured percentage would say the opposite of what it
/// means. Under a listing signal the delta cannot be positive (a region
/// contains the world), so the figure would be a permanent red stripe and
/// the sign already carries the whole message. And a `place` that clears
/// `is_troll_listing` against `home` is not a wide-market finding: it is a
/// home figure so thin that the analyzer refuses to price against it
/// elsewhere, and painting that emerald is exactly the defect #1266
/// removed from the Price tell. Otherwise the same display ceiling
/// applies, for the same reason ROI is clamped.
fn scope_vs_home_pct(state: ScopeVsHome) -> Option<f32> {
    match state {
        ScopeVsHome::Pair {
            place,
            home,
            two_sided: true,
        } if !is_troll_listing(place, home) => {
            delta_pct(Some(place), home).map(|p| p.min(VS_MEDIAN_DISPLAY_CEILING_PCT))
        }
        _ => None,
    }
}

fn cell_scope_vs_home(r: &RecipeRow, _: &CellCtx) -> CellValue {
    CellValue::SignedGil {
        delta: scope_vs_home_delta(r),
        pct: scope_vs_home_pct(r.scope_vs_home),
        unavailable: r.scope_vs_home == ScopeVsHome::Unavailable,
    }
}

fn cell_profit_per_day(r: &RecipeRow, _: &CellCtx) -> CellValue {
    match r.profit() {
        Some(profit) => CellValue::Gil(profit_per_day_from_rate(profit, r.daily_sales)),
        None => CellValue::GilWithNote {
            amount: None,
            note: CellNote::NoSales,
        },
    }
}

/// One read of the page's sparkline store, projected. The read happens
/// inside the row's reactive closure, which is what makes the cell re-render
/// when a batch merges; with no store (every other page, and every test)
/// the cell stays on its loading shape, which is also the server's.
fn spark_with<V>(r: &RecipeRow, ctx: &CellCtx, f: impl Fn(&SparkValue) -> V) -> Enrich<V> {
    let key = (r.recipe.item_result, r.stat_hq);
    match ctx.sparklines {
        Some(store) => store.with(|s| s.state(&key).map(f)),
        None => Enrich::Loading,
    }
}

fn cell_trend(r: &RecipeRow, ctx: &CellCtx) -> CellValue {
    CellValue::Sparkline(spark_with(r, ctx, SparkValue::clone))
}

fn cell_drift(r: &RecipeRow, ctx: &CellCtx) -> CellValue {
    CellValue::LazyPct(spark_with(r, ctx, |v| v.delta_pct))
}

/// The same, for the client-only 30-day body: `Loading` while it is in
/// flight, `Missing` once it has landed with no row for this item (and on a
/// page that has no such body).
fn late_30<V>(r: &RecipeRow, ctx: &CellCtx, f: impl Fn(&ItemSaleStats) -> V) -> Enrich<V> {
    if ctx.stats_30_unavailable.is_some_and(|failed| failed.get()) {
        return Enrich::Unavailable;
    }
    let Some(stats) = ctx.stats_30 else {
        return Enrich::Missing;
    };
    stats.with(|index| match index {
        None => Enrich::Loading,
        Some(index) => match index.get(&(r.recipe.item_result, r.stat_hq)) {
            Some(row) => Enrich::Ready(f(row)),
            None => Enrich::Missing,
        },
    })
}

fn cell_volume_30(r: &RecipeRow, ctx: &CellCtx) -> CellValue {
    CellValue::LateCount(late_30(r, ctx, |s| s.units_sold))
}

/// The 30-day VWAP, and its percent against Price.
///
/// The percent is dropped at a wider sell scope, and the absolute figure is
/// not. Same split, and same reason, as the 7-day twin in `price_rows`:
/// `market_price` follows the sell scope while `s.vwap` comes from the
/// 30-day sell-**world** body, so at `datacenter` / `region` the numerator
/// is the cheapest across strictly more worlds and the percentage goes
/// structurally negative page-wide from the user's own setting rather than
/// from the market. The VWAP itself is a sell-world figure whose column
/// says so; only the comparison against a price from somewhere else is
/// meaningless.
fn cell_vwap_30(r: &RecipeRow, ctx: &CellCtx) -> CellValue {
    let price = r.price_is_sell_world.then(|| r.price()).flatten();
    CellValue::LateGilWithPct(late_30(r, ctx, move |s| {
        (s.vwap, price.and_then(|p| vwap_pct(p, s.vwap)))
    }))
}

const CELL_R: &str = "px-4 py-2 w-32 shrink-0 text-right";
const CELL_R_MD: &str = "px-4 py-2 w-32 shrink-0 text-right hidden md:block";
const CELL_28_MD: &str = "px-4 py-2 w-28 shrink-0 text-right hidden md:block";
const HEAD: &str = "w-32 shrink-0 p-4";
const HEAD_MD: &str = "w-32 shrink-0 p-4 hidden md:block";
const HEAD_28_MD: &str = "w-28 shrink-0 p-4 hidden md:block";

/// The two-line, wider variants a formula column switches to while the
/// ledger marks are on.
const FORMULA_HEAD: &str = "w-40 shrink-0 px-3 py-2 leading-tight";
const FORMULA_CELL: &str = "px-3 py-2 w-40 shrink-0 text-right";

/// The alternative-signal columns: two-line headers (sub-label + pill)
/// at the formula width, desktop only. `md:flex`, not `md:block`:
/// `SortableHeaderCell` appends `flex flex-col justify-center` for a
/// two-line header, and a later `md:block` would override it at md+.
const HEAD_40_MD: &str = "w-40 shrink-0 px-3 py-2 leading-tight hidden md:flex";
const CELL_40_MD: &str = "px-3 py-2 w-40 shrink-0 text-right hidden md:block";

const HEAD_MD_2: &str = "w-32 shrink-0 px-4 py-2 leading-tight hidden md:flex";
const HEAD_28_MD_2: &str = "w-28 shrink-0 px-4 py-2 leading-tight hidden md:flex";

/// The two lazy columns' headers: the grid draws these itself (they are
/// unsortable), so the class carries `flex flex-col` for the label and its
/// "7d · ‹sell world›" line. `md:flex`, never `md:block`, for the same
/// reason `HEAD_40_MD` is.
const HEAD_LAZY_MD: &str =
    "w-28 shrink-0 px-4 py-2 leading-tight hidden md:flex flex-col justify-center gap-0.5";
const HEAD_LAZY_MD_END: &str = "w-28 shrink-0 px-4 py-2 leading-tight hidden md:flex flex-col \
     justify-center gap-0.5 items-end";
/// A cell that centres a fixed-width graphic (the 80 px sparkline in a
/// `w-28` column, the same 16 px of padding either side as the numbers).
const CELL_28_MID_MD: &str = "px-4 py-2 w-28 shrink-0 hidden md:flex items-center justify-center";
/// A right-aligned numeric cell, as the 7-day Volume column already spells
/// it inline.
const CELL_28_NUM_MD: &str =
    "px-4 py-2 w-28 shrink-0 text-right hidden md:block font-mono tabular-nums";

/// Every field at its table-wide default, so each column below spells
/// out only what it actually differs in.
const RECIPE_BASE: ToolColumnMeta<RecipeRow, SortMode> = ToolColumnMeta {
    spec: &SPEC_ITEM,
    id: "",
    sort_id: "",
    sort: Sortability::No,
    default_dir: SortDir::Desc,
    header_class: "",
    cell_class: "",
    default_on: true,
    cell: cell_custom,
    side: None,
    formula_header_class: "",
    formula_cell_class: "",
    lab: None,
};

/// The recipe table, column by column, classes copied verbatim from the
/// markup this replaced. `id` = the `?cols=` token (always-on columns
/// have none); `sort_id` = the `?sort=` token.
static RECIPE_COLUMNS: [ToolColumnMeta<RecipeRow, SortMode>; 32] = [
    ToolColumnMeta {
        spec: &SPEC_ITEM,
        header_class: "w-64 md:w-80 shrink-0 p-4",
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_PROFIT,
        sort_id: "profit",
        sort: sortability_for(Layer::Computed, Some(SortMode::Profit)),
        header_class: HEAD,
        cell_class: CELL_R,
        // Custom, not `CellValue::Gil`: the marked cell carries the row's
        // arithmetic as a `title`, which no generic cell renders.
        cell: cell_custom,
        side: Some(TermRole::Result),
        formula_header_class: FORMULA_HEAD,
        formula_cell_class: FORMULA_CELL,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_ROI,
        sort_id: "roi",
        sort: sortability_for(Layer::Computed, Some(SortMode::Roi)),
        header_class: HEAD,
        cell_class: CELL_R,
        cell: cell_roi,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_COST,
        sort_id: "cost",
        sort: sortability_for(Layer::Computed, Some(SortMode::CostPerUnit)),
        default_dir: SortDir::Asc,
        header_class: HEAD,
        // A custom cell, but the class still comes from the table: the
        // grid hands it to the `custom` closure so a marked Cost cell
        // widens with its header.
        cell_class: CELL_R,
        side: Some(TermRole::Cost),
        formula_header_class: FORMULA_HEAD,
        formula_cell_class: FORMULA_CELL,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_PRICE,
        sort_id: "price",
        sort: sortability_for(Layer::RowLocal, Some(SortMode::Price)),
        header_class: HEAD,
        cell_class: CELL_R,
        cell: cell_price,
        side: Some(TermRole::Revenue),
        formula_header_class: FORMULA_HEAD,
        formula_cell_class: FORMULA_CELL,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_DAILY,
        sort_id: "velocity",
        sort: sortability_for(Layer::Bulk, Some(SortMode::Velocity)),
        header_class: HEAD_MD,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_AVG,
        sort_id: "avg-price",
        sort: sortability_for(Layer::Bulk, Some(SortMode::AvgPrice)),
        header_class: HEAD_MD,
        cell_class: CELL_R_MD,
        cell: cell_avg,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_CONFIDENCE,
        id: COL_CONFIDENCE,
        sort_id: "confidence",
        sort: sortability_for(Layer::Bulk, Some(SortMode::Confidence)),
        header_class: HEAD_28_MD,
        cell_class: "px-4 py-2 w-28 shrink-0 flex items-center justify-end hidden md:flex",
        cell: cell_confidence,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_LAST_SOLD,
        id: COL_LAST_SOLD,
        sort_id: "last-sold",
        sort: sortability_for(Layer::Bulk, Some(SortMode::LastSold)),
        header_class: HEAD_28_MD,
        cell_class: CELL_28_MD,
        default_on: false,
        cell: cell_last_sold,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_VOLUME,
        id: COL_VOLUME,
        sort_id: "volume",
        sort: sortability_for(Layer::Bulk, Some(SortMode::Volume)),
        header_class: HEAD_28_MD,
        cell_class: CELL_28_NUM_MD,
        default_on: false,
        cell: cell_volume,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_VWAP,
        id: COL_VWAP,
        sort_id: "vwap",
        sort: sortability_for(Layer::Bulk, Some(SortMode::Vwap)),
        header_class: HEAD_MD,
        cell_class: CELL_R_MD,
        default_on: false,
        cell: cell_vwap,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_TAX,
        id: COL_TAX,
        sort_id: "tax",
        sort: sortability_for(Layer::Computed, Some(SortMode::Tax)),
        header_class: HEAD_28_MD,
        cell_class: CELL_28_MD,
        default_on: false,
        cell: cell_tax,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_WORLD,
        id: COL_LISTING_WORLD,
        header_class: HEAD_28_MD,
        default_on: false,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_DC,
        id: COL_LISTING_DC,
        header_class: HEAD_28_MD,
        default_on: false,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_REV_LISTING_MIN,
        id: COL_REV_LISTING_MIN,
        sort_id: COL_REV_LISTING_MIN,
        sort: sortability_for(
            Layer::RowLocal,
            Some(SortMode::RevSignal(PriceSignal::ListingMin)),
        ),
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_rev_listing_min,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_REV_SALE_MIN,
        id: COL_REV_SALE_MIN,
        sort_id: COL_REV_SALE_MIN,
        sort: sortability_for(Layer::Bulk, Some(SortMode::RevSignal(PriceSignal::SaleMin))),
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_rev_sale_min,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_REV_SALE_MEDIAN,
        id: COL_REV_SALE_MEDIAN,
        sort_id: COL_REV_SALE_MEDIAN,
        sort: sortability_for(
            Layer::Bulk,
            Some(SortMode::RevSignal(PriceSignal::SaleMedian)),
        ),
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_rev_sale_median,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_REV_SALE_AVG,
        id: COL_REV_SALE_AVG,
        sort_id: COL_REV_SALE_AVG,
        sort: sortability_for(Layer::Bulk, Some(SortMode::RevSignal(PriceSignal::SaleAvg))),
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_rev_sale_avg,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_COST_LISTING_MIN,
        id: COL_COST_LISTING_MIN,
        sort_id: COL_COST_LISTING_MIN,
        sort: sortability_for(
            Layer::Computed,
            Some(SortMode::CostSignal(PriceSignal::ListingMin)),
        ),
        default_dir: SortDir::Asc,
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_cost_listing_min,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_COST_SALE_MIN,
        id: COL_COST_SALE_MIN,
        sort_id: COL_COST_SALE_MIN,
        sort: sortability_for(
            Layer::Computed,
            Some(SortMode::CostSignal(PriceSignal::SaleMin)),
        ),
        default_dir: SortDir::Asc,
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_cost_sale_min,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_COST_SALE_MEDIAN,
        id: COL_COST_SALE_MEDIAN,
        sort_id: COL_COST_SALE_MEDIAN,
        sort: sortability_for(
            Layer::Computed,
            Some(SortMode::CostSignal(PriceSignal::SaleMedian)),
        ),
        default_dir: SortDir::Asc,
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_cost_sale_median,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_COST_SALE_AVG,
        id: COL_COST_SALE_AVG,
        sort_id: COL_COST_SALE_AVG,
        sort: sortability_for(
            Layer::Computed,
            Some(SortMode::CostSignal(PriceSignal::SaleAvg)),
        ),
        default_dir: SortDir::Asc,
        header_class: HEAD_40_MD,
        cell_class: CELL_40_MD,
        default_on: false,
        cell: cell_cost_sale_avg,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_HOP_GAIN,
        id: COL_HOP_GAIN,
        sort_id: COL_HOP_GAIN,
        sort: sortability_for(Layer::Computed, Some(SortMode::HopGain)),
        header_class: HEAD_28_MD,
        cell_class: CELL_28_MD,
        default_on: false,
        cell: cell_hop_gain,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_HOP_WORLDS,
        id: COL_HOP_WORLDS,
        sort_id: COL_HOP_WORLDS,
        sort: sortability_for(Layer::Computed, Some(SortMode::HopWorlds)),
        default_dir: SortDir::Asc,
        header_class: HEAD_28_MD,
        // Custom: the tooltip needs the page's world names.
        cell_class: CELL_28_MD,
        default_on: false,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_PROFIT_PER_DAY,
        id: COL_PROFIT_PER_DAY,
        sort_id: COL_PROFIT_PER_DAY,
        sort: sortability_for(Layer::Computed, Some(SortMode::ProfitPerDay)),
        header_class: HEAD_MD,
        cell_class: CELL_R_MD,
        default_on: false,
        cell: cell_profit_per_day,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_TREND,
        id: COL_TREND,
        // Lazy: fetched per visible window, so it never sorts and carries
        // no `?sort=` token.
        sort: sortability_for(Layer::Lazy(RECIPE_TREND_FEED), None),
        header_class: HEAD_LAZY_MD,
        cell_class: CELL_28_MID_MD,
        default_on: false,
        cell: cell_trend,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_DRIFT,
        id: COL_DRIFT,
        // The same feed, read as a first-to-last percent: one request
        // serves both columns.
        sort: sortability_for(Layer::Lazy(RECIPE_TREND_FEED), None),
        header_class: HEAD_LAZY_MD_END,
        cell_class: CELL_28_NUM_MD,
        default_on: false,
        cell: cell_drift,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_VOLUME_30D,
        id: COL_VOLUME_30D,
        sort_id: COL_VOLUME_30D,
        // Bulk: a whole-scope body, even though this one is fetched
        // client-side after the table (`needed.rs`'s SellWorldStats(30)).
        sort: sortability_for(Layer::Bulk, Some(SortMode::Volume30)),
        header_class: HEAD_28_MD,
        cell_class: CELL_28_NUM_MD,
        default_on: false,
        cell: cell_volume_30,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_VWAP_30D,
        id: COL_VWAP_30D,
        sort_id: COL_VWAP_30D,
        sort: sortability_for(Layer::Bulk, Some(SortMode::Vwap30)),
        header_class: HEAD_MD,
        cell_class: CELL_R_MD,
        default_on: false,
        cell: cell_vwap_30,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_SCOPE_VS_HOME,
        id: COL_SCOPE_VS_HOME,
        sort_id: COL_SCOPE_VS_HOME,
        sort: sortability_for(Layer::Computed, Some(SortMode::ScopeVsHome)),
        header_class: HEAD_28_MD,
        cell_class: CELL_28_MD,
        default_on: false,
        cell: cell_scope_vs_home,
        ..RECIPE_BASE
    },
    // The gil-traded pair: bulk columns from the two sides' statistics
    // bodies at the page window, appended after Phase F's column.
    ToolColumnMeta {
        spec: &SPEC_REV_GIL,
        id: COL_REV_GIL,
        sort_id: COL_REV_GIL,
        sort: sortability_for(Layer::Bulk, Some(SortMode::RevGil)),
        header_class: HEAD_40_MD,
        cell_class: CELL_28_NUM_MD,
        default_on: false,
        cell: cell_rev_gil,
        ..RECIPE_BASE
    },
    ToolColumnMeta {
        spec: &SPEC_COST_GIL,
        id: COL_COST_GIL,
        sort_id: COL_COST_GIL,
        sort: sortability_for(Layer::Bulk, Some(SortMode::CostGil)),
        header_class: HEAD_40_MD,
        cell_class: CELL_28_NUM_MD,
        default_on: false,
        cell: cell_cost_gil,
        ..RECIPE_BASE
    },
];
/// Rewrite pre-market-model query params (#1206 era) to their successors.
/// Returns `None` when nothing needs rewriting (the common case — avoids a
/// navigate loop). `scope` carried region|datacenter and became
/// `buy-scope`; `revenue=world-min` described what is now the default and
/// simply drops.
fn migrate_legacy_params(pairs: &[(String, String)]) -> Option<Vec<(String, String)>> {
    let legacy = pairs
        .iter()
        .any(|(k, v)| k == "scope" || (k == "revenue" && v == "world-min"));
    if !legacy {
        return None;
    }
    Some(
        pairs
            .iter()
            .filter(|(k, v)| !(k == "revenue" && v == "world-min"))
            .map(|(k, v)| {
                if k == "scope" {
                    (FILTER_BUY_SCOPE.to_string(), v.clone())
                } else {
                    (k.clone(), v.clone())
                }
            })
            .collect(),
    )
}

/// What the visible columns and the sort target ask of the pricing pass.
/// Visible cost columns come out in table order (the cap claims them in
/// that order).
fn signal_wants(visible: &HashSet<&'static str>, sort: Option<SortMode>) -> SignalWants {
    let visible_cost = RECIPE_COLUMNS
        .iter()
        .filter(|c| !c.id.is_empty() && visible.contains(c.id))
        .filter_map(|c| match c.spec.kind {
            ColumnKind::CostSignal(s) => Some(s),
            _ => None,
        })
        .collect();
    let sort_cost = match sort {
        Some(SortMode::CostSignal(s)) => Some(s),
        _ => None,
    };
    let visible_rev = RECIPE_COLUMNS
        .iter()
        .filter(|c| !c.id.is_empty() && visible.contains(c.id))
        .filter_map(|c| match c.spec.kind {
            ColumnKind::RevSignal(s) => Some(s),
            _ => None,
        })
        .collect();
    let sort_rev = match sort {
        Some(SortMode::RevSignal(s)) => Some(s),
        _ => None,
    };
    SignalWants {
        visible_cost,
        sort_cost,
        hop: visible.contains(COL_HOP_GAIN) || sort == Some(SortMode::HopGain),
        worlds: visible.contains(COL_HOP_WORLDS) || sort == Some(SortMode::HopWorlds),
        visible_rev,
        sort_rev,
        scope_vs_home: visible.contains(COL_SCOPE_VS_HOME) || sort == Some(SortMode::ScopeVsHome),
    }
}

/// The buy-scope sale-stats resource key: the scope name and the window
/// when the body is needed, `None` (no fetch) otherwise.
fn buy_stats_scope_key(
    formula: &ProfitFormula,
    needs: &RecipeNeeds,
    scope_name: String,
) -> Option<(String, u16)> {
    needed_bodies(formula, needs)
        .contains(&BodyRole::BuyScopeStats(needs.window))
        .then_some((scope_name, needs.window))
}

/// A visible column or hidden query target requires its data on every device.
/// VirtualGrid allows these columns to be inserted on narrow screens too.
fn stats_30_wanted(visible: &HashSet<&'static str>, sort: Option<SortMode>) -> bool {
    visible.contains(COL_VOLUME_30D)
        || visible.contains(COL_VWAP_30D)
        || matches!(sort, Some(SortMode::Volume30 | SortMode::Vwap30))
}

/// The revenue-side gil column is visible or the sort target.
fn rev_gil_wanted(visible: &HashSet<&'static str>, sort: Option<SortMode>) -> bool {
    visible.contains(COL_REV_GIL) || sort == Some(SortMode::RevGil)
}

/// The cost-side gil column is visible or the sort target.
fn cost_gil_wanted(visible: &HashSet<&'static str>, sort: Option<SortMode>) -> bool {
    visible.contains(COL_COST_GIL) || sort == Some(SortMode::CostGil)
}

/// The sell world's body at the page window, for the sale signals that
/// read the sell world when the window is not the seven-day context one:
/// `(world, days)` when `needed_bodies` asks for it, `None` otherwise. A
/// formula body, so it joins the Suspense gate like the buy scope's.
fn sell_window_key(
    formula: &ProfitFormula,
    needs: &RecipeNeeds,
    world: Option<&str>,
) -> Option<(String, u16)> {
    if needs.window == SALE_STATS_WINDOW_DAYS {
        return None;
    }
    needed_bodies(formula, needs)
        .contains(&BodyRole::SellWorldStats(needs.window))
        .then(|| world.map(|w| (w.to_string(), needs.window)))
        .flatten()
}

/// The windows the page fetches on its own gate for the sell world: the
/// seven-day context body always, plus the page window when a sale signal
/// reads the sell world there. The shared loader leaves these slots alone
/// and the table hands it the bodies.
fn provided_windows(sell_window: Option<&(String, u16)>) -> Vec<Window> {
    let mut windows = vec![Window::D7];
    if let Some((_, days)) = sell_window
        && let Some(window) = Window::ALL.into_iter().find(|w| w.days() == *days)
    {
        windows.push(window);
    }
    windows
}

/// A visible or queried Trend/Drift column needs the row mirror at every
/// viewport width. The enrichment hook still fetches only the visible rows.
fn spark_rows_wanted(visible: &HashSet<&'static str>) -> bool {
    visible.contains(COL_TREND) || visible.contains(COL_DRIFT)
}

/// Which formula side a header pill writes, and the signal it writes.
fn pill_param(kind: ColumnKind) -> Option<(TermRole, PriceSignal)> {
    match kind {
        ColumnKind::RevSignal(s) => Some((TermRole::Revenue, s)),
        ColumnKind::CostSignal(s) => Some((TermRole::Cost, s)),
        _ => None,
    }
}

/// `NeededSignals::capped` as the `[bool; 4]` the cell context carries.
fn capped_flags(capped: &BTreeSet<PriceSignal>) -> [bool; 4] {
    let mut flags = [false; 4];
    for s in capped {
        flags[s.index()] = true;
    }
    flags
}

/// The full picker label of a signal ("Sale median (30d)").
fn signal_label(i18n: I18nContext<Locale, I18nKeys>, s: PriceSignal, window: Window) -> String {
    match s {
        PriceSignal::ListingMin => t_string!(i18n, price_basis_listing_min).to_string(),
        PriceSignal::SaleMin => stat_label(StatKind::Min, window),
        PriceSignal::SaleMedian => stat_label(StatKind::Median, window),
        PriceSignal::SaleAvg => stat_label(StatKind::Average, window),
    }
}

/// The one-sentence definition of a signal, for header titles.
fn signal_help(i18n: I18nContext<Locale, I18nKeys>, s: PriceSignal, window: Window) -> String {
    let days = window.days().to_string();
    match s {
        PriceSignal::ListingMin => t_string!(i18n, price_basis_listing_min_help).to_string(),
        PriceSignal::SaleMin => t_string!(i18n, price_basis_sale_min_help, days = days).to_string(),
        PriceSignal::SaleMedian => {
            t_string!(i18n, price_basis_sale_median_help, days = days).to_string()
        }
        PriceSignal::SaleAvg => t_string!(i18n, price_basis_sale_avg_help, days = days).to_string(),
    }
}

/// A market column's second line: the window and where the number comes
/// from ("7d · Gilgamesh"), the kit's rule that a sub-label carries window
/// and source. The separator is the same one the signal columns use. The
/// window is the column's own: the seven-day context columns say 7d
/// whatever the page window is, the sale-signal columns say the page's.
fn window_and_place(window: Window, place: &str) -> String {
    format!("{} · {}", window_label(window), place)
}

/// The header extra for a market-side column: its recipe-specific tooltip
/// (the flip finder's `analyzer_tooltip_*` describe 30-day resale-quality
/// numbers, which these are not), whether it carries the window line, and
/// the two-line classes the two pre-existing columns switch to while this
/// extra is in effect. `None` for every other kind, so Phase D's four arms
/// keep theirs.
///
/// Trend and Drift pass `None` for the class: their own `HEAD_LAZY_MD`
/// already carries `flex flex-col justify-center gap-0.5`, which the
/// grid's *unsortable* two-line arm does not append for them.
fn market_extra(
    i18n: I18nContext<Locale, I18nKeys>,
    kind: ColumnKind,
    sell_place: &str,
    scoped_place: Option<&str>,
) -> Option<HeaderExtra> {
    // Each `t_string!` here is a plain key, so the tuple holds
    // `&'static str` and the one allocation happens at the end.
    let (title, windowed, header_class) = match kind {
        ColumnKind::SalesPerDay7 => (
            t_string!(i18n, recipe_analyzer_tooltip_daily_sales),
            true,
            Some(HEAD_MD_2),
        ),
        ColumnKind::Confidence => (
            t_string!(i18n, recipe_analyzer_tooltip_confidence),
            true,
            Some(HEAD_28_MD_2),
        ),
        ColumnKind::ProfitPerDay => (
            t_string!(i18n, recipe_analyzer_tooltip_profit_per_day),
            false,
            None,
        ),
        ColumnKind::Trend => (t_string!(i18n, recipe_analyzer_tooltip_trend), true, None),
        ColumnKind::DriftSpark => (t_string!(i18n, recipe_analyzer_tooltip_drift), true, None),
        // The 30-day pair says its window in its label, so line 2 would
        // only repeat it.
        ColumnKind::VolumeUnits30 => (
            t_string!(i18n, recipe_analyzer_tooltip_volume_30d),
            false,
            None,
        ),
        ColumnKind::Vwap30 => (
            t_string!(i18n, recipe_analyzer_tooltip_vwap_30d),
            false,
            None,
        ),
        _ => return None,
    };
    // Profit/day is the one market column that is *not* one market's
    // number: it is `profit × daily_sales`, a scope-wide revenue times a
    // sell-world velocity. The rate does not move with the sell scope —
    // which is why the column keeps no `7d · ‹place›` line — but the gil
    // it reports does, and it is the column people sort by to pick what to
    // craft. Two keys rather than one edited one, exactly as
    // `recipe_analyzer_calc_formula_live_scoped` does it: the default
    // page's tooltip must not move.
    let title = match (kind, scoped_place) {
        (ColumnKind::ProfitPerDay, Some(place)) => t_string!(
            i18n,
            recipe_analyzer_tooltip_profit_per_day_scoped,
            place = place.to_string()
        )
        .to_string(),
        _ => title.to_string(),
    };
    Some(HeaderExtra {
        title,
        line2: windowed.then(|| HeaderLine2 {
            sub_label: window_and_place(Window::D7, sell_place),
            pill: None,
        }),
        header_class,
    })
}

/// One Worlds-to-visit line: (world id, (world name, datacenter) when
/// known, ingredient lines priced there). An alias, or the tuple trips
/// `clippy::type_complexity`.
type WorldLine = (i32, Option<(String, String)>, u16);

/// The Worlds-to-visit tooltip: "• world · ingredients: n" lines grouped
/// by datacenter in first-appearance order (a `Vec`, never a map), then the
/// datacenter count and the buy-side note. An unknown world shows its id.
/// The bullet lives in the locale string, as the sub-craft tooltip's does.
fn worlds_tooltip(i18n: I18nContext<Locale, I18nKeys>, entries: &[WorldLine], dcs: u8) -> String {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for (id, names, n) in entries {
        let (world, dc) = match names {
            Some((w, d)) => (w.clone(), d.clone()),
            None => (id.to_string(), String::new()),
        };
        let line = t_string!(i18n, analyzer_hop_worlds_row, world = world, n = *n).to_string();
        match groups.iter_mut().find(|(g, _)| *g == dc) {
            Some((_, lines)) => lines.push(line),
            None => groups.push((dc, vec![line])),
        }
    }
    let mut out = String::new();
    for (dc, lines) in groups {
        if !dc.is_empty() {
            out.push_str(&dc);
            out.push('\n');
        }
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.push_str(&t_string!(i18n, analyzer_hop_worlds_dcs, n = dcs).to_string());
    out.push('\n');
    // A plain-key `t_string!` is already a `&'static str`.
    out.push_str(t_string!(i18n, analyzer_hop_worlds_note));
    out
}

/// Whether any crafter is above level 0. A user with all-zero levels can't
/// craft anything, so the analyzer has nothing to rank.
fn has_any_level(levels: &CrafterLevels) -> bool {
    JOB_CODES
        .iter()
        .any(|code| level_for_job_code(levels, code).unwrap_or(0) > 0)
}

/// Why the results table has nothing in it. Each variant maps to a distinct
/// empty state — a blank table with no explanation is what made #1063 read as
/// "BSM is broken" rather than "this filter combination excludes everything".
#[derive(Debug, Clone, PartialEq, Eq)]
enum EmptyReason {
    /// Every crafter level is 0.
    NoLevels,
    /// A job filter is active and that one job's level is 0.
    JobLevelZero(String),
    /// Levels are set and recipes exist, but the filters removed all of them.
    FiltersExcludeAll,
}

/// Classify an empty results table. `results_empty` is the outcome of the full
/// filter pipeline; the other arguments are the inputs that most often explain
/// it. Returns `None` whenever there are rows to show, so an explanation can
/// never render above a populated table.
fn empty_reason(
    results_empty: bool,
    levels: &CrafterLevels,
    job_filter: Option<&str>,
) -> Option<EmptyReason> {
    if !results_empty {
        return None;
    }
    // A zeroed job is named ahead of the all-zero case: it's the filter the
    // user is actually looking at, and it's the one thing they can act on.
    if let Some(job) = job_filter
        && level_for_job_code(levels, job) == Some(0)
    {
        return Some(EmptyReason::JobLevelZero(job.to_string()));
    }
    if !has_any_level(levels) {
        return Some(EmptyReason::NoLevels);
    }
    Some(EmptyReason::FiltersExcludeAll)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SortMode {
    Roi,
    Profit,
    Velocity,
    CostPerUnit,
    Price,
    AvgPrice,
    LastSold,
    Volume,
    Vwap,
    Tax,
    Confidence,
    /// An alternative revenue column (`rev-‹token›`).
    RevSignal(PriceSignal),
    /// An alternative cost column (`cost-‹token›`).
    CostSignal(PriceSignal),
    HopGain,
    HopWorlds,
    /// Profit times the 7-day rollup rate. Computed per comparison; there
    /// is no row field to keep in sync.
    ProfitPerDay,
    /// Units sold over 30 days, from the client-only body.
    Volume30,
    /// The 30-day volume-weighted average price, from the same body.
    Vwap30,
    /// The sell-scope revenue signal minus the sell world's own.
    ScopeVsHome,
    /// Gil traded of the output at the revenue place, page window.
    RevGil,
    /// The thinnest ingredient market on the buy scope, page window.
    CostGil,
}

impl FromStr for SortMode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        sort_from_token(&RECIPE_COLUMNS, s).ok_or(())
    }
}

impl Display for SortMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Every variant is catalogued exactly once (pinned by test); the
        // fallback token only guards against a future variant added to the
        // enum before the table.
        f.write_str(sort_token(&RECIPE_COLUMNS, *self).unwrap_or("profit"))
    }
}

impl SortColumn for SortMode {
    fn fallback() -> Self {
        SortMode::Profit
    }

    /// Cost per unit reads best-first ascending — the cheapest craft is the
    /// interesting one. Everything else is a biggest-first metric; both come
    /// from the column table's `default_dir`.
    fn default_dir(self) -> SortDir {
        default_dir_for(&RECIPE_COLUMNS, self)
    }
}

fn hop_sort_key(hop: Option<HopGain>) -> Option<i32> {
    match hop {
        Some(HopGain::Gain(g)) => Some(g),
        _ => None,
    }
}

/// A row's 30-day statistics, when that body has landed. Keyed on the same
/// quality the row's 7-day figures came from.
fn stat_30<'a>(index: Option<&'a StatsIndex>, r: &RecipeProfitData) -> Option<&'a ItemSaleStats> {
    index?.get(&(r.recipe.item_result, r.stat_hq))
}

/// The mode the rows are actually sorted by. The 30-day body is client-only
/// and lands after the first paint; sorting the whole table by "nothing
/// yet" would leave it in key order and then shuffle it, so until the body
/// arrives *with rows* a 30-day sort reads as Profit. "With rows", not
/// merely "present": a failed fetch and a world with no 30-day history both
/// store an empty index, which sorts no better than nothing. The header
/// still shows what was asked for, and the table re-sorts itself the moment
/// real rows land.
fn effective_sort_mode(mode: SortMode, stats_30_loaded: bool) -> SortMode {
    match mode {
        SortMode::Volume30 | SortMode::Vwap30 if !stats_30_loaded => SortMode::Profit,
        other => other,
    }
}

/// The ordering for `mode` with `dir` already applied. The plain modes
/// flip whole; the alternative-signal and hop modes flip only between two
/// present values (`cmp_none_last`), so "—" / "needed" rows stay last
/// whichever way the header points.
fn compare_recipes(
    mode: SortMode,
    dir: SortDir,
    a: &RecipeProfitData,
    b: &RecipeProfitData,
    stats_30: Option<&StatsIndex>,
) -> Ordering {
    let oriented = |o: Ordering| match dir {
        SortDir::Asc => o,
        SortDir::Desc => o.reverse(),
    };
    match mode {
        SortMode::Roi => cmp_none_last(a.roi(), b.roi(), dir, i32::cmp),
        SortMode::Profit => cmp_none_last(a.profit(), b.profit(), dir, i32::cmp),
        SortMode::Velocity => oriented(
            a.daily_sales
                .partial_cmp(&b.daily_sales)
                .unwrap_or(Ordering::Equal),
        ),
        SortMode::CostPerUnit => oriented(a.cost.cmp(&b.cost)),
        SortMode::Price => cmp_none_last(a.price(), b.price(), dir, i32::cmp),
        SortMode::AvgPrice => oriented(a.avg_price.cmp(&b.avg_price)),
        // Desc (the default) = most recent first: larger unix is newer.
        SortMode::LastSold => oriented(a.last_sold_unix.cmp(&b.last_sold_unix)),
        SortMode::Volume => oriented(a.units_sold.cmp(&b.units_sold)),
        SortMode::Vwap => oriented(a.vwap.cmp(&b.vwap)),
        SortMode::Tax => cmp_none_last(a.tax(), b.tax(), dir, i32::cmp),
        SortMode::Confidence => {
            oriented(confidence_rank(a.confidence).cmp(&confidence_rank(b.confidence)))
        }
        SortMode::RevSignal(s) => {
            cmp_none_last(a.rev_alt[s.index()], b.rev_alt[s.index()], dir, i32::cmp)
        }
        SortMode::CostSignal(s) => {
            cmp_none_last(a.cost_alt[s.index()], b.cost_alt[s.index()], dir, i32::cmp)
        }
        SortMode::HopGain => cmp_none_last(hop_sort_key(a.hop), hop_sort_key(b.hop), dir, i32::cmp),
        SortMode::HopWorlds => cmp_none_last(
            a.worlds.as_ref().map(|w| w.worlds.len()),
            b.worlds.as_ref().map(|w| w.worlds.len()),
            dir,
            usize::cmp,
        ),
        SortMode::ProfitPerDay => cmp_none_last(
            a.profit()
                .map(|p| profit_per_day_from_rate(p, a.daily_sales)),
            b.profit()
                .map(|p| profit_per_day_from_rate(p, b.daily_sales)),
            dir,
            i32::cmp,
        ),
        SortMode::Volume30 => cmp_none_last(
            stat_30(stats_30, a).map(|s| s.units_sold),
            stat_30(stats_30, b).map(|s| s.units_sold),
            dir,
            u64::cmp,
        ),
        SortMode::Vwap30 => cmp_none_last(
            stat_30(stats_30, a).map(|s| s.vwap).filter(|v| *v > 0),
            stat_30(stats_30, b).map(|s| s.vwap).filter(|v| *v > 0),
            dir,
            i32::cmp,
        ),
        SortMode::ScopeVsHome => cmp_none_last(
            scope_vs_home_delta(a),
            scope_vs_home_delta(b),
            dir,
            i32::cmp,
        ),
        SortMode::RevGil => cmp_none_last(a.rev_gil, b.rev_gil, dir, u64::cmp),
        SortMode::CostGil => cmp_none_last(a.cost_gil, b.cost_gil, dir, u64::cmp),
    }
}

/// Everything the pricing pass reads, snapshotted out of the reactive
/// graph so the pass is a plain function (and unit-testable).
struct PriceInputs<'a> {
    /// False when listing and history bodies resolved to different markets.
    listing_stats_match: bool,
    stats_failed: StatFailures,
    recipes: &'a [&'static Recipe],
    recipe_level_tables: &'static xiv_gen::IdMap<RecipeLevelTableId, xiv_gen::RecipeLevelTable>,
    recipes_by_output: &'a HashMap<ItemId, Vec<&'static Recipe>>,
    /// Buy-scope listings.
    buy_listings: &'a CheapestListingsMap,
    /// Sell-**world** listings (absent before a world resolves). Hop gain's
    /// home run and Scope vs home's home side price against these, and only
    /// these.
    sell_listings: Option<&'a CheapestListingsMap>,
    /// Buy-scope sale stats, indexed. `None` when not fetched.
    buy_stats: Option<&'a StatsIndex>,
    /// Sell-**world** seven-day sale stats, indexed. Empty when not
    /// fetched. Velocity, avg price, confidence, last sold, volume, VWAP and
    /// the statistics quality every lazy column keys on all read this, at
    /// every sell scope and every page window (spec §4).
    sell_stats: &'a StatsIndex,
    /// Sell-**world** sale stats at the page window: what a sale *signal*
    /// reads on the sell world (Hop gain's home side, Scope vs home's home
    /// side). `Some(sell_stats)` at the seven-day window; the separate
    /// window body otherwise, `None` when it was not fetched or failed.
    sell_window_stats: Option<&'a StatsIndex>,
    /// Sell-**place** listings: the sell world's map under the default sell
    /// scope, the scope's own map otherwise. The `SignalView` `over` layer
    /// revenue is priced from.
    revenue_listings: Option<&'a CheapestListingsMap>,
    /// Sell-**place** sale stats. `Some(sell_stats)` under the default sell
    /// scope; `None` when a wider scope's body was not fetched, which makes
    /// every `rev-sale-*` cell "—" rather than a sell-world number under a
    /// scope heading. This is also what `ProfitFormula::effective`'s second
    /// argument was computed from at the call site, so a sale revenue
    /// signal with no body has already been downgraded before it gets here.
    revenue_stats: Option<&'a StatsIndex>,
    /// Raw recent sales by item (both qualities merged), for the outlier
    /// filter and the rollup failover.
    raw_sales: &'a HashMap<i32, Vec<&'a SaleData>>,
    formula: ProfitFormula,
    levels: &'a CrafterLevels,
    job_filter: Option<&'a str>,
    use_subcrafts: bool,
    require_hq: bool,
    filter_outliers: bool,
    /// Sold in window: drop rows with no sale on the sell place in the
    /// page window.
    sold_only: bool,
    /// Last sold within: drop rows whose newest sale in the window body is
    /// older than this many seconds; `None` = no filter.
    last_sold_within_secs: Option<u64>,
    /// The clock the recency filter reads. See [`hour_now_unix`].
    now_unix: i64,
    shards: ShardsMode,
    /// The on-hand stockpile when the on-hand toggle is on.
    // TODO(follow-up): when `CraftOptions::active_craft_list` is set, fetch
    // the list resource and build a `ListOnHand` from its items instead of
    // this local stockpile. The type is in place; the async resource fetch
    // is the missing piece.
    on_hand: Option<&'a HashMap<i32, i32>>,
    /// Which cost signals to run per recipe, and whether hop / worlds are
    /// wanted. The selected signal is always in the set.
    needs: &'a NeededSignals,
    /// The sell world's id (0 while unresolved) — the "home" that Worlds
    /// to visit excludes.
    home_world_id: i32,
    /// World id → datacenter name, for Worlds to visit.
    dc_of: &'a dyn Fn(i32) -> Option<&'a str>,
}

/// Scope vs home's three states. Not an `Option`, because a bare `None`
/// would make the dash mean four things at once and the header tooltip can
/// only name one of them.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
enum ScopeVsHome {
    /// The column was not asked for, or the sell scope IS the sell world.
    /// The whole column is dashes and the header tooltip's last sentence is
    /// what explains it, so the cell adds no title of its own.
    #[default]
    Off,
    /// Asked for at a wider scope, but one of the two markets has no figure
    /// for the selected revenue signal — the dominant case under a sale
    /// signal, where the 7-day window covers a small minority of items. The
    /// cell titles its dash, the way `CellValue::LazyPct`'s empty state
    /// does.
    Unavailable,
    /// Both markets answered. `two_sided` is "the revenue signal is a sale
    /// statistic", i.e. the delta can genuinely go either way and a
    /// percentage against `home` answers a real question; under a listing
    /// signal a wider market can only undercut, the sign is the whole
    /// message, and Task 4 drops the percentage rather than painting a
    /// permanent red stripe. Page-wide rather than per-row, and carried on
    /// the row anyway because `CellCtx` is shared with the flip finder and
    /// has twenty exhaustive literals.
    Pair {
        place: i32,
        home: i32,
        two_sided: bool,
    },
}

/// The bare number one revenue signal reads at one place: the cheapest
/// listing with **no** statistics overlay and no cross-place fallback, or
/// the statistic with no listing fallback. `None` means "this place has no
/// such number", never 0.
///
/// One function for both places on purpose. `rev_alt` reads it at the sell
/// place; Scope vs home's home side reads it at the sell world with the
/// same signal, and a fixture that swaps the maps under it can therefore
/// tell the two apart.
fn rev_signal_at(
    listings: Option<&CheapestListingsMap>,
    stats: Option<&StatsIndex>,
    item: i32,
    signal: PriceSignal,
) -> Option<i32> {
    match signal.sale_stat() {
        None => listings
            .and_then(|l| l.find_matching_listings(item).lowest_gil())
            .filter(|p| *p > 0),
        Some(stat) => stats.and_then(|s| stat_only_cheapest(s, item, stat)),
    }
}

/// The clock the recency filter reads, floored to the hour. The row set is
/// computed on the server and again on the client, and a different set
/// on the two sides is a hydration mismatch; flooring makes them agree
/// except across an hour boundary that falls inside the page load.
fn hour_now_unix() -> i64 {
    let now = chrono::Utc::now().timestamp();
    now - now.rem_euclid(3_600)
}

/// `?last-sold=` as seconds, `None` for absent, blank or unparsable. A bare
/// non-negative integer is read as a number of days before falling back to
/// `humantime`'s duration syntax (`"90"` and `"90d"` both work).
fn last_sold_within_secs(raw: Option<&str>) -> Option<u64> {
    raw.map(str::trim).filter(|v| !v.is_empty()).and_then(|v| {
        v.parse::<u64>()
            .ok()
            .map(|d| d.saturating_mul(86_400))
            .or_else(|| humantime::parse_duration(v).ok().map(|d| d.as_secs()))
    })
}

/// One priced row per craftable recipe with a sell price, under the
/// selected formula. Unprofitable rows are dropped here (the formula's
/// drop rule); thresholds and sorting happen in [`filter_and_sort`].
fn price_rows(inp: &PriceInputs<'_>) -> (Vec<RecipeProfitData>, u32) {
    price_rows_with(inp, Some)
}

// The server table needs the very same decisions as the interactive grid,
// but retaining a full ingredient tree for every recipe would dominate its
// memory use. Project each row as it is priced, before the next cost run.
fn price_rows_with<T>(
    inp: &PriceInputs<'_>,
    mut project: impl FnMut(RecipeProfitData) -> Option<T>,
) -> (Vec<T>, u32) {
    let mut results = Vec::new();

    // If no levels set, return empty (but we'll show a message)
    if !has_any_level(inp.levels) {
        return (results, 0);
    }

    let runs_done = std::cell::Cell::new(0u32);
    // One game-data read for the whole pass. Calling `is_shard_item` per
    // ingredient repeats `tracked_data()`'s context lookup and subscription
    // for every ingredient of every recipe and sub-recipe — a third of the
    // pricing time in the 2026-09 profile of a filter toggle.
    let shard_ids = shard_item_ids();
    let is_shard = |id: ItemId| shard_ids.binary_search(&id.0).is_ok();
    // A row kept *unpriced* must at least be sellable. A result that cannot
    // be listed on the market board (quest and untradeable crafts, the
    // sheet's empty placeholder recipes) has no sales by definition, and
    // under a sale signal every one of them would otherwise survive as a
    // "no sales in window" row — ~6,000 extra rows on Gilgamesh, doubling
    // the table. Ids the pack does not know pass (fixtures).
    let items = &tracked_data().items;
    let sellable = |id: i32| {
        id != 0
            && items
                .get(&ItemId(id))
                .is_none_or(|item| item.item_search_category != 0)
    };
    let selected = inp.formula.cost_signal();
    let scope_is_home = inp.formula.buy_scope() == BuyScope::World;
    // A buy-scope view under `signal`: the listing, or the stat over it.
    // Same two layers the cloned `override_listings` / `overlay_sale_stats`
    // maps used to build, now evaluated per lookup.
    let scope_view = |signal: PriceSignal| SignalView {
        over: None,
        base: inp.buy_listings,
        stats: inp.buy_stats.zip(signal.sale_stat()),
    };
    let ingredient_view = scope_view(selected);
    let sell_scope_is_world = inp.formula.sell_scope() == Scope::World;
    let revenue_view = SignalView {
        over: inp.revenue_listings,
        base: inp.buy_listings,
        stats: inp
            .revenue_stats
            .zip(inp.formula.revenue_signal().sale_stat()),
    };
    // Hop's home side: the sell world alone (deliberately not layered over
    // the buy scope, or an ingredient with no home listing would be priced
    // at the scope price and zero the gain for exactly the ingredients
    // that force the trip), under the selected cost signal when its
    // sell-world body is here, else the listing pass on both sides.
    let hop_signal = if inp.sell_window_stats.is_some() {
        selected
    } else {
        PriceSignal::ListingMin
    };
    let home_view = inp.sell_listings.map(|sell| SignalView {
        over: None,
        base: sell,
        stats: inp.sell_window_stats.zip(hop_signal.sale_stat()),
    });

    for recipe in inp.recipes.iter().copied() {
        // Filter by job and level
        let required_level = inp
            .recipe_level_tables
            .get(&RecipeLevelTableId(recipe.recipe_level_table))
            .map(|t| t.class_job_level as i32)
            .unwrap_or(0);

        let job_code = craft_type_acronym(recipe.craft_type);
        let user_level = level_for_job_code(inp.levels, job_code).unwrap_or(0);

        if let Some(filter) = inp.job_filter
            && filter != job_code
        {
            continue;
        }

        // Check if the user can realistically craft this recipe.
        // If we have a required_level from RecipeLevelTable, ensure user_level >= required_level.
        // If we don't, fall back to "any non-zero level can craft".
        if user_level == 0 {
            continue;
        }
        if required_level > 0 && user_level < required_level {
            continue;
        }

        // The sale evidence both row filters read: the sell place's body
        // at the page window, which `RecipeNeeds::evidence` requests
        // whenever either filter is set. Until it lands the filters do not
        // apply — rows are kept, `sold_in_window` is `false` and
        // `window_last_sold_unix` is `None` — because dropping rows
        // against the wrong body (a narrower context that can read "never
        // sold" while the wider window says otherwise) is worse than not
        // filtering at all. Both qualities count when the body IS here —
        // the filters ask "does this sell", not "does this quality sell".
        let (sold_in_window, window_last_sold_unix) = if let Some(evidence) = inp.revenue_stats {
            let evidence_rows = [
                evidence.get(&(recipe.item_result, false)),
                evidence.get(&(recipe.item_result, true)),
            ];
            let sold_in_window = evidence_rows.iter().flatten().any(|s| s.num_sold > 0);
            let window_last_sold_unix = evidence_rows
                .iter()
                .flatten()
                .map(|s| s.last_sold_unix)
                .filter(|t| *t > 0)
                .max();
            if inp.sold_only && !sold_in_window {
                continue;
            }
            if let Some(within) = inp.last_sold_within_secs
                && !window_last_sold_unix
                    .is_some_and(|t| inp.now_unix.saturating_sub(t) <= within as i64)
            {
                continue;
            }
            (sold_in_window, window_last_sold_unix)
        } else {
            (false, None)
        };

        let sales_stats = if inp.filter_outliers {
            inp.raw_sales
                .get(&recipe.item_result)
                .map(|sales| analyze_sales(sales, true))
        } else {
            sales_stats_from_rollup(inp.sell_stats, recipe.item_result).or_else(|| {
                inp.raw_sales
                    .get(&recipe.item_result)
                    .map(|sales| analyze_sales(sales, false))
            })
        }
        .unwrap_or(SalesStats {
            daily_sales: 0.0,
            avg_price: 0,
            total_sales: 0,
        });

        let revenue_summary = revenue_view.find_matching_listings(recipe.item_result);
        // Preserve the cheapest-quality revenue policy, including NQ on a
        // tie, but retain its quality for comparisons and market history.
        let price_hq = match (revenue_summary.lq, revenue_summary.hq) {
            (None, Some(_)) => true,
            (Some(nq), Some(hq)) => hq.price < nq.price,
            _ => false,
        };
        let market_price = revenue_summary.lowest_gil().unwrap_or(0);
        // A sale-statistic revenue with no sale row for the window on the
        // sell place has NO revenue. The listing layers under the stat in
        // `revenue_view` are the cost side's fallback, not this side's:
        // absence of sales is the signal, and no listing (least of all
        // another world's) stands in for it.
        let revenue_signal = inp.formula.revenue_signal();
        let unpriced = revenue_signal.sale_stat().is_some()
            && rev_signal_at(
                inp.revenue_listings,
                inp.revenue_stats,
                recipe.item_result,
                revenue_signal,
            )
            .is_none();

        if market_price == 0 && !unpriced {
            continue;
        }
        if unpriced && !sellable(recipe.item_result) {
            continue;
        }

        // Deliberately the un-overlaid buy-scope listings, not the priced
        // view: `cheapest_world_id` must keep meaning "where the
        // scope-cheapest listing sits" regardless of which pricing bases
        // are selected.
        let scope_summary = inp.buy_listings.find_matching_listings(recipe.item_result);
        let cheapest_world_id = scope_summary.chosen(false).map(|d| d.world_id).unwrap_or(0);
        // The revenue-side listing's world — but only when the price IS a
        // listing. `revenue_summary` layers a sale statistic over the
        // listing (`SignalView::quality`) and, when the stat backs the
        // price, still carries the LISTING's world alongside it; reading
        // `.chosen(..).world_id` unconditionally would misreport that
        // listing's (possibly foreign) world as where the statistic-priced
        // row's revenue came from. So: resolve whether the chosen quality's
        // price actually came from the statistic first, and zero the world
        // in that case; only a listing (same-world or the buy-scope
        // fallback) reports a world here. An unpriced row is zeroed the
        // same way — it has no listing to point at either.
        let stat_backed_price = match revenue_signal.sale_stat() {
            Some(stat) => inp
                .revenue_stats
                .and_then(|s| s.get(&(recipe.item_result, price_hq)))
                .is_some_and(|row| stat_price(row, stat) > 0),
            None => false,
        };
        let revenue_world_id = if stat_backed_price || unpriced {
            0
        } else {
            revenue_summary
                .chosen(price_hq)
                .map(|d| d.world_id)
                .unwrap_or(0)
        };

        // One `compute_cost` under `view`, over a fresh on-hand snapshot:
        // compute_cost consumes from the snapshot, and reusing one across
        // recipes (or across runs of one recipe) would wrongly deplete the
        // user's stockpile. `runs_done` feeds the debug timing log.
        let cost_run = |view: &SignalView<'_>| -> CostBreakdown {
            runs_done.set(runs_done.get() + 1);
            let active = ultros_crafting::cost::StockSnapshot::new(inp.on_hand);
            let opts = CraftingCostOptions {
                require_hq: inp.require_hq,
                max_subcraft_depth: if inp.use_subcrafts { 2 } else { 0 },
                shards: inp.shards,
                on_hand: &active,
                vendor_prices: Some(vendor_price_map()),
            };
            compute_cost(recipe, view, inp.recipes_by_output, &opts, &is_shard)
        };
        let breakdown = cost_run(&ingredient_view);

        // `breakdown.cost` is the cost of one execution of the recipe, which
        // yields `amount_result` units; the market price is per unit, so
        // compare per unit.
        let cost_per_unit = per_unit_cost(breakdown.cost, recipe.amount_result);

        let (line, dropped) = profit_line(market_price, cost_per_unit, &inp.formula);
        // An unpriced row has no net for the drop rule to compare against.
        if dropped && !unpriced {
            continue;
        }

        // Alternative cost runs, for kept rows only: the drop rule, ROI and
        // the row set are the selected pair's alone. A sale signal whose
        // buy-scope body is absent is not run — its cell shows "—" rather
        // than a listing number under a sale heading.
        let mut runs: [Option<CostBreakdown>; 4] = [None, None, None, None];
        for s in &inp.needs.cost {
            if *s == selected || (s.sale_stat().is_some() && inp.buy_stats.is_none()) {
                continue;
            }
            runs[s.index()] = Some(cost_run(&scope_view(*s)));
        }
        let run_for = |s: PriceSignal| -> Option<&CostBreakdown> {
            if s == selected {
                Some(&breakdown)
            } else {
                runs[s.index()].as_ref()
            }
        };
        let mut cost_alt = [None; 4];
        for s in PriceSignal::ALL {
            cost_alt[s.index()] = run_for(s).map(|b| per_unit_cost(b.cost, recipe.amount_result));
        }

        let hop = match (&home_view, inp.needs.hop) {
            // Buy from = This world only: no trip to price.
            (Some(_), true) if scope_is_home => Some(HopGain::Unavailable),
            (Some(home), true) => {
                let home_run = cost_run(home);
                let owned;
                // Reachable when a sale cost signal is selected but the
                // sell-world body failed: hop degrades to the listing
                // pass, which is not otherwise in the run set.
                let scope_run: &CostBreakdown = match run_for(hop_signal) {
                    Some(b) => b,
                    None => {
                        owned = cost_run(&scope_view(hop_signal));
                        &owned
                    }
                };
                Some(hop_gain(
                    &home_run,
                    scope_run,
                    recipe.amount_result,
                    scope_is_home,
                ))
            }
            _ => None,
        };
        // Worlds to visit reads the listing-min scope run whatever the
        // selected signal (`needed_signals` puts ListingMin in the set).
        let worlds = (inp.needs.worlds && !scope_is_home).then(|| {
            let owned;
            // Unreachable via needed_signals (it claims ListingMin first
            // whenever Worlds is wanted); kept for a hand-built NeededSignals.
            let listing_run: &CostBreakdown = match run_for(PriceSignal::ListingMin) {
                Some(b) => b,
                None => {
                    owned = cost_run(&scope_view(PriceSignal::ListingMin));
                    &owned
                }
            };
            worlds_to_visit(listing_run, inp.home_world_id, inp.dc_of)
        });

        let item = recipe.item_result;
        // The bare sell-PLACE number per revenue signal, no fallback.
        let rev_alt = [
            rev_signal_at(
                inp.revenue_listings,
                inp.revenue_stats,
                item,
                PriceSignal::ListingMin,
            ),
            rev_signal_at(
                inp.revenue_listings,
                inp.revenue_stats,
                item,
                PriceSignal::SaleMin,
            ),
            rev_signal_at(
                inp.revenue_listings,
                inp.revenue_stats,
                item,
                PriceSignal::SaleMedian,
            ),
            rev_signal_at(
                inp.revenue_listings,
                inp.revenue_stats,
                item,
                PriceSignal::SaleAvg,
            ),
        ];
        let revenue = if unpriced {
            Revenue::Unpriced
        } else {
            Revenue::Priced {
                price: market_price,
                fell_back: rev_alt[revenue_signal.index()] != Some(market_price),
            }
        };

        // Scope vs home: the selected revenue signal at the sell place and
        // on the sell world's own map.
        let scope_vs_home = if !inp.needs.scope_vs_home || sell_scope_is_world {
            ScopeVsHome::Off
        } else {
            let signal = inp.formula.revenue_signal();
            let place = rev_alt[signal.index()];
            let home = rev_signal_at(inp.sell_listings, inp.sell_window_stats, item, signal);
            match (place, home) {
                (Some(place), Some(home)) => ScopeVsHome::Pair {
                    place,
                    home,
                    two_sided: signal.sale_stat().is_some(),
                },
                _ => ScopeVsHome::Unavailable,
            }
        };

        // Ingredient quality is independent of output revenue. Never fill
        // missing history with a different quality's market context.
        // Even at a wider revenue scope, context stays on the sell world.
        let sell_stat = inp.sell_stats.get(&(recipe.item_result, price_hq));
        let stat_hq = price_hq;
        // Gil traded at the revenue place, for the priced quality: the
        // body a sale revenue signal reads, at the page window. A zero is
        // an old server's serde default, not a free market.
        let rev_gil = inp
            .revenue_stats
            .and_then(|s| s.get(&(recipe.item_result, price_hq)))
            .map(|s| s.gil_volume)
            .filter(|g| *g > 0);
        // The thinnest ingredient market: the least gil traded on the buy
        // scope among the lines the pass bought there. Read
        // the selected quality under Require HQ (including NQ fallback),
        // both qualities otherwise; a line with no row traded nothing.
        // Provenance includes winning subcraft leaves and excludes vendors,
        // fully owned inputs and excluded shards.
        let cost_gil = inp.buy_stats.and_then(|stats| {
            breakdown
                .market_purchases
                .iter()
                .map(|line| {
                    let gil =
                        |hq: bool| stats.get(&(line.item_id.0, hq)).map_or(0, |s| s.gil_volume);
                    if inp.require_hq {
                        gil(line.hq)
                    } else {
                        gil(false) + gil(true)
                    }
                })
                .min()
        });
        let vwap = sell_stat.map(|s| s.vwap).unwrap_or(0);
        // The Price median tell's operand, and only that. Left empty at a
        // wider sell scope: `market_price` then comes from a whole
        // datacenter or region while this median is one world's, so the
        // tell would compare two different markets and read red on nearly
        // every row — the user's own setting wearing the colour #1266 set
        // aside for a suspicious listing. `price_note` degrades to
        // `ListingFallback` / `None` and the sub-line keeps its shape.
        let sell_median = sell_scope_is_world
            .then(|| sell_stat.map(|s| s.median_price).filter(|p| *p > 0))
            .flatten();

        // Both operands belong to the same scope and exact output quality.
        // A buy-scope fallback cannot be compared with sell-world history.
        let matching_listing = inp.revenue_listings.and_then(|listings| {
            let matches = listings.find_matching_listings(recipe.item_result);
            if price_hq { matches.hq } else { matches.lq }.map(|listing| listing.price)
        });
        let matching_median = (inp.listing_stats_match && !inp.stats_failed.revenue)
            .then(|| {
                inp.revenue_stats?
                    .get(&(recipe.item_result, price_hq))
                    .map(|s| s.median_price)
            })
            .flatten();
        let listing_assessment = assess_listing(
            inp.formula.revenue_signal(),
            market_price,
            matching_listing,
            matching_median,
        );
        let unpriced_lines = breakdown.unpriced_market_lines;

        if let Some(result) = project(RecipeProfitData {
            listing_assessment,
            stats_failed: inp.stats_failed,
            recipe,
            revenue,
            line: (!unpriced).then_some(line),
            cost: line.cost,
            cheapest_world_id,
            breakdown: Arc::new(breakdown),
            daily_sales: sales_stats.daily_sales,
            avg_price: sales_stats.avg_price,
            total_sales: sales_stats.total_sales,
            required_level,
            last_sold_unix: sell_stat.map(|s| s.last_sold_unix).unwrap_or(0),
            units_sold: sell_stat.map(|s| s.units_sold).unwrap_or(0),
            has_sell_stats: sell_stat.is_some(),
            sold_in_window,
            window_last_sold_unix,
            vwap,
            // Suppressed at a wider sell scope for the same reason as
            // `sell_median` above, and it is the same mismatch one line
            // apart: the numerator is the scope's cheapest across strictly
            // more worlds while `vwap` is one world's, so the percentage
            // would go structurally negative page-wide from the user's own
            // setting. The absolute `vwap` stays — it is a sell-world
            // figure and its column says so; only the comparison against a
            // price from somewhere else is meaningless. The decision table
            // lists `vwap_pct` under "stays on the sell world" without
            // noticing its numerator moved; this makes the code match that.
            vwap_pct: (sell_scope_is_world && !unpriced)
                .then(|| vwap_pct(market_price, vwap))
                .flatten(),
            confidence: sell_stat.map(|s| s.confidence).unwrap_or_default(),
            stat_hq,
            cost_alt,
            rev_alt,
            sell_median,
            unpriced: unpriced_lines,
            hop,
            worlds,
            scope_vs_home,
            price_is_sell_world: sell_scope_is_world,
            rev_gil,
            cost_gil,
            revenue_world_id,
        }) {
            results.push(result);
        }
    }

    (results, runs_done.get())
}

/// The rows in header order. Row filters (profit, ROI, sales/day, the
/// listing location) are the grid's metric filters now, resolved from
/// their old keys by [`recipe_filter_aliases`]; only the sort is native.
fn sort_recipes(
    rows: &[Arc<RecipeProfitData>],
    mode: SortMode,
    dir: SortDir,
    stats_30: Option<&StatsIndex>,
) -> Vec<(usize, Arc<RecipeProfitData>)> {
    // A failed fetch stores an *empty* index (Task 8) so the cells settle to
    // "—" rather than shimmering; for sorting that is still "not landed",
    // because every key would compare `None` against `None`, leave the
    // key-id tiebreak in charge, and put the table in recipe-id order.
    let mut kept: Vec<Arc<RecipeProfitData>> = rows.to_vec();
    // The table is virtualized, so retaining the full result set adds
    // browser-side rows without increasing DOM size or server work.
    kept.sort_by(|a, b| compare_recipe_rows(a, b, mode, dir, stats_30));
    kept.into_iter().enumerate().collect()
}

fn compare_recipe_rows(
    a: &RecipeRow,
    b: &RecipeRow,
    mode: SortMode,
    dir: SortDir,
    stats_30: Option<&StatsIndex>,
) -> Ordering {
    let stats_30 = stats_30.filter(|i| !i.is_empty());
    let mode = effective_sort_mode(mode, stats_30.is_some());
    // Unpriced rows (a sale-statistic revenue with no sale row) trail
    // every priced row whatever the mode and direction: there is no
    // figure to rank, and a fast-moving ingredient market is not one.
    a.line
        .is_none()
        .cmp(&b.line.is_none())
        .then_with(|| compare_recipes(mode, dir, a, b, stats_30))
        // Deterministic tiebreak: the input comes from a std HashMap, so
        // without it ties could order differently on the server and the
        // client and mismatch the SSR-rendered rows.
        .then_with(|| a.recipe.key_id.0.cmp(&b.recipe.key_id.0))
}

/// One sell-world history payload: the 7-day rollup plus, only when that
/// rollup failed, the raw recent sales as a failover. Keyed on the world
/// alone, so the opt-in outlier filter never re-requests the rollup — the
/// on-demand raw body is [`raw_sales_key`]'s separate resource.
// `ArcResource` values round-trip through `JsonSerdeCodec`, so serde is
// required (both field types already derive it). `stats` and `raw` carry
// `#[serde(default, with = "crate::columnar_wire::serde_with")]` so those two DTO
// fields still go through the columnar (struct-of-arrays) wire shape even
// though the struct itself keeps the default codec.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct SellHistory {
    #[serde(default, with = "crate::columnar_wire::serde_with")]
    stats: Option<BulkSaleStats>,
    #[serde(default, with = "crate::columnar_wire::serde_with")]
    raw: Option<RecentSales>,
    stats_failed: bool,
    raw_failed: bool,
}

/// The raw-sales resource key. Deliberately built from URL state only — the
/// old key read the rollup resource inside a memo, which Leptos flags at
/// hydration (#1248 follow-up). The rollup's own failover is decided inside
/// [`fetch_sell_history`], off the reactive graph entirely.
fn raw_sales_key(world: Option<&str>, outliers: bool) -> Option<(String, bool)> {
    world.map(|w| (w.to_string(), outliers))
}

async fn fetch_sell_history(world: String) -> SellHistory {
    // The raw sales are only a failover here: if the rollup request fails,
    // fetch them so the analyzer stays useful while ClickHouse recovers.
    let stats = get_sale_stats(&world, SALE_STATS_WINDOW_DAYS).await;
    let raw = if stats.is_err() {
        Some(get_recent_sales_for_world(&world).await)
    } else {
        None
    };
    SellHistory {
        stats_failed: stats.is_err(),
        stats: stats.ok(),
        raw_failed: matches!(raw, Some(Err(_))),
        raw: raw.and_then(|r| r.ok()),
    }
}

/// The sell-scope bodies' resource key: `(place name, want listings, want
/// statistics)`, or `None` when nothing is needed. Both halves go through
/// [`needed_bodies`] so the gate lives in one place — the rule
/// [`buy_stats_scope_key`] and [`stats_30_key`] already follow — and they
/// are separate booleans because the dedupe against the buy scope can
/// cover one and not the other.
///
/// `place` is the page's `revenue_place`, the same string the strip chip,
/// the picker heading and the live sentence name. An unresolved one is
/// refused outright: `"…"` is not a market, and a request for it is a
/// guaranteed 404 under a label the player is reading as a place.
fn sell_scope_key(
    formula: &ProfitFormula,
    needs: &RecipeNeeds,
    place: &str,
) -> Option<(String, bool, bool, u16)> {
    if !place_resolved(place) {
        return None;
    }
    let bodies = needed_bodies(formula, needs);
    let want_listings = bodies.contains(&BodyRole::CheapestSellScope);
    let want_stats = bodies.contains(&BodyRole::SellScopeStats(needs.window));
    (want_listings || want_stats)
        .then(|| (place.to_string(), want_listings, want_stats, needs.window))
}

/// Where the table reads one half of the revenue side from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum RevenueSource {
    /// The sell world's own body: every pre-Phase-F page, and every page at
    /// the default sell scope.
    SellWorld,
    /// The buy-scope body stands in — the sell scope resolved to the same
    /// place name, which is why `needed_bodies` skipped the fetch.
    BuyScope,
    /// The sell scope's own body.
    Scope,
    /// A wider scope whose body did not arrive. Listings fall through
    /// `SignalView`'s base layer to the buy scope and `rev-sale-*` cells
    /// render "—"; the amber banner names the place.
    Missing,
}

fn revenue_source(scope: Scope, is_buy_scope: bool, have_body: bool) -> RevenueSource {
    match scope {
        Scope::World => RevenueSource::SellWorld,
        _ if have_body => RevenueSource::Scope,
        _ if is_buy_scope => RevenueSource::BuyScope,
        _ => RevenueSource::Missing,
    }
}

/// The cheapest map revenue's `over` layer reads.
fn revenue_listings_source(scope: Scope, is_buy_scope: bool, have_body: bool) -> RevenueSource {
    revenue_source(scope, is_buy_scope, have_body)
}

/// The statistics index a sale revenue signal reads. Same rule, named
/// separately because the dedupe can cover one half and not the other:
/// `CheapestBuyScope` is unconditional while `BuyScopeStats(7)` is not.
fn revenue_stats_source(scope: Scope, is_buy_scope: bool, have_body: bool) -> RevenueSource {
    revenue_source(scope, is_buy_scope, have_body)
}

/// One sell-scope payload. Two bodies behind one resource so the Suspense
/// join stays one tuple and the "which half did we get" logic lives in
/// one place, the way [`SellHistory`] already folds the rollup and its
/// failover.
// `ArcResource` values round-trip through `JsonSerdeCodec`, so serde is
// required (both field types already derive it). `listings` and `stats`
// carry `#[serde(default, with = "crate::columnar_wire::serde_with")]` so those two
// DTO fields still go through the columnar (struct-of-arrays) wire shape
// even though the struct itself keeps the default codec.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct SellScopeBodies {
    #[serde(default, with = "crate::columnar_wire::serde_with")]
    listings: Option<CheapestListings>,
    #[serde(default, with = "crate::columnar_wire::serde_with")]
    stats: Option<BulkSaleStats>,
    /// The cheapest map was asked for and did not arrive: revenue falls
    /// through `SignalView`'s base layer to the buy scope, which is a
    /// different market from the one every label still names.
    listings_failed: bool,
    /// A statistics body was asked for and did not arrive: the revenue
    /// signal degrades to the listing, exactly as a failed buy-scope or
    /// sell-world body does.
    stats_failed: bool,
}

/// Where a failed sell-scope payload actually left the revenue numbers.
///
/// The arms are **different markets**, and one string cannot describe them.
/// Only `ToBuyScope` means the numbers left the place the strip, the picker
/// heading and the live sentence all still name; the other two mean they
/// stayed and it is the *source* that changed.
///
/// An earlier version of this claimed "a failed cheapest map subsumes the
/// other — with no `over` layer the statistics have nothing to overlay".
/// That is false, and `SignalView::quality` is where to see it: it computes
/// `over.or(base)` and then, when a non-zero stat row exists, returns the
/// **stat price regardless of which layer produced the listing**. The
/// statistics never needed the `over` layer. So cheapest-down /
/// history-up — the ordinary transient shape, since `fetch_sell_scope`
/// joins two independent endpoints — still prices every item with a stat
/// row at this market's own sale median, and telling the player it fell
/// back to where ingredients are bought would be exactly the defect this
/// enum exists to prevent, wearing the other arm's clothes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ScopeFallback {
    /// Nothing here can price revenue: the numbers are the buy scope's.
    BuyScope,
    /// The statistics missed: revenue is this market's own listing.
    ScopeListings,
    /// The cheapest map missed but a sale signal reads the statistics,
    /// which arrived: revenue is this market's own sale history.
    ScopeStats,
}

fn scope_fallback(
    bodies: &Option<SellScopeBodies>,
    revenue_is_sale_stat: bool,
) -> Option<ScopeFallback> {
    let b = bodies.as_ref()?;
    match (b.listings_failed, b.stats_failed) {
        (false, false) => None,
        (false, true) => Some(ScopeFallback::ScopeListings),
        (true, false) if revenue_is_sale_stat => Some(ScopeFallback::ScopeStats),
        (true, _) => Some(ScopeFallback::BuyScope),
    }
}

async fn fetch_sell_scope(
    name: String,
    want_listings: bool,
    want_stats: bool,
    days: u16,
) -> SellScopeBodies {
    // Joined, not sequential. Both are wanted together under a sale revenue
    // signal at a wider scope, both are heavy (the plan budgets ~578 KB for
    // a region), and both sit on the Suspense gate — so awaiting them in
    // turn is table latency the user watches. `routes/analyzer.rs` joins its
    // two independent feeds for the same reason.
    let (listings, stats) = futures::join!(
        async {
            match want_listings {
                true => get_cheapest_listings(&name).await.ok(),
                false => None,
            }
        },
        async {
            match want_stats {
                true => get_sale_stats(&name, days).await.ok(),
                false => None,
            }
        }
    );
    SellScopeBodies {
        listings_failed: want_listings && listings.is_none(),
        stats_failed: want_stats && stats.is_none(),
        listings,
        stats,
    }
}

#[component]
fn RecipeAnalyzerTable(
    global_cheapest_listings: CheapestListings,
    recent_sales: Option<RecentSales>,
    /// Bulk sale statistics for the buy scope (cost bases); `None` while
    /// not requested (listing basis) or when the fetch failed.
    sale_stats: Option<BulkSaleStats>,
    /// Bulk sale statistics for the sell world (sale-stat revenue
    /// metrics); `None` while not requested or failed.
    sell_world_sale_stats: Option<BulkSaleStats>,
    /// True when a sale-stat cost basis is selected but the buy-scope
    /// stats fetch failed — the table silently degrades to the listing
    /// basis, so say so.
    buy_stats_error: bool,
    /// The same, for the sell world's sale history.
    sell_stats_error: bool,
    /// Cheapest listings on the analyzer's sell world. Revenue is always
    /// that world's price; absent only before a world resolves.
    sell_world_listings: Option<CheapestListings>,
    /// The sell world's statistics at the page window, when a sale signal
    /// reads the sell world at a window other than the seven-day context
    /// one; `None` when not requested or failed.
    sell_window_sale_stats: Option<BulkSaleStats>,
    /// That window body was asked for and did not arrive.
    sell_window_stats_error: bool,
    /// The page window, resolved inside the Suspense closure so a window
    /// change rebuilds the table like a scope change does.
    window: Window,
    /// The sell world's shared loader: the pinned 30-day pair and every
    /// shared `market-*` column read it, and the table hands it the bodies
    /// the page fetched on its own gate.
    sell_market: MarketData,
    /// The page's filter registry: the grid evaluates its filters, the
    /// toolbar counts its rows.
    filters: FilterRegistry,
    world: Signal<String>,
    /// Visible optional columns (`?cols=`), owned by the parent because the
    /// table remounts whenever its resources change.
    visible_cols: Memo<HashSet<&'static str>>,
    /// Visible columns plus hidden filters/sorts that require data.
    query_cols: Memo<HashSet<&'static str>>,
    /// Current `?sort=`, owned by the parent for the same remount reason.
    sort_mode: Memo<Option<SortMode>>,
    /// Current `?dir=`, owned by the parent for the same remount reason.
    sort_dir: Memo<Option<SortDir>>,
    /// `(buy, sell)` stats-*loaded* flags: the very pair this table's
    /// `formula` memo hands `ProfitFormula::effective`. Written here —
    /// this is where the resource outcomes are known — and read by the
    /// page's strip chips and info-panel sentence, so all three describe
    /// the same fallback the rows were priced with.
    stats_loaded: RwSignal<(bool, bool)>,
    /// The sell world's name, for the market columns' "7d · ‹place›"
    /// sub-labels. Never the sell scope: those figures come from the sell
    /// world's own data whatever the scope is.
    #[prop(into)]
    sell_place: Signal<String>,
    /// The sell PLACE's name: the sell world under the default sell scope,
    /// its datacenter or region otherwise. Everything that names where
    /// revenue came from reads this; everything that names where the 7-day
    /// figures came from reads `sell_place`.
    #[prop(into)]
    revenue_place: Signal<String>,
    sell_scope: Option<SellScope>,
    /// The buy scope's name, for the Cost mark.
    #[prop(into)]
    buy_place: Signal<String>,
    /// The ledger chips, built on the page and rendered above the control bar.
    strip_terms: Callback<(), Vec<StripTerm>>,
    /// The cost signals to run per recipe and the hop flags (page-level,
    /// because the fetch gate reads the same value).
    needs: Memo<NeededSignals>,
    /// The buy scope IS the sell world: reuse its stats index as the
    /// buy-scope index instead of a second identical body.
    buy_stats_aliased: bool,
    sell_scope_bodies: Option<SellScopeBodies>,
    /// The sell scope resolved to the buy scope's place, so the buy-side
    /// bodies stand in for it (Task 8's resolution reads this).
    sell_scope_is_buy_scope: bool,
    #[prop(into)] home_world_id: Signal<i32>,
    on_pill: Callback<ColumnKind>,
    /// The page-level handles E2's market columns use: the sparkline store
    /// the page's hook fills, the client-only 30-day body, the scroller's
    /// rendered range and the rows mirror the hook reads.
    market: MarketHandles,
    /// The recipe whose cost breakdown drawer is open. Owned by the page so
    /// the drawer survives the table remounting on a scope change.
    breakdown_selected: RwSignal<Option<i32>>,
) -> impl IntoView {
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
    let prices = Arc::new(CheapestListingsMap::from(global_cheapest_listings));
    // An absent payload behaves as "no sales anywhere": every sale-stat
    // basis degrades to the listing basis (`ProfitFormula::effective`).
    let sell_stats_loaded = sell_world_sale_stats.is_some();
    // Aliased = the sell body IS the buy body, so its outcome is the buy
    // outcome: a failed sell fetch degrades the cost signal too, and
    // `effective()` must see that (labels never name a signal the numbers
    // fell back from). Resolved below, once the window body is known.
    let sale_stats_loaded = sale_stats.is_some();
    let sale_stats = sale_stats.unwrap_or_default();
    let sell_world_sale_stats = sell_world_sale_stats.unwrap_or_default();
    let sell_world_prices = sell_world_listings.map(|l| Arc::new(CheapestListingsMap::from(l)));
    let data = tracked_data();
    let items = &data.items;
    let recipes = &data.recipes;
    let recipe_level_tables = &data.recipe_level_tables;
    // Not `use_i18n()`: this table lives inside the analyzer's `<Transition>`,
    // so on the server it can be constructed under the fresh, empty owner
    // `ScopedFuture` substitutes when the request's owner was already
    // disposed. The panicking accessor aborts the SSR response there
    // (GlitchTip #7304); the default locale does not.
    let i18n = crate::i18n_fallback::use_i18n_or_default();
    let recipe_query = use_query_map_or_default();

    // Index recipes by output item for subcraft lookup
    let recipes_by_output = Memo::new(move |_| {
        let mut map: HashMap<ItemId, Vec<&'static Recipe>> = HashMap::new();
        for recipe in recipes.values() {
            map.entry(ItemId(recipe.item_result))
                .or_default()
                .push(recipe);
        }
        map
    });

    // The calculation controls the pricing pass reads. The row filters
    // (profit, ROI, sales/day, listing location) are the grid's metric
    // filters, resolved from their old keys by the page's registry.
    let (job_filter, set_job_filter) = filter_query_signal::<String>(FILTER_JOB);
    let (use_subcrafts, _) = filter_query_signal::<bool>(FILTER_SUBCRAFTS);
    let (require_hq, _) = filter_query_signal::<bool>(FILTER_REQUIRE_HQ);
    let (filter_outliers, _) = filter_query_signal::<bool>(FILTER_OUTLIERS);
    let (hide_suspicious, _) = filter_query_signal::<bool>(FILTER_HIDE_SUSPICIOUS);
    let (exclude_shards_url, _) = filter_query_signal::<bool>(FILTER_EXCLUDE_SHARDS);
    let (use_on_hand_url, _) = filter_query_signal::<bool>(FILTER_USE_ON_HAND);
    let (sold_only, _) = filter_query_signal::<bool>(FILTER_SOLD);
    let (last_sold_within, _) = filter_query_signal::<String>(FILTER_LAST_SOLD);
    let (cost_basis, _) = filter_query_signal::<CostBasis>(FILTER_COST_BASIS);
    let (revenue_metric, _) = filter_query_signal::<RevenueMetric>(FILTER_REVENUE);
    let (buy_scope, _) = filter_query_signal::<BuyScope>(FILTER_BUY_SCOPE);

    // `cheapest_world_id` -> (world name, datacenter name), for the
    // cheapest-listing columns and their filters. World data is static for
    // the session, so this is built once.
    let world_names: Arc<HashMap<i32, (String, String)>> = {
        let helper = use_context::<LocalWorldData>()
            .expect("Should always have local world data")
            .0
            .unwrap();
        Arc::new(
            helper
                .get_inner_data()
                .regions
                .iter()
                .flat_map(|r| r.datacenters.iter())
                .flat_map(|dc| {
                    dc.worlds
                        .iter()
                        .map(move |w| (w.id, (w.name.clone(), dc.name.clone())))
                })
                .collect(),
        )
    };

    let cookies = use_context::<Cookies>().unwrap();
    let (crafter_levels, _) = cookies.use_cookie_typed::<_, CrafterLevels>("CRAFTER_LEVELS");
    let (craft_options, _) =
        cookies.use_cookie_typed::<_, CraftOptions>(craft_options::COOKIE_NAME);
    let exclude_shards_enabled = move || {
        exclude_shards_url()
            .unwrap_or_else(|| craft_options.get().unwrap_or_default().exclude_shards)
    };
    // Priced with nothing on hand until this table has hydrated: the map
    // is localStorage-only, so reading it earlier prices a different table
    // than the server rendered (see `on_hand_ready`).
    let on_hand_ready = on_hand_ready();
    let use_on_hand_enabled = move || {
        use_on_hand_url().unwrap_or_else(|| craft_options.get().unwrap_or_default().use_on_hand)
            && on_hand_ready.get()
    };

    // Indexes are built once per payload, not once per recompute.
    let sell_stats_index: Arc<StatsIndex> = Arc::new(stats_index(&sell_world_sale_stats));
    // The sell world's body at the page window: the seven-day context body
    // at the default window, the separate window body otherwise. Every
    // sale signal that reads the sell world reads this one.
    let window_is_context = window == Window::D7;
    let sell_window_requested = sell_window_sale_stats.is_some() || sell_window_stats_error;
    let sell_window_body: Option<Arc<StatsIndex>> = sell_window_sale_stats
        .as_ref()
        .map(|body| Arc::new(stats_index(body)));
    let sell_window_index: Option<Arc<StatsIndex>> = if window_is_context {
        sell_stats_loaded.then(|| sell_stats_index.clone())
    } else {
        sell_window_body.clone()
    };
    let sell_window_error = if window_is_context {
        sell_stats_error
    } else {
        sell_window_stats_error
    };
    // Aliased = the buy body IS the sell world's body at the window.
    let buy_stats_loaded = sale_stats_loaded || (buy_stats_aliased && sell_window_index.is_some());
    let buy_stats_index: Option<Arc<StatsIndex>> = if buy_stats_aliased {
        sell_window_index.clone()
    } else {
        sale_stats_loaded.then(|| Arc::new(stats_index(&sale_stats)))
    };
    // Hand the shared loader the bodies the page fetched on its gate, so
    // the pinned 30-day pair and the shared columns never request them
    // again. Keyed by the loader's own scope string; nothing to supply
    // before a sell world resolves.
    let loader_scope = sell_market.scope.get_untracked();
    if !loader_scope.is_empty() {
        sell_market.supply(
            Window::D7,
            loader_scope.clone(),
            sell_stats_index.clone(),
            sell_stats_error,
        );
        if !window_is_context && sell_window_requested {
            sell_market.supply(
                window,
                loader_scope,
                sell_window_body.clone().unwrap_or_default(),
                sell_window_stats_error,
            );
        }
    }
    let all_recipes: Arc<Vec<&'static Recipe>> = Arc::new(recipes.values().collect());

    // Where revenue is priced. Resolved once, from the scope the PAGE
    // gated and handed down — never from a `get_untracked()` read of the
    // query signal. The page passes this prop from inside the Suspense
    // closure, so a scope change rebuilds the table and re-runs this;
    // `the_sell_scope_is_counted_and_cleared_like_the_other_market_params`
    // pins both halves of that (the prop read inside the closure, and no
    // untracked read anywhere), because it is otherwise an accidental
    // invariant.
    let sell_scope_value = sell_scope.map(SellScope::scope).unwrap_or(Scope::World);
    let scope_is_wider = sell_scope_value != Scope::World;
    let scope_prices = sell_scope_bodies
        .as_ref()
        .and_then(|b| b.listings.clone())
        .map(|l| Arc::new(CheapestListingsMap::from(l)));
    let scope_stats_index: Option<Arc<StatsIndex>> = sell_scope_bodies
        .as_ref()
        .and_then(|b| b.stats.as_ref())
        .map(|s| Arc::new(stats_index(s)));
    let listing_stats_match = revenue_listings_source(
        sell_scope_value,
        sell_scope_is_buy_scope,
        scope_prices.is_some(),
    ) == revenue_stats_source(
        sell_scope_value,
        sell_scope_is_buy_scope,
        scope_stats_index.is_some(),
    );
    let revenue_prices: Option<Arc<CheapestListingsMap>> = match revenue_listings_source(
        sell_scope_value,
        sell_scope_is_buy_scope,
        scope_prices.is_some(),
    ) {
        RevenueSource::SellWorld => sell_world_prices.clone(),
        RevenueSource::BuyScope => Some(prices.clone()),
        RevenueSource::Scope => scope_prices,
        RevenueSource::Missing => None,
    };
    // `revenue_stats_loaded` is what `effective()` downgrades on, so it
    // must say "the body REVENUE reads arrived", never "the sell world's
    // did". `sell_stats_loaded` keeps its own meaning for `hop_signal`.
    //
    // The `Missing` arm's `false` is NOT only "the fetch failed": it is
    // also the ordinary `?sell-scope=datacenter` page under a listing
    // revenue signal with no `rev-sale-*` column, where no statistics body
    // was ever *requested*. So `revenue_stats_loaded` reads false on a
    // perfectly healthy page, and what makes that safe lives in
    // `needed.rs`, not here: `wants_sell_stats` is exactly the condition
    // under which a sale revenue signal can reach this table, so in this
    // state the signal is provably a listing and `effective()` — which
    // only ever downgrades a *sale* signal — has nothing to downgrade.
    // All three consumers compare `effective()` outputs; one that rendered
    // the boolean directly would light a fallback that never happened.
    let (revenue_stats_index, revenue_stats_loaded): (Option<Arc<StatsIndex>>, bool) =
        match revenue_stats_source(
            sell_scope_value,
            sell_scope_is_buy_scope,
            scope_stats_index.is_some(),
        ) {
            RevenueSource::SellWorld => (sell_window_index.clone(), sell_window_index.is_some()),
            RevenueSource::BuyScope => (buy_stats_index.clone(), buy_stats_loaded),
            RevenueSource::Scope => (scope_stats_index, true),
            RevenueSource::Missing => (None, false),
        };
    let stats_failed = StatFailures {
        buy: buy_stats_error || (buy_stats_aliased && sell_window_error),
        sell: sell_stats_error,
        revenue: if sell_scope_value == Scope::World {
            sell_window_error
        } else if revenue_stats_loaded {
            false
        } else if sell_scope_is_buy_scope {
            buy_stats_error || (buy_stats_aliased && sell_window_error)
        } else {
            sell_scope_bodies
                .as_ref()
                .is_some_and(|body| body.stats_failed)
        },
    };

    // The table is the only place that knows how each stats body actually
    // resolved; publish the loaded pair once so the page's strip and info
    // panel derive the fallback from the same two booleans the rows did.
    // The second half is the REVENUE side's body, not the sell world's —
    // `effective()`'s second argument — or a failed sell-scope fetch would
    // leave the strip's dot dark while the headers say the signal fell
    // back. It sits here, below the resolution, for that one reason.
    Effect::new(move |_| stats_loaded.set((buy_stats_loaded, revenue_stats_loaded)));

    let formula = Memo::new(move |_| {
        // Through the SAME function the page and the pricing harness use.
        // The page's `formula_page` answers fetch keys; THIS one prices
        // every row, and a scope seated only on the first is a column of
        // dashes that no unit test can see (Phase E2's median tell).
        seat_sell_scope(
            ProfitFormula::recipe_from_query(cost_basis(), revenue_metric(), buy_scope()),
            sell_scope,
        )
        .effective(buy_stats_loaded, revenue_stats_loaded)
    });

    // Header marks come from the *effective* formula above, never from the
    // raw selection: a header must not name a signal the numbers fell back
    // from.
    // A `Memo`, not a derived signal: the grid reads this once per formula
    // cell per row, and a derived signal would rebuild the label map (and
    // re-render every row on any unrelated query change) each time.
    let marks = Memo::new(move |_| {
        Some({
            let f = formula.get();
            let m = f.marks(revenue_place.get(), buy_place.get());
            mark_labels(
                &m,
                &short_signal(i18n, m.cost, window),
                &short_signal(i18n, m.revenue, window),
                t_string!(i18n, recipe_analyzer_profit_sub),
            )
        })
    });

    let header_extras = Memo::new(move |_| {
        let mut by_kind = HashMap::new();
        let f = formula.get();
        let selected_cost = cost_basis().unwrap_or_default();
        let selected_revenue = revenue_metric().unwrap_or_default();
        let sell_now = sell_place.get();
        let revenue_now = revenue_place.get();
        // `Some` only when a wider scope really moved the revenue side, on
        // the live sentence's own gate rather than on a name comparison.
        // The one column it reaches — Profit/day — blends the two markets
        // and says so.
        let scoped_now = scope_is_wider.then(|| revenue_now.clone());
        for col in RECIPE_COLUMNS.iter() {
            let extra = match col.spec.kind {
                ColumnKind::SalesPerDay7 | ColumnKind::AvgPrice => HeaderExtra {
                    title: t_string!(
                        i18n,
                        recipe_analyzer_native_history,
                        world = sell_now.clone()
                    )
                    .to_string(),
                    line2: Some(HeaderLine2 {
                        sub_label: if filter_outliers().unwrap_or(false) {
                            format!(
                                "{} · {}",
                                t_string!(i18n, analyzer_recent_sample_suffix),
                                sell_now
                            )
                        } else {
                            window_and_place(Window::D7, &sell_now)
                        },
                        pill: None,
                    }),
                    header_class: Some(HEAD_MD_2),
                },
                ColumnKind::RevSignal(s) => HeaderExtra {
                    title: format!(
                        "{} {}",
                        signal_help(i18n, s, window),
                        t_string!(i18n, market_cheapest_quality),
                    ),
                    line2: Some(HeaderLine2 {
                        sub_label: if s == f.revenue_signal() {
                            t_string!(i18n, analyzer_equals_price_slot).to_string()
                        } else {
                            format!("{} · {}", short_signal(i18n, s, window), revenue_now)
                        },
                        pill: Some(HeaderPill {
                            aria: t_string!(
                                i18n,
                                analyzer_use_as_revenue_aria,
                                signal = signal_label(i18n, s, window)
                            )
                            .to_string(),
                            pressed: s == selected_revenue,
                        }),
                    }),
                    header_class: None,
                },
                ColumnKind::CostSignal(s) => HeaderExtra {
                    title: signal_help(i18n, s, window),
                    line2: Some(HeaderLine2 {
                        sub_label: if s == f.cost_signal() {
                            t_string!(i18n, analyzer_equals_cost_slot).to_string()
                        } else {
                            format!("{} · {}", short_signal(i18n, s, window), buy_place.get())
                        },
                        pill: Some(HeaderPill {
                            aria: t_string!(
                                i18n,
                                analyzer_use_as_cost_aria,
                                signal = signal_label(i18n, s, window)
                            )
                            .to_string(),
                            pressed: s == selected_cost,
                        }),
                    }),
                    header_class: None,
                },
                // The gil pair: the window and the place the figure comes
                // from on line 2, like the sale-signal columns beside them,
                // and a tooltip that says which quality / which lines.
                ColumnKind::RevGil => HeaderExtra {
                    title: t_string!(i18n, recipe_analyzer_tooltip_rev_gil).to_string(),
                    line2: Some(HeaderLine2 {
                        sub_label: window_and_place(window, &revenue_now),
                        pill: None,
                    }),
                    header_class: None,
                },
                ColumnKind::CostGil => HeaderExtra {
                    title: t_string!(i18n, recipe_analyzer_tooltip_cost_gil).to_string(),
                    line2: Some(HeaderLine2 {
                        sub_label: window_and_place(window, &buy_place.get()),
                        pill: None,
                    }),
                    header_class: None,
                },
                ColumnKind::HopGain => HeaderExtra {
                    title: t_string!(i18n, analyzer_hop_gain_help).to_string(),
                    line2: None,
                    header_class: None,
                },
                ColumnKind::HopWorlds => HeaderExtra {
                    title: t_string!(i18n, analyzer_hop_worlds_help).to_string(),
                    line2: None,
                    header_class: None,
                },
                // The sign convention — "negative means the wider market
                // prices lower, and under the cheapest listing it never
                // goes above zero" — exists only in this string, and the
                // catch-all below would drop the column's tooltip
                // entirely. No second line: `HEAD_28_MD` is a one-line
                // class, and the place a `7d · ‹place›` sub-label would
                // name is exactly the thing this column compares two of.
                ColumnKind::ScopeVsHome => HeaderExtra {
                    title: t_string!(i18n, analyzer_scope_vs_home_help).to_string(),
                    line2: None,
                    header_class: None,
                },
                kind => match market_extra(i18n, kind, &sell_now, scoped_now.as_deref()) {
                    Some(extra) => extra,
                    None => continue,
                },
            };
            by_kind.insert(col.spec.kind, extra);
        }
        HeaderExtras { by_kind }
    });

    // The pricing pass. Rebuilt only when a pricing input changes — a
    // header click or a threshold edit re-runs `filter_and_sort` alone,
    // unless the new sort target adds a signal to `needs`.
    let on_hand_map = use_context::<OnHandMap>();
    let world_names_for_pricing = world_names.clone();
    let priced: Memo<Arc<Vec<Arc<RecipeProfitData>>>> = {
        let prices = prices.clone();
        let sell_world_prices = sell_world_prices.clone();
        let sell_stats_index = sell_stats_index.clone();
        let sell_window_index = sell_window_index.clone();
        let buy_stats_index = buy_stats_index.clone();
        // Resolved above, once per payload. The closure is `move`, so the
        // two revenue handles need their own clones here exactly as the
        // four above do.
        let revenue_prices = revenue_prices.clone();
        let revenue_stats_index = revenue_stats_index.clone();
        let all_recipes = all_recipes.clone();
        Memo::new(move |_| {
            let raw_sales: HashMap<i32, Vec<&SaleData>> = recent_sales
                .as_ref()
                .map(|sales| {
                    let mut map: HashMap<i32, Vec<&SaleData>> = HashMap::new();
                    for sale in &sales.sales {
                        map.entry(sale.item_id).or_default().push(sale);
                    }
                    map
                })
                .unwrap_or_default();
            let levels = crafter_levels.get().unwrap_or_default();
            let job = job_filter();
            let on_hand = use_on_hand_enabled()
                .then(|| on_hand_map.map(|m| m.0.get_untracked()).unwrap_or_default());
            let recipes_by_output = recipes_by_output();
            let needs = needs.get();
            let dc_of = |id: i32| world_names_for_pricing.get(&id).map(|(_, dc)| dc.as_str());
            let inp = PriceInputs {
                listing_stats_match,
                stats_failed,
                recipes: &all_recipes,
                recipe_level_tables,
                recipes_by_output: &recipes_by_output,
                buy_listings: &prices,
                sell_listings: sell_world_prices.as_deref(),
                buy_stats: buy_stats_index.as_deref(),
                sell_stats: &sell_stats_index,
                sell_window_stats: sell_window_index.as_deref(),
                // The resolved revenue side. At the default sell scope both
                // resolve to `RevenueSource::SellWorld`, i.e. exactly
                // `sell_world_prices` and `Some(&sell_stats_index)` — the
                // values spelled out here before this task, so no
                // pre-Phase-F URL moves.
                revenue_listings: revenue_prices.as_deref(),
                revenue_stats: revenue_stats_index.as_deref(),
                raw_sales: &raw_sales,
                formula: formula(),
                levels: &levels,
                job_filter: job.as_deref(),
                use_subcrafts: use_subcrafts().unwrap_or(false),
                require_hq: require_hq().unwrap_or(false),
                filter_outliers: filter_outliers().unwrap_or(false),
                sold_only: sold_only().unwrap_or(false),
                last_sold_within_secs: last_sold_within_secs(last_sold_within().as_deref()),
                now_unix: hour_now_unix(),
                shards: if exclude_shards_enabled() {
                    ShardsMode::ExcludeShards
                } else {
                    ShardsMode::IncludeMarket
                },
                on_hand: on_hand.as_ref(),
                needs: &needs,
                home_world_id: home_world_id.get(),
                dc_of: &dc_of,
            };
            #[cfg(all(debug_assertions, feature = "hydrate"))]
            let t0 = js_sys::Date::now();
            let (rows, cost_runs) = price_rows(&inp);
            #[cfg(all(debug_assertions, feature = "hydrate"))]
            leptos::logging::log!(
                "price_rows: {} recipes priced in {:.1} ms ({} compute_cost calls, hop {})",
                rows.len(),
                js_sys::Date::now() - t0,
                cost_runs,
                inp.needs.hop
            );
            #[cfg(not(all(debug_assertions, feature = "hydrate")))]
            let _ = cost_runs;
            Arc::new(rows.into_iter().map(Arc::new).collect())
        })
    };

    // Sorted, in header order; the grid applies the row filters. The
    // 30-day slot is read here so a body landing re-sorts a 30-day sort.
    let table_query = use_query_map_or_default();
    let computed_data = Memo::new(move |_| {
        let mode = sort_mode().unwrap_or_else(SortMode::fallback);
        let dir = sort_dir().unwrap_or_else(|| mode.default_dir());
        let stats_30 = sell_market.stats(Window::D30);
        let hide_suspicious = hide_suspicious().unwrap_or(false);
        let rows = priced()
            .iter()
            .filter(|row| listing_visible(row.listing_assessment, hide_suspicious))
            .cloned()
            .collect::<Vec<_>>();
        if table_query.with(|query| grid_owns_settled_recipe_sort(query.get("sort").as_deref())) {
            rows.into_iter().enumerate().collect()
        } else {
            sort_recipes(&rows, mode, dir, stats_30.as_deref())
        }
    });

    // Publish the sorted rows for the page's lazy fetch — the hook reads
    // this mirror, so an empty mirror is no request at all. The clone is
    // one `Arc` per row and only happens while a lazy column is on.
    let wants_lazy = Memo::new(move |_| query_cols.with(spark_rows_wanted));

    // The grid's filtered count, not the sorted rows: the row filters live
    // in the grid now. The grid registers that count when it is
    // constructed, which is why its view is built before this memo is
    // first read (below).
    let empty_state = Memo::new(move |_| {
        empty_reason(
            filters.row_count() == 0,
            &crafter_levels.get().unwrap_or_default(),
            job_filter().as_deref(),
        )
    });

    let location = crate::components::app_link::use_location_or_default();
    #[cfg(feature = "hydrate")]
    let clear_nav = use_navigate();
    // Clear all through the registry: every row filter goes, the bases,
    // scopes and window stay, exactly as the toolbar's own button does.
    let clear_filters = Callback::new(move |()| {
        let _next = filters.clear_all(&location.query.get_untracked());
        #[cfg(feature = "hydrate")]
        clear_nav(
            &format!(
                "{}{}{}",
                location.pathname.get_untracked(),
                _next.to_query_string(),
                location.hash.get_untracked()
            ),
            NavigateOptions {
                replace: true,
                scroll: false,
                ..Default::default()
            },
        );
    });
    let clear_job_filter = Callback::new(move |()| set_job_filter(None));

    // Native presentation metadata feeds the grid definitions once. The
    // toolbar reads the completed registry, including every shared market
    // column, and uses the same visibility commands as the header menus.
    // Do not read the registry here: that would cycle back into its definitions.
    let native_picker = Signal::derive(move || {
        let f = formula.get();
        grouped_picker_options(
            &RECIPE_COLUMNS,
            i18n,
            &PickerContext {
                // The Revenue group's heading names where the revenue
                // signals are read, so it follows the sell scope.
                sell_place: revenue_place.get(),
                buy_place: buy_place.get(),
                revenue: f.revenue_signal(),
                cost: f.cost_signal(),
                capped: needs.get().capped,
                // Hints Scope vs home before it is ticked: at the
                // default scope the column is dashes end to end.
                sell_scope_is_world: sell_scope.map(SellScope::scope).unwrap_or(Scope::World)
                    == Scope::World,
            },
        )
    });

    // The cells the grid hands back to the page: they need context the row
    // does not carry (item names and icons, the world link, the on-hand
    // list button). Every branch is the old cell's markup verbatim, keyed
    // by the column's kind.
    let world_names_for_measure = world_names.clone();
    let world_names_for_query = world_names.clone();
    let world_names_for_cells = world_names.clone();
    let custom: CustomCell<RecipeRow> = Arc::new(move |data, kind, class| {
        let data = data.clone();
        let item_id = ItemId(data.recipe.item_result);
        match kind {
            ColumnKind::Item => {
                let item = items
                    .get(&item_id)
                    .map(|i| i.name.as_str())
                    .unwrap_or("Unknown");
                let item_level = items.get(&item_id).map(|i| i.level_item).unwrap_or(0);
                let job_abbrev = craft_type_acronym(data.recipe.craft_type);
                let unverified = data.listing_assessment == ListingAssessment::Unverified;
                let item_name = item.to_string();
                view! {
                    <div class="flex flex-col w-full min-w-0 gap-1">
                        <div class="flex flex-row items-center gap-1 w-full min-w-0">
                         <a
                            class="flex flex-row items-center gap-2 hover:text-brand-300 transition-colors truncate overflow-x-clip min-w-0"
                            href=crate::routes::recipe_view::recipe_href(data.recipe.key_id.0, Some(&world()), &recipe_query.get())
                        >
                            <div class="shrink-0">
                                <ItemIcon item_id=item_id.0 icon_size=IconSize::Small />
                            </div>
                            <div class="flex flex-col min-w-0">
                                <span class="truncate" title=item>{item}</span>
                                <span class="text-xs text-[color:var(--color-text-muted)]">
                                    {t_string!(i18n, recipe_analyzer_item_level_label, level = data.required_level, ilvl = item_level).to_string()}
                                    " " {job_abbrev}
                                </span>
                                {unverified.then(|| view! {
                                    <span class="text-[10px] leading-3 text-amber-300" data-listing-evidence="unverified"
                                        title=t_string!(i18n, analyzer_listing_unverified_help).to_string()>
                                        {t!(i18n, analyzer_listing_unverified_label)}
                                    </span>
                                })}
                            </div>
                        </a>
                        <ItemActions item_id=item_id.0 item_name=item hq=data.stat_hq />
                        </div>
                        <div class="flex items-center gap-2 pl-8">
                            <AddRecipeToList recipe=data.recipe initial_hq=require_hq.get_untracked().unwrap_or(false) show_label=true />
                            <BreakdownToggle selected=breakdown_selected recipe_id=data.recipe.key_id.0 item_name=item_name />
                        </div>
                    </div>
                }
                .into_any()
            }
            // The ledger's `=` result term. The class is the grid's, so a
            // marked cell tracks its header's width; the readout spells
            // the row's own arithmetic out in a `title`.
            ColumnKind::Profit => {
                let readout = {
                    let data = data.clone();
                    move || {
                        Some(match data.line {
                            Some(line) => t_string!(
                                i18n,
                                recipe_analyzer_profit_readout,
                                price = line.revenue.separate_with_commas(),
                                tax = line.tax.separate_with_commas(),
                                cost = line.cost.separate_with_commas(),
                                profit = line.profit.separate_with_commas()
                            )
                            .to_string(),
                            None => t_string!(i18n, analyzer_price_no_sales_title).to_string(),
                        })
                    }
                };
                let profit = data.profit();
                view! {
                    <div  class=class title=readout>
                        <GilOrDash amount=profit />
                    </div>
                }
                .into_any()
            }
            ColumnKind::CostSlot => {
                let yield_note = {
                    let data_for_yield = data.clone();
                    (data.recipe.amount_result > 1).then(|| view! {
                        <div class="text-xs text-[color:var(--color-text-muted)]">
                            {t!(i18n, recipe_analyzer_yield_note, n = move || data_for_yield.recipe.amount_result)}
                        </div>
                    })
                };
                let sub_badge = {
                    let has_sub_crafts = !data.breakdown.sub_crafts.is_empty();
                    let sub_crafts = data.breakdown.sub_crafts.clone();
                    view! {
                        <Show when=move || has_sub_crafts>
                            {
                                let sub_crafts_for_text = sub_crafts.clone();
                                let count = sub_crafts.len();
                                view! {
                                    <Tooltip
                                        tooltip_text={
                                            let sub_crafts_details: Vec<(String, i32, i32)> = sub_crafts_for_text.iter().map(|sub| {
                                                let name = items.get(&sub.item_id).map(|i| i.name.to_string()).unwrap_or("Unknown".to_string());
                                                (name, sub.amount, sub.unit_cost)
                                            }).collect();
                                            Signal::derive(move || {
                                                let mut tooltip = t_string!(i18n, recipe_analyzer_subcraft_header).to_string();
                                                for (name, amount, cost) in &sub_crafts_details {
                                                    tooltip.push_str(
                                                        &t_string!(i18n, recipe_analyzer_subcraft_row, count = *amount, name = name.clone(), gil = *cost).to_string(),
                                                    );
                                                }
                                                tooltip
                                            })
                                        }
                                    >
                                        <div class="text-xs text-brand-300 flex items-center justify-end gap-1 cursor-help">
                                            <Icon icon=i::FaHammerSolid width="0.8em" height="0.8em" />
                                            <span>{count} " " {t!(i18n, recipe_analyzer_sub_suffix)}</span>
                                        </div>
                                    </Tooltip>
                                }
                            }
                        </Show>
                    }
                };
                if data.unpriced > 0 {
                    let n = data.unpriced;
                    view! {
                        <div  class=class>
                            <Gil amount=data.cost />
                            {yield_note}
                            {sub_badge}
                            <div
                                class="text-[10px] leading-3 text-amber-300 cursor-help"
                                title=t_string!(i18n, analyzer_cost_unpriced_title, n = n).to_string()
                            >
                                {t_string!(i18n, analyzer_cost_unpriced, n = n).to_string()}
                            </div>
                        </div>
                    }
                    .into_any()
                } else {
                    view! {
                        <div  class=class>
                            <Gil amount=data.cost />
                            {yield_note}
                            {sub_badge}
                        </div>
                    }
                    .into_any()
                }
            }
            ColumnKind::SalesPerDay7 => {
                // Window length, approximated back out of the sample count
                // and the per-day rate.
                let sales_tooltip = t_string!(
                    i18n,
                    recipe_analyzer_sales_tooltip,
                    count = data.total_sales,
                    days = format!(
                        "{:.1}",
                        data.total_sales as f32 / data.daily_sales.max(0.001)
                    )
                )
                .to_string();
                let per_day = t_string!(
                    i18n,
                    recipe_analyzer_sales_per_day,
                    sales = format!("{:.1}", data.daily_sales)
                )
                .to_string();
                view! {
                    <div  class=format!("{class} text-right")>
                        <span class="text-xs text-[color:var(--color-text-muted)]" title=sales_tooltip>
                            {per_day}
                        </span>
                    </div>
                }
                .into_any()
            }
            // (world, datacenter) names of the cheapest listing; `None` for
            // the stat-overlay placeholder world 0.
            ColumnKind::ListingWorld => {
                let listing_location = world_names_for_cells.get(&data.cheapest_world_id).cloned();
                match listing_location {
                    Some((world, _)) => {
                        let tooltip = t_string!(i18n, analyzer_only_show_world)
                            .to_string()
                            .replace("%world%", &world);
                        let value = Signal::derive({
                            let world = world.clone();
                            move || world.clone()
                        });
                        view! {
                            <div  class=format!("{class} items-center")>
                                <Tooltip tooltip_text=Signal::derive(move || tooltip.clone())>
                                    <QueryButton
                                        key=FILTER_LISTING_WORLD
                                        value=value
                                        class="!text-brand-300 hover:text-brand-200 truncate"
                                        active_classes="!text-neutral-300 hover:text-neutral-200 truncate"
                                        remove_queries=&[FILTER_LISTING_DC]
                                    >
                                        {move || value.get()}
                                    </QueryButton>
                                </Tooltip>
                            </div>
                        }.into_any()
                    }
                    None => view! {
                        <div  class=format!("{class} items-center text-[color:var(--color-text-muted)]")>"—"</div>
                    }.into_any(),
                }
            }
            ColumnKind::ListingDc => {
                let listing_location = world_names_for_cells.get(&data.cheapest_world_id).cloned();
                match listing_location {
                    Some((_, dc)) => {
                        let tooltip = t_string!(i18n, analyzer_only_show_world)
                            .to_string()
                            .replace("%world%", &dc);
                        let value = Signal::derive({
                            let dc = dc.clone();
                            move || dc.clone()
                        });
                        view! {
                            <div  class=format!("{class} items-center")>
                                <Tooltip tooltip_text=Signal::derive(move || tooltip.clone())>
                                    <QueryButton
                                        key=FILTER_LISTING_DC
                                        value=value
                                        class="!text-brand-300 hover:text-brand-200 truncate"
                                        active_classes="!text-neutral-300 hover:text-neutral-200 truncate"
                                        remove_queries=&[FILTER_LISTING_WORLD]
                                    >
                                        {move || value.get()}
                                    </QueryButton>
                                </Tooltip>
                            </div>
                        }.into_any()
                    }
                    None => view! {
                        <div  class=format!("{class} items-center text-[color:var(--color-text-muted)]")>"—"</div>
                    }.into_any(),
                }
            }
            ColumnKind::HopWorlds => {
                let (count, tooltip) = match &data.worlds {
                    Some(w) => {
                        let entries: Vec<WorldLine> = w
                            .worlds
                            .iter()
                            .map(|(id, n)| (*id, world_names_for_cells.get(id).cloned(), *n))
                            .collect();
                        (Some(w.worlds.len()), worlds_tooltip(i18n, &entries, w.dcs))
                    }
                    None => (None, t_string!(i18n, analyzer_hop_worlds_note).to_string()),
                };
                let text = count
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "—".to_string());
                let muted = if count.is_some() {
                    ""
                } else {
                    "text-[color:var(--color-text-muted)]"
                };
                // `Tooltip`'s children are an `Fn` closure: clone, never move.
                view! {
                    <div  class=class>
                        <Tooltip tooltip_text=Signal::derive(move || tooltip.clone())>
                            <span class=muted>{text.clone()}</span>
                        </Tooltip>
                    </div>
                }
                .into_any()
            }
            other => unreachable!("no custom cell for column {other:?}"),
        }
    });

    // A memo, not `Signal::derive`: every cell render and both auto-fit
    // measurements per cell read this, and a derive re-ran `Utc::now()` (a
    // JS call) and the `needs` read on each of those tens of thousands of
    // reads per pass. The minute tick keeps the "last sold … ago" labels
    // moving now that the value is cached.
    let UseIntervalReturn {
        counter: minute_tick,
        ..
    } = use_interval(60_000);
    // Everything about a cell's rendered text *except* the clock. The auto-fit
    // pass keys off this rather than off `cell_ctx`, because
    // `recipe_measure_version` tracks whatever it is handed: feeding it the
    // ticking context would schedule a full re-measure of every row of every
    // auto-fit column once a minute, forever — the same pass this change set
    // out to make rarer. A "3h ago" label changing width is not worth one.
    let fit_ctx: Signal<CellCtx> = Memo::new(move |_| CellCtx {
        now_unix: 0,
        // `with`, not `get`: `get` would clone both sets each time.
        capped_cost: needs.with(|n| capped_flags(&n.capped)),
        // Copy handles: reading them costs nothing until a lazy cell
        // actually looks inside, inside the row's own closure. Handed over
        // unconditionally — on the server too — so both sides agree what a
        // lazy cell's "no data yet" looks like.
        sparklines: Some(market.sparklines),
        stats_30: Some(market.stats_30),
        stats_30_unavailable: Some(market.stats_30_unavailable),
    })
    .into();
    // A memo, not `Signal::derive`: every cell render and both auto-fit
    // measurements per cell read this, and a derive re-ran `Utc::now()` (a JS
    // call) on each of those tens of thousands of reads per pass. The minute
    // tick keeps the "last sold … ago" labels moving now that it is cached.
    let cell_ctx: Signal<CellCtx> = Memo::new(move |_| {
        minute_tick.track();
        CellCtx {
            now_unix: chrono::Utc::now().timestamp(),
            ..fit_ctx.get()
        }
    })
    .into();
    let measure_version = recipe_measure_version(market, fit_ctx, header_extras, marks);

    // Hoisted out of the `view!` below so both arms of the one child that
    // renders it can move it; its condition and its text are exactly what
    // they were.
    let stats_line = (buy_stats_error || sell_stats_error).then(|| {
        view! {
            <div class="text-amber-400 text-sm">
                {t!(i18n, recipe_analyzer_sale_stats_unavailable)}
            </div>
        }
    });

    // Built outside `ControlBar`'s `actions` closure: that closure runs
    // in a render effect and `t_string!` is tracked, so resolving the
    // labels there would rebuild the whole slot on a language switch.
    let presets = Signal::derive(move || recipe_analyzer_presets(i18n.get_locale()));
    // Resolve the reactive provider once, then borrow it during O(n log n)
    // domain comparisons rather than cloning the scope and Arc each time.
    let comparison_stats = Memo::new(move |_| sell_market.stats(Window::D30));

    // Built before the page's view so the grid registers its filtered row
    // count with the registry before the toolbar's summary and the empty
    // state read it — on the server as well as the client.
    let grid = view! {
             <div>
                <AnalyzerGrid
                    show_saved_views=false
                    columns=&RECIPE_COLUMNS
                    market=sell_market
                    // The output item where it sells, at the quality the
                    // row priced: what every shared `market-*` column reads.
                    subject=Arc::new(move |data: &RecipeRow| {
                        let mut subject = recipe_market_subject(data, sell_world_prices.as_deref());
                        subject.label = items.get(&ItemId(data.recipe.item_result)).map(|i| i.name.to_string()).unwrap_or_default();
                        subject
                    })
                    rows=computed_data
                    visible_cols=visible_cols
                    sort_mode=sort_mode
                    sort_dir=sort_dir
                    ctx=cell_ctx
                    measure_version=measure_version
                    custom=custom
                    custom_compare=Arc::new(move |a, b, mode, dir| {
                        if matches!(mode, SortMode::Volume30 | SortMode::Vwap30) {
                            // Provider-backed metric extraction and computed_data
                            // already track this body once per query evaluation.
                            comparison_stats.with_untracked(|stats| compare_recipe_rows(a, b, mode, dir, stats.as_deref()))
                        } else {
                            compare_recipe_rows(a, b, mode, dir, None)
                        }
                    })
                    custom_value=Arc::new(move |data: &RecipeRow, kind| {
                        match kind {
                            ColumnKind::Item => items.get(&ItemId(data.recipe.item_result))
                                .map(|item| GridValue::Text(item.name.clone()))
                                .unwrap_or(GridValue::Missing),
                            ColumnKind::Profit => profit_query_value(data),
                            ColumnKind::CostSlot => GridValue::Number(f64::from(data.cost)),
                            // A number even at zero: the seeded `min-sales`
                            // floor is a metric filter now and must keep
                            // excluding an output nothing bought.
                            ColumnKind::SalesPerDay7 => if data.stats_failed.sell {
                                GridValue::Unavailable
                            } else {
                                GridValue::Number(f64::from(data.daily_sales))
                            },
                            ColumnKind::ListingWorld => world_names_for_query.get(&data.cheapest_world_id)
                                .map(|(world, _)| GridValue::Text(world.clone()))
                                .unwrap_or(GridValue::Missing),
                            ColumnKind::ListingDc => world_names_for_query.get(&data.cheapest_world_id)
                                .map(|(_, dc)| GridValue::Text(dc.clone()))
                                .unwrap_or(GridValue::Missing),
                            ColumnKind::HopWorlds => data.worlds.as_ref().map(|visits| {
                                let places = visits.worlds.iter()
                                    .filter_map(|(id, _)| world_names_for_query.get(id))
                                    .flat_map(|(world, dc)| [world.clone(), dc.clone()])
                                    .collect::<BTreeSet<_>>();
                                GridValue::Set(places.into_iter().collect())
                            }).unwrap_or(GridValue::Missing),
                            _ => GridValue::Missing,
                        }
                    })
                    on_rows=Callback::new(move |rows| {
                        let rows = if wants_lazy.get() { rows } else { Vec::new() };
                        if market.rows.with_untracked(|previous| previous != &rows) {
                            market.rows.set(rows);
                        }
                    })
                    // Header-menu shortcuts to the calculation controls
                    // the column reads; the row filters come from the
                    // column's own metric.
                    column_filters=Callback::new(move |kind| {
                        let keys: &[&str] = match kind {
                            ColumnKind::Item => &[FILTER_JOB],
                            ColumnKind::CostSlot => &[FILTER_SUBCRAFTS, FILTER_EXCLUDE_SHARDS, FILTER_USE_ON_HAND],
                            ColumnKind::RevenueSlot => &[FILTER_SOLD, FILTER_LAST_SOLD],
                            _ => &[],
                        };
                        let controls = recipe_filter_controls(i18n, window);
                        keys.iter().filter_map(|key| controls.iter().find(|c| c.key == *key).cloned()).collect()
                    })
                    picker=native_picker
                    custom_measure=Arc::new(move |data: &RecipeRow, kind| {
                        match kind {
                            ColumnKind::Item => (items.get(&ItemId(data.recipe.item_result)).map(|i|i.name.as_str()).unwrap_or_default().to_string(),108.0),
                            ColumnKind::Profit => (data.profit().map(|p| p.separate_with_commas()).unwrap_or_default(), 42.0),
                            ColumnKind::CostSlot => (data.cost.separate_with_commas(),42.0),
                            ColumnKind::SalesPerDay7 => (format!("{:.1}",data.daily_sales),40.0),
                            ColumnKind::ListingWorld => (world_names_for_measure.get(&data.cheapest_world_id).map(|(world,_)|world.clone()).unwrap_or_default(),24.0),
                            ColumnKind::ListingDc => (world_names_for_measure.get(&data.cheapest_world_id).map(|(_,dc)|dc.clone()).unwrap_or_default(),24.0),
                            ColumnKind::HopWorlds => (data.worlds.as_ref().map(|w|w.worlds.len().to_string()).unwrap_or_default(),24.0),
                            _ => (String::new(),100.0),
                        }
                    })
                    row_height=RECIPE_ROW_HEIGHT



                    marks=marks
                    extras=header_extras
                    on_pill=on_pill
                    visible_range=market.visible_range
                />
             </div>
    };

    view! {
        <div class="flex flex-col gap-6">
            <ActiveListBanner />
            {match scope_fallback(
                &sell_scope_bodies,
                formula.get_untracked().revenue_signal().sale_stat().is_some(),
            ) {
                None => stats_line.into_any(),
                // A sell-scope body was asked for and did not arrive. Name
                // the market — this line is otherwise indistinguishable
                // from the one above it — and name the RIGHT one: the two
                // arms leave the numbers in two different places, and a
                // banner that describes the other one is worse than none.
                Some(fallback) => view! {
                    {stats_line}
                    <div class="text-amber-400 text-sm">
                        {match fallback {
                            // The cheapest map missed, so `SignalView`'s
                            // `over` layer is empty and revenue fell
                            // through to the buy scope while the strip, the
                            // picker heading and the live sentence all
                            // still name the scope.
                            ScopeFallback::BuyScope => view! {
                                {t!(
                                    i18n,
                                    recipe_analyzer_sell_scope_unavailable,
                                    place = move || revenue_place.get(),
                                )}
                            }
                            .into_any(),
                            // Only the statistics missed: `quality` returns
                            // the scope's OWN listing, so the numbers are
                            // still the market this banner names and it is
                            // the signal that degraded.
                            ScopeFallback::ScopeListings => view! {
                                {t!(
                                    i18n,
                                    recipe_analyzer_sell_scope_stats_unavailable,
                                    place = move || revenue_place.get(),
                                )}
                            }
                            .into_any(),
                            // The mirror image, and the one the first cut of
                            // this banner got wrong: the cheapest map missed
                            // but a sale signal reads the statistics, which
                            // arrived. `quality` applies them without needing
                            // the `over` layer, so the numbers are still this
                            // market's — via its sale history rather than its
                            // listings.
                            ScopeFallback::ScopeStats => view! {
                                {t!(
                                    i18n,
                                    recipe_analyzer_sell_scope_listings_unavailable,
                                    place = move || revenue_place.get(),
                                )}
                            }
                            .into_any(),
                        }}
                    </div>
                }
                .into_any(),
            }}
            <RecipePriceControls terms=strip_terms window=sell_market.window />

            // The toolbar: the registry owns the `+ Filter` menu and the
            // chip row, the grid owns the row count.
            <ControlBar sticky=false
                summary=move || {
                    view! {
                        <span class="text-sm font-semibold text-[color:var(--color-text)] whitespace-nowrap truncate">
                            {move || t!(i18n, recipe_analyzer_result_count, n = move || filters.row_count())}
                        </span>
                    }
                    .into_any()
                }
                actions=move || {
                    view! {
                        <RealtimeStatus status=realtime_status last_update=last_update />
                        <GridSavedViews id="recipe-analyzer-grid" presets=presets />
                    }
                        .into_any()
                }
                empty_label=Signal::derive(move || {
                    t_string!(i18n, recipe_analyzer_no_filters_hint).to_string()
                })
            />

            {move || match empty_state.get() {
                None => ().into_any(),
                Some(EmptyReason::NoLevels) => view! {
                    <ActionableEmptyState
                        title=t_string!(i18n, recipe_analyzer_empty_set_levels_title).to_string()
                        body=t_string!(i18n, recipe_analyzer_empty_set_levels_body).to_string()
                        action_href="/help/recipe-analyzer"
                        action_label=t_string!(i18n, recipe_analyzer_empty_read_help).to_string()
                    />
                }.into_any(),
                Some(EmptyReason::JobLevelZero(job)) => {
                    let job = job_name(i18n, &job);
                    view! {
                        <ActionableEmptyState
                            title=t_string!(i18n, recipe_analyzer_empty_job_level_zero_title, job = job.clone()).to_string()
                            body=t_string!(i18n, recipe_analyzer_empty_job_level_zero_body, job = job).to_string()
                            on_action=clear_job_filter
                            action_label=t_string!(i18n, recipe_analyzer_empty_clear_job_filter).to_string()
                            secondary_action_href="/help/recipe-analyzer"
                            secondary_action_label=t_string!(i18n, recipe_analyzer_empty_read_help).to_string()
                        />
                    }.into_any()
                }
                Some(EmptyReason::FiltersExcludeAll) => view! {
                    <ActionableEmptyState
                        title=t_string!(i18n, recipe_analyzer_empty_filters_title).to_string()
                        body=t_string!(i18n, recipe_analyzer_empty_filters_body).to_string()
                        on_action=clear_filters
                        action_label=t_string!(i18n, recipe_analyzer_empty_clear_filters).to_string()
                        secondary_action_href="/help/recipe-analyzer"
                        secondary_action_label=t_string!(i18n, recipe_analyzer_empty_read_help).to_string()
                    />
                }.into_any(),
            }}

            {grid}
            <RecipeBreakdownDrawer
                selected=breakdown_selected
                rows=computed_data
                shards=Signal::derive(move || if exclude_shards_enabled() {
                    ShardsMode::ExcludeShards
                } else {
                    ShardsMode::IncludeMarket
                })
                require_hq=Signal::derive(move || require_hq().unwrap_or(false))
                revenue_signal=Signal::derive(move || formula.get().revenue_signal())
                revenue_place=revenue_place
                window=window
            />
        </div>
    }
}

#[component]
fn CollapseIcon(collapsed: Signal<bool>) -> impl IntoView {
    view! {
        <Show
            when=collapsed
            fallback=|| view! { <div class="ml-auto"><Icon icon=i::BiChevronDownRegular /></div> }
        >
            <div class="ml-auto"><Icon icon=i::BiChevronUpRegular /></div>
        </Show>
    }
}

#[component]
pub fn RecipeAnalyzer() -> impl IntoView {
    provide_grid_saved_views("recipe-analyzer-grid");
    let i18n = use_i18n();
    // Seeded here rather than in RecipeAnalyzerTable: that lives inside the
    // Suspense closure and remounts whenever its resources change, which would
    // keep undoing a filter the user had cleared.
    seed_analyzer_default_view("recipe-analyzer");
    let breakdown_selected = RwSignal::new(None::<i32>);
    let query = use_query_map_or_default();
    let (selected_world, set_selected_world) = use_analyzer_world("/recipe-analyzer");
    let region = use_region_for_world(move || selected_world.get().map(|world| world.name));
    let datacenter = use_datacenter_for_world(move || selected_world.get().map(|world| world.name));

    let (buy_scope, set_buy_scope) = filter_query_signal::<BuyScope>(FILTER_BUY_SCOPE);
    let (cost_basis, set_cost_basis) = filter_query_signal::<CostBasis>(FILTER_COST_BASIS);
    let (revenue_metric, set_revenue_metric) = filter_query_signal::<RevenueMetric>(FILTER_REVENUE);
    // The sale-price market; the setter strips the default world scope.
    let (sell_scope, set_sell_scope) = filter_query_signal::<SellScope>(FILTER_SELL_SCOPE);
    let (filter_outliers, _) = filter_query_signal::<bool>(FILTER_OUTLIERS);
    // The evidence row filters read the sell place's window body; either
    // being set is what makes the fetch gate request it.
    let (sold_page, _) = filter_query_signal::<bool>(FILTER_SOLD);
    let (hide_suspicious_page, _) = filter_query_signal::<bool>(FILTER_HIDE_SUSPICIOUS);
    let (last_sold_page, _) = filter_query_signal::<String>(FILTER_LAST_SOLD);
    let evidence_wanted = Memo::new(move |_| {
        sold_page.get().unwrap_or(false)
            || hide_suspicious_page.get().unwrap_or(false)
            || last_sold_within_secs(last_sold_page.get().as_deref()).is_some()
    });

    // The one page window (#1328): every sale signal on both sides reads
    // it, its chip sits beside the formula strip, and the column labels
    // read it from context.
    let window = MarketWindow::new(Window::D7, &Window::ALL);
    provide_context(window);
    // The shared filter registry (#1351): the old row-filter keys become
    // aliases of the grid's metric filters, the calculation controls stay
    // URL keys the pricing pass reads. Page level, so an edit in progress
    // survives the table's remounts.
    let filters = register_filters(
        recipe_filter_aliases(),
        Signal::derive(move || recipe_filter_controls(i18n, window.selected.get())),
    );

    // Sub-crafts drive the cost-column cap; read here so the fetch gate
    // (page level) and the pass (table) agree.
    let (use_subcrafts_page, _) = filter_query_signal::<bool>(FILTER_SUBCRAFTS);
    // `(buy, sell)` stats-loaded flags — written by an Effect inside the
    // table, where the resource outcomes are known. `(true, true)` until
    // then, so SSR and the pre-Effect client render name the selected
    // signals rather than flashing a fallback that never happened.
    let stats_loaded = RwSignal::new((true, true));
    // The *selected* formula. `effective()` is applied at each reader:
    // the table marks its headers from its own copy, and the info panel's
    // sentence and the strip's dots apply it below over `stats_loaded`.
    let formula_page = Memo::new(move |_| {
        seat_sell_scope(
            ProfitFormula::recipe_from_query(cost_basis(), revenue_metric(), buy_scope()),
            sell_scope(),
        )
    });

    // The column keys are read here rather than in the table because the
    // table remounts whenever its resources change.
    let (sort_mode, _) = query_signal::<SortMode>("sort");
    let (sort_dir, _) = query_signal::<SortDir>("dir");
    let visible_cols = Memo::new(move |_| {
        query.with(|q| parse_visible_cols(column_query(q), &OPTIONAL_COLUMN_ORDER, &DEFAULT_COLS))
    });
    let query_cols = Memo::new(move |_| {
        query.with(|q| {
            recipe_query_columns(
                visible_cols.get(),
                &resolve_filters(q, &recipe_filter_aliases())
                    .into_keys()
                    .collect(),
                q.get("sort").as_deref(),
            )
        })
    });

    // Hidden filter and sort targets also need their price providers.
    let needs_page: Memo<NeededSignals> = Memo::new(move |_| {
        let f = formula_page.get();
        needed_signals(
            &f,
            &signal_wants(&query_cols.get(), sort_mode.get()),
            use_subcrafts_page().unwrap_or(false),
        )
    });

    // Rewrite pre-market-model query params once on mount, before the
    // signals above are read reactively (see `migrate_legacy_params`).
    {
        let nav = use_navigate();
        Effect::new(move |_| {
            let pairs: Vec<(String, String)> = query.with_untracked(|q| {
                q.clone()
                    .into_iter()
                    .map(|(k, v)| (k.into_owned(), v))
                    .collect()
            });
            if let Some(migrated) = migrate_legacy_params(&pairs) {
                let mut query = leptos_router::params::ParamsMap::new();
                for (key, value) in migrated {
                    query.insert(key, value);
                }
                let location = leptos_router::hooks::use_location();
                nav(
                    &format!(
                        "{}{}{}",
                        location.pathname.get_untracked(),
                        query.to_query_string(),
                        location.hash.get_untracked()
                    ),
                    NavigateOptions {
                        replace: true,
                        scroll: false,
                        ..Default::default()
                    },
                );
            }
        });
    }

    // The name fed to ingredient-pricing fetches: the sell world itself,
    // its datacenter (the default), or the whole region. World scope needs
    // a resolved world; before one exists (first paint without a home-world
    // cookie) fall back to the datacenter, then the region, so the resource
    // always has a fetchable name.
    let buy_scope_name = Memo::new(move |_| match buy_scope().unwrap_or_default() {
        BuyScope::World => selected_world
            .get()
            .map(|w| w.name)
            .or_else(|| datacenter.get())
            .unwrap_or_else(|| region.get()),
        BuyScope::Datacenter => datacenter().unwrap_or_else(|| region.get()),
        BuyScope::Region => region(),
    });

    // Where each side of the ledger is priced, by name. The sell world can
    // legitimately be unresolved on a first paint with no home-world cookie.
    let sell_place = Memo::new(move |_| {
        selected_world
            .get()
            .map(|w| w.name)
            .unwrap_or_else(|| UNRESOLVED_PLACE.to_string())
    });
    // Revenue follows its selected market; sales velocity stays on the sell world.
    let revenue_place = Memo::new(move |_| {
        revenue_place_for(
            sell_scope(),
            &sell_place.get(),
            datacenter().as_deref(),
            &region.get(),
        )
    });
    let buy_place = Memo::new(move |_| buy_scope_name.get());

    let sell_scope_note = Signal::derive(move || {
        sell_scope()
            .filter(|s| s.scope() != Scope::World)
            .filter(|_| formula_page.get().revenue_signal().sale_stat().is_none())
            .map(|_| {
                t_string!(
                    i18n,
                    recipe_analyzer_sell_scope_note,
                    place = revenue_place.get()
                )
                .to_string()
            })
    });

    // The ledger as chips: `[=] Profit / unit  [+] revenue · sell world
    // [−] 5% tax  [−] cost · buy scope`. Every select writes the same URL
    // param its Market-popover twin does, so the two stay in lockstep. Built
    // once and handed to both the inline row and the popover.
    let strip_terms = move || {
        vec![
            StripTerm::fixed(
                TermRole::Result,
                Signal::derive(move || t_string!(i18n, formula_term_profit_per_unit).to_string()),
            ),
            StripTerm {
                role: TermRole::Revenue,
                label: Signal::derive(String::new),
                // The sell PLACE, not the sell world: the header mark
                // beside this chip, the picker's Revenue heading and the
                // live sentence all moved to it in Task 5, and a chip
                // reading `· Gilgamesh` under a mark reading `Aether`
                // describes two markets at once.
                place: Some(revenue_place.into()),
                select: Some(StripSelect {
                    value: Signal::derive(move || revenue_metric().unwrap_or_default().to_string()),
                    options: cost_basis_options(i18n, window.selected.get()),
                    on_change: Callback::new(move |v: String| {
                        let parsed = v.parse::<RevenueMetric>().ok();
                        set_revenue_metric(parsed.filter(|m| *m != RevenueMetric::default()));
                    }),
                    aria: t_string!(i18n, formula_change_revenue_aria).to_string(),
                }),
                place_select: Some(StripSelect {
                    value: Signal::derive(move || sell_scope().unwrap_or_default().to_string()),
                    options: sell_scope_options(i18n),
                    on_change: Callback::new(move |v: String| {
                        let parsed = v.parse::<SellScope>().ok();
                        // `SellScope::default()` is the WORLD, not
                        // `Scope::default()`'s datacenter: stripping the
                        // wrong one here would rewrite every URL.
                        set_sell_scope(parsed.filter(|s| *s != SellScope::default()));
                    }),
                    aria: t_string!(i18n, formula_change_sell_scope_aria).to_string(),
                }),
                // Lit only when *this* term fell back: the effective
                // revenue signal differs from the selected one.
                degraded: Signal::derive(move || {
                    let loaded = stats_loaded.get();
                    let f = formula_page.get();
                    f.revenue_signal() != f.effective(loaded.0, loaded.1).revenue_signal()
                }),
            },
            StripTerm::fixed(
                TermRole::Tax,
                Signal::derive(move || t_string!(i18n, formula_term_tax).to_string()),
            ),
            StripTerm {
                role: TermRole::Cost,
                label: Signal::derive(String::new),
                place: None,
                select: Some(StripSelect {
                    value: Signal::derive(move || cost_basis().unwrap_or_default().to_string()),
                    options: cost_basis_options(i18n, window.selected.get()),
                    on_change: Callback::new(move |v: String| {
                        let parsed = v.parse::<CostBasis>().ok();
                        set_cost_basis(parsed.filter(|b| *b != CostBasis::default()));
                    }),
                    aria: t_string!(i18n, formula_change_cost_aria).to_string(),
                }),
                place_select: Some(StripSelect {
                    value: Signal::derive(move || buy_scope().unwrap_or_default().to_string()),
                    options: buy_scope_options(i18n),
                    on_change: Callback::new(move |v: String| {
                        let parsed = v.parse::<BuyScope>().ok();
                        set_buy_scope(parsed.filter(|s| *s != BuyScope::default()));
                    }),
                    aria: t_string!(i18n, formula_change_scope_aria).to_string(),
                }),
                degraded: Signal::derive(move || {
                    let loaded = stats_loaded.get();
                    let f = formula_page.get();
                    f.cost_signal() != f.effective(loaded.0, loaded.1).cost_signal()
                }),
            },
        ]
    };

    let global_cheapest_listings =
        columnar_resource(buy_scope_name, move |scope_name: String| async move {
            get_cheapest_listings(&scope_name).await
        });

    let buy_scope_is_sell_world = Memo::new(move |_| {
        buy_scope().unwrap_or_default() == BuyScope::World && selected_world.get().is_some()
    });
    let buy_sale_stats_scope = Memo::new(move |_| {
        let formula = ProfitFormula::recipe_from_query(cost_basis(), None, buy_scope());
        let needs = RecipeNeeds {
            window: window.selected.get().days(),
            cost_gil: cost_gil_wanted(&query_cols.get(), sort_mode.get()),
            buy_scope_is_sell_world: buy_scope_is_sell_world.get(),
            cost_signals: needs_page.get().cost,
            // Honest defaults, not placeholders: this key answers the
            // BUY-scope body alone, and `needed_bodies`' sell-scope rules
            // are reached only from `sell_scope_key`, which builds its own
            // `RecipeNeeds` from the page's real gates.
            ..RecipeNeeds::default()
        };
        buy_stats_scope_key(&formula, &needs, buy_scope_name.get())
    });
    let sale_stats = columnar_resource(
        buy_sale_stats_scope,
        move |key: Option<(String, u16)>| async move {
            match key {
                Some((name, days)) => get_sale_stats(&name, days).await.map(Some),
                None => Ok(None),
            }
        },
    );

    // Revenue is always the sell world's price now, so its listings are
    // always needed (the old fetch was gated on the world-min metric).
    let sell_world_name = Memo::new(move |_| selected_world.get().map(|w| w.name));

    // E2's market columns. One set of handles for the page, so a table
    // remount keeps every settled sparkline key and the 30-day body.
    let market = MarketHandles {
        sparklines: RwSignal::new(SparkStore::default()),
        stats_30: RwSignal::new(None),
        stats_30_unavailable: RwSignal::new(false),
        visible_range: RwSignal::new((0, 0)),
        rows: RwSignal::new(Vec::new()),
    };
    use_visible_enrichment(
        market.sparklines,
        market.rows.into(),
        market.visible_range.into(),
        sell_world_name.into(),
        recipe_spark_key,
        fetch_recipe_sparklines,
        RECIPE_ENRICHMENT,
    );

    // The sell world's body at the page window, for the sale signals that
    // read the sell world at a window other than the seven-day one. A
    // formula body: it joins the Suspense gate like the buy scope's.
    let sell_window_source = Memo::new(move |_| {
        let formula = formula_page.get();
        let signals = needs_page.get();
        let needs = RecipeNeeds {
            window: window.selected.get().days(),
            rev_gil: rev_gil_wanted(&query_cols.get(), sort_mode.get()),
            cost_gil: cost_gil_wanted(&query_cols.get(), sort_mode.get()),
            hop: signals.hop,
            scope_vs_home: signals.scope_vs_home,
            buy_scope_is_sell_world: buy_scope_is_sell_world.get(),
            cost_signals: signals.cost,
            rev_signals: signals.rev,
            evidence: evidence_wanted.get(),
            ..RecipeNeeds::default()
        };
        sell_window_key(&formula, &needs, sell_world_name.get().as_deref())
    });
    let sell_window_stats = columnar_resource(
        sell_window_source,
        move |key: Option<(String, u16)>| async move {
            match key {
                Some((name, days)) => Some(get_sale_stats(&name, days).await),
                None => None,
            }
        },
    );

    // The sell world's shared per-window loader (#1331). The seven-day
    // context body and the window body above are fetched on the page's
    // gate and handed over by the table; every other window — the pinned
    // 30-day pair's, a shared `market-*-90` column's — is loaded on demand
    // here, deduplicated and guarded against scope and window races like
    // every other analyzer's.
    let provided = Memo::new(move |_| provided_windows(sell_window_source.get().as_ref()));
    let sell_market = use_market_data_with(
        Signal::derive(move || sell_world_name.get().unwrap_or_default()),
        window,
        provided.into(),
    );
    // The pinned 30-day pair, through `needed_bodies` like every other
    // body: the loader fetches the 30-day slot the first time a 30-day
    // column is visible or the sort target, and keeps it across toggles.
    Effect::new(move |_| {
        let needs = RecipeNeeds {
            stats_30: stats_30_wanted(&query_cols.get(), sort_mode.get()),
            ..RecipeNeeds::default()
        };
        if needed_bodies(&formula_page.get(), &needs)
            .contains(&BodyRole::SellWorldStats(STATS_30_WINDOW_DAYS))
        {
            sell_market.want(Window::D30);
        }
    });
    // The cells read the pair through `CellCtx`'s handles: mirror the slot.
    Effect::new(move |_| {
        market.stats_30.set(sell_market.stats(Window::D30));
        market
            .stats_30_unavailable
            .set(sell_market.stats_failed(Window::D30));
    });

    // The sell scope resolved to the same place the buy side already
    // fetches: its cheapest body holds these rows, and (when a sale cost
    // signal fetched it) its statistics body does too. A raw name equality,
    // guarded on both sides — `"…" == "…"` before a world resolves would
    // claim a body nobody fetched.
    let sell_scope_is_buy_scope = Memo::new(move |_| {
        place_resolved(&revenue_place.get())
            && place_resolved(&buy_scope_name.get())
            && revenue_place.get() == buy_scope_name.get()
    });

    let sell_scope_source = Memo::new(move |_| {
        let formula = formula_page.get();
        let signals = needs_page.get();
        let needs = RecipeNeeds {
            window: window.selected.get().days(),
            rev_gil: rev_gil_wanted(&query_cols.get(), sort_mode.get()),
            cost_gil: cost_gil_wanted(&query_cols.get(), sort_mode.get()),
            sell_scope_is_buy_scope: sell_scope_is_buy_scope.get(),
            // The page's REAL alias gate. `needed_bodies` computes
            // `BuyScopeStats` from this, and the sell side's dedupe only
            // fires when that body is actually in the set — a defaulted
            // `false` here would claim a body nobody fetched and leave
            // every `rev-sale-*` cell permanently "—".
            buy_scope_is_sell_world: buy_scope_is_sell_world.get(),
            cost_signals: signals.cost,
            // `NeededSignals::rev`'s first production reader. Until this
            // line it was written by `needed_signals` and read by nothing
            // that ships, and the dead-code lint could not say so: the
            // derived `Debug`/`PartialEq` count as reads.
            rev_signals: signals.rev,
            evidence: evidence_wanted.get(),
            ..RecipeNeeds::default()
        };
        // The one name. `revenue_place` is what the strip chip, the picker
        // heading and the live sentence say, fallback arm included, so the
        // body fetched, the body deduped against and the body labelled are
        // the same market.
        let place = revenue_place.get();
        sell_scope_key(&formula, &needs, &place)
    });
    let sell_world_listings =
        columnar_resource(sell_world_name, move |world: Option<String>| async move {
            match world {
                Some(world) => get_cheapest_listings(&world).await.map(Some),
                None => Ok(None),
            }
        });

    // The same 7-day rollup supplies velocity, average price, sale-stat
    // revenue metrics, and optional stats columns. It is the analyzer's one
    // default sale-history payload regardless of which columns are visible.
    // Keyed on the world alone: toggling the outlier chip must not re-request
    // this (heavy) body, so its failover raw sales live in here while the
    // on-demand raw sales get their own resource below.
    let sell_history = ArcResource::new(sell_world_name, move |world: Option<String>| async move {
        match world {
            Some(world) => Some(fetch_sell_history(world).await),
            None => None,
        }
    });

    // Raw sale samples are needed only for the opt-in outlier filter. Its own
    // resource, so flipping the chip on fetches exactly this body and
    // flipping it off fetches nothing at all.
    let raw_sales_source = Memo::new(move |_| {
        raw_sales_key(
            sell_world_name.get().as_deref(),
            filter_outliers().unwrap_or(false),
        )
    });
    let raw_sales = columnar_resource(
        raw_sales_source,
        move |key: Option<(String, bool)>| async move {
            match key {
                Some((world, true)) => Some(get_recent_sales_for_world(&world).await),
                _ => None,
            }
        },
    );

    let sell_scope_bodies = ArcResource::new(
        sell_scope_source,
        move |key: Option<(String, bool, bool, u16)>| async move {
            match key {
                Some((name, listings, stats, days)) => {
                    Some(fetch_sell_scope(name, listings, stats, days).await)
                }
                None => None,
            }
        },
    );

    // A header pill writes exactly one param through the filter signal
    // (no scroll-to-top, no history spam); the default is stripped like
    // the visible price controls' setters do.
    let on_pill = Callback::new(move |kind: ColumnKind| match pill_param(kind) {
        Some((TermRole::Cost, s)) => {
            set_cost_basis(Some(s).filter(|s| *s != CostBasis::default()));
        }
        Some((TermRole::Revenue, s)) => {
            set_revenue_metric(Some(s).filter(|s| *s != RevenueMetric::default()));
        }
        _ => {}
    });
    let home_world_id = Memo::new(move |_| selected_world.get().map(|w| w.id).unwrap_or(0));

    let sell_history_for_header = sell_history.clone();
    let raw_sales_for_header = raw_sales.clone();
    let route_params = leptos_router::hooks::use_params_map();
    let canonical_href =
        move || route_params.with(|p| canonical_tool_href("/recipe-analyzer", p.get_str("world")));
    view! {
        <div class="flex flex-col gap-4 h-full">
            <MetaCanonical href=canonical_href />
            <MetaTitle title=move || t_string!(i18n, recipe_analyzer_title).to_string() />
            <MetaDescription text=t_string!(i18n, recipe_analyzer_meta_desc) />

            <div class="flex flex-col gap-4">
                <ToolHeader
                    title=t_string!(i18n, recipe_analyzer).to_string()
                    summary=t_string!(i18n, recipe_analyzer_tool_summary).to_string()
                    context=t_string!(i18n, recipe_analyzer_tool_context).to_string()
                    help_href="/help/recipe-analyzer"
                    help_body=t_string!(i18n, recipe_analyzer_tool_help).to_string()
                    calculation=ToolCalculation::new(
                        t_string!(i18n, recipe_analyzer_calc_title).to_string(),
                        Signal::derive(move || {
                            // The EFFECTIVE formula: a failed stats body
                            // downgrades the signal, and the sentence must
                            // never name a signal the numbers ignore.
                            let loaded = stats_loaded.get();
                            let f = formula_page.get().effective(loaded.0, loaded.1);
                            let label_of = |s: PriceSignal| {
                                cost_basis_options(i18n, window.selected.get())
                                    .into_iter()
                                    .find(|(t, _)| *t == s.to_string())
                                    .map(|(_, l)| l)
                                    .unwrap_or_default()
                            };
                            let scoped = sell_scope()
                                .is_some_and(|s| s.scope() != Scope::World);
                            // The connectives are translated: this is a
                            // template, never a `format!` in Rust.
                            //
                            // Two keys, not one edited key: "on {{sell}}"
                            // is right for a world and wrong for a
                            // datacenter, and rewording the shared string
                            // would move the default page's sentence.
                            if scoped {
                                t_string!(
                                    i18n,
                                    recipe_analyzer_calc_formula_live_scoped,
                                    revenue = label_of(f.revenue_signal()),
                                    sell = revenue_place.get(),
                                    tax = t_string!(i18n, formula_term_tax).to_string(),
                                    cost = label_of(f.cost_signal()),
                                    buy = buy_place.get()
                                )
                                .to_string()
                            } else {
                                t_string!(
                                    i18n,
                                    recipe_analyzer_calc_formula_live,
                                    revenue = label_of(f.revenue_signal()),
                                    sell = revenue_place.get(),
                                    tax = t_string!(i18n, formula_term_tax).to_string(),
                                    cost = label_of(f.cost_signal()),
                                    buy = buy_place.get()
                                )
                                .to_string()
                            }
                        }),
                        Signal::derive(move || {
                            let mut details = t_string!(i18n, recipe_analyzer_calc_details).to_string();
                            details.push(' ');
                            details.push_str(t_string!(i18n, recipe_analyzer_calc_signal_semantics));
                            details
                        }),
                    )
                    assumptions=vec![
                        t_string!(i18n, recipe_analyzer_assumption_crafter_levels).to_string(),
                        t_string!(i18n, recipe_analyzer_assumption_subcraft_recursion).to_string(),
                        t_string!(i18n, recipe_analyzer_assumption_sales_velocity).to_string(),
                    ]
                >
                    <Suspense fallback=InlineStatusSkeleton>
                        {move || {
                            // Either raw-sales fetch failing shows this, exactly
                            // as the one pre-fold `recent_sales` resource did.
                            let on_demand_failed = matches!(
                                raw_sales_for_header.get().flatten(),
                                Some(Err(_))
                            );
                            let failover_failed = sell_history_for_header
                                .get()
                                .flatten()
                                .is_some_and(|h| h.raw_failed);
                            (on_demand_failed || failover_failed)
                                .then(|| view! { <div class="text-negative text-sm">{t!(i18n, error_loading_sales_data)}</div> })
                        }}
                    </Suspense>
                </ToolHeader>
                {
                    let (show_settings, set_show_settings) = signal(false);
                    view! {
                        <div class="panel p-4 rounded-xl bg-brand-900/20 border border-white/10">
                            <button
                                class="flex items-center gap-2 text-brand-300 hover:text-brand-200 transition-colors font-medium w-full"
                                on:click=move |_| set_show_settings.update(|v| *v = !*v)
                            >
                                <Icon icon=i::AiSettingOutlined />
                                {t!(i18n, recipe_analyzer_adjust_levels)}
                                <CollapseIcon collapsed=show_settings.into() />
                            </button>
                            <div class=move || {
                                if show_settings() {
                                    "mt-4 block animate-in fade-in slide-in-from-top-2 duration-200"
                                } else {
                                    "hidden"
                                }
                            }>
                                <CrafterSettings />
                            </div>
                        </div>
                    }
                }
                // Rendered unconditionally: gating on `selected_world.is_some()`
                // hid the only control that can set a world from a visitor who
                // has neither a home-world cookie nor `?world=` in the URL.
                <div class="flex flex-col md:flex-row items-center gap-2">
                    <label class="text-[color:var(--brand-fg)] font-semibold">{t!(i18n, recipe_analyzer_sell_world_label)}</label>
                    <div class="w-full md:w-auto" data-testid="analyzer-world-picker">
                        <WorldOnlyPicker
                            label=Signal::derive(move || t_string!(i18n, recipe_analyzer_sell_world_label).to_string())
                            current_world=selected_world.into()
                            set_current_world=set_selected_world
                        />
                    </div>
                </div>
                <Show when=move || selected_world.get().is_none()>
                    <p role="status" class="text-sm text-[color:var(--status-warning)]">{t!(i18n, a11y_world_scope_notice, scope = move || buy_scope_name.get())}</p>
                </Show>
                {move || {
                    sell_scope_note
                        .get()
                        .map(|note| {
                            view! {
                                <p class="text-xs text-[color:var(--color-text-muted)] max-w-prose">
                                    {note}
                                </p>
                            }
                        })
                }}

                <Suspense fallback=move || view! { <BoxSkeleton /> }>
                    {move || {
                        let listings = global_cheapest_listings.get();
                        let stats = sale_stats.get();
                        let sell_listings = sell_world_listings.get();
                        let history = sell_history.get();
                        let raw = raw_sales.get();
                        // A formula body: the table cannot price a row
                        // without the map revenue comes from, so it joins
                        // the gate rather than filling in late.
                        let scope_bodies = sell_scope_bodies.get();
                        // The sell world at the page window, same reason.
                        let window_stats = sell_window_stats.get();
                        match (listings, stats, sell_listings, history, raw, scope_bodies, window_stats) {
                            (
                                Some(Ok(listings)),
                                Some(stats),
                                Some(sell_listings),
                                Some(history),
                                Some(raw),
                                Some(bodies),
                                Some(window_stats),
                            ) => {
                                // A failed stats fetch is non-fatal: the table
                                // degrades to the listing basis and says so.
                                let (sale_stats, buy_stats_error) = match stats {
                                    Ok(stats) => (stats, false),
                                    Err(_) => (None, true),
                                };
                                // No sell world resolved yet, so nothing was
                                // requested: reads as "no sales anywhere".
                                let history = history.unwrap_or(SellHistory {
                                    stats: None,
                                    raw: None,
                                    stats_failed: false,
                                    raw_failed: false,
                                });
                                // The on-demand body wins; the rollup's
                                // failover body fills in when it was fetched.
                                let recent_sales = raw
                                    .and_then(|r| r.ok())
                                    .or(history.raw);
                                // Not requested (`None`), arrived, or failed.
                                let (sell_window_sale_stats, sell_window_stats_error) =
                                    match window_stats {
                                        None => (None, false),
                                        Some(Ok(body)) => (Some(body), false),
                                        Some(Err(_)) => (None, true),
                                    };
                                view! {
                                    <RecipeAnalyzerTable
                                        global_cheapest_listings=listings
                                        recent_sales=recent_sales
                                        sale_stats=sale_stats
                                        sell_world_sale_stats=history.stats
                                        buy_stats_error=buy_stats_error
                                        sell_stats_error=history.stats_failed
                                        sell_world_listings=sell_listings.ok().flatten()
                                        sell_window_sale_stats=sell_window_sale_stats
                                        sell_window_stats_error=sell_window_stats_error
                                        window=window.selected.get()
                                        sell_market=sell_market
                                        filters=filters
                                        world=Signal::derive(buy_scope_name)
                                        visible_cols=visible_cols
                                        query_cols=query_cols
                                        sort_mode=sort_mode
                                        sort_dir=sort_dir
                                        stats_loaded=stats_loaded
                                        sell_place=sell_place
                                        revenue_place=revenue_place
                                        sell_scope=sell_scope()
                                        buy_place=buy_place
                                        strip_terms=Callback::new(move |()| strip_terms())
                                        needs=needs_page
                                        buy_stats_aliased=buy_scope_is_sell_world.get()
                                        sell_scope_bodies=bodies
                                        sell_scope_is_buy_scope=sell_scope_is_buy_scope.get()
                                        home_world_id=home_world_id
                                        on_pill=on_pill
                                        market=market
                                        breakdown_selected=breakdown_selected
                                    />
                                }.into_any()
                            }
                            (Some(Err(e)), _, _, _, _, _, _) => {
                                // The table — and the Effect that publishes
                                // the pair — is gone; leaving the last
                                // outcome behind would keep stale dots lit.
                                stats_loaded.set((true, true));
                                view! {
                                    <div class="text-negative">
                                        "Error loading listings: " {e.to_string()}
                                    </div>
                                }.into_any()
                            }
                            _ => {
                                view! { <BoxSkeleton /> }.into_any()
                            }
                        }
                    }}
                </Suspense>
            </div>
        </div>
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::components::virtual_grid::columns::ColumnQuery;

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
                    "sort" => assert!(
                        std::str::FromStr::from_str(value)
                            .map(|_: SortMode| ())
                            .is_ok(),
                        "{query}"
                    ),
                    other => assert!(
                        recipe_filter_aliases().iter().any(|a| a.key == other),
                        "{query}"
                    ),
                }
            }
        }
    }

    // Only the tests read these — the window ones, the median tell's sign,
    // which asserts the colour the note renders in rather than only its
    // sign, and `Term`, the ledger slot's discriminant. (`Scope` was here
    // too until Task 3 gave it a production reader on this page; it is
    // imported at module level now.) Imported here rather than at
    // module level: they have no
    // production caller on this page, and `--all-targets` also compiles the
    // lib without `cfg(test)`, where `-D warnings` turns an unused import
    // into a failure.
    use crate::analysis::{DELTA_DEAD_BAND_PCT, signed_delta_class};
    use crate::analyzer_kit::enrichment::{chunk_keys, visible_keys};
    use crate::components::virtual_grid::{GRID_OVERSCAN, row_range};
    use std::collections::BTreeSet;
    use ultros_api_types::cheapest_listings::CheapestListingItem;
    use xiv_gen::ClassJobId;

    /// This module's production half. `include_str!` pulls in the test
    /// module's own source, so a literal needle would satisfy itself;
    /// splitting on the test attribute keeps every search below to the code
    /// that actually ships. Split on two anchors rather than one needle
    /// holding a real newline: a CRLF checkout would make that needle miss.
    fn production_source() -> &'static str {
        const SRC: &str = include_str!("recipe_analyzer.rs");
        let (production, rest) = SRC
            .split_once(&format!("#[cfg({})]", "test"))
            .expect("the production half ends at the test module attribute");
        assert!(
            rest.trim_start().starts_with(&format!("mod {} {{", "test")),
            "the attribute ending the production half must be the test module's"
        );
        production
    }

    /// `production_source()` with all whitespace removed, so a needle
    /// cannot be broken by rustfmt's line wrapping (or by a CRLF
    /// checkout). Assert against this whenever the thing being pinned is a
    /// multi-argument call: rustfmt breaks any call it cannot fit in 100
    /// columns onto one line per argument, and a needle written as one
    /// line then pins text the formatter will never emit — a test that can
    /// only fail.
    fn production_squeezed() -> String {
        production_source()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    }

    /// The registry's keys are the `filter_query_signal` keys the old
    /// toolbar wrote verbatim — a drifted key here silently breaks every
    /// bookmarked filter deep link. The row filters are aliases of the
    /// grid's metric filters on the columns they always measured; the
    /// calculation controls keep their keys and run before pricing.
    #[test]
    fn filter_registry_keys_are_a_stable_url_contract() {
        let aliases: Vec<(&str, &str)> = recipe_filter_aliases()
            .iter()
            .map(|a| (a.key, a.column))
            .collect();
        assert_eq!(
            aliases,
            [
                ("profit", "profit"),
                ("roi", "roi"),
                ("min-sales", "daily-sales"),
                ("listing-world", "listing-world"),
                ("listing-dc", "listing-dc"),
            ]
        );
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let controls = recipe_filter_controls(i18n, Window::D7);
            let keys: Vec<&str> = controls.iter().map(|c| c.key).collect();
            assert_eq!(
                keys,
                [
                    "job",
                    "cost-basis",
                    "revenue",
                    "buy-scope",
                    "sell-scope",
                    "subcrafts",
                    "require-hq",
                    "filter-outliers",
                    "hide-suspicious",
                    "shards-exclude",
                    "on-hand",
                    "sold",
                    "last-sold",
                ]
            );
            // The bases and scopes are view-level calculation choices:
            // visible at their default, kept by Clear all like the window.
            for (key, default) in [
                (FILTER_COST_BASIS, "listing-min"),
                (FILTER_REVENUE, "listing-min"),
                (FILTER_BUY_SCOPE, "datacenter"),
                (FILTER_SELL_SCOPE, "world"),
            ] {
                let control = controls.iter().find(|c| c.key == key).expect(key);
                assert_eq!(control.default_value.as_deref(), Some(default), "{key}");
                assert!(!control.clear_with_filters, "{key} survives Clear all");
                assert!(
                    control.calculation,
                    "{key} belongs only to the formula strip"
                );
                assert!(!control.options.is_empty(), "{key} is a select");
            }
            // The toggles are row-shaping choices and clear with the rest.
            for key in [
                FILTER_SUBCRAFTS,
                FILTER_REQUIRE_HQ,
                FILTER_OUTLIERS,
                FILTER_HIDE_SUSPICIOUS,
                FILTER_EXCLUDE_SHARDS,
                FILTER_USE_ON_HAND,
                FILTER_SOLD,
            ] {
                let control = controls.iter().find(|c| c.key == key).expect(key);
                assert!(control.clear_with_filters, "{key}");
                assert!(control.default_value.is_none(), "{key}");
            }
            // Last sold within is free text (a humantime duration), not a
            // toggle or a select.
            let within = controls
                .iter()
                .find(|c| c.key == FILTER_LAST_SOLD)
                .expect("last-sold");
            assert!(
                !within.numeric && within.options.is_empty(),
                "free text like the flip finder's"
            );
            assert!(within.clear_with_filters);
            // The sale bases are labelled for the window the page selected.
            let basis = controls
                .iter()
                .find(|c| c.key == FILTER_COST_BASIS)
                .unwrap();
            assert!(basis.options.iter().any(|(_, l)| l == "Sale median (7d)"));
            let thirty = recipe_filter_controls(i18n, Window::D30);
            let basis = thirty.iter().find(|c| c.key == FILTER_REVENUE).unwrap();
            assert!(basis.options.iter().any(|(_, l)| l == "Sale median (30d)"));
        });
        assert_eq!(
            [
                FILTER_PROFIT,
                FILTER_ROI,
                FILTER_MIN_SALES,
                FILTER_JOB,
                FILTER_SUBCRAFTS,
                FILTER_REQUIRE_HQ,
                FILTER_OUTLIERS,
                FILTER_EXCLUDE_SHARDS,
                FILTER_USE_ON_HAND,
                FILTER_SOLD,
                FILTER_LAST_SOLD,
            ],
            [
                "profit",
                "roi",
                "min-sales",
                "job",
                "subcrafts",
                "require-hq",
                "filter-outliers",
                "shards-exclude",
                "on-hand",
                "sold",
                "last-sold",
            ]
        );
        // Pricing params left the filter menu (#1233) but their URL keys
        // are still a bookmark contract.
        assert_eq!(FILTER_COST_BASIS, "cost-basis");
        assert_eq!(FILTER_REVENUE, "revenue");
        assert_eq!(FILTER_BUY_SCOPE, "buy-scope");
        // Phase F: a Market control, not a row filter, and a bookmark
        // contract like the three above.
        assert_eq!(FILTER_SELL_SCOPE, "sell-scope");
        assert!(
            !recipe_filter_aliases()
                .iter()
                .any(|a| a.key == FILTER_SELL_SCOPE),
            "sell-scope is a Market control, not a row filter"
        );
        // Set by clicking a cheapest-listing world/DC cell, not the menu.
        assert_eq!(FILTER_LISTING_WORLD, "listing-world");
        assert_eq!(FILTER_LISTING_DC, "listing-dc");
    }

    #[test]
    fn sell_scope_applies_without_an_experiment() {
        let base = ProfitFormula::recipe_from_query(None, None, None);
        assert_eq!(seat_sell_scope(base, None), base);
        for scope in [Scope::World, Scope::Datacenter, Scope::Region] {
            assert_eq!(
                seat_sell_scope(base, Some(SellScope(scope))).sell_scope(),
                scope
            );
        }
    }

    /// One strip term can carry BOTH selects — the signal and the place —
    /// and still show the resolved place name between them. That is the
    /// mechanism behind the spec's "fourth Market select": the cost chip
    /// already has two, and Phase F gives the revenue chip its second.
    ///
    /// This renders a hand-built term, so it pins the COMPONENT, not the
    /// page's `strip_terms` (a closure over the page's signals, which no
    /// unit test can call). The production half is pinned by the
    /// source-read assertions below it.
    #[test]
    fn a_strip_term_carries_both_a_signal_select_and_a_place_select() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let terms = vec![
                StripTerm::fixed(TermRole::Result, Signal::derive(|| "Profit / unit".into())),
                StripTerm {
                    role: TermRole::Revenue,
                    label: Signal::derive(String::new),
                    place: Some(Signal::derive(|| "Aether".to_string())),
                    select: Some(StripSelect {
                        value: Signal::derive(|| "listing-min".to_string()),
                        options: cost_basis_options(i18n, Window::D7),
                        on_change: Callback::new(|_: String| {}),
                        aria: "signal".into(),
                    }),
                    place_select: Some(StripSelect {
                        value: Signal::derive(|| "datacenter".to_string()),
                        options: sell_scope_options(i18n),
                        on_change: Callback::new(|_: String| {}),
                        aria: t_string!(i18n, formula_change_sell_scope_aria).to_string(),
                    }),
                    degraded: Signal::derive(|| false),
                },
            ];
            let html = view! { <FormulaStrip terms=terms /> }.to_html();
            assert_eq!(
                html.matches("<select").count(),
                2,
                "one revenue term, two selects: {html}"
            );
            assert!(
                html.contains("Aether"),
                "the resolved place stays visible: {html}"
            );
            assert!(html.contains("value=\"region\""), "{html}");
            // The aria-label is the sell scope's own, not the buy side's:
            // handing `formula_change_scope_aria` to this select would
            // render "Change where ingredients are bought" over a control
            // that moves the sale price, and every assertion above would
            // still pass.
            assert!(
                html.contains(&format!(
                    "aria-label=\"{}\"",
                    t_string!(i18n, formula_change_sell_scope_aria)
                )),
                "{html}"
            );
        });

        // The production strip: the revenue term really does grow the
        // second select, and the page really does end up with four.
        let production = production_source();
        assert_eq!(
            production
                .matches("place_select: Some(StripSelect {")
                .count(),
            2,
            "the cost chip's and the revenue chip's — four selects on the strip"
        );
        // Both of the next two are scoped to the text BEFORE the second
        // `place_select`, i.e. the revenue chip alone. Whole-file existence
        // checks would stay green if the two chips' aria keys were simply
        // swapped — which re-introduces exactly the defect the second
        // assertion exists to catch, one chip over. Squeezed, so rustfmt's
        // wrapping cannot decide whether a needle matches.
        let second_select = production
            .match_indices("place_select: Some(StripSelect {")
            .nth(1)
            .expect("two place_selects on the strip")
            .0;
        let revenue_chip: String = production[..second_select]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            revenue_chip.contains(&format!("options:{}(i18n),", "sell_scope_options")),
            "…and the revenue one offers the sell-scope tokens"
        );
        // …under its own aria-label. The rendered assertion above cannot
        // see this: the term it renders is built in this test. Writing
        // this select by copying the cost chip's — which is how it would
        // be written — leaves `formula_change_scope_aria` behind, and
        // "Change where ingredients are bought" then narrates a control
        // that moves the sale price. An unused i18n key raises no warning,
        // so nothing else in the build would notice.
        assert!(
            revenue_chip.contains(&format!(
                "aria:t_string!(i18n,{}).to_string(),",
                "formula_change_sell_scope_aria"
            )),
            "…and names itself with the sell side's aria-label"
        );
        // The chip's own place name follows the sell PLACE, not the sell
        // world: it was the last revenue-side label still naming the
        // world, and leaving it would put `· Gilgamesh` on the chip beside
        // a header mark reading `Aether` on the same screen. Asserted in
        // both directions — the positive alone would survive a chip that
        // grew a second `place`, and the negative alone would survive the
        // whole `place` field being deleted.
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(&format!("place:Some({}.into()),", "revenue_place")),
            "the revenue chip names the sell PLACE"
        );
        assert!(
            !squeezed.contains(&format!("place:Some({}.into())", "sell_place")),
            "…and no strip chip names the sell WORLD any more"
        );
    }

    /// The three sell-scope tokens are the buy-scope tokens, and every one
    /// of them has a label in every locale — a select whose option renders
    /// blank is how a bookmarked value becomes unreachable. The `world`
    /// label is its own key, not the buy side's: "This world only" belongs
    /// to a buying sentence, and this one is where a price is READ.
    #[test]
    fn every_sell_scope_token_has_a_picker_label() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let options = sell_scope_options(i18n);
            let tokens: Vec<&str> = options.iter().map(|(t, _)| *t).collect();
            assert_eq!(tokens, ["world", "datacenter", "region"]);
            for (token, label) in &options {
                assert!(!label.is_empty(), "{token} has no label");
                assert_eq!(token.parse::<SellScope>().unwrap().to_string(), *token);
            }
            assert_ne!(
                options[0].1,
                t_string!(i18n, buy_scope_home_world),
                "the sell side's `world` label is its own string"
            );
        });
    }

    #[test]
    fn the_sell_scope_is_counted_and_cleared_like_the_other_market_params() {
        let production = production_source();
        // The scope is a registered calculation input, edited in the formula
        // strip and preserved by Clear all.
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let controls = recipe_filter_controls(i18n, Window::D7);
            let control = controls
                .iter()
                .find(|c| c.key == FILTER_SELL_SCOPE)
                .expect("registered");
            assert_eq!(control.default_value.as_deref(), Some("world"));
            assert!(!control.clear_with_filters);
            assert_eq!(control.options, sell_scope_options(i18n));
        });
        assert!(
            !production.contains(&format!("{}.get_untracked()", "sell_scope")),
            "the table never reads the scope untracked: the page resolves it \
             inside the Suspense closure and hands it down"
        );
        // The positive half of that rule, and the thing the plan's own
        // self-review called out as unpinned: the scope has to be READ
        // inside the Suspense closure, because that read is what makes a
        // scope change rebuild the table and re-run the pricing memo. The
        // negative assertion above only bans the wrong way of doing it.
        // Squeezed (rustfmt does not touch `view!` bodies, but a needle
        // that survives reformatting either way costs nothing), and
        // anchored on the `sell_scope=` prop prefix: the identical call is
        // written twice more in this module — the strip select's `value`
        // and the live sentence's `scoped` — and only this one is the
        // hand-off that forces the rebuild. (The brief said three; the
        // third, `revenue_place`, goes through `revenue_place_for`, which
        // holds the gate itself.)
        assert!(
            production_squeezed().contains("sell_scope=sell_scope()"),
            "the page must resolve the scope INSIDE the Suspense closure and \
             pass it as a prop; nothing else rebuilds the table when it moves"
        );
        // The setter strips the SELL side's default. `SellScope::default()`
        // is the world; `Scope::default()` is the datacenter, and the
        // page's other three selects all spell the second form — so a
        // copy-pasted `!= Scope::default()` here would leave
        // `?sell-scope=world` in every URL, strip `?sell-scope=datacenter`
        // out of the ones that meant it, and re-price them on the world.
        // (It would not even compile against `Option<SellScope>`; this pins
        // the shape anyway, because the fix that does compile is
        // `SellScope(Scope::default())`.)
        assert!(
            production_squeezed()
                .contains("set_sell_scope(parsed.filter(|s|*s!=SellScope::default()));"),
            "the sell-scope setter strips the sell side's default, not the buy side's"
        );
        // The two scope controls keep their own labels, used once each: in
        // the registry. The formula strip has its own accessible labels for
        // the inline controls.
        assert_eq!(
            production_source()
                .matches("recipe_analyzer_buy_from_label")
                .count(),
            1
        );
        assert_eq!(
            production_source()
                .matches("recipe_analyzer_sell_scope_label")
                .count(),
            1
        );
    }

    #[test]
    fn the_wider_scope_says_what_it_does_to_the_numbers() {
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(
                "letsell_scope_note=Signal::derive(move||{sell_scope().filter(|s|s.scope()!=Scope::World)"
            ),
            "the note only appears for a wider sale-price market"
        );
        assert!(
            squeezed.contains("recipe_analyzer_sell_scope_note,place=revenue_place.get()"),
            "…and names the market the price was read across, not the sell world"
        );
        let note = squeezed.find("sell_scope_note.get()").unwrap();
        let table = squeezed[note..].find("<Suspense").unwrap();
        assert!(table > 0, "the scope note renders above the results");
    }

    #[test]
    fn legacy_scope_param_becomes_buy_scope() {
        let out = migrate_legacy_params(&[
            ("world".into(), "Gilgamesh".into()),
            ("scope".into(), "datacenter".into()),
        ])
        .unwrap();
        assert_eq!(
            out,
            vec![
                ("world".to_string(), "Gilgamesh".to_string()),
                ("buy-scope".to_string(), "datacenter".to_string()),
            ]
        );
    }

    #[test]
    fn legacy_world_min_revenue_drops() {
        let out = migrate_legacy_params(&[("revenue".into(), "world-min".into())]).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn modern_urls_are_left_alone() {
        assert_eq!(
            migrate_legacy_params(&[
                ("buy-scope".into(), "region".into()),
                ("revenue".into(), "sale-median".into()),
            ]),
            None
        );
    }

    const ALL_SORT_MODES: [SortMode; 27] = [
        SortMode::Roi,
        SortMode::Profit,
        SortMode::Velocity,
        SortMode::CostPerUnit,
        SortMode::Price,
        SortMode::AvgPrice,
        SortMode::LastSold,
        SortMode::Volume,
        SortMode::Vwap,
        SortMode::Tax,
        SortMode::Confidence,
        SortMode::RevSignal(PriceSignal::ListingMin),
        SortMode::RevSignal(PriceSignal::SaleMin),
        SortMode::RevSignal(PriceSignal::SaleMedian),
        SortMode::RevSignal(PriceSignal::SaleAvg),
        SortMode::CostSignal(PriceSignal::ListingMin),
        SortMode::CostSignal(PriceSignal::SaleMin),
        SortMode::CostSignal(PriceSignal::SaleMedian),
        SortMode::CostSignal(PriceSignal::SaleAvg),
        SortMode::HopGain,
        SortMode::HopWorlds,
        SortMode::ProfitPerDay,
        SortMode::Volume30,
        SortMode::Vwap30,
        SortMode::ScopeVsHome,
        SortMode::RevGil,
        SortMode::CostGil,
    ];

    /// Display must produce exactly the token FromStr parses back — the
    /// shared SortHeader's hrefs depend on that round trip.
    #[test]
    fn sort_mode_round_trips_through_the_url() {
        for mode in ALL_SORT_MODES {
            assert_eq!(mode.to_string().parse::<SortMode>(), Ok(mode));
        }
        assert!("bogus".parse::<SortMode>().is_err());
        // malformed signal tokens are rejected
        assert!("rev-".parse::<SortMode>().is_err());
        assert!("cost-mars".parse::<SortMode>().is_err());
        assert!("rev-listing-min".parse::<SortMode>().is_ok());
        assert_eq!(
            SortMode::CostSignal(PriceSignal::SaleAvg).to_string(),
            "cost-sale-avg"
        );
        assert_eq!(SortMode::HopWorlds.to_string(), "hop-worlds");
        assert_eq!(SortMode::ProfitPerDay.to_string(), "profit-per-day");
        assert_eq!(SortMode::Volume30.to_string(), "volume-30d");
        assert_eq!("vwap-30d".parse::<SortMode>(), Ok(SortMode::Vwap30));
        assert_eq!(SortMode::ScopeVsHome.to_string(), "scope-vs-home");
        assert_eq!(
            "scope-vs-home".parse::<SortMode>(),
            Ok(SortMode::ScopeVsHome)
        );
    }

    /// `?cols=` tokens and the default set are a bookmark contract; both
    /// are derived from `RECIPE_COLUMNS`, so a reordered or retokenised
    /// table would silently rewrite every shared link.
    #[test]
    fn recipe_optional_column_order_is_a_stable_url_contract() {
        assert_eq!(
            OPTIONAL_COLUMN_ORDER.as_slice(),
            &[
                "confidence",
                "last-sold",
                "volume",
                "vwap",
                "tax",
                "listing-world",
                "listing-dc",
                "rev-listing-min",
                "rev-sale-min",
                "rev-sale-median",
                "rev-sale-avg",
                "cost-listing-min",
                "cost-sale-min",
                "cost-sale-median",
                "cost-sale-avg",
                "hop-gain",
                "hop-worlds",
                // Phase E2, appended so every serialized old URL stays
                // byte-identical.
                "profit-per-day",
                "trend",
                "drift",
                "volume-30d",
                "vwap-30d",
                // Phase F, appended for the same reason E2's five were.
                "scope-vs-home",
                // #1331's gil pair, appended for the same reason.
                "rev-gil",
                "cost-gil",
            ]
        );
    }

    /// Phase F's complete URL surface, in one assertion, so a reviewer can
    /// read what a bookmark is promised without reconstructing it from six
    /// tests. Each half is also pinned where it lives; this is the index.
    #[test]
    fn phase_f_adds_exactly_one_key_and_one_column_token() {
        // One selection key, and it is NOT a row filter.
        assert_eq!(FILTER_SELL_SCOPE, "sell-scope");
        assert_eq!(recipe_filter_aliases().len(), 5);
        assert!(
            !recipe_filter_aliases()
                .iter()
                .any(|a| a.key == FILTER_SELL_SCOPE)
        );
        // Its three values are the buy scope's three, and `world` is the
        // default the setter strips.
        assert_eq!(SellScope::default().to_string(), "world");

        // 23 through Phase F; #1331 appends the gil pair after it.
        assert_eq!(OPTIONAL_COLUMN_ORDER.len(), 25);
        assert_eq!(OPTIONAL_COLUMN_ORDER[22], COL_SCOPE_VS_HOME);
        assert_eq!(&OPTIONAL_COLUMN_ORDER[23..], &[COL_REV_GIL, COL_COST_GIL]);
        assert_eq!(DEFAULT_COLS.as_slice(), &["confidence"]);
        assert_eq!(RECIPE_COLUMNS.len(), 32);
        let col = RECIPE_COLUMNS
            .iter()
            .find(|c| c.id == COL_SCOPE_VS_HOME)
            .expect("catalogued");
        assert_eq!(col.lab, None);
        assert!(!col.default_on);

        assert_eq!(ALL_SORT_MODES.len(), 27);
        assert_eq!(SortMode::ScopeVsHome.to_string(), COL_SCOPE_VS_HOME);

        // And nothing was migrated, renamed or removed.
        assert_eq!(
            migrate_legacy_params(&[("sell-scope".into(), "region".into())]),
            None,
            "a Phase F URL is already modern"
        );

        // Inserted market columns are available at every viewport width.
        assert!(!production_source().contains("wide_viewport"));
    }

    /// Every sort mode must be catalogued by exactly one column: two
    /// columns claiming one mode makes `Display` pick an arbitrary token,
    /// and none makes the mode unreachable from a URL.
    #[test]
    fn every_recipe_sort_mode_is_catalogued_exactly_once() {
        for mode in ALL_SORT_MODES {
            let hits = RECIPE_COLUMNS
                .iter()
                .filter(|c| matches!(c.sort, Sortability::By(m) if m == mode))
                .count();
            assert_eq!(hits, 1, "{mode:?} catalogued {hits} times");
            assert_eq!(mode.to_string().parse::<SortMode>(), Ok(mode));
        }
        assert_eq!(SortMode::CostPerUnit.default_dir(), SortDir::Asc);
        assert_eq!(SortMode::Profit.default_dir(), SortDir::Desc);
        // new default directions
        assert_eq!(SortMode::HopWorlds.default_dir(), SortDir::Asc);
        assert_eq!(SortMode::HopGain.default_dir(), SortDir::Desc);
        assert_eq!(
            SortMode::CostSignal(PriceSignal::SaleMin).default_dir(),
            SortDir::Asc
        );
        assert_eq!(
            SortMode::RevSignal(PriceSignal::SaleMin).default_dir(),
            SortDir::Desc
        );
    }

    /// Better bands sort above worse ones, and rows without deep-scan data
    /// (`Unknown`) sort below everything under the default descending sort.
    #[test]
    fn confidence_ranks_better_bands_higher() {
        let ordered = [
            ConfidenceBand::Unknown,
            ConfidenceBand::Unusable,
            ConfidenceBand::Low,
            ConfidenceBand::Medium,
            ConfidenceBand::High,
        ];
        for pair in ordered.windows(2) {
            assert!(confidence_rank(pair[0]) < confidence_rank(pair[1]));
        }
    }

    /// % vs VWAP guards the divide: no VWAP (no sales, old server) must be
    /// "no figure", never a NaN or an infinite percent.
    #[test]
    fn vwap_pct_math() {
        assert_eq!(vwap_pct(150, 100), Some(50.0));
        assert_eq!(vwap_pct(50, 100), Some(-50.0));
        assert_eq!(vwap_pct(100, 0), None);
        assert_eq!(vwap_pct(0, 0), None);
    }

    #[test]
    fn rollup_sales_summary_combines_quality_rows() {
        let stats = HashMap::from([
            (
                (42, false),
                ItemSaleStats {
                    item_id: 42,
                    hq: false,
                    avg_price: 100,
                    num_sold: 14,
                    ..Default::default()
                },
            ),
            (
                (42, true),
                ItemSaleStats {
                    item_id: 42,
                    hq: true,
                    avg_price: 400,
                    num_sold: 7,
                    ..Default::default()
                },
            ),
        ]);

        let summary = sales_stats_from_rollup(&stats, 42).unwrap();
        assert_eq!(summary.total_sales, 21);
        assert_eq!(summary.daily_sales, 3.0);
        assert_eq!(summary.avg_price, 200);
        assert!(sales_stats_from_rollup(&stats, 99).is_none());
    }

    /// `Recipe::craft_type` is a row index into the `CraftType` sheet, which
    /// xiv-gen doesn't load. The eight Disciple of the Hand jobs are
    /// consecutive `ClassJob` rows starting at carpenter, in the same order
    /// `CraftType` uses, so walk those rows and pin both the spelling and the
    /// ordering against real game data instead of a second copy of the same
    /// hand-written list.
    ///
    /// `doh_dol_job_index` alone can't anchor this: it restarts at 0 for the
    /// gatherers, so miner also reports index 0. It's checked here as a second
    /// signal once the row is known to be a crafter.
    #[test]
    fn craft_type_acronyms_match_the_crafter_class_jobs() {
        let data = xiv_gen_db::data();
        let carpenter = data
            .class_jobs
            .iter()
            .find(|(_, j)| j.abbreviation == "CRP")
            .map(|(id, _)| id.0)
            .expect("game data should have a carpenter");

        for (offset, expected) in JOB_CODES.iter().enumerate() {
            let row = ClassJobId(carpenter + offset as i32);
            let class_job = data
                .class_jobs
                .get(&row)
                .unwrap_or_else(|| panic!("no ClassJob at row {}", row.0));
            assert_eq!(
                &class_job.abbreviation, expected,
                "ClassJob row {} is {:?}, not {expected}",
                row.0, class_job.abbreviation
            );
            assert_eq!(
                class_job.doh_dol_job_index as usize, offset,
                "{expected} should be crafter #{offset}"
            );
            assert_eq!(craft_type_acronym(offset as i32), *expected);
        }
    }

    #[test]
    fn craft_type_acronym_is_empty_outside_the_crafters() {
        assert_eq!(craft_type_acronym(8), "");
        assert_eq!(craft_type_acronym(-1), "");
    }

    /// Every acronym the job-filter dropdown can emit must resolve to a level.
    /// A missing arm here is what turns "filter by BSM" into a silent zero.
    #[test]
    fn every_job_code_resolves_to_a_level() {
        let levels = CrafterLevels::default();
        for code in JOB_CODES {
            assert_eq!(
                level_for_job_code(&levels, code),
                Some(100),
                "{code} should read back the default level"
            );
        }
        assert_eq!(level_for_job_code(&levels, "MIN"), None);
        assert_eq!(level_for_job_code(&levels, ""), None);
    }

    #[test]
    fn level_for_job_code_reads_the_matching_field() {
        let levels = CrafterLevels {
            blacksmith: 0,
            ..Default::default()
        };
        assert_eq!(level_for_job_code(&levels, "BSM"), Some(0));
        assert_eq!(level_for_job_code(&levels, "CRP"), Some(100));
    }

    /// An explanation must never render above a populated table, whatever the
    /// levels and filter say.
    #[test]
    fn no_empty_state_when_there_are_results() {
        assert_eq!(
            empty_reason(false, &CrafterLevels::default(), None),
            None,
            "a populated table needs no explanation"
        );
        let zeroed = CrafterLevels {
            blacksmith: 0,
            ..Default::default()
        };
        assert_eq!(empty_reason(false, &zeroed, Some("BSM")), None);
    }

    #[test]
    fn all_zero_levels_reports_no_levels() {
        let levels = CrafterLevels {
            carpenter: 0,
            blacksmith: 0,
            armorer: 0,
            goldsmith: 0,
            leatherworker: 0,
            weaver: 0,
            alchemist: 0,
            culinarian: 0,
        };
        assert!(!has_any_level(&levels));
        assert_eq!(
            empty_reason(true, &levels, None),
            Some(EmptyReason::NoLevels)
        );
    }

    /// The #1063 report: filtering to a job whose level is 0 produced a blank
    /// table that read as "this job is broken".
    #[test]
    fn zeroed_job_under_its_own_filter_is_called_out() {
        let levels = CrafterLevels {
            blacksmith: 0,
            ..Default::default()
        };
        assert!(
            has_any_level(&levels),
            "the other seven jobs are still leveled"
        );
        assert_eq!(
            empty_reason(true, &levels, Some("BSM")),
            Some(EmptyReason::JobLevelZero("BSM".to_string()))
        );
    }

    /// A zeroed job is worth naming even when the *other* jobs are also zero:
    /// it's the filter the user is actually looking at.
    #[test]
    fn job_level_zero_outranks_no_levels() {
        let levels = CrafterLevels {
            carpenter: 0,
            blacksmith: 0,
            armorer: 0,
            goldsmith: 0,
            leatherworker: 0,
            weaver: 0,
            alchemist: 0,
            culinarian: 0,
        };
        assert_eq!(
            empty_reason(true, &levels, Some("BSM")),
            Some(EmptyReason::JobLevelZero("BSM".to_string()))
        );
    }

    /// A leveled job with no rows left is the filters' doing, not the level's.
    #[test]
    fn leveled_job_with_no_rows_blames_the_filters() {
        assert_eq!(
            empty_reason(true, &CrafterLevels::default(), Some("BSM")),
            Some(EmptyReason::FiltersExcludeAll)
        );
        assert_eq!(
            empty_reason(true, &CrafterLevels::default(), None),
            Some(EmptyReason::FiltersExcludeAll)
        );
    }

    /// An unknown job filter can't be blamed on a level of 0.
    #[test]
    fn unknown_job_filter_falls_through_to_the_filter_message() {
        assert_eq!(
            empty_reason(true, &CrafterLevels::default(), Some("MIN")),
            Some(EmptyReason::FiltersExcludeAll)
        );
    }

    // --- `price_rows` / `filter_and_sort` -----------------------------------

    /// Deterministic synthetic market: every item `i` lists NQ at
    /// `100 + (i % 97) * 7` on world 1 and HQ at that plus 50 on world 2;
    /// the sell world lists the OUTPUT items of the fixture recipes 20%
    /// higher on world 3; 7d stats exist for every third item.
    fn fixture(
        recipes: &[&'static Recipe],
    ) -> (CheapestListingsMap, CheapestListingsMap, BulkSaleStats) {
        let mut buy = Vec::new();
        let mut sell = Vec::new();
        let mut stats = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for r in recipes {
            for id in r.ingredient.iter().chain(std::iter::once(&r.item_result)) {
                if *id == 0 || !seen.insert(*id) {
                    continue;
                }
                let nq = 100 + (*id % 97) * 7;
                buy.push(CheapestListingItem {
                    item_id: *id,
                    hq: false,
                    cheapest_price: nq,
                    world_id: 1,
                });
                buy.push(CheapestListingItem {
                    item_id: *id,
                    hq: true,
                    cheapest_price: nq + 50,
                    world_id: 2,
                });
                if *id % 3 == 0 {
                    stats.push(ItemSaleStats {
                        item_id: *id,
                        hq: false,
                        min_price: nq - 10,
                        median_price: nq + 5,
                        avg_price: nq + 9,
                        num_sold: 14,
                        ..Default::default()
                    });
                }
            }
            let out = r.item_result;
            let nq = 100 + (out % 97) * 7;
            sell.push(CheapestListingItem {
                item_id: out,
                hq: false,
                cheapest_price: nq * 12 / 10,
                world_id: 3,
            });
        }
        (
            CheapestListingsMap::from(CheapestListings {
                cheapest_listings: buy,
            }),
            CheapestListingsMap::from(CheapestListings {
                cheapest_listings: sell,
            }),
            BulkSaleStats { stats },
        )
    }

    fn fixture_recipes() -> Vec<&'static Recipe> {
        let data = xiv_gen_db::data();
        let mut all: Vec<&'static Recipe> = data.recipes.values().collect();
        if all.len() > 300 {
            all.select_nth_unstable_by_key(300, |r| r.key_id.0);
            all.truncate(300);
        }
        all.sort_unstable_by_key(|r| r.key_id.0);
        all
    }

    struct RunOpts {
        outliers: bool,
        suspicious_outputs: bool,
        needs: NeededSignals,
        sell_listings: bool,
        sell_stats: bool,
        scope: Option<BuyScope>,
        require_hq: bool,
        /// The sell scope. `None` = `Scope::World`, i.e. today's behaviour
        /// and `Term::Fixed`.
        sell_scope: Option<Scope>,
        /// Hand the pass the scope maps from `scope_fixture`. Off with a
        /// non-`World` scope models "the body was asked for and failed",
        /// where revenue falls through to the buy-scope layer.
        scope_bodies: bool,
    }

    impl Default for RunOpts {
        fn default() -> Self {
            Self {
                outliers: false,
                suspicious_outputs: false,
                needs: NeededSignals::default(),
                sell_listings: true,
                sell_stats: true,
                scope: None,
                require_hq: false,
                sell_scope: None,
                scope_bodies: false,
            }
        }
    }

    /// The sell-scope fixture: the HOME price view, scaled.
    ///
    /// Derived through a `SignalView` with the same layering the pass uses,
    /// so every quality the home run can resolve is present here too and
    /// scaled the same way. NQ-only would leave HQ falling through to the
    /// buy scope and pin `min(lq, hq)` at the unscaled number for most ids.
    ///   * even output ids  -> HALF the home price (a wider market
    ///     undercuts: the realistic direction),
    ///   * odd output ids   -> DOUBLE it (impossible in production, and
    ///     exactly why it is here: a lookup that read the home map, or took
    ///     `min(scope, home)`, would still pass on the even half alone),
    ///   * every third recipe -> absent from the scope map entirely, so the
    ///     `SignalView` `over` layer falls through to the buy-scope `base`.
    ///
    /// Statistics move the same three ways, and every figure of theirs that
    /// is NOT a price is stamped with a value the sell world's own row does
    /// not carry - see the comment on the `ItemSaleStats` literal below.
    ///
    /// Ingredients that are not themselves a fixture output are scaled in
    /// too, for the reason given at the second loop.
    fn scope_fixture(
        recipes: &[&'static Recipe],
        buy: &CheapestListingsMap,
        sell: &CheapestListingsMap,
        sell_stats: &StatsIndex,
    ) -> (CheapestListingsMap, StatsIndex) {
        let home = SignalView {
            over: Some(sell),
            base: buy,
            stats: None,
        };
        // Keyed on the ITEM's own parity, so an item scales the same way
        // whether it is reached as an output or as an ingredient.
        let scale_at = |id: i32, p: i32| if id % 2 == 0 { p / 2 } else { p * 2 };
        let scoped_rows = |item: i32| -> Vec<CheapestListingItem> {
            let pair = home.find_matching_listings(item);
            [(false, pair.lq), (true, pair.hq)]
                .into_iter()
                .filter_map(|(hq, found)| {
                    found.map(|l| CheapestListingItem {
                        item_id: item,
                        hq,
                        cheapest_price: scale_at(item, l.price),
                        world_id: 9,
                    })
                })
                .collect()
        };
        let outputs: BTreeSet<i32> = recipes.iter().map(|r| r.item_result).collect();
        let mut listings = Vec::new();
        let mut stats = StatsIndex::new();
        for (i, r) in recipes.iter().enumerate() {
            if i % 3 == 2 {
                continue; // absent from the scope entirely
            }
            let out = r.item_result;
            let scale = |p: i32| scale_at(out, p);
            listings.extend(scoped_rows(out));
            for hq in [false, true] {
                if let Some(row) = sell_stats.get(&(out, hq)) {
                    stats.insert(
                        (out, hq),
                        ItemSaleStats {
                            min_price: scale(row.min_price),
                            median_price: scale(row.median_price),
                            avg_price: scale(row.avg_price),
                            // Velocity, volume, VWAP, last sold and the
                            // confidence band are sell-WORLD figures at
                            // every sell scope. Scaling the three prices
                            // alone leaves them equal to the sell world's
                            // by construction (`..*row`), so a pass that
                            // read THIS map for them would agree with one
                            // that read the world's - verified by mutation:
                            // with these five left at `..*row`,
                            // looking up these fields in `revenue_stats`
                            // would otherwise pass the home-context test.
                            // A fixture that does not vary the
                            // discriminator cannot tell two lookups apart.
                            num_sold: row.num_sold + 1,
                            units_sold: row.units_sold + 5,
                            vwap: row.vwap + 7,
                            last_sold_unix: row.last_sold_unix + 3_600,
                            confidence: ConfidenceBand::High,
                            ..*row
                        },
                    );
                }
            }
        }
        // A real sell-scope cheapest-listings body carries the INGREDIENTS
        // too, not only the outputs, and leaving them out is not neutral:
        // with an output-only map, Hop gain's home run (`home_view`, whose
        // `over` layer must stay `None`) reads nothing but ingredients, so
        // pointing it at the scope map changes no number and
        // `assert_eq!(r.hop, h.hop)` cannot fail. Verified by mutation.
        // Items that are some fixture recipe's OUTPUT are skipped, so the
        // "absent from the scope" class stays absent.
        let mut seen = BTreeSet::new();
        for r in recipes.iter() {
            for id in r.ingredient.iter() {
                if *id == 0 || outputs.contains(id) || !seen.insert(*id) {
                    continue;
                }
                listings.extend(scoped_rows(*id));
            }
        }
        (
            CheapestListingsMap::from(CheapestListings {
                cheapest_listings: listings,
            }),
            stats,
        )
    }

    fn run_with(cost: PriceSignal, revenue: PriceSignal, o: &RunOpts) -> Vec<RecipeProfitData> {
        let data = xiv_gen_db::data();
        let recipes = fixture_recipes();
        let (buy, mut sell, stats) = fixture(&recipes);
        let index = stats_index(&stats);
        let mut sell_index = index.clone();
        if o.suspicious_outputs {
            sell = CheapestListingsMap::from(CheapestListings {
                cheapest_listings: recipes
                    .iter()
                    .flat_map(|recipe| {
                        [false, true].map(|hq| CheapestListingItem {
                            item_id: recipe.item_result,
                            hq,
                            cheapest_price: 40_000_000,
                            world_id: 3,
                        })
                    })
                    .collect(),
            });
            for recipe in &recipes {
                for hq in [false, true] {
                    sell_index.insert(
                        (recipe.item_result, hq),
                        ItemSaleStats {
                            item_id: recipe.item_result,
                            hq,
                            median_price: 10_000,
                            num_sold: 700,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        let empty_index = StatsIndex::new();
        let by_output: HashMap<ItemId, Vec<&'static Recipe>> = HashMap::new();
        let raw_sales = HashMap::new();
        let levels = CrafterLevels::default(); // 100 in every job
        // Fixture geography: buy NQ on world 1 (Aether), buy HQ on world 2
        // (Primal), the sell world is 3 (Aether). A closure, not a fn item:
        // a fn item's `Output` is fixed to `Option<&'static str>` and cannot
        // unsize into `dyn Fn(i32) -> Option<&'a str>` while `'a` borrows
        // the locals above.
        let fixture_dc = |w: i32| match w {
            1 | 3 => Some("Aether"),
            2 => Some("Primal"),
            _ => None,
        };
        let (scope_listings, scope_stats) = scope_fixture(&recipes, &buy, &sell, &sell_index);
        let wider = o.sell_scope.is_some_and(|s| s != Scope::World);
        let use_scope = wider && o.scope_bodies;
        // The SAME resolver the table runs, so the harness cannot pick a
        // map by a rule production does not use. `is_buy_scope` is `false`
        // here — the fixture's buy maps are a different place — and that
        // arm is covered directly by
        // `the_table_resolves_the_revenue_side_from_the_pages_scope`.
        let revenue_at = revenue_source(o.sell_scope.unwrap_or(Scope::World), false, use_scope);
        // Seated through the SAME function production uses. Two
        // constructions of one ledger is exactly how Phase E2's median tell
        // shipped past a green suite; `seat_sell_scope(f, None)`
        // returns `f`, so every existing run is byte-identical.
        let formula = seat_sell_scope(
            ProfitFormula::recipe_from_query(Some(cost), Some(revenue), o.scope),
            o.sell_scope.map(SellScope),
        );
        let inp = PriceInputs {
            listing_stats_match: true,
            stats_failed: StatFailures::default(),
            recipes: &recipes,
            recipe_level_tables: &data.recipe_level_tables,
            recipes_by_output: &by_output,
            buy_listings: &buy,
            sell_listings: o.sell_listings.then_some(&sell),
            buy_stats: Some(&index),
            sell_stats: if o.sell_stats {
                &sell_index
            } else {
                &empty_index
            },
            sell_window_stats: o.sell_stats.then_some(&sell_index),
            raw_sales: &raw_sales,
            revenue_listings: match revenue_at {
                RevenueSource::SellWorld => o.sell_listings.then_some(&sell),
                RevenueSource::BuyScope => Some(&buy),
                RevenueSource::Scope => Some(&scope_listings),
                RevenueSource::Missing => None,
            },
            revenue_stats: match revenue_at {
                RevenueSource::SellWorld => o.sell_stats.then_some(&sell_index),
                RevenueSource::BuyScope => Some(&index),
                RevenueSource::Scope => Some(&scope_stats),
                RevenueSource::Missing => None,
            },
            formula,
            levels: &levels,
            job_filter: None,
            use_subcrafts: false,
            require_hq: o.require_hq,
            filter_outliers: o.outliers,
            sold_only: false,
            last_sold_within_secs: None,
            now_unix: 1_700_000_000,
            shards: ShardsMode::ExcludeShards,
            on_hand: None,
            needs: &o.needs,
            home_world_id: 3,
            dc_of: &fixture_dc,
        };
        price_rows(&inp).0
    }

    fn run(cost: PriceSignal, revenue: PriceSignal, outliers: bool) -> Vec<RecipeProfitData> {
        let f = ProfitFormula::recipe_from_query(Some(cost), Some(revenue), None);
        run_with(
            cost,
            revenue,
            &RunOpts {
                outliers,
                needs: needed_signals(&f, &SignalWants::default(), false),
                ..RunOpts::default()
            },
        )
    }

    fn everything_wanted(cost: PriceSignal) -> NeededSignals {
        let f = ProfitFormula::recipe_from_query(Some(cost), None, None);
        let wants = SignalWants {
            visible_cost: PriceSignal::ALL.to_vec(),
            sort_cost: None,
            hop: true,
            worlds: true,
            visible_rev: PriceSignal::ALL.to_vec(),
            sort_rev: None,
            scope_vs_home: true,
        };
        needed_signals(&f, &wants, false)
    }

    /// The drawer explains the Cost column, so the run a row keeps must be
    /// the selected signal's — not whichever alternative ran last — and its
    /// lines must add up to exactly the number the column shows.
    #[test]
    fn the_kept_breakdown_is_the_selected_signals_run() {
        for cost in PriceSignal::ALL {
            let rows = run_with(
                cost,
                PriceSignal::ListingMin,
                &RunOpts {
                    needs: everything_wanted(cost),
                    ..RunOpts::default()
                },
            );
            assert!(!rows.is_empty(), "{cost:?}");
            for r in &rows {
                let model = breakdown::breakdown_model(
                    &r.breakdown,
                    r.recipe.amount_result,
                    ShardsMode::ExcludeShards,
                );
                assert!(!model.lines.is_empty(), "{cost:?}");
                let lines: i32 = model.lines.iter().filter_map(|l| l.total).sum();
                assert_eq!(lines, model.cost_per_craft, "{cost:?}");
                assert_eq!(model.cost_per_unit, r.cost, "{cost:?}");
                assert_eq!(r.cost_alt[cost.index()], Some(r.cost), "{cost:?}");
            }
        }
    }

    /// Server-rendered, so no hydration: the drawer names the recipe, one
    /// row per ingredient, the inline ingredient editor and the ledger's profit.
    #[test]
    fn the_breakdown_drawer_renders_the_selected_row() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            provide_context(axum::http::Request::new(()).into_parts().0);
            provide_context(crate::global_state::cookies::Cookies::new());
            let rows = run(PriceSignal::ListingMin, PriceSignal::ListingMin, false);
            let first = rows
                .iter()
                .find(|row| {
                    row.recipe.ingredient.iter().any(|id| {
                        *id != 0
                            && crate::global_state::xiv_data::tracked_data()
                                .items
                                .contains_key(&ItemId(*id))
                    })
                })
                .expect("a priced fixture row with known ingredients")
                .clone();
            let id = first.recipe.key_id.0;
            let expected_lines = first.breakdown.ingredient_lines.len();
            let profit = first.profit().expect("priced");
            let sorted: Vec<(usize, RecipeRow)> =
                rows.into_iter().map(Arc::new).enumerate().collect();
            let rows = Memo::new(move |_| sorted.clone());
            let selected = RwSignal::new(Some(id));
            let render = || {
                view! {
                    <breakdown::RecipeBreakdownDrawer
                        selected
                        rows
                        shards=ShardsMode::ExcludeShards
                        require_hq=false
                        revenue_signal=PriceSignal::ListingMin
                        revenue_place="Gilgamesh".to_string()
                        window=Window::D7
                    />
                }
                .to_html()
            };
            let html = render();
            assert!(
                html.contains(&format!("data-recipe-breakdown=\"{id}\"")),
                "{html}"
            );
            assert_eq!(html.matches("data-breakdown-line=").count(), expected_lines);
            assert!(html.contains("data-recipe-list-form"));
            assert!(html.contains("Add ingredients"));
            assert!(html.contains("craft-qty-"));
            assert!(html.contains("ingredient-qty-"), "{html}");
            assert!(!html.contains("role=\"dialog\""));
            assert!(html.contains(&format!("data-breakdown-profit=\"{profit}\"")));
            assert!(
                html.contains("Gilgamesh"),
                "the revenue line names the place"
            );
            selected.set(None);
            assert!(!render().contains("data-recipe-breakdown="));
        });
    }

    /// The drop rule, ROI and the row set are the selected pair's alone;
    /// alternative columns are informational.
    #[test]
    fn alt_columns_never_change_row_membership() {
        let base = run(PriceSignal::ListingMin, PriceSignal::ListingMin, false);
        let full = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: everything_wanted(PriceSignal::ListingMin),
                ..RunOpts::default()
            },
        );
        assert_eq!(base.len(), full.len());
        for (a, b) in base.iter().zip(&full) {
            assert_eq!(a.recipe.key_id, b.recipe.key_id);
            assert_eq!(
                (
                    a.profit().unwrap(),
                    a.cost,
                    a.price().unwrap(),
                    a.roi().unwrap()
                ),
                (
                    b.profit().unwrap(),
                    b.cost,
                    b.price().unwrap(),
                    b.roi().unwrap()
                )
            );
            assert_eq!(
                b.cost_alt[PriceSignal::ListingMin.index()],
                Some(b.cost),
                "the selected run is its own alt"
            );
        }
        assert!(
            full.iter()
                .any(|r| r.cost_alt[PriceSignal::SaleMedian.index()].is_some())
        );
        assert!(
            base.iter()
                .all(|r| r.cost_alt[PriceSignal::SaleMedian.index()].is_none()
                    && r.hop.is_none()
                    && r.worlds.is_none())
        );
    }

    /// An alternative cost column equals what selecting that signal would
    /// have priced the same row at.
    #[test]
    fn cost_alt_matches_a_dedicated_run() {
        let full = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: everything_wanted(PriceSignal::ListingMin),
                ..RunOpts::default()
            },
        );
        let median = run(PriceSignal::SaleMedian, PriceSignal::ListingMin, false);
        let by_key: HashMap<i32, i32> =
            median.iter().map(|r| (r.recipe.key_id.0, r.cost)).collect();
        let mut compared = 0;
        for r in &full {
            if let Some(cost) = by_key.get(&r.recipe.key_id.0) {
                assert_eq!(
                    r.cost_alt[PriceSignal::SaleMedian.index()],
                    Some(*cost),
                    "recipe {}",
                    r.recipe.key_id.0
                );
                compared += 1;
            }
        }
        assert!(compared > 20, "only {compared} rows compared");
    }

    /// Alternative revenue columns are the bare sell-world statistic (or
    /// listing): nothing falls back, so no sell world means "-" everywhere.
    #[test]
    fn revenue_alt_columns_are_none_without_sell_world_data() {
        let none = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                sell_listings: false,
                sell_stats: false,
                ..RunOpts::default()
            },
        );
        assert!(none.len() > 20);
        assert!(none.iter().all(|r| r.rev_alt == [None; 4] && r.fell_back()));
        let some = run(PriceSignal::ListingMin, PriceSignal::ListingMin, false);
        for r in &some {
            let out = r.recipe.item_result;
            let nq = 100 + (out % 97) * 7;
            assert_eq!(
                r.rev_alt[PriceSignal::ListingMin.index()],
                Some(nq * 12 / 10),
                "sell listing, no fallback"
            );
            // The fixture writes a stats row for every third item, but
            // skips item 0 (recipe 0's degenerate output) entirely.
            let expect_stat = out % 3 == 0 && out != 0;
            assert_eq!(
                r.rev_alt[PriceSignal::SaleMedian.index()],
                expect_stat.then_some(nq + 5),
                "recipe {} (item {out})",
                r.recipe.key_id.0
            );
        }
    }

    /// The Price slot's "listing" tell: set exactly when the number shown
    /// is not the selected signal on the sell world.
    #[test]
    fn price_fallback_tell_marks_buy_scope_prices() {
        let rows = run(PriceSignal::ListingMin, PriceSignal::ListingMin, false);
        let mut fell = 0;
        for r in &rows {
            let nq = 100 + (r.recipe.item_result % 97) * 7;
            let sell_price = nq * 12 / 10;
            // The buy scope's HQ listing (nq + 50) undercuts the sell world
            // once nq > 250: that price came from the buy scope.
            assert_eq!(
                r.fell_back(),
                r.price().unwrap() != sell_price,
                "recipe {}",
                r.recipe.key_id.0
            );
            fell += usize::from(r.fell_back());
        }
        assert!(fell > 0 && fell < rows.len(), "{fell} of {}", rows.len());
    }

    #[test]
    fn hop_and_worlds_are_computed_only_when_needed() {
        let full = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: everything_wanted(PriceSignal::ListingMin),
                ..RunOpts::default()
            },
        );
        assert!(full.iter().all(|r| r.hop.is_some() && r.worlds.is_some()));
        // The sell world lists only outputs: every market ingredient is
        // missing at home, so those rows read "needed". Depends on game
        // data: some kept row needs a non-vendor, non-shard ingredient that
        // is not one of the 300 fixture outputs (true for every pack so
        // far; re-check on a game-data bump).
        assert!(full.iter().any(|r| r.hop == Some(HopGain::Needed)));
        // Cheapest ingredient listings sit on buy world 1 (NQ beats HQ + 50).
        let with_trip: Vec<&RecipeProfitData> = full
            .iter()
            .filter(|r| !r.worlds.as_ref().unwrap().worlds.is_empty())
            .collect();
        assert!(!with_trip.is_empty());
        for r in with_trip {
            let w = r.worlds.as_ref().unwrap();
            assert!(w.worlds.iter().all(|(id, n)| *id == 1 && *n > 0), "{w:?}");
            assert_eq!(w.dcs, 1);
        }
        // Buy from = This world only: no trip to compute.
        let home_only = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: everything_wanted(PriceSignal::ListingMin),
                scope: Some(BuyScope::World),
                ..RunOpts::default()
            },
        );
        assert!(
            home_only
                .iter()
                .all(|r| r.hop == Some(HopGain::Unavailable) && r.worlds.is_none())
        );
        // Unpriced under the selected signal is carried on the row.
        assert!(
            full.iter().all(|r| r.unpriced == 0),
            "the fixture lists every ingredient"
        );
    }

    /// Every row obeys the formula's arithmetic and the drop rule; this
    /// runs over 300 real recipes with synthetic prices.
    #[test]
    fn price_rows_rows_obey_the_formula() {
        let rows = run(PriceSignal::ListingMin, PriceSignal::ListingMin, false);
        assert!(rows.len() > 50, "fixture priced only {} rows", rows.len());
        for r in &rows {
            let net = r.price().unwrap() as i64 * 95 / 100;
            assert!(
                (r.cost as i64) < net,
                "row kept with cost >= net: {:?}",
                r.recipe.key_id
            );
            assert_eq!(r.profit().unwrap() as i64, net - r.cost as i64);
            assert_eq!(r.tax().unwrap() as i64, r.price().unwrap() as i64 - net);
            let roi = if r.cost > 0 {
                (r.profit().unwrap() as f64 / r.cost as f64 * 100.0) as i32
            } else {
                0
            };
            assert_eq!(r.roi().unwrap(), roi);
            // Revenue is `lowest_gil()` over the sell world's NQ listing (20% up)
            // and the buy scope's HQ listing (`nq + 50`), whichever is lower:
            // exactly today's `override_listings` + `lowest_gil` behaviour.
            let nq = 100 + (r.recipe.item_result % 97) * 7;
            assert_eq!(r.price().unwrap(), (nq * 12 / 10).min(nq + 50));
        }
    }

    /// The characterization oracle. Regenerate ONLY if a phase changes the
    /// numbers on purpose: run with `--nocapture`, copy the printed tuples.
    #[test]
    fn price_rows_matches_recorded_oracle_on_fixture() {
        let rows = run(PriceSignal::SaleMedian, PriceSignal::ListingMin, false);
        let got: Vec<(i32, i32, i32, i32, i32, i32)> = rows
            .iter()
            .take(12)
            .map(|r| {
                (
                    r.recipe.key_id.0,
                    r.profit().unwrap(),
                    r.roi().unwrap(),
                    r.cost,
                    r.price().unwrap(),
                    r.tax().unwrap(),
                )
            })
            .collect();
        println!("ORACLE = {got:?}");
        // Recorded against `ShardsMode::ExcludeShards` actually excluding
        // crystals. The pre-fix numbers were taken while
        // `CRYSTAL_SEARCH_CATEGORY` pointed at 59 ("Catalysts"), so
        // `is_shard_item` never matched and the fixture's crystal
        // ingredients were priced into every cost despite the mode.
        const ORACLE: &[(i32, i32, i32, i32, i32, i32)] = &[
            (0, 114, 0, 0, 120, 6),
            (1, 203, 3383, 6, 220, 11),
            (2, 284, 1577, 18, 318, 16),
            (3, 452, 1965, 23, 500, 25),
            (4, 296, 1138, 26, 339, 17),
            (5, 446, 4955, 9, 479, 24),
            (6, 118, 437, 27, 153, 8),
            (7, 458, 1526, 30, 514, 26),
            (8, 127, 488, 26, 162, 9),
            (9, 670, 2161, 31, 738, 37),
            (10, 88, 338, 26, 120, 6),
            (11, 189, 675, 28, 229, 12),
        ];
        assert_eq!(got, ORACLE);
    }

    /// One row of the revenue projection: everything the sell-stat lookup
    /// produces that `price_rows_matches_recorded_oracle_on_fixture` cannot
    /// see.
    type RevProjection = (i32, Option<i32>, [Option<i32>; 4], bool, Option<i32>, bool);

    fn revenue_projection(rows: &[RecipeProfitData]) -> Vec<RevProjection> {
        rows.iter()
            .take(12)
            .map(|r| {
                (
                    r.recipe.key_id.0,
                    r.price(),
                    r.rev_alt,
                    r.fell_back(),
                    r.sell_median,
                    r.stat_hq,
                )
            })
            .collect()
    }

    /// The revenue-side characterization oracle, in the two fixture shapes
    /// that matter: every output has a sell-world listing (`WITH`), and no
    /// output has one (`WITHOUT`) — the spec's "includes items with no
    /// sell-world listing" parity case, which the default fixture cannot
    /// produce because it lists every output.
    ///
    /// Recorded at `c662eec0` (base `e3db0888`) before Phase F split the sell place from the
    /// sell world; regenerate ONLY if a phase moves these numbers on
    /// purpose (run with `--nocapture` and copy the printed tuples).
    #[test]
    fn default_sell_scope_preserves_revenue_and_tracks_the_winning_quality() {
        let with = revenue_projection(&run(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            false,
        ));
        let f = ProfitFormula::recipe_from_query(
            Some(PriceSignal::ListingMin),
            Some(PriceSignal::SaleMedian),
            None,
        );
        let without = revenue_projection(&run_with(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            &RunOpts {
                needs: needed_signals(&f, &SignalWants::default(), false),
                sell_listings: false,
                ..RunOpts::default()
            },
        ));
        println!("REVENUE_ORACLE_WITH = {with:?}");
        println!("REVENUE_ORACLE_WITHOUT = {without:?}");
        // Prices and fallback flags retain the pre-Phase-F oracle. The quality
        // fix intentionally changes stat_hq where the buy-side HQ fallback
        // (nq + 50) beats the sell world's NQ listing (nq * 1.2). Missing
        // same-quality history still leaves the median empty.
        //
        // Which recipes appear (and in what order) was re-recorded once
        // `ShardsMode::ExcludeShards` began excluding crystals: the earlier
        // rows were captured while `CRYSTAL_SEARCH_CATEGORY` pointed at 59
        // ("Catalysts"), so `is_shard_item` never matched and the fixture's
        // crystal ingredients were priced into every cost despite the mode.
        // Re-recorded for Task 1: a sale-stat revenue signal with no sale
        // row on the sell place is now `Unpriced` (price `None`) rather
        // than priced off the buy-scope listing that used to sit under
        // `rev_alt[SaleMedian]`'s `None` — rows 0, 1, 2, 6, 7, 9, 11 in
        // `WITH` had a listing fallback price before and have no price now.
        // The row set is unchanged: unpriced rows are kept and exempt from
        // the formula's drop rule, but only when the result can be sold at
        // all. Fixture recipe 0 is the sheet's empty placeholder (item 0),
        // so it is dropped under every signal and recipe 12 fills the
        // twelfth row as before.
        const WITH: &[RevProjection] = &[
            (1, None, [Some(220), None, None, None], false, None, false),
            (2, None, [Some(321), None, None, None], false, None, true),
            (
                3,
                Some(455),
                [Some(540), Some(440), Some(455), Some(459)],
                false,
                Some(455),
                false,
            ),
            (
                4,
                Some(294),
                [Some(346), Some(279), Some(294), Some(298)],
                false,
                Some(294),
                false,
            ),
            (
                5,
                Some(434),
                [Some(514), Some(419), Some(434), Some(438)],
                false,
                Some(434),
                false,
            ),
            (6, None, [Some(153), None, None, None], false, None, false),
            (7, None, [Some(556), None, None, None], false, None, true),
            (
                8,
                Some(140),
                [Some(162), Some(125), Some(140), Some(144)],
                false,
                Some(140),
                false,
            ),
            (9, None, [Some(825), None, None, None], false, None, true),
            (
                10,
                Some(105),
                [Some(120), Some(90), Some(105), Some(109)],
                false,
                Some(105),
                false,
            ),
            (11, None, [Some(229), None, None, None], false, None, false),
            (
                12,
                Some(378),
                [Some(447), Some(363), Some(378), Some(382)],
                false,
                Some(378),
                false,
            ),
        ];
        const WITHOUT: &[RevProjection] = &[
            (1, None, [None, None, None, None], false, None, false),
            (2, None, [None, None, None, None], false, None, false),
            (
                3,
                Some(455),
                [None, Some(440), Some(455), Some(459)],
                false,
                Some(455),
                false,
            ),
            (
                4,
                Some(294),
                [None, Some(279), Some(294), Some(298)],
                false,
                Some(294),
                false,
            ),
            (
                5,
                Some(434),
                [None, Some(419), Some(434), Some(438)],
                false,
                Some(434),
                false,
            ),
            (6, None, [None, None, None, None], false, None, false),
            (7, None, [None, None, None, None], false, None, false),
            (
                8,
                Some(140),
                [None, Some(125), Some(140), Some(144)],
                false,
                Some(140),
                false,
            ),
            (9, None, [None, None, None, None], false, None, false),
            (
                10,
                Some(105),
                [None, Some(90), Some(105), Some(109)],
                false,
                Some(105),
                false,
            ),
            (11, None, [None, None, None, None], false, None, false),
            (
                12,
                Some(378),
                [None, Some(363), Some(378), Some(382)],
                false,
                Some(378),
                false,
            ),
        ];
        assert_eq!(with.as_slice(), WITH);
        assert_eq!(without.as_slice(), WITHOUT, "no sell-world listing");
        assert!(
            without.iter().any(|(_, _, alt, ..)| alt[0].is_none()),
            "the WITHOUT shape must contain rows whose sell-world listing is absent, or it is not the parity case the spec asks for"
        );
    }

    /// `run_with`'s `else if wider { None }` arm — "the body was asked for
    /// and did not arrive" — which every other scope test skips: each one
    /// pairs `sell_scope: Some(..)` with `scope_bodies: true`. It is the
    /// state the amber banner exists for, so what the pass produces in it
    /// is a contract, not an accident: the alternative revenue cells go
    /// blank, Scope vs home reads `Unavailable` rather than a delta against
    /// a market that never answered, and the headline price still resolves
    /// — through `SignalView`'s base layer, i.e. the BUY scope, which is a
    /// different market from the one the strip, the picker heading and the
    /// live sentence all still name.
    #[test]
    fn a_sell_scope_body_that_never_arrived_falls_through_to_the_buy_scope() {
        let opts = |scope_bodies| RunOpts {
            needs: everything_wanted(PriceSignal::ListingMin),
            sell_scope: Some(Scope::Region),
            scope_bodies,
            ..RunOpts::default()
        };
        let failed = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &opts(false),
        );
        assert!(
            !failed.is_empty(),
            "the failed-body run must keep rows, or every assertion below is vacuous"
        );
        for r in &failed {
            assert_eq!(
                r.scope_vs_home,
                ScopeVsHome::Unavailable,
                "a market that never answered has no delta to show"
            );
            assert_eq!(
                r.rev_alt, [None; 4],
                "every alternative revenue cell reads \"—\": the sell place \
                 has no figure, and the buy scope's is not its figure"
            );
            assert!(
                r.fell_back(),
                "the selected signal did not come from the sell place"
            );
            // The fixture lists every item NQ at `100 + (id % 97) * 7` on
            // the buy scope, so the fall-through price is computable per
            // row rather than merely "some number".
            let out = r.recipe.item_result;
            assert_eq!(
                r.price().unwrap(),
                100 + (out % 97) * 7,
                "the price must come from the buy-scope base layer"
            );
        }
        // …and that is emphatically NOT the market the labels name. The
        // fixture's sell world lists the same outputs 20% higher, so had
        // the body arrived every one of these rows would carry a different
        // number under the same heading — which is the whole reason the
        // banner says which market missed.
        let arrived = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &opts(true),
        );
        let by_key: HashMap<i32, &RecipeProfitData> =
            arrived.iter().map(|r| (r.recipe.key_id.0, r)).collect();
        let mut compared = 0;
        for r in &failed {
            let Some(a) = by_key.get(&r.recipe.key_id.0) else {
                continue;
            };
            if a.rev_alt[PriceSignal::ListingMin.index()].is_none() {
                // `scope_fixture` leaves every third recipe out of the scope
                // map on purpose, so the arrived run fell through to the
                // same base layer this one did: the two agree by design and
                // comparing them would prove nothing either way.
                continue;
            }
            assert_ne!(
                (r.price().unwrap(), r.rev_alt),
                (a.price().unwrap(), a.rev_alt),
                "recipe {}: a missing body must not price like a present one",
                r.recipe.key_id.0
            );
            compared += 1;
        }
        assert!(
            compared > 0,
            "no shared row was actually present in the scope map, so nothing \
             above compared a missing body against a present one"
        );
    }

    /// Revenue follows the sell scope, and the fixture proves each surviving
    /// row actually discriminates. The classes are read off
    /// `rev_alt[ListingMin]` rather than off `market_price`: that entry is
    /// the bare scope-map lookup with no HQ clamp and no base fallback, so
    /// `None` means "absent from the scope map" and nothing else, while a
    /// price comparison cannot tell a fall-through from an undercut (the
    /// buy-scope NQ price is below the home price too).
    #[test]
    fn revenue_reads_the_sell_scope_and_every_class_of_row_says_so() {
        let li = PriceSignal::ListingMin.index();
        for signal in [PriceSignal::ListingMin, PriceSignal::SaleMedian] {
            let f =
                ProfitFormula::recipe_from_query(Some(PriceSignal::ListingMin), Some(signal), None);
            let needs = needed_signals(&f, &SignalWants::default(), false);
            let home = run_with(
                PriceSignal::ListingMin,
                signal,
                &RunOpts {
                    needs: needs.clone(),
                    ..RunOpts::default()
                },
            );
            let scoped = run_with(
                PriceSignal::ListingMin,
                signal,
                &RunOpts {
                    needs,
                    sell_scope: Some(Scope::Region),
                    scope_bodies: true,
                    ..RunOpts::default()
                },
            );
            let home_by_key: HashMap<i32, &RecipeProfitData> =
                home.iter().map(|r| (r.recipe.key_id.0, r)).collect();

            let (mut cheaper, mut dearer, mut fell_through) = (0, 0, 0);
            let (mut price_down, mut price_up) = (0, 0);
            for r in &scoped {
                let Some(h) = home_by_key.get(&r.recipe.key_id.0) else {
                    continue;
                };
                match (r.rev_alt[li], h.rev_alt[li]) {
                    (None, Some(_)) => {
                        fell_through += 1;
                        // Priceable via the base (buy-scope) listing layer
                        // — unless the row is unpriced outright (a
                        // sale-stat signal with no sale row anywhere for
                        // it), which is a real "no revenue" state this
                        // pattern does not rule out.
                        if let Some(rp) = r.price() {
                            assert!(
                                rp > 0,
                                "the base layer must keep a scope-missing row priceable"
                            );
                        }
                    }
                    (Some(s), Some(hh)) if s < hh => cheaper += 1,
                    (Some(s), Some(hh)) if s > hh => dearer += 1,
                    pair => panic!("{signal:?}: undiscriminating row {pair:?}"),
                }
                // An unpriced pair (no sale row for the selected stat) has
                // no headline price to compare.
                if let (Some(rp), Some(hp)) = (r.price(), h.price()) {
                    match rp.cmp(&hp) {
                        Ordering::Less => price_down += 1,
                        Ordering::Greater => price_up += 1,
                        Ordering::Equal => {}
                    }
                }
            }
            assert!(
                cheaper > 0 && dearer > 0,
                "{signal:?}: the fixture must move the scope lookup BOTH ways \
                 (cheaper {cheaper}, dearer {dearer}); a one-directional \
                 fixture cannot tell a scope lookup from a clamp"
            );
            assert!(
                fell_through > 0,
                "{signal:?}: no row was absent from the scope map"
            );
            assert!(
                price_down > 0 && price_up > 0,
                "{signal:?}: the headline price must move both ways too \
                 (down {price_down}, up {price_up})"
            );

            // `over` and `stats` are two separate fields of one
            // `SignalView`, and every count above moves with the listing
            // layer alone: verified by mutation, a build whose revenue
            // STATISTICS kept reading the sell world passes all of them.
            // Under a sale signal the sell place's own statistic is what
            // `quality()` returns for whichever quality carries it, so the
            // headline price can never sit above it - and reading the
            // world's unscaled statistic instead puts it there on the
            // halved (even-id) rows.
            if signal.sale_stat().is_some() {
                let mut priced_at_the_sell_places_statistic = 0;
                for r in &scoped {
                    let Some(stat) = r.rev_alt[signal.index()] else {
                        continue;
                    };
                    // A row with a sell-place statistic is priced (never
                    // unpriced: `unpriced` requires that statistic to be
                    // absent), so this unwrap is safe.
                    let price = r.price().unwrap();
                    assert!(
                        price <= stat,
                        "row {} priced at {} above its own sell-place {signal:?} of {stat}",
                        r.recipe.key_id.0,
                        price
                    );
                    priced_at_the_sell_places_statistic += usize::from(price == stat);
                }
                assert!(
                    priced_at_the_sell_places_statistic > 0,
                    "{signal:?}: no row priced AT the sell place's statistic, so the \
                     assertion above cannot see the statistics layer"
                );
            }
        }
    }

    /// Context stays on the sell world. Quality-specific fields may select
    /// its other quality when the wider market changes the winning price;
    /// item-wide velocity and the buy-side hop calculations do not move.
    #[test]
    fn home_context_uses_the_selected_quality_at_every_sell_scope() {
        let needs = everything_wanted(PriceSignal::ListingMin);
        let home = run_with(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            &RunOpts {
                needs: needs.clone(),
                scope: Some(BuyScope::Region),
                ..RunOpts::default()
            },
        );
        let scoped = run_with(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            &RunOpts {
                needs,
                scope: Some(BuyScope::Region),
                sell_scope: Some(Scope::Region),
                scope_bodies: true,
                ..RunOpts::default()
            },
        );
        let by_key: HashMap<i32, &RecipeProfitData> =
            home.iter().map(|r| (r.recipe.key_id.0, r)).collect();
        let home_stats = stats_index(&fixture(&fixture_recipes()).2);
        let mut compared = 0;
        for r in &scoped {
            let Some(h) = by_key.get(&r.recipe.key_id.0) else {
                continue;
            };
            compared += 1;
            assert_eq!(r.daily_sales, h.daily_sales, "{}", r.recipe.key_id.0);
            assert_eq!(r.avg_price, h.avg_price);
            let expected = home_stats.get(&(r.recipe.item_result, r.stat_hq));
            assert_eq!(r.units_sold, expected.map(|s| s.units_sold).unwrap_or(0));
            assert_eq!(r.vwap, expected.map(|s| s.vwap).unwrap_or(0));
            assert_eq!(
                r.last_sold_unix,
                expected.map(|s| s.last_sold_unix).unwrap_or(0)
            );
            assert_eq!(
                r.confidence,
                expected.map(|s| s.confidence).unwrap_or_default()
            );
            assert_eq!(
                r.hop, h.hop,
                "Hop gain is buy-side and prices home at the world"
            );
            assert_eq!(r.worlds, h.worlds);
        }
        assert!(compared > 20, "only {compared} rows compared");
    }

    /// The Price median tell is SUPPRESSED at a wider sell scope, not
    /// re-based. `price_note` compares the row's price against
    /// `sell_median`; move the price to a region and the two operands stop
    /// describing the same market, so the tell would read negative and red
    /// on nearly every row - caused by the user's own setting rather than
    /// by a suspicious listing. #1266 was merged to make that tell
    /// trustworthy; a page-wide false alarm is how a colour stops being
    /// read. The sub-line keeps its shape: `price_note` falls to
    /// `ListingFallback` or `None`.
    #[test]
    fn the_price_median_tell_is_suppressed_at_a_wider_sell_scope() {
        let f = ProfitFormula::recipe_from_query(
            Some(PriceSignal::ListingMin),
            Some(PriceSignal::SaleMedian),
            None,
        );
        let needs = needed_signals(&f, &SignalWants::default(), false);
        let home = run_with(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            &RunOpts {
                needs: needs.clone(),
                ..RunOpts::default()
            },
        );
        assert!(
            home.iter().any(|r| r.sell_median.is_some()),
            "the fixture must carry medians at the default scope, or this \
             test cannot tell suppression from an empty fixture"
        );
        let scoped = run_with(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            &RunOpts {
                needs,
                sell_scope: Some(Scope::Region),
                scope_bodies: true,
                ..RunOpts::default()
            },
        );
        assert!(
            scoped.iter().all(|r| r.sell_median.is_none()),
            "a wider sell scope must leave the median tell's operand empty"
        );
        // ...and the note therefore never carries a percentage. Unpriced
        // rows (no sale row for the widened scope's stat) have no price to
        // note at all.
        for r in &scoped {
            let Some(price) = r.price() else { continue };
            assert!(
                !matches!(
                    price_note(price, r.sell_median, r.fell_back()),
                    CellNote::VsMedian { .. } | CellNote::Troll { .. }
                ),
                "row {} still renders a median tell",
                r.recipe.key_id.0
            );
        }
    }

    /// Scope vs home: both places under one signal, both directions of
    /// sign, and every non-`Pair` state the design names.
    #[test]
    fn scope_vs_home_records_both_places_and_only_when_asked() {
        let wanted = NeededSignals {
            scope_vs_home: true,
            ..NeededSignals::default()
        };
        // Not asked for: never computed, whatever the scope.
        let quiet = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                sell_scope: Some(Scope::Region),
                scope_bodies: true,
                ..RunOpts::default()
            },
        );
        assert!(quiet.iter().all(|r| r.scope_vs_home == ScopeVsHome::Off));

        // Asked for, but the sell scope IS the world: nothing to compare,
        // and the whole column is `Off` (the header tooltip says why).
        let flat = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: wanted.clone(),
                ..RunOpts::default()
            },
        );
        assert!(flat.iter().all(|r| r.scope_vs_home == ScopeVsHome::Off));

        // Asked for at a wider scope: both directions appear, and a row the
        // scope map does not hold is `Unavailable`, never `Off`.
        let scoped = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: wanted,
                sell_scope: Some(Scope::Region),
                scope_bodies: true,
                ..RunOpts::default()
            },
        );
        assert!(scoped.iter().all(|r| r.scope_vs_home != ScopeVsHome::Off));
        let deltas: Vec<i32> = scoped
            .iter()
            .filter_map(|r| match r.scope_vs_home {
                ScopeVsHome::Pair { place, home, .. } => Some(place - home),
                _ => None,
            })
            .collect();
        assert!(!deltas.is_empty());
        assert!(
            deltas.iter().any(|d| *d < 0),
            "no row where the scope undercuts"
        );
        assert!(
            deltas.iter().any(|d| *d > 0),
            "no row where the scope is dearer"
        );
        assert!(
            scoped
                .iter()
                .any(|r| r.scope_vs_home == ScopeVsHome::Unavailable),
            "the fixture's third class must reach the Unavailable state"
        );
        // Every recorded pair has a real value on BOTH sides, and a listing
        // signal is one-sided so the percentage will be dropped in Task 4.
        assert!(scoped.iter().all(|r| match r.scope_vs_home {
            ScopeVsHome::Pair {
                place,
                home,
                two_sided,
            } => place > 0 && home > 0 && !two_sided,
            _ => true,
        }));

        // The two-sided half. Every `Pair` above is `ListingMin`, so
        // `two_sided` is `false` on all of them and `scope_vs_home_pct`
        // returns `None` every time: before this block BOTH coloured arms
        // of the percentage — the red one and, far more importantly, the
        // emerald one #1266's troll guard exists to police — were reached
        // only by hand-set rows. A sale signal is what makes the delta go
        // either way, and the fixture's parity split is what makes both
        // directions appear in one pass.
        let sale = run_with(
            PriceSignal::ListingMin,
            PriceSignal::SaleMedian,
            &RunOpts {
                needs: NeededSignals {
                    scope_vs_home: true,
                    ..NeededSignals::default()
                },
                sell_scope: Some(Scope::Region),
                scope_bodies: true,
                ..RunOpts::default()
            },
        );
        let pairs: Vec<ScopeVsHome> = sale
            .iter()
            .map(|r| r.scope_vs_home)
            .filter(|s| {
                matches!(
                    s,
                    ScopeVsHome::Pair {
                        two_sided: true,
                        ..
                    }
                )
            })
            .collect();
        assert!(
            !pairs.is_empty(),
            "a sale revenue signal must produce two-sided pairs"
        );
        let pcts: Vec<f32> = pairs.iter().filter_map(|s| scope_vs_home_pct(*s)).collect();
        assert!(
            pcts.iter().any(|p| *p > 0.0),
            "no row reaches the EMERALD arm of the percentage — the one the \
             troll guard polices, and the one Phase E2 shipped inverted"
        );
        assert!(
            pcts.iter().any(|p| *p < 0.0),
            "no row reaches the red arm of the percentage"
        );
    }

    fn row(key: i32, profit: i32, roi: i32, daily: f32, world: i32) -> Arc<RecipeProfitData> {
        let recipe = fixture_recipes()
            .into_iter()
            .find(|r| r.key_id.0 == key)
            .expect("fixture recipe");
        Arc::new(RecipeProfitData {
            listing_assessment: ListingAssessment::Unverified,
            stats_failed: StatFailures::default(),
            recipe,
            revenue: Revenue::Priced {
                price: 2,
                fell_back: false,
            },
            line: Some(ProfitLine {
                revenue: 2,
                tax: 0,
                cost: 1,
                profit,
                roi,
            }),
            cost: 1,
            cheapest_world_id: world,
            breakdown: Arc::default(),
            daily_sales: daily,
            avg_price: 0,
            total_sales: 0,
            required_level: 1,
            last_sold_unix: 0,
            units_sold: 0,
            has_sell_stats: false,
            sold_in_window: false,
            window_last_sold_unix: None,
            vwap: 0,
            vwap_pct: None,
            confidence: ConfidenceBand::Unknown,
            stat_hq: false,
            cost_alt: [None; 4],
            rev_alt: [None; 4],
            sell_median: None,
            unpriced: 0,
            hop: None,
            worlds: None,
            scope_vs_home: ScopeVsHome::Off,
            price_is_sell_world: true,
            rev_gil: None,
            cost_gil: None,
            revenue_world_id: world,
        })
    }

    #[test]
    fn sort_recipes_is_pure_with_a_key_tiebreak() {
        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(4)
            .map(|r| r.key_id.0)
            .collect();
        // The two profit-200 rows are fed in DESCENDING key order, so a
        // stable sort without the key-id tiebreak would emit them the other
        // way round and this test would fail.
        let rows = vec![
            row(keys[0], 100, 10, 1.0, 7),
            row(keys[1], 300, 30, 0.5, 8),
            row(keys[3], 200, 5, 3.0, 9),
            row(keys[2], 200, 20, 2.0, 7),
        ];
        let out = sort_recipes(&rows, SortMode::Profit, SortDir::Desc, None);
        // Every row kept (the grid filters); ties broken by key id
        // ascending; indexes renumbered.
        let got: Vec<(usize, i32, i32)> = out
            .iter()
            .map(|(i, r)| (*i, r.profit().unwrap(), r.recipe.key_id.0))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 300, keys[1]),
                (1, 200, keys[2]),
                (2, 200, keys[3]),
                (3, 100, keys[0])
            ]
        );
        // Ascending flips the order but keeps the same tiebreak direction.
        let out = sort_recipes(&rows, SortMode::Profit, SortDir::Asc, None);
        assert_eq!(out[1].1.profit().unwrap(), 200);
        assert_eq!(out[1].1.recipe.key_id.0, keys[2]);
    }

    fn unpriced_row(key: i32, daily: f32) -> Arc<RecipeProfitData> {
        let mut r = Arc::try_unwrap(row(key, 0, 0, daily, 1)).ok().unwrap();
        r.revenue = Revenue::Unpriced;
        r.line = None;
        Arc::new(r)
    }

    /// An unpriced row has nothing to rank: it trails every priced row
    /// whatever the header points at, in both directions — even under
    /// Velocity, where its own daily rate would otherwise put it first.
    #[test]
    fn unpriced_rows_sort_last_under_every_mode_and_direction() {
        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(3)
            .map(|r| r.key_id.0)
            .collect();
        let rows = vec![
            unpriced_row(keys[0], 9.0),
            row(keys[1], 100, 10, 1.0, 7),
            row(keys[2], 300, 30, 0.5, 8),
        ];
        let modes = [
            SortMode::Profit,
            SortMode::Roi,
            SortMode::Price,
            SortMode::Tax,
            SortMode::Velocity,
            SortMode::CostPerUnit,
            SortMode::ProfitPerDay,
            SortMode::LastSold,
        ];
        for (i, mode) in modes.into_iter().enumerate() {
            for dir in [SortDir::Asc, SortDir::Desc] {
                let out = sort_recipes(&rows, mode, dir, None);
                assert_eq!(
                    out.last().unwrap().1.recipe.key_id.0,
                    keys[0],
                    "mode #{i} {dir:?}: the unpriced row must be last"
                );
                assert!(out[..2].iter().all(|(_, r)| r.line.is_some()));
            }
        }
        // Priced rows still order among themselves.
        let out = sort_recipes(&rows, SortMode::Profit, SortDir::Desc, None);
        assert_eq!(out[0].1.profit(), Some(300));
        assert_eq!(out[1].1.profit(), Some(100));
    }

    /// The old row-filter keys are read as the grid's metric filters on the
    /// columns they always measured, so every bookmark keeps its rows: an
    /// inclusive floor, and a location filter that drops unknown worlds
    /// because their cell is `Missing`.
    #[test]
    fn legacy_filter_keys_resolve_to_grid_metrics() {
        use crate::components::virtual_grid::metrics::MetricFilter;
        use leptos_router::params::ParamsMap;
        let mut query = ParamsMap::new();
        query.insert("profit", "200".into());
        query.insert("roi", "abc".into());
        query.insert("min-sales", "0.5".into());
        query.insert("listing-world", "Gilgamesh".into());
        let filters = resolve_filters(&query, &recipe_filter_aliases());
        let floor = filters.get("profit").expect("profit alias");
        assert_eq!(floor.op, FilterOp::Gte);
        assert_eq!(floor.matches(&GridValue::Number(200.0), false), Some(true));
        assert_eq!(floor.matches(&GridValue::Number(199.0), false), Some(false));
        assert!(
            !filters.contains_key("roi"),
            "an unparseable integer is no filter"
        );
        assert_eq!(filters.get("daily-sales").unwrap().value, "0.5");
        for unlimited in ["0", "", "-1", "NaN"] {
            let mut unlimited_query = ParamsMap::new();
            unlimited_query.insert("min-sales", unlimited.into());
            assert!(
                resolve_filters(&unlimited_query, &recipe_filter_aliases()).is_empty(),
                "min-sales={unlimited} must not create a threshold"
            );
        }
        let world: &MetricFilter = filters.get("listing-world").unwrap();
        assert_eq!(world.op, FilterOp::Eq);
        assert_eq!(
            world.matches(&GridValue::Text("Gilgamesh".into()), false),
            Some(true)
        );
        assert_eq!(world.matches(&GridValue::Missing, false), Some(false));
        // An explicit grid entry wins over its alias.
        query.insert(
            "gf",
            serde_json::json!({"profit": {"op": "lte", "value": "50"}}).to_string(),
        );
        let filters = resolve_filters(&query, &recipe_filter_aliases());
        assert_eq!(filters.get("profit").unwrap().op, FilterOp::Lte);
    }

    #[test]
    fn signal_columns_have_unique_ids_and_sort_tokens() {
        let mut ids: Vec<&str> = RECIPE_COLUMNS
            .iter()
            .map(|c| c.id)
            .filter(|i| !i.is_empty())
            .collect();
        let mut sorts: Vec<&str> = RECIPE_COLUMNS
            .iter()
            .map(|c| c.sort_id)
            .filter(|i| !i.is_empty())
            .collect();
        let (n_ids, n_sorts) = (ids.len(), sorts.len());
        ids.sort_unstable();
        ids.dedup();
        sorts.sort_unstable();
        sorts.dedup();
        assert_eq!((ids.len(), sorts.len()), (n_ids, n_sorts));
        assert_eq!(n_ids, 25);
        assert_eq!(
            n_sorts, 27,
            "the eleven sorts at HEAD, the ten signal and hop columns, E2's three, \
             F's Scope vs home and #1331's gil pair; listing world/dc, trend and \
             drift do not sort"
        );
        assert!(RECIPE_COLUMNS.iter().all(|c| c.lab.is_none()));
    }

    /// `scope_row` returns a `RecipeRow`, i.e. `Arc<RecipeProfitData>`, the
    /// way `hop_row` and `price_row` do: every cell fn takes `&RecipeRow`,
    /// and `compare_recipes` takes `&RecipeProfitData`, which `&Arc<T>`
    /// deref-coerces into.
    fn scope_row(key: i32, state: ScopeVsHome) -> RecipeRow {
        let mut r = Arc::try_unwrap(row(key, 0, 0, 1.0, 1)).ok().unwrap();
        r.scope_vs_home = state;
        Arc::new(r)
    }

    fn pair(place: i32, home: i32, two_sided: bool) -> ScopeVsHome {
        ScopeVsHome::Pair {
            place,
            home,
            two_sided,
        }
    }

    /// Scope vs home renders the delta, its percent against the home value,
    /// and nothing at all when there is no pair. The sort key is the same
    /// delta, and it sorts none-last in both directions like every other
    /// optional-value column on this page.
    #[test]
    fn scope_vs_home_cell_and_sort_read_the_same_delta() {
        let ctx = test_ctx();
        let cheaper = scope_row(1, pair(900, 1_000, true));
        let dearer = scope_row(2, pair(1_100, 1_000, true));
        let off = scope_row(3, ScopeVsHome::Off);
        let missing = scope_row(4, ScopeVsHome::Unavailable);
        assert_eq!(
            cell_scope_vs_home(&cheaper, &ctx),
            CellValue::SignedGil {
                delta: Some(-100),
                pct: Some(-10.0),
                unavailable: false,
            }
        );
        assert_eq!(
            cell_scope_vs_home(&dearer, &ctx),
            CellValue::SignedGil {
                delta: Some(100),
                pct: Some(10.0),
                unavailable: false,
            }
        );
        assert_eq!(
            cell_scope_vs_home(&off, &ctx),
            CellValue::SignedGil {
                delta: None,
                pct: None,
                unavailable: false,
            }
        );
        assert_eq!(
            cell_scope_vs_home(&missing, &ctx),
            CellValue::SignedGil {
                delta: None,
                pct: None,
                unavailable: true,
            },
            "a dash that could have been a figure says so"
        );
        assert_eq!(scope_vs_home_delta(&cheaper), Some(-100));
        assert_eq!(scope_vs_home_delta(&off), None);
        assert_eq!(scope_vs_home_delta(&missing), None);

        for dir in [SortDir::Asc, SortDir::Desc] {
            assert_eq!(
                compare_recipes(SortMode::ScopeVsHome, dir, &cheaper, &missing, None),
                Ordering::Less,
                "a row with no pair sorts last whichever way the header points"
            );
            assert_eq!(
                compare_recipes(SortMode::ScopeVsHome, dir, &missing, &dearer, None),
                Ordering::Greater
            );
        }
        assert_eq!(
            compare_recipes(
                SortMode::ScopeVsHome,
                SortDir::Desc,
                &dearer,
                &cheaper,
                None
            ),
            Ordering::Less,
            "descending puts the biggest gain first"
        );
        assert_eq!(SortMode::ScopeVsHome.default_dir(), SortDir::Desc);
    }

    /// Phase E2 shipped a coloured percentage whose GREEN arm meant "do not
    /// trust this figure", and #1266 corrected it with a display ceiling
    /// and a troll guard. Scope vs home inherits both rather than
    /// re-earning them:
    ///
    /// * under a listing signal the delta is structurally <= 0, so the
    ///   percentage is dropped and the cell renders uncoloured — a
    ///   permanently red stripe in the codebase's warning colour teaches
    ///   players to ignore the colour;
    /// * a scope figure 50x the home one is not a finding, it is a thin or
    ///   laundered home median, and `is_troll_listing` is the same helper
    ///   `price_note` gates on;
    /// * anything below that is clamped to the same ceiling that exists
    ///   because prod rendered "+399900%".
    #[test]
    fn scope_vs_home_never_paints_a_thin_home_median_green() {
        let ctx = test_ctx();
        let pct_of = |r: &RecipeRow| match cell_scope_vs_home(r, &ctx) {
            CellValue::SignedGil { pct, .. } => pct,
            other => panic!("{other:?}"),
        };
        // One-sided: the listing signal. The gil delta survives, the
        // percentage does not.
        let listing = scope_row(1, pair(900, 1_000, false));
        assert_eq!(scope_vs_home_delta(&listing), Some(-100));
        assert_eq!(pct_of(&listing), None);
        // Troll-shaped: the only way this column renders green.
        let thin = scope_row(2, pair(100_000, 100, true));
        assert!(is_troll_listing(100_000, 100));
        assert_eq!(
            pct_of(&thin),
            None,
            "a home figure the analyzer would not price against must not be \
             the baseline for an emerald percentage"
        );
        assert_eq!(scope_vs_home_delta(&thin), Some(99_900));
        // Below the troll multiple, the ceiling still applies.
        let big = scope_row(3, pair(2_000, 100, true));
        assert!(!is_troll_listing(2_000, 100));
        assert_eq!(pct_of(&big), Some(VS_MEDIAN_DISPLAY_CEILING_PCT));
        // And an ordinary figure is untouched.
        assert_eq!(pct_of(&scope_row(4, pair(1_100, 1_000, true))), Some(10.0));
    }

    /// Task 3 suppressed the 7-day VWAP percentage at a wider sell scope
    /// because its numerator (`market_price`) follows the sell scope while
    /// its denominator is the sell world's own figure. The 30-day twin has
    /// the identical mismatch, one body later: `cell_vwap_30` divides the
    /// same `market_price` by a VWAP from the 30-day sell-WORLD payload. It
    /// cannot be suppressed in the pass — that body is client-only and
    /// lands after the rows are priced — so the row carries the one bit the
    /// cell needs.
    ///
    /// The absolute VWAP survives in both cases: it is a sell-world figure
    /// and its column says so. Only the comparison moves.
    #[test]
    fn the_30_day_vwap_percentage_is_suppressed_at_a_wider_sell_scope() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            let key = fixture_recipes()[0].key_id.0;
            let mut home = Arc::try_unwrap(row(key, 0, 0, 1.0, 1)).ok().unwrap();
            home.revenue = Revenue::Priced {
                price: 150,
                fell_back: false,
            };
            let item = home.recipe.item_result;
            let mut scoped = home.clone();
            scoped.price_is_sell_world = false;
            let index: StatsIndex = [((item, false), stats_row(item, false, 9, 100))]
                .into_iter()
                .collect();
            let store: LateStats = RwSignal::new(Some(Arc::new(index)));
            let ctx = CellCtx {
                stats_30: Some(store),
                ..test_ctx()
            };
            assert!(
                home.price_is_sell_world,
                "the default fixture row must be the un-scoped case, or this \
                 test cannot tell suppression from an empty comparison"
            );
            assert_eq!(
                cell_vwap_30(&Arc::new(home), &ctx),
                CellValue::LateGilWithPct(Enrich::Ready((100, Some(50.0)))),
                "on the sell world the percentage is 150 against 100"
            );
            assert_eq!(
                cell_vwap_30(&Arc::new(scoped), &ctx),
                CellValue::LateGilWithPct(Enrich::Ready((100, None))),
                "at a wider sell scope the VWAP stays and the percentage goes"
            );
        });
    }

    fn hop_row(key: i32, hop: Option<HopGain>, alt: Option<i32>) -> Arc<RecipeProfitData> {
        let mut r = Arc::try_unwrap(row(key, 0, 0, 1.0, 1)).ok().unwrap();
        r.hop = hop;
        r.cost_alt[PriceSignal::SaleMedian.index()] = alt;
        Arc::new(r)
    }

    /// `Needed` / `Unavailable` (and an unrun alt signal) sort last in both
    /// directions; `HopWorlds` defaults ascending.
    #[test]
    fn hop_needed_sorts_last_both_directions() {
        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(4)
            .map(|r| r.key_id.0)
            .collect();
        let rows = vec![
            hop_row(keys[0], Some(HopGain::Gain(5)), Some(300)),
            hop_row(keys[1], Some(HopGain::Needed), None),
            hop_row(keys[2], Some(HopGain::Gain(-3)), Some(100)),
            hop_row(keys[3], Some(HopGain::Unavailable), Some(200)),
        ];
        let order = |mode: SortMode, dir: SortDir| -> Vec<i32> {
            sort_recipes(&rows, mode, dir, None)
                .into_iter()
                .map(|(_, r)| r.recipe.key_id.0)
                .collect()
        };
        assert_eq!(
            order(SortMode::HopGain, SortDir::Desc),
            vec![keys[0], keys[2], keys[1], keys[3]]
        );
        assert_eq!(
            order(SortMode::HopGain, SortDir::Asc),
            vec![keys[2], keys[0], keys[1], keys[3]]
        );
        let median = SortMode::CostSignal(PriceSignal::SaleMedian);
        assert_eq!(
            order(median, SortDir::Asc),
            vec![keys[2], keys[3], keys[0], keys[1]]
        );
        assert_eq!(
            order(median, SortDir::Desc),
            vec![keys[0], keys[3], keys[2], keys[1]]
        );
        // The pre-existing modes still flip whole.
        assert_eq!(order(SortMode::Profit, SortDir::Desc).len(), 4);
    }

    #[test]
    fn delta_pct_math() {
        assert_eq!(delta_pct(Some(138), 100), Some(38.0));
        assert_eq!(delta_pct(Some(50), 100), Some(-50.0));
        assert_eq!(delta_pct(None, 100), None);
        assert_eq!(
            delta_pct(Some(0), 100),
            None,
            "an unpriced alt has no delta"
        );
        assert_eq!(delta_pct(Some(100), 0), None);
        assert_eq!(
            delta_pct(Some(100), 100),
            None,
            "the duplicate column shows no +0%"
        );
    }

    fn price_row(key: i32, price: i32, median: Option<i32>, fell_back: bool) -> RecipeRow {
        let mut r = Arc::try_unwrap(row(key, 0, 0, 1.0, 1)).ok().unwrap();
        r.revenue = Revenue::Priced { price, fell_back };
        r.line = r.line.map(|l| ProfitLine {
            revenue: price,
            ..l
        });
        r.sell_median = median;
        Arc::new(r)
    }

    #[test]
    fn the_price_note_always_carries_the_median_tell() {
        let key = fixture_recipes()[0].key_id.0;
        let ctx = test_ctx();
        // A price of 138 against a median of 100 is 38% ABOVE it: positive,
        // and green. (The other orientation — the median measured against
        // the price — would paint a fake-low listing green.)
        assert_eq!(
            cell_price(&price_row(key, 138, Some(100), false), &ctx),
            CellValue::GilWithNote {
                amount: Some(138),
                note: CellNote::VsMedian {
                    listing: false,
                    pct: 38.0
                }
            }
        );
        // Below the median, and the listing tell keeps its place in front.
        assert_eq!(
            cell_price(&price_row(key, 75, Some(100), true), &ctx),
            CellValue::GilWithNote {
                amount: Some(75),
                note: CellNote::VsMedian {
                    listing: true,
                    pct: -25.0
                }
            }
        );
        // The two four-percent cases, spelled out with the colour each
        // renders, because the sign is the whole decision here: a listing
        // cheaper than the median is the warning (red), a listing dearer
        // than it reads positive (emerald).
        let colour = |v: CellValue| match v {
            CellValue::GilWithNote {
                note: CellNote::VsMedian { pct, .. },
                ..
            } => signed_delta_class(Some(pct), DELTA_DEAD_BAND_PCT),
            other => panic!("expected a median tell, got {other:?}"),
        };
        assert_eq!(
            colour(cell_price(&price_row(key, 960, Some(1000), false), &ctx)),
            "text-negative",
            "960 against a median of 1000 is -4%: the suspiciously cheap \
             listing is the warning, not the good news"
        );
        assert_eq!(
            colour(cell_price(&price_row(key, 1040, Some(1000), false), &ctx)),
            "text-positive",
            "1040 against a median of 1000 is +4%"
        );
        // No sale history on the sell world: Phase D's note, unchanged.
        assert_eq!(
            cell_price(&price_row(key, 100, None, true), &ctx),
            CellValue::GilWithNote {
                amount: Some(100),
                note: CellNote::ListingFallback
            }
        );
        // Price IS the median (the median basis): no "+0%" tell.
        assert_eq!(
            cell_price(&price_row(key, 100, Some(100), false), &ctx),
            CellValue::GilWithNote {
                amount: Some(100),
                note: CellNote::None
            }
        );
    }

    /// The tell reads `sell_median` — the quality-matched 7-day median — and
    /// nothing else. `rev_alt[SaleMedian]` is the cheaper-of-both-qualities
    /// figure behind the "Sale median (7d)" column, and feeding it to this
    /// comparison is exactly the #1264 defect: it is still populated here,
    /// and it must not produce a tell.
    #[test]
    fn the_median_tell_ignores_the_cheapest_quality_column() {
        let key = fixture_recipes()[0].key_id.0;
        let ctx = test_ctx();
        let mut r = Arc::try_unwrap(row(key, 0, 0, 1.0, 1)).ok().unwrap();
        r.revenue = Revenue::Priced {
            price: 40_000_000,
            fell_back: false,
        };
        // The alternative-revenue column's basis: present, and wildly below
        // the price. Under #1264 this alone rendered "+399900%" in emerald.
        r.rev_alt[PriceSignal::SaleMedian.index()] = Some(10_000);
        r.sell_median = None;
        assert_eq!(
            cell_price(&Arc::new(r), &ctx),
            CellValue::GilWithNote {
                amount: Some(40_000_000),
                note: CellNote::None
            },
            "no quality-matched median means no tell, whatever rev_alt holds"
        );
    }

    /// Above the median is not unbounded good news. At 50x — the multiple
    /// `is_troll_listing` already refuses to price against — the percentage
    /// gives way to the warning; below that it is clamped, for the reason
    /// ROI is.
    #[test]
    fn a_price_far_above_the_median_warns_instead_of_reading_emerald() {
        let key = fixture_recipes()[0].key_id.0;
        let ctx = test_ctx();
        let note =
            |price, median| match cell_price(&price_row(key, price, Some(median), false), &ctx) {
                CellValue::GilWithNote { note, .. } => note,
                other => panic!("expected a note, got {other:?}"),
            };
        // The prod row that prompted this: Agate Ring of Slaying, priced
        // 40,000,000 against a ~10,000 median. 4000x, so: the warning.
        assert_eq!(note(40_000_000, 10_000), CellNote::Troll { listing: false });
        // `is_troll_listing` is a strict `>`, so exactly 50x is still a
        // percentage — clamped, because +4900% is not a figure anyone acts
        // on — and 50x plus one gil is the warning.
        assert_eq!(
            note(50_000, 1_000),
            CellNote::VsMedian {
                listing: false,
                pct: VS_MEDIAN_DISPLAY_CEILING_PCT
            }
        );
        assert_eq!(note(50_001, 1_000), CellNote::Troll { listing: false });
        assert_eq!(
            note(11_000, 1_000),
            CellNote::VsMedian {
                listing: false,
                pct: VS_MEDIAN_DISPLAY_CEILING_PCT
            },
            "+1000% clamps"
        );
        // Inside the ceiling nothing is touched. (Compared with a tolerance:
        // `delta_pct` divides in f32, so a figure this large is not exactly
        // representable and an equality here would pin a rounding artefact,
        // not the behaviour.)
        let pct_of = |price, median| match note(price, median) {
            CellNote::VsMedian { pct, .. } => pct,
            other => panic!("expected a percentage, got {other:?}"),
        };
        let under = pct_of(10_980, 1_000);
        assert!(
            (under - 998.0).abs() < 0.01,
            "just under the ceiling is untouched, got {under}"
        );
        // The clamp really is one-sided: the low side cannot reach it,
        // because the numerator is a positive price over a positive median.
        assert_eq!(pct_of(1, 100), -99.0);
        // The listing tell keeps its place in front of the warning.
        assert_eq!(
            cell_price(&price_row(key, 40_000_000, Some(10_000), true), &ctx),
            CellValue::GilWithNote {
                amount: Some(40_000_000),
                note: CellNote::Troll { listing: true }
            }
        );
    }

    #[test]
    fn suspicious_listing_filter_hides_high_velocity_trolls_and_can_be_cleared() {
        // Ruthenium-shaped: sales velocity can be perfectly healthy while the
        // only current listing asks thousands of times the realized price.
        let assessment = assess_listing(
            PriceSignal::ListingMin,
            40_000_000,
            Some(40_000_000),
            Some(10_000),
        );
        assert_eq!(assessment, ListingAssessment::Suspicious);
        assert!(!listing_visible(assessment, true));
        assert!(listing_visible(assessment, false));
        let rows = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                suspicious_outputs: true,
                ..RunOpts::default()
            },
        );
        assert!(!rows.is_empty());
        for row in &rows {
            assert!(
                row.daily_sales >= 1.0,
                "ordinary velocity defaults cannot remove this row"
            );
            assert_eq!(row.listing_assessment, ListingAssessment::Suspicious);
            assert!(!listing_visible(row.listing_assessment, true));
            assert!(listing_visible(row.listing_assessment, false));
        }
        assert_eq!(
            assess_listing(PriceSignal::ListingMin, 50_000, Some(50_000), Some(1_000)),
            ListingAssessment::Supported
        );
        assert_eq!(
            assess_listing(PriceSignal::ListingMin, 50_001, Some(50_001), Some(1_000)),
            ListingAssessment::Suspicious
        );
    }

    #[test]
    fn suspicious_listing_filter_preserves_unknown_or_mismatched_evidence() {
        for (listing, median) in [
            (Some(40_000_000), None),
            (Some(40_000_000), Some(0)),
            (None, Some(10_000)),
            (Some(20_000), Some(10_000)),
        ] {
            let assessment = assess_listing(PriceSignal::ListingMin, 40_000_000, listing, median);
            assert_eq!(assessment, ListingAssessment::Unverified);
            assert!(listing_visible(assessment, true));
        }
        let history = assess_listing(
            PriceSignal::SaleMedian,
            40_000_000,
            Some(40_000_000),
            Some(10_000),
        );
        assert_eq!(history, ListingAssessment::NotListing);
        assert!(listing_visible(history, true));
    }

    #[test]
    fn upstream_sort_is_skipped_only_when_grid_values_cannot_be_pending() {
        for id in ["profit", "roi", "cost", "price"] {
            assert!(grid_owns_settled_recipe_sort(Some(&format!("grid:{id}"))));
        }
        for token in [
            None,
            Some("profit"),
            Some("grid:volume-30d"),
            Some("grid:market-sale-median"),
            Some("grid:daily-sales"),
            Some("grid:unknown"),
        ] {
            assert!(!grid_owns_settled_recipe_sort(token));
        }
    }

    #[test]
    fn shared_market_subject_uses_exact_home_quality_not_scoped_revenue() {
        let mut row = (*price_row(
            fixture_recipes()[0].key_id.0,
            40_000_000,
            Some(10_000),
            false,
        ))
        .clone();
        row.stat_hq = true;
        row.revenue_world_id = 999;
        row.rev_alt[PriceSignal::ListingMin.index()] = Some(40_000_000);
        let home = CheapestListingsMap::from(CheapestListings {
            cheapest_listings: [false, true]
                .map(|hq| CheapestListingItem {
                    item_id: row.recipe.item_result,
                    hq,
                    cheapest_price: if hq { 500 } else { 100 },
                    world_id: 3,
                })
                .to_vec(),
        });
        let subject = recipe_market_subject(&row, Some(&home));
        assert!(subject.hq);
        assert_eq!(subject.listing_price, Some(500));
        assert_eq!(subject.world_id, 3);
        let unknown = recipe_market_subject(&row, None);
        assert_eq!(unknown.listing_price, None);
        assert_eq!(unknown.world_id, 0);
    }

    #[test]
    fn pricing_pass_assesses_only_history_for_the_priced_quality_and_market() {
        let recipes = fixture_recipes();
        let (buy, sell, stats) = fixture(&recipes);
        let stats = stats_index(&stats);
        for scope in [Scope::World, Scope::Region] {
            let (scope_listings, scope_stats) = scope_fixture(&recipes, &buy, &sell, &stats);
            let (expected_listings, expected_stats) = if scope == Scope::World {
                (&sell, &stats)
            } else {
                (&scope_listings, &scope_stats)
            };
            let rows = run_with(
                PriceSignal::ListingMin,
                PriceSignal::ListingMin,
                &RunOpts {
                    sell_scope: Some(scope),
                    scope_bodies: true,
                    ..RunOpts::default()
                },
            );
            assert!(!rows.is_empty());
            for row in rows {
                let listings = expected_listings.find_matching_listings(row.recipe.item_result);
                let listing = if row.stat_hq {
                    listings.hq
                } else {
                    listings.lq
                }
                .map(|l| l.price);
                let median = expected_stats
                    .get(&(row.recipe.item_result, row.stat_hq))
                    .map(|s| s.median_price);
                assert_eq!(
                    row.listing_assessment,
                    assess_listing(
                        PriceSignal::ListingMin,
                        row.price().unwrap(),
                        listing,
                        median
                    )
                );
            }
        }
    }

    fn test_ctx() -> CellCtx {
        CellCtx {
            now_unix: 1_700_000_000,

            capped_cost: [false; 4],
            sparklines: None,
            stats_30: None,
            stats_30_unavailable: None,
        }
    }

    fn stats_row(item_id: i32, hq: bool, units_sold: u64, vwap: i32) -> ItemSaleStats {
        ItemSaleStats {
            item_id,
            hq,
            units_sold,
            vwap,
            ..Default::default()
        }
    }

    /// Profit/day is the row's profit times the 7-day rollup rate, computed
    /// in the cell and in the comparator from the same helper — no field,
    /// no fetch.
    #[test]
    fn profit_per_day_is_profit_times_the_rollup_rate() {
        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(2)
            .map(|r| r.key_id.0)
            .collect();
        let fast = row(keys[0], 1_000, 0, 3.0, 1);
        let slow = row(keys[1], 1_000, 0, 0.25, 1);
        assert_eq!(
            cell_profit_per_day(&fast, &test_ctx()),
            CellValue::Gil(3_000)
        );
        assert_eq!(cell_profit_per_day(&slow, &test_ctx()), CellValue::Gil(250));
        let out = sort_recipes(&[slow, fast], SortMode::ProfitPerDay, SortDir::Desc, None);
        assert_eq!(
            out.iter()
                .map(|(_, r)| r.recipe.key_id.0)
                .collect::<Vec<_>>(),
            vec![keys[0], keys[1]],
            "the faster seller ranks first even at equal profit"
        );
    }

    /// A 30-day sort reads as Profit until the client-only body lands, then
    /// orders by the 30-day figure with the rows the body knows nothing
    /// about last in both directions.
    #[test]
    fn thirty_day_sorts_fall_back_to_profit_until_the_body_lands() {
        assert_eq!(
            effective_sort_mode(SortMode::Volume30, false),
            SortMode::Profit
        );
        assert_eq!(
            effective_sort_mode(SortMode::Vwap30, false),
            SortMode::Profit
        );
        assert_eq!(
            effective_sort_mode(SortMode::Volume30, true),
            SortMode::Volume30
        );
        assert_eq!(
            effective_sort_mode(SortMode::Profit, false),
            SortMode::Profit
        );

        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(3)
            .map(|r| r.key_id.0)
            .collect();
        let rows = vec![
            row(keys[0], 10, 0, 1.0, 1),
            row(keys[1], 20, 0, 1.0, 1),
            row(keys[2], 30, 0, 1.0, 1),
        ];
        // Three recipes, three distinct output items: without that the two
        // index rows below would collide and the ordering would be an
        // accident.
        let outputs: HashSet<i32> = rows.iter().map(|r| r.recipe.item_result).collect();
        assert_eq!(outputs.len(), 3, "the fixture rows price distinct items");
        let mut index: StatsIndex = StatsIndex::new();
        index.insert(
            (rows[0].recipe.item_result, false),
            stats_row(rows[0].recipe.item_result, false, 500, 100),
        );
        index.insert(
            (rows[1].recipe.item_result, false),
            stats_row(rows[1].recipe.item_result, false, 900, 200),
        );
        // rows[2] is not in the 30-day body at all.
        let order = |dir, index: Option<&StatsIndex>| {
            sort_recipes(&rows, SortMode::Volume30, dir, index)
                .into_iter()
                .map(|(_, r)| r.recipe.key_id.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order(SortDir::Desc, Some(&index)),
            vec![keys[1], keys[0], keys[2]]
        );
        assert_eq!(
            order(SortDir::Asc, Some(&index)),
            vec![keys[0], keys[1], keys[2]]
        );
        // No body yet: profit order, not "every row equal".
        assert_eq!(order(SortDir::Desc, None), vec![keys[2], keys[1], keys[0]]);
        // A failed fetch stores an empty index: still profit order, never
        // the recipe-id order an all-`None` comparison would leave behind.
        assert_eq!(
            order(SortDir::Desc, Some(&StatsIndex::new())),
            vec![keys[2], keys[1], keys[0]]
        );
    }

    /// The lazy pair is unreachable from a URL and unreachable from a
    /// header click: no `?sort=` token, `Sortability::LazyNever`.
    #[test]
    fn the_lazy_columns_never_sort() {
        for id in [COL_TREND, COL_DRIFT] {
            let col = RECIPE_COLUMNS
                .iter()
                .find(|c| c.id == id)
                .expect("column in the table");
            assert_eq!(col.sort, Sortability::LazyNever, "{id}");
            assert!(col.sort_id.is_empty(), "{id}");
        }
        assert!("trend".parse::<SortMode>().is_err());
        assert!("drift".parse::<SortMode>().is_err());
    }

    /// A `LazyNever` column with a second header line takes the grid's
    /// *unsortable* two-line arm, which emits two bare `<span>`s.
    /// `SortableHeaderCell` appends `flex flex-col justify-center gap-0.5`
    /// for its own two-line headers; that arm does not, so the column has to
    /// stack them itself or Task 9's "7d · ‹sell world›" line lands *beside*
    /// the label instead of under it — and `HEADER_SUB_LINE`'s `truncate` /
    /// `max-w-full` stay inert until the span is a flex item. `md:flex`,
    /// never `md:block`, which would override the direction at md+.
    #[test]
    fn the_lazy_headers_stack_their_own_two_lines() {
        for id in [COL_TREND, COL_DRIFT] {
            let class = RECIPE_COLUMNS
                .iter()
                .find(|c| c.id == id)
                .expect("column in the table")
                .header_class;
            assert!(
                class.contains("md:flex") && !class.contains("md:block"),
                "{id}: `hidden md:flex`, never `md:block` ({class})"
            );
            assert!(
                class.contains("flex-col")
                    && class.contains("justify-center")
                    && class.contains("gap-0.5"),
                "{id}: the grid's unsortable arm appends nothing, so the \
                 column carries everything SortableHeaderCell would have \
                 added — flex-col to stack, justify-center to sit level \
                 with its neighbours, gap-0.5 for the line spacing ({class})"
            );
        }
    }

    /// Every market column's header says what window it covers and where
    /// the number comes from; the two 30-day columns carry the window in
    /// their label instead, so they get a tooltip only.
    #[test]
    fn market_headers_carry_their_tooltip_and_the_window() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let daily = market_extra(i18n, ColumnKind::SalesPerDay7, "Gilgamesh", None).unwrap();
            let line2 = daily.line2.clone().expect("a second line");
            assert_eq!(line2.sub_label, "7d · Gilgamesh");
            assert!(line2.pill.is_none(), "no formula input to write");
            assert_eq!(daily.header_class, Some(HEAD_MD_2));
            assert!(!daily.title.is_empty());
            for kind in [
                ColumnKind::Confidence,
                ColumnKind::Trend,
                ColumnKind::DriftSpark,
            ] {
                let e = market_extra(i18n, kind, "Gilgamesh", None).unwrap();
                assert_eq!(e.line2.expect("a second line").sub_label, "7d · Gilgamesh");
            }
            assert_eq!(
                market_extra(i18n, ColumnKind::Confidence, "Gilgamesh", None)
                    .unwrap()
                    .header_class,
                Some(HEAD_28_MD_2)
            );
            // Trend and Drift take the grid's *unsortable* two-line arm,
            // which appends nothing: they keep their own `HEAD_LAZY_MD*`,
            // whose `flex flex-col` is what stacks the two spans. Handing
            // them a `header_class` here would silently drop it.
            for (kind, id) in [
                (ColumnKind::Trend, COL_TREND),
                (ColumnKind::DriftSpark, COL_DRIFT),
            ] {
                assert_eq!(
                    market_extra(i18n, kind, "Gilgamesh", None)
                        .unwrap()
                        .header_class,
                    None,
                    "{id}: the column's own class stacks the lines"
                );
                let class = RECIPE_COLUMNS
                    .iter()
                    .find(|c| c.id == id)
                    .expect("column in the table")
                    .header_class;
                assert!(
                    class.contains("flex-col"),
                    "{id}: a second line with no flex-col lays the two spans \
                     side by side ({class})"
                );
            }
            for kind in [
                ColumnKind::ProfitPerDay,
                ColumnKind::VolumeUnits30,
                ColumnKind::Vwap30,
            ] {
                let e = market_extra(i18n, kind, "Gilgamesh", None).unwrap();
                assert!(e.line2.is_none(), "{kind:?}: the label carries the window");
                assert_eq!(e.header_class, None, "{kind:?}: classes do not move");
                assert!(!e.title.is_empty());
            }
            // Phase D's kinds keep their own extras; a plain column has none.
            assert!(market_extra(i18n, ColumnKind::HopGain, "Gilgamesh", None).is_none());
            assert!(market_extra(i18n, ColumnKind::Item, "Gilgamesh", None).is_none());

            // A wider sell scope moves exactly ONE tooltip, and only its
            // title: Profit/day is `profit × daily_sales`, a scope-wide
            // revenue times a sell-world velocity, so it is the one market
            // column whose number is not one market's. The two-key shape
            // (`…_scoped`) is what keeps the default page's tooltip byte
            // for byte where it was.
            let scoped = market_extra(i18n, ColumnKind::ProfitPerDay, "Gilgamesh", Some("Aether"))
                .expect("a market extra");
            let plain =
                market_extra(i18n, ColumnKind::ProfitPerDay, "Gilgamesh", None).expect("ditto");
            assert!(
                scoped.title.contains("Aether"),
                "the scoped Profit/day tooltip names the market the profit \
                 was read across ({})",
                scoped.title
            );
            assert_ne!(scoped.title, plain.title);
            assert_eq!(scoped.line2, plain.line2, "no second line either way");
            assert_eq!(scoped.header_class, plain.header_class);
            // …and nothing else moves. A scoped arm keyed on the wrong kind
            // — or on none, applying to all of them — dies here.
            for kind in [
                ColumnKind::SalesPerDay7,
                ColumnKind::Confidence,
                ColumnKind::Trend,
                ColumnKind::DriftSpark,
                ColumnKind::VolumeUnits30,
                ColumnKind::Vwap30,
            ] {
                assert_eq!(
                    market_extra(i18n, kind, "Gilgamesh", Some("Aether"))
                        .expect("a market extra")
                        .title,
                    market_extra(i18n, kind, "Gilgamesh", None)
                        .expect("a market extra")
                        .title,
                    "{kind:?}: reads one market and must not name a second"
                );
            }
        });
    }

    /// `market_extra` puts the place it is GIVEN on line 2 — it has no
    /// other source for one, so this pins the composition (`7d · ‹place›`)
    /// and nothing more. Which place actually reaches the call is a
    /// different question and a different test
    /// (`the_two_places_reach_the_labels_they_belong_to`), because the two
    /// variables are one character apart in `header_extras`.
    #[test]
    fn market_extras_put_the_place_they_are_given_on_the_second_line() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            for kind in [
                ColumnKind::SalesPerDay7,
                ColumnKind::Confidence,
                ColumnKind::Trend,
                ColumnKind::DriftSpark,
            ] {
                let one = market_extra(i18n, kind, "Gilgamesh", None).expect("a market extra");
                let two = market_extra(i18n, kind, "Aether", None).expect("a market extra");
                let (l1, l2) = (
                    one.line2.expect("a second line").sub_label,
                    two.line2.expect("a second line").sub_label,
                );
                assert!(l1.ends_with("Gilgamesh"), "{kind:?}: {l1}");
                assert!(l2.ends_with("Aether"), "{kind:?}: {l2}");
                assert_ne!(l1, l2, "{kind:?}: the place is interpolated, not baked in");
            }
        });
    }

    /// `market_extra` takes the sell WORLD; the marks, the alternative
    /// revenue headers, the picker heading and the live sentence take the
    /// sell PLACE. Reading the production half back out of the source is
    /// the only way to see which variable reached which call — the same
    /// technique `the_page_wires_both_gates_to_what_it_fetches` uses.
    ///
    /// Every needle aimed at a multi-argument call goes through
    /// `production_squeezed()`: rustfmt breaks any call it cannot fit in
    /// 100 columns onto one line per argument, and this phase has already
    /// shipped one pin that could never match because of it.
    #[test]
    fn the_two_places_reach_the_labels_they_belong_to() {
        let production = production_source();
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(&format!(
                "{}(i18n,kind,&{},scoped_now.as_deref())",
                "market_extra", "sell_now"
            )),
            "market_extra takes the sell WORLD in the place slot, the sell PLACE beside it"
        );
        assert!(
            production.contains(&format!("let {} = {}.get();", "sell_now", "sell_place")),
            "and `sell_now` is the sell world"
        );
        assert!(
            squeezed.contains(&format!(
                "f.{}({}.get(),buy_place.get())",
                "marks", "revenue_place"
            )),
            "the header marks name the sell PLACE"
        );
        assert!(
            production.contains(&format!(
                "let {} = {}.get();",
                "revenue_now", "revenue_place"
            )),
            "and `revenue_now` is the sell place"
        );
        // The alternative-revenue headers read "‹signal› · ‹place›", and
        // that place is where the signal would be READ, not where the
        // 7-day figures live. Reverting this one to `sell_now` leaves
        // `revenue_now` merely unused — a warning, and only at Task 9's
        // `-D warnings` — so pin the argument itself.
        assert!(
            squeezed.contains(&format!("short_signal(i18n,s,window),{})", "revenue_now")),
            "the alternative revenue sub-labels name the sell PLACE"
        );
        assert!(
            production.contains(&format!("{}: {}.get(),", "sell_place", "revenue_place")),
            "the picker's Revenue heading names the sell PLACE"
        );
        assert!(
            production.contains(&format!("{} = {}.get(),", "sell", "revenue_place")),
            "the live formula sentence names the sell PLACE"
        );
        assert!(
            squeezed.contains(&format!("{}({}(),", "revenue_place_for", "sell_scope")),
            "`revenue_place` must resolve through `revenue_place_for`, which \
             resolves the sale-price market"
        );
    }

    #[test]
    fn the_two_places_agree_until_the_scope_moves() {
        for param in [None, Some(SellScope::default())] {
            assert_eq!(
                revenue_place_for(param, "Gilgamesh", Some("Aether"), "North-America"),
                "Gilgamesh"
            );
        }
        assert_eq!(
            revenue_place_for(
                Some(SellScope(Scope::Datacenter)),
                "Gilgamesh",
                Some("Aether"),
                "North-America"
            ),
            "Aether"
        );
        assert_eq!(
            revenue_place_for(
                Some(SellScope(Scope::Datacenter)),
                "Gilgamesh",
                None,
                "North-America"
            ),
            "North-America"
        );
        assert_eq!(
            revenue_place_for(
                Some(SellScope(Scope::Region)),
                "Gilgamesh",
                Some("Aether"),
                "North-America"
            ),
            "North-America"
        );
    }

    /// `header_extras` ends in a catch-all that delegates to
    /// `market_extra`, which returns `None` for a non-market kind and makes
    /// the whole column `continue`. A column with no arm of its own
    /// therefore ships a header with no tooltip and the key it was written
    /// for ships dead in seven locales. Two arms already exist for exactly
    /// this reason (`HopGain`, `HopWorlds`); Scope vs home needs the third,
    /// because the sign convention only exists in that string.
    #[test]
    fn the_scope_vs_home_header_has_its_own_extras_arm() {
        let production = production_source();
        assert!(
            production.contains("ColumnKind::ScopeVsHome => HeaderExtra {"),
            "no `header_extras` arm: the catch-all's `market_extra` returns \
             None for this kind and the tooltip never renders"
        );
        assert_eq!(
            production.matches("analyzer_scope_vs_home_help").count(),
            1,
            "the tooltip key is read exactly once, by that arm"
        );
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            assert!(
                market_extra(use_i18n(), ColumnKind::ScopeVsHome, "Aether", None).is_none(),
                "if this ever returns Some, delete the arm instead of keeping both"
            );
        });
    }

    #[test]
    fn the_live_formula_sentence_scopes_the_sell_slot() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let plain = t_string!(
                i18n,
                recipe_analyzer_calc_formula_live,
                revenue = "Sale median".to_string(),
                sell = "Gilgamesh".to_string(),
                tax = "5% tax".to_string(),
                cost = "Cheapest listing".to_string(),
                buy = "Aether".to_string()
            )
            .to_string();
            let scoped = t_string!(
                i18n,
                recipe_analyzer_calc_formula_live_scoped,
                revenue = "Sale median".to_string(),
                sell = "Aether".to_string(),
                tax = "5% tax".to_string(),
                cost = "Cheapest listing".to_string(),
                buy = "Aether".to_string()
            )
            .to_string();
            assert!(plain.contains("on Gilgamesh"), "{plain}");
            // The world preposition must be gone from the sell slot — the
            // cost half's own "across {{buy}}" is what the scoped sentence
            // reuses, so a copy-paste that left `on` in place would still
            // contain "across Aether" and pass the assertion below.
            assert!(!scoped.contains("on Aether"), "{scoped}");
            assert!(scoped.contains("across Aether"), "{scoped}");
        });
        let production = production_source();
        assert!(
            production.contains("recipe_analyzer_calc_formula_live_scoped"),
            "the scoped variant must actually be selected somewhere"
        );
        assert!(
            production_squeezed().contains("sell_scope().is_some_and(|s|s.scope()!=Scope::World)"),
            "the sentence must switch on a scope wider \
             than the sell world"
        );
    }

    /// Trend and Drift sit side by side in the Market group, so they cannot
    /// share a label. The flip finder's `analyzer_col_drift` is "Tendance"
    /// in fr and "Trend" in de — the same word `analyzer_col_spark` uses —
    /// which is why the recipe analyzer has a key of its own.
    #[test]
    fn trend_and_drift_read_differently_in_every_locale() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            let i18n = leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>();
            provide_context(i18n);
            for locale in [
                Locale::en,
                Locale::fr,
                Locale::de,
                Locale::ja,
                Locale::cn,
                Locale::ko,
                Locale::tc,
            ] {
                i18n.set_locale(locale);
                let (trend, drift) = (label_trend(i18n), label_drift(i18n));
                assert!(!trend.is_empty() && !drift.is_empty(), "{locale:?}");
                assert_ne!(trend, drift, "{locale:?}: two columns, one word");
            }
        });
    }

    /// The prod shape of 2026-09-18 (Gilgamesh, item 13047): the output
    /// has no listing and no sale on the sell world, and exactly one
    /// listing elsewhere on the buy scope, at a troll price. Returns the
    /// rows the pass kept (zero or one). `output_history` = the HQ
    /// output's `(last_sold_unix, num_sold)` on the sell world, priced at
    /// 50,000; `None` = never sold.
    fn evidence_fixture(
        revenue: PriceSignal,
        output_history: Option<(i64, i64)>,
        sold_only: bool,
        last_sold_within_secs: Option<u64>,
        revenue_body: bool,
    ) -> Vec<RecipeProfitData> {
        static RECIPE: Recipe = Recipe {
            key_id: xiv_gen::RecipeId(9999100),
            item_result: 9999101,
            amount_result: 1,
            ingredient: [9999102, 0, 0, 0, 0, 0, 0, 0],
            amount_ingredient: [1, 0, 0, 0, 0, 0, 0, 0],
            craft_type: 0,
            recipe_level_table: 0,
        };
        let listing = |item_id, hq, cheapest_price, world_id| CheapestListingItem {
            item_id,
            hq,
            cheapest_price,
            world_id,
        };
        // The buy scope (a datacenter): the ingredient at home, the output
        // only on another world.
        let buy = CheapestListingsMap::from(CheapestListings {
            cheapest_listings: vec![
                listing(9999102, false, 10, 1),
                listing(RECIPE.item_result, true, 24_999_999, 2),
            ],
        });
        // The sell world: the ingredient only.
        let sell = CheapestListingsMap::from(CheapestListings {
            cheapest_listings: vec![listing(9999102, false, 10, 1)],
        });
        let stat = |item_id, hq, price, last_sold_unix, num_sold| ItemSaleStats {
            item_id,
            hq,
            min_price: price,
            median_price: price,
            avg_price: price,
            vwap: price,
            units_sold: num_sold as u64,
            num_sold,
            last_sold_unix,
            ..Default::default()
        };
        let mut stats: StatsIndex = HashMap::new();
        stats.insert((9999102, false), stat(9999102, false, 10, 1_699_990_000, 7));
        if let Some((last_sold_unix, num_sold)) = output_history {
            stats.insert(
                (RECIPE.item_result, true),
                stat(RECIPE.item_result, true, 50_000, last_sold_unix, num_sold),
            );
        }
        let formula = ProfitFormula::recipe_from_query(None, Some(revenue), None)
            .effective(false, revenue_body);
        let (rows, _) = price_rows(&PriceInputs {
            listing_stats_match: true,
            stats_failed: StatFailures::default(),
            recipes: &[&RECIPE],
            recipe_level_tables: &xiv_gen_db::data().recipe_level_tables,
            recipes_by_output: &HashMap::new(),
            buy_listings: &buy,
            sell_listings: Some(&sell),
            buy_stats: None,
            sell_stats: &stats,
            sell_window_stats: Some(&stats),
            revenue_listings: Some(&sell),
            revenue_stats: revenue_body.then_some(&stats),
            raw_sales: &HashMap::new(),
            formula,
            levels: &CrafterLevels::default(),
            job_filter: None,
            use_subcrafts: false,
            require_hq: false,
            filter_outliers: false,
            sold_only,
            last_sold_within_secs,
            now_unix: 1_700_000_000,
            shards: ShardsMode::ExcludeShards,
            on_hand: None,
            needs: &needed_signals(&formula, &SignalWants::default(), false),
            home_world_id: 1,
            dc_of: &|_| None,
        });
        rows
    }

    #[test]
    fn sale_stat_revenue_with_no_sale_row_is_unpriced_not_a_listing() {
        let rows = evidence_fixture(PriceSignal::SaleMedian, None, false, None, true);
        assert_eq!(rows.len(), 1, "the row is kept, not dropped");
        let r = &rows[0];
        assert_eq!(r.revenue, Revenue::Unpriced);
        assert_eq!(r.line, None);
        assert_eq!(r.price(), None);
        assert_eq!(r.profit(), None);
        assert_eq!(r.roi(), None);
        assert_eq!(r.tax(), None);
        assert!(!r.fell_back());
        assert_eq!(r.cost, 10, "the cost side still prices from the buy scope");
        assert_eq!(
            r.revenue_world_id, 0,
            "no listing world for a price that does not exist"
        );
        assert_eq!(r.vwap_pct, None);
        let row: RecipeRow = Arc::new(r.clone());
        assert_eq!(
            cell_price(&row, &test_ctx()),
            CellValue::GilWithNote {
                amount: None,
                note: CellNote::NoSales
            }
        );
        assert_eq!(cell_roi(&row, &test_ctx()), CellValue::RoiBadge(None));
        assert_eq!(
            cell_tax(&row, &test_ctx()),
            CellValue::GilWithNote {
                amount: None,
                note: CellNote::NoSales
            }
        );
        assert_eq!(profit_query_value(r), GridValue::Missing);
    }

    /// Only a sellable result survives as unpriced. A recipe whose output
    /// cannot be listed on the market board (search category 0) has no
    /// sales by definition and must not become a "no sales in window" row;
    /// with every job at cap that was ~6,000 rows on Gilgamesh.
    #[test]
    fn an_unsellable_result_is_dropped_rather_than_kept_unpriced() {
        let data = xiv_gen_db::data();
        let recipe = data
            .recipes
            .values()
            .find(|r| {
                r.item_result != 0
                    && data
                        .items
                        .get(&ItemId(r.item_result))
                        .is_some_and(|item| item.item_search_category == 0)
            })
            .expect("the pack has a recipe for an unlistable item");
        let empty_listings = CheapestListingsMap::from(CheapestListings {
            cheapest_listings: Vec::new(),
        });
        let stats: StatsIndex = HashMap::new();
        let formula = ProfitFormula::recipe_from_query(None, Some(PriceSignal::SaleMedian), None)
            .effective(false, true);
        let (rows, _) = price_rows(&PriceInputs {
            listing_stats_match: true,
            stats_failed: StatFailures::default(),
            recipes: &[recipe],
            recipe_level_tables: &data.recipe_level_tables,
            recipes_by_output: &HashMap::new(),
            buy_listings: &empty_listings,
            sell_listings: Some(&empty_listings),
            buy_stats: None,
            sell_stats: &stats,
            sell_window_stats: Some(&stats),
            revenue_listings: Some(&empty_listings),
            revenue_stats: Some(&stats),
            raw_sales: &HashMap::new(),
            formula,
            levels: &CrafterLevels::default(),
            job_filter: None,
            use_subcrafts: false,
            require_hq: false,
            filter_outliers: false,
            sold_only: false,
            last_sold_within_secs: None,
            now_unix: 1_700_000_000,
            shards: ShardsMode::ExcludeShards,
            on_hand: None,
            needs: &needed_signals(&formula, &SignalWants::default(), false),
            home_world_id: 1,
            dc_of: &|_| None,
        });
        assert!(
            rows.is_empty(),
            "recipe {} for unlistable item {} was kept unpriced",
            recipe.key_id.0,
            recipe.item_result
        );
    }

    #[test]
    fn a_sale_row_in_the_window_prices_the_row_from_the_statistic() {
        let rows = evidence_fixture(
            PriceSignal::SaleMedian,
            Some((1_699_000_000, 3)),
            false,
            None,
            true,
        );
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(
            r.revenue,
            Revenue::Priced {
                price: 50_000,
                fell_back: false
            }
        );
        assert_eq!(r.line.map(|l| l.revenue), Some(50_000));
        assert_eq!(
            profit_query_value(r),
            GridValue::Number(f64::from(r.profit().unwrap()))
        );
        // The price came from the sell place's own statistic, not a
        // listing: the buy scope's listing on world 2 must not leak in as
        // this row's revenue world.
        assert_eq!(
            r.revenue_world_id, 0,
            "a statistic-priced row reports no listing world, even though \
             a buy-scope listing exists"
        );
    }

    #[test]
    fn listing_revenue_keeps_the_buy_scope_fallback_and_its_tell() {
        let rows = evidence_fixture(PriceSignal::ListingMin, None, false, None, true);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(
            r.revenue,
            Revenue::Priced {
                price: 24_999_999,
                fell_back: true
            }
        );
        assert_eq!(r.line.map(|l| l.revenue), Some(24_999_999));
        assert_eq!(r.revenue_world_id, 2);
    }

    #[test]
    fn sold_in_window_hides_rows_with_no_sale_on_the_sell_place() {
        // No output history: hidden under the toggle, kept (unpriced) without it.
        assert!(evidence_fixture(PriceSignal::SaleMedian, None, true, None, true).is_empty());
        let kept = evidence_fixture(PriceSignal::SaleMedian, None, false, None, true);
        assert_eq!(kept.len(), 1);
        assert!(!kept[0].sold_in_window);
        assert_eq!(kept[0].window_last_sold_unix, None);
        // The toggle reads the sale body, not the price: a listing revenue
        // is hidden the same way.
        assert!(evidence_fixture(PriceSignal::ListingMin, None, true, None, true).is_empty());
        // A sale in the window passes and records when.
        let rows = evidence_fixture(
            PriceSignal::ListingMin,
            Some((1_699_000_000, 3)),
            true,
            None,
            true,
        );
        assert_eq!(rows.len(), 1);
        assert!(rows[0].sold_in_window);
        assert_eq!(rows[0].window_last_sold_unix, Some(1_699_000_000));
    }

    /// The recency filter reads the window body (Task 3's evidence), not
    /// the seven-day context, so at a 90-day window a sale 30 days ago
    /// passes and one 176 days ago does not.
    #[test]
    fn last_sold_within_is_inclusive_and_reads_the_window_body() {
        let now = 1_700_000_000_i64;
        let day = 86_400_i64;
        let within_90d = Some(90 * 86_400_u64);
        let at = |days_ago: i64| Some((now - days_ago * day, 2_i64));
        assert_eq!(
            evidence_fixture(PriceSignal::SaleMedian, at(30), false, within_90d, true).len(),
            1
        );
        // Exactly on the bound: kept (inclusive, the repo convention).
        assert_eq!(
            evidence_fixture(PriceSignal::SaleMedian, at(90), false, within_90d, true).len(),
            1
        );
        assert!(
            evidence_fixture(PriceSignal::SaleMedian, at(176), false, within_90d, true).is_empty()
        );
        assert!(
            evidence_fixture(PriceSignal::SaleMedian, None, false, within_90d, true).is_empty()
        );
        // No filter: everything kept.
        assert_eq!(
            evidence_fixture(PriceSignal::SaleMedian, None, false, None, true).len(),
            1
        );
        // The URL value is a humantime duration, like the flip finder's.
        assert_eq!(
            humantime::parse_duration("90d").map(|d| d.as_secs()).ok(),
            within_90d
        );
        // A bare integer is read as days, not seconds.
        assert_eq!(last_sold_within_secs(Some("90")), Some(90 * 86_400));
        assert_eq!(last_sold_within_secs(Some(" ")), None);
    }

    /// Without the revenue body (`RecipeNeeds::evidence` not yet wired up),
    /// both row filters must be no-ops: dropping rows against the wrong
    /// body is worse than not filtering. `.effective(false, false)`
    /// downgrades the sale signal to a listing, matching what the formula
    /// itself does when the stats it would read are not loaded.
    #[test]
    fn evidence_filters_are_inactive_without_the_revenue_body() {
        let rows = evidence_fixture(
            PriceSignal::SaleMedian,
            None,
            true,
            Some(90 * 86_400),
            false,
        );
        assert_eq!(
            rows.len(),
            1,
            "sold_only and last_sold_within must not drop rows when the revenue body is absent"
        );
        assert!(!rows[0].sold_in_window);
        assert_eq!(rows[0].window_last_sold_unix, None);
    }

    /// One deterministic recipe with independent ingredient and output prices.
    /// Its synthetic IDs deliberately have no vendor or shard special cases.
    fn quality_fixture(
        nq_listing: Option<i32>,
        hq_listing: Option<i32>,
        history: &[(bool, i32)],
        require_hq: bool,
        revenue: PriceSignal,
    ) -> RecipeProfitData {
        quality_fixture_at(nq_listing, hq_listing, history, require_hq, revenue, None)
    }

    struct QualityScope<'a> {
        scope: Scope,
        listings: Option<&'a [(bool, i32)]>,
        history: Option<&'a [(bool, i32)]>,
    }

    fn quality_fixture_at(
        nq_listing: Option<i32>,
        hq_listing: Option<i32>,
        history: &[(bool, i32)],
        require_hq: bool,
        revenue: PriceSignal,
        wider: Option<QualityScope<'_>>,
    ) -> RecipeProfitData {
        static RECIPE: Recipe = Recipe {
            key_id: xiv_gen::RecipeId(9999000),
            item_result: 9999001,
            amount_result: 1,
            ingredient: [9999002, 0, 0, 0, 0, 0, 0, 0],
            amount_ingredient: [1, 0, 0, 0, 0, 0, 0, 0],
            craft_type: 0,
            recipe_level_table: 0,
        };
        let mut listings = Vec::new();
        for (item_id, hq, price) in [
            (RECIPE.item_result, false, nq_listing),
            (RECIPE.item_result, true, hq_listing),
            (9999002, false, Some(10)),
            (9999002, true, Some(20)),
        ] {
            if let Some(cheapest_price) = price {
                listings.push(CheapestListingItem {
                    item_id,
                    hq,
                    cheapest_price,
                    world_id: 1,
                });
            }
        }
        let prices = CheapestListingsMap::from(CheapestListings {
            cheapest_listings: listings,
        });
        let stats: StatsIndex = history
            .iter()
            .map(|&(hq, price)| {
                (
                    (RECIPE.item_result, hq),
                    ItemSaleStats {
                        item_id: RECIPE.item_result,
                        hq,
                        min_price: price,
                        median_price: price,
                        avg_price: price,
                        vwap: price,
                        units_sold: if hq { 140 } else { 70 },
                        num_sold: 7,
                        ..Default::default()
                    },
                )
            })
            .collect();
        let scope_listings = wider.as_ref().and_then(|s| s.listings).map(|rows| {
            CheapestListingsMap::from(CheapestListings {
                cheapest_listings: rows
                    .iter()
                    .map(|&(hq, cheapest_price)| CheapestListingItem {
                        item_id: RECIPE.item_result,
                        hq,
                        cheapest_price,
                        world_id: 2,
                    })
                    .collect(),
            })
        });
        let scope_stats: Option<StatsIndex> = wider.as_ref().and_then(|s| s.history).map(|rows| {
            rows.iter()
                .map(|&(hq, price)| {
                    (
                        (RECIPE.item_result, hq),
                        ItemSaleStats {
                            item_id: RECIPE.item_result,
                            hq,
                            min_price: price,
                            median_price: price,
                            avg_price: price,
                            vwap: 9_999,
                            units_sold: 999,
                            num_sold: 700,
                            ..Default::default()
                        },
                    )
                })
                .collect()
        });
        let (revenue_listings, revenue_stats) = if wider.is_some() {
            (scope_listings.as_ref(), scope_stats.as_ref())
        } else {
            (Some(&prices), Some(&stats))
        };
        let formula = seat_sell_scope(
            ProfitFormula::recipe_from_query(None, Some(revenue), None),
            wider.as_ref().map(|s| SellScope(s.scope)),
        )
        .effective(false, revenue_stats.is_some());
        let (rows, _) = price_rows(&PriceInputs {
            listing_stats_match: true,
            stats_failed: StatFailures::default(),
            recipes: &[&RECIPE],
            recipe_level_tables: &xiv_gen_db::data().recipe_level_tables,
            recipes_by_output: &HashMap::new(),
            buy_listings: &prices,
            sell_listings: Some(&prices),
            buy_stats: None,
            sell_stats: &stats,
            sell_window_stats: Some(&stats),
            revenue_listings,
            revenue_stats,
            raw_sales: &HashMap::new(),
            formula,
            levels: &CrafterLevels::default(),
            job_filter: None,
            use_subcrafts: false,
            require_hq,
            filter_outliers: false,
            sold_only: false,
            last_sold_within_secs: None,
            now_unix: 1_700_000_000,
            shards: ShardsMode::ExcludeShards,
            on_hand: None,
            needs: &needed_signals(
                &formula,
                &SignalWants {
                    scope_vs_home: true,
                    ..SignalWants::default()
                },
                false,
            ),
            home_world_id: 1,
            dc_of: &|_| None,
        });
        rows.into_iter().next().expect("the fixture is profitable")
    }

    #[test]
    fn wider_revenue_keeps_winning_quality_and_home_context_without_cross_market_ratios() {
        for scope in [Scope::Datacenter, Scope::Region] {
            for require_hq in [false, true] {
                for signal in [
                    PriceSignal::ListingMin,
                    PriceSignal::SaleMin,
                    PriceSignal::SaleMedian,
                    PriceSignal::SaleAvg,
                ] {
                    let row = quality_fixture_at(
                        Some(100),
                        Some(500),
                        &[(false, 110), (true, 550)],
                        require_hq,
                        signal,
                        Some(QualityScope {
                            scope,
                            listings: Some(&[(false, 150), (true, 80)]),
                            history: Some(&[(false, 200), (true, 120)]),
                        }),
                    );
                    let sale = signal.sale_stat().is_some();
                    let price = if sale { 120 } else { 80 };
                    assert_eq!(row.price().unwrap(), price);
                    assert!(
                        row.stat_hq,
                        "the wider market selects HQ even though home selects NQ"
                    );
                    assert_eq!(row.cost, if require_hq { 20 } else { 10 });
                    assert_eq!(row.profit().unwrap(), price * 95 / 100 - row.cost);
                    assert_eq!(
                        row.vwap, 550,
                        "VWAP stays on the home world's winning-quality history"
                    );
                    assert_eq!(row.units_sold, 140);
                    assert_eq!(
                        row.daily_sales, 2.0,
                        "velocity stays item-wide on the home world"
                    );
                    assert_eq!(row.sell_median, None);
                    assert_eq!(row.vwap_pct, None);
                    assert!(!row.price_is_sell_world);
                    assert_eq!(
                        row.scope_vs_home,
                        ScopeVsHome::Pair {
                            place: price,
                            home: if sale { 110 } else { 100 },
                            two_sided: sale,
                        }
                    );
                    assert_eq!(recipe_spark_key(&(0, Arc::new(row))), (9999001, true));
                }
            }
        }
    }

    #[test]
    fn wider_revenue_fallbacks_keep_the_resolved_quality_and_scope_guards() {
        for scope in [Scope::Datacenter, Scope::Region] {
            for missing_body in [false, true] {
                let row = quality_fixture_at(
                    Some(100),
                    Some(500),
                    &[(false, 110), (true, 550)],
                    false,
                    PriceSignal::SaleMedian,
                    Some(QualityScope {
                        scope,
                        listings: (!missing_body).then_some(&[(false, 150), (true, 80)][..]),
                        history: (!missing_body).then_some(&[(false, 200)][..]),
                    }),
                );
                assert_eq!(row.price().unwrap(), if missing_body { 100 } else { 80 });
                assert_eq!(row.stat_hq, !missing_body);
                assert_eq!(row.vwap, if missing_body { 110 } else { 550 });
                assert_eq!(row.sell_median, None);
                assert_eq!(row.vwap_pct, None);
                assert!(row.fell_back());
                assert!(!row.price_is_sell_world);
                assert_eq!(row.daily_sales, 2.0);
            }
        }
    }

    #[test]
    fn market_context_follows_revenue_quality_not_ingredient_quality() {
        for require_hq in [false, true] {
            for (nq, hq, expected_hq, price) in [
                (None, Some(40_000), true, 40_000),
                (Some(100), None, false, 100),
                (Some(100), Some(40_000), false, 100),
                (Some(50_000), Some(40_000), true, 40_000),
                (Some(100), Some(100), false, 100),
            ] {
                let r = quality_fixture(
                    nq,
                    hq,
                    &[(false, 100), (true, 45_000)],
                    require_hq,
                    PriceSignal::ListingMin,
                );
                let median = if expected_hq { 45_000 } else { 100 };
                assert_eq!(r.price().unwrap(), price);
                assert_eq!(r.cost, if require_hq { 20 } else { 10 });
                assert_eq!(r.profit().unwrap(), price * 95 / 100 - r.cost);
                assert_eq!(r.stat_hq, expected_hq);
                assert_eq!(r.sell_median, Some(median));
                assert_eq!(r.vwap, median);
                assert_eq!(r.units_sold, if expected_hq { 140 } else { 70 });
                assert_eq!(r.daily_sales, 2.0, "the item-wide velocity stays unchanged");
                assert_eq!(r.rev_alt[PriceSignal::SaleMedian.index()], Some(100));
                assert_eq!(recipe_spark_key(&(0, Arc::new(r))), (9999001, expected_hq));
            }
        }
    }

    #[test]
    fn missing_same_quality_history_never_borrows_the_other_quality() {
        for (nq, hq, history, expected_hq) in [
            (None, Some(40_000), vec![(false, 100)], true),
            (Some(100), None, vec![(true, 45_000)], false),
        ] {
            let r = quality_fixture(nq, hq, &history, false, PriceSignal::ListingMin);
            assert_eq!(r.stat_hq, expected_hq);
            assert_eq!(r.sell_median, None);
            assert_eq!(r.vwap, 0);
            assert_eq!(r.vwap_pct, None);
            assert_eq!(r.confidence, ConfidenceBand::Unknown);
            let other_quality: StatsIndex = [(
                (r.recipe.item_result, !expected_hq),
                stats_row(r.recipe.item_result, !expected_hq, 999, 999),
            )]
            .into_iter()
            .collect();
            assert!(stat_30(Some(&other_quality), &r).is_none());
            let owner = Owner::new();
            owner.with(|| {
                let mut ctx = test_ctx();
                ctx.stats_30 = Some(RwSignal::new(Some(Arc::new(other_quality))));
                let r = Arc::new(r);
                assert_eq!(late_30(&r, &ctx, |s| s.vwap), Enrich::Missing);
            });
        }
    }

    #[test]
    fn sale_basis_and_listing_fallback_retain_the_selected_quality() {
        let r = quality_fixture(
            Some(100),
            Some(40_000),
            &[(false, 500), (true, 200)],
            false,
            PriceSignal::SaleMedian,
        );
        assert_eq!(
            (r.price().unwrap(), r.stat_hq, r.sell_median),
            (200, true, Some(200))
        );
        assert!(!r.fell_back());
        let r = quality_fixture(
            Some(100),
            Some(40_000),
            &[(true, 45_000)],
            true,
            PriceSignal::SaleMedian,
        );
        assert_eq!(
            (r.price().unwrap(), r.stat_hq, r.sell_median),
            (100, false, None)
        );
        assert_eq!(r.vwap_pct, None);
        assert!(r.fell_back());
    }

    #[test]
    fn all_recipe_columns_and_sorts_are_available_without_labs() {
        assert!(RECIPE_COLUMNS.iter().all(|column| column.lab.is_none()));
        for mode in ALL_SORT_MODES.iter() {
            assert_eq!(mode.to_string().parse::<SortMode>(), Ok(*mode));
        }
    }

    /// Every picker entry is a `?cols=` token (both derive from the table).
    #[test]
    fn picker_columns_are_a_subset_of_optional_column_order() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let ctx = PickerContext {
                sell_place: String::new(),
                buy_place: String::new(),
                revenue: PriceSignal::ListingMin,
                cost: PriceSignal::ListingMin,
                capped: BTreeSet::new(),
                sell_scope_is_world: true,
            };
            let ids: Vec<&str> = grouped_picker_options(&RECIPE_COLUMNS, i18n, &ctx)
                .iter()
                .map(|o| o.id)
                .collect();
            assert_eq!(ids.len(), 25);
            assert!(ids.iter().all(|id| OPTIONAL_COLUMN_ORDER.contains(id)));
        });
    }

    /// Every optional column is in a named group, and the two new ones hold
    /// what the kit says they hold.
    #[test]
    fn the_grouped_picker_lists_market_and_location() {
        // The hint below is a pure function of this field, so the field has
        // to be a pure function of the page's scope: hard-coding it either
        // way hints every page or none, and no unit test can render the
        // picker's own `Signal::derive` to notice.
        assert!(
            production_squeezed().contains(
                "sell_scope_is_world:sell_scope.map(SellScope::scope)\
                 .unwrap_or(Scope::World)==Scope::World,"
            ),
            "the picker's hint follows the table's own sell-scope prop"
        );
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let ctx = PickerContext {
                sell_place: "Gilgamesh".into(),
                buy_place: "Aether".into(),
                revenue: PriceSignal::ListingMin,
                cost: PriceSignal::ListingMin,
                capped: BTreeSet::new(),
                sell_scope_is_world: true,
            };
            let got = grouped_picker_options(&RECIPE_COLUMNS, i18n, &ctx);
            let mut headings: Vec<String> = got
                .iter()
                .map(|o| o.group.as_ref().expect("a heading").label.clone())
                .collect();
            headings.dedup();
            assert_eq!(
                headings,
                vec![
                    "Revenue · Gilgamesh",
                    "Cost · Aether",
                    "Travel",
                    "Market",
                    "Location"
                ]
            );
            let ids_in = |label: &str| -> Vec<&str> {
                got.iter()
                    .filter(|o| o.group.as_ref().unwrap().label == label)
                    .map(|o| o.id)
                    .collect()
            };
            assert_eq!(
                ids_in("Market"),
                [
                    "confidence",
                    "last-sold",
                    "volume",
                    "vwap",
                    "tax",
                    "profit-per-day",
                    "trend",
                    "drift",
                    "volume-30d",
                    "vwap-30d"
                ]
            );
            assert_eq!(
                ids_in("Travel"),
                ["hop-gain", "hop-worlds", "scope-vs-home"],
                "the picker groups by (group, table index), so the appended \
                 column still lists third in Travel"
            );
            assert_eq!(ids_in("Location"), ["listing-world", "listing-dc"]);

            // Ticking Scope vs home at the default sell scope renders a
            // column of dashes, and the picker is the only place that can
            // say so BEFORE the click. Hinted, never disabled: it is a
            // perfectly working toggle, and the capped cost columns are
            // the ones that lock.
            let hinted = got
                .iter()
                .find(|o| o.id == COL_SCOPE_VS_HOME)
                .expect("catalogued");
            assert_eq!(
                hinted.hint.as_deref(),
                Some(t_string!(i18n, analyzer_picker_scope_vs_home_hint)),
                "the entry says what the column needs before it is ticked"
            );
            assert!(
                !hinted.disabled,
                "a hint is not a lock — widening the scope and ticking the \
                 column are two independent actions and either can go first"
            );
            // …and it is gone once the scope IS wider, which is the whole
            // claim. A hint keyed on the column alone would survive this.
            let wider = grouped_picker_options(
                &RECIPE_COLUMNS,
                i18n,
                &PickerContext {
                    sell_scope_is_world: false,
                    ..ctx
                },
            );
            assert_eq!(
                wider
                    .iter()
                    .find(|o| o.id == COL_SCOPE_VS_HOME)
                    .expect("catalogued")
                    .hint,
                None
            );
            // No other entry moved with the scope: the hint belongs to one
            // column, and `capped` is what greys the cost ones.
            for (a, b) in got.iter().zip(wider.iter()) {
                assert_eq!(a.id, b.id);
                if a.id != COL_SCOPE_VS_HOME {
                    assert_eq!(a.hint, b.hint, "{}", a.id);
                    assert_eq!(a.disabled, b.disabled, "{}", a.id);
                }
            }
        });
    }

    #[test]
    fn raw_sales_key_reads_outliers_not_resource_state() {
        assert_eq!(
            raw_sales_key(Some("Gilgamesh"), false),
            Some(("Gilgamesh".to_string(), false))
        );
        assert_eq!(
            raw_sales_key(Some("Gilgamesh"), true),
            Some(("Gilgamesh".to_string(), true))
        );
        assert_eq!(raw_sales_key(None, true), None);
    }

    /// The header sub-labels are built from the *effective* formula's
    /// marks, so a mark never names a signal the numbers fell back from.
    /// Each role's label pairs the short signal name with the place the
    /// price came from; the result carries the tool's own sub-line.
    #[test]
    fn formula_marks_labels_name_signal_and_place() {
        let f = ProfitFormula::recipe_from_query(Some(PriceSignal::SaleMedian), None, None);
        let m = f.marks("Gilgamesh".into(), "Aether".into());
        let labels = mark_labels(&m, "7d median", "listing", "per unit · after 5% tax");
        assert_eq!(labels.labels[&TermRole::Cost], "7d median · Aether");
        assert_eq!(labels.labels[&TermRole::Revenue], "listing · Gilgamesh");
        assert_eq!(labels.labels[&TermRole::Result], "per unit · after 5% tax");
    }

    /// The info panel's `label_of` finds a signal's picker label by
    /// matching `PriceSignal`'s URL token against `cost_basis_options`'
    /// first field. A token that drifts out of that list would silently
    /// blank the sentence's revenue or cost name, so pin the pairing.
    #[test]
    fn every_price_signal_token_has_a_picker_label() {
        // `t_string!` needs an I18nContext, which spawns an Effect: stand
        // up the executor and the context, as the kit's tests do.
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            for signal in [
                PriceSignal::ListingMin,
                PriceSignal::SaleMin,
                PriceSignal::SaleMedian,
                PriceSignal::SaleAvg,
            ] {
                let token = signal.to_string();
                let label = cost_basis_options(i18n, Window::D7)
                    .into_iter()
                    .find(|(t, _)| *t == token)
                    .map(|(_, l)| l);
                assert!(
                    label.is_some_and(|l| !l.is_empty()),
                    "no picker label for {token}"
                );
            }
        });
    }

    /// A pill writes exactly one param: `cost-basis` for a cost column,
    /// `revenue` for a revenue column, nothing for anything else.
    #[test]
    fn use_as_pill_writes_exactly_one_param() {
        assert_eq!(
            pill_param(ColumnKind::CostSignal(PriceSignal::SaleMedian)),
            Some((TermRole::Cost, PriceSignal::SaleMedian))
        );
        assert_eq!(
            pill_param(ColumnKind::RevSignal(PriceSignal::SaleAvg)),
            Some((TermRole::Revenue, PriceSignal::SaleAvg))
        );
        assert_eq!(pill_param(ColumnKind::HopGain), None);
        assert_eq!(pill_param(ColumnKind::CostSlot), None);
    }

    #[test]
    fn measurement_version_tracks_external_values_without_rows_or_scrolling() {
        let owner = Owner::new();
        owner.with(|| {
            let market = MarketHandles {
                sparklines: RwSignal::new(SparkStore::default()),
                stats_30: RwSignal::new(None),
                stats_30_unavailable: RwSignal::new(false),
                visible_range: RwSignal::new((0, 0)),
                rows: RwSignal::new(Vec::new()),
            };
            let capped = RwSignal::new(false);
            let ctx = Signal::derive(move || {
                let mut ctx = test_ctx();
                ctx.capped_cost[0] = capped.get();
                ctx
            });
            let extra_source = RwSignal::new(HeaderExtras::default());
            let extras = Memo::new(move |_| extra_source.get());
            let mark_source = RwSignal::new(None::<MarkLabels>);
            let marks = Memo::new(move |_| mark_source.get());
            let version = recipe_measure_version(market, ctx, extras, marks);
            assert_eq!(version.get(), 0);
            market.visible_range.set((10, 20));
            assert_eq!(version.get(), 0, "scrolling alone must not rescan widths");
            let key = (42, false);
            for (revision, amount) in [(1, 10), (2, 100_000)] {
                market.sparklines.update(|store| {
                    store.merge(
                        &[key],
                        vec![(
                            key,
                            SparkValue {
                                points: vec![amount],
                                delta_pct: Some(amount as f32),
                            },
                        )],
                    );
                });
                assert_eq!(
                    version.get(),
                    revision,
                    "same-key values invalidate measurement"
                );
            }
            market.stats_30.set(Some(Arc::new(StatsIndex::default())));
            assert_eq!(version.get(), 3);
            market.stats_30_unavailable.set(true);
            assert_eq!(version.get(), 4);
            capped.set(true);
            assert_eq!(version.get(), 5);
            extra_source.update(|headers| {
                headers.by_kind.insert(
                    ColumnKind::Tax,
                    HeaderExtra {
                        title: "Updated header context".into(),
                        line2: None,
                        header_class: None,
                    },
                );
            });
            assert_eq!(version.get(), 6);
            mark_source.set(Some(MarkLabels {
                labels: HashMap::from([(TermRole::Cost, "7d median".into())]),
            }));
            assert_eq!(version.get(), 7);
            assert!(
                market.rows.with(Vec::is_empty),
                "no candidate rows were needed"
            );
        });
    }

    /// `recipe_measure_version` tracks the whole `CellCtx` it is handed, so a
    /// ticking `now_unix` in there schedules a full auto-fit pass — every row
    /// of every auto-fit column — once a minute, forever. That is why
    /// `RecipeAnalyzerTable` builds a clock-free `fit_ctx` for the version and
    /// keeps the minute tick on the separate `cell_ctx` the cells read.
    #[test]
    fn the_clock_must_stay_out_of_the_measurement_context() {
        let owner = Owner::new();
        owner.with(|| {
            let market = MarketHandles {
                sparklines: RwSignal::new(SparkStore::default()),
                stats_30: RwSignal::new(None),
                stats_30_unavailable: RwSignal::new(false),
                visible_range: RwSignal::new((0, 0)),
                rows: RwSignal::new(Vec::new()),
            };
            let extras = Memo::new(move |_| HeaderExtras::default());
            let marks = Memo::new(move |_| None::<MarkLabels>);

            let tick = RwSignal::new(0u64);
            // The shape the fix avoids: the clock inside the tracked context.
            let ticking = Signal::derive(move || {
                let mut ctx = test_ctx();
                ctx.now_unix = tick.get() as i64 * 60;
                ctx
            });
            let ticking_version = recipe_measure_version(market, ticking, extras, marks);
            assert_eq!(ticking_version.get(), 0);
            tick.set(1);
            assert_eq!(
                ticking_version.get(),
                1,
                "a clock-only change rescans widths — this is the trap"
            );

            // The shape the table actually uses: no clock, so a minute passing
            // cannot invalidate the measurement.
            let capped = RwSignal::new(false);
            let fit = Signal::derive(move || {
                let mut ctx = test_ctx();
                ctx.now_unix = 0;
                ctx.capped_cost[0] = capped.get();
                ctx
            });
            let fit_version = recipe_measure_version(market, fit, extras, marks);
            assert_eq!(fit_version.get(), 0);
            tick.set(2);
            assert_eq!(
                fit_version.get(),
                0,
                "a minute tick must not schedule an auto-fit pass"
            );
            capped.set(true);
            assert_eq!(
                fit_version.get(),
                1,
                "a real text change still invalidates measurement"
            );
        });
    }

    #[test]
    fn failed_seven_day_feeds_preserve_listing_fallbacks_and_other_sources() {
        let recipe = fixture_recipes()[0];
        let mut data = row(recipe.key_id.0, 100, 10, 1.0, 7);
        let ctx = test_ctx();
        let listing_revenue = rev_alt_cell(&data, PriceSignal::ListingMin);
        let listing_cost = cost_alt_cell(&data, &ctx, PriceSignal::ListingMin);
        Arc::make_mut(&mut data).stats_failed.sell = true;
        let failed_market_cells = [
            cell_avg(&data, &ctx),
            cell_confidence(&data, &ctx),
            cell_last_sold(&data, &ctx),
            cell_volume(&data, &ctx),
            cell_vwap(&data, &ctx),
        ];
        assert!(failed_market_cells.into_iter().all(|cell| matches!(
            cell,
            CellValue::LateCount(Enrich::Unavailable)
                | CellValue::LateGilWithPct(Enrich::Unavailable)
        )));
        // Sell-world history failure says nothing about a different revenue scope.
        assert!(matches!(
            rev_alt_cell(&data, PriceSignal::SaleMedian),
            CellValue::MutedGil { .. }
        ));
        Arc::make_mut(&mut data).stats_failed.revenue = true;
        Arc::make_mut(&mut data).stats_failed.buy = true;
        for signal in [
            PriceSignal::SaleMin,
            PriceSignal::SaleMedian,
            PriceSignal::SaleAvg,
        ] {
            assert_eq!(
                rev_alt_cell(&data, signal),
                CellValue::LateGilWithPct(Enrich::Unavailable)
            );
            assert_eq!(
                cost_alt_cell(&data, &ctx, signal),
                CellValue::LateGilWithPct(Enrich::Unavailable)
            );
        }
        assert_eq!(
            rev_alt_cell(&data, PriceSignal::ListingMin),
            listing_revenue
        );
        assert_eq!(
            cost_alt_cell(&data, &ctx, PriceSignal::ListingMin),
            listing_cost
        );
        assert_eq!(data.profit().unwrap(), 100);
    }

    #[test]
    fn failed_thirty_day_history_is_unavailable_not_missing() {
        let owner = Owner::new();
        owner.with(|| {
            let recipe = fixture_recipes()[0];
            let data = row(recipe.key_id.0, 100, 10, 1.0, 7);
            let unavailable = RwSignal::new(true);
            let mut ctx = test_ctx();
            ctx.stats_30 = Some(RwSignal::new(Some(Arc::new(StatsIndex::default()))));
            ctx.stats_30_unavailable = Some(unavailable);
            assert_eq!(
                cell_volume_30(&data, &ctx),
                CellValue::LateCount(Enrich::Unavailable)
            );
            assert_eq!(
                cell_vwap_30(&data, &ctx),
                CellValue::LateGilWithPct(Enrich::Unavailable)
            );
            unavailable.set(false);
            assert_eq!(
                cell_volume_30(&data, &ctx),
                CellValue::LateCount(Enrich::Missing)
            );
        });
    }

    #[test]
    fn market_columns_distinguish_missing_history_from_zero_units() {
        let recipe = fixture_recipes()[0];
        let mut missing = row(recipe.key_id.0, 100, 10, 0.0, 7);
        let ctx = test_ctx();
        assert_eq!(
            cell_volume(&missing, &ctx),
            CellValue::LateCount(Enrich::Missing)
        );
        assert_eq!(
            cell_avg(&missing, &ctx),
            CellValue::LateGilWithPct(Enrich::Missing),
        );
        Arc::make_mut(&mut missing).has_sell_stats = true;
        assert_eq!(cell_volume(&missing, &ctx), CellValue::Count(0));
    }

    #[test]
    fn hidden_grid_queries_keep_recipe_providers_requested() {
        let visible = HashSet::from([COL_LISTING_WORLD]);
        let active = HashSet::from([
            COL_COST_SALE_MEDIAN.to_string(),
            COL_HOP_GAIN.to_string(),
            COL_HOP_WORLDS.to_string(),
            COL_DRIFT.to_string(),
            "unknown-column".to_string(),
        ]);
        let queried = recipe_query_columns(
            visible.clone(),
            &active,
            Some(&format!("grid:{COL_VOLUME_30D}")),
        );
        assert_eq!(visible, HashSet::from([COL_LISTING_WORLD]));
        assert!(!queried.contains("unknown-column"));
        let signals = signal_wants(&queried, None);
        assert!(signals.visible_cost.contains(&PriceSignal::SaleMedian));
        assert!(signals.hop && signals.worlds);
        assert!(spark_rows_wanted(&queried));
        assert!(stats_30_wanted(&queried, None));
        assert_eq!(
            recipe_query_columns(visible.clone(), &HashSet::new(), Some("profit")),
            visible,
        );
    }

    #[test]
    fn signal_wants_reads_visible_columns_and_the_sort_target() {
        let visible: HashSet<&'static str> = [
            COL_CONFIDENCE,
            COL_COST_SALE_AVG,
            COL_COST_LISTING_MIN,
            COL_REV_SALE_MIN,
        ]
        .into_iter()
        .collect();
        let w = signal_wants(&visible, Some(SortMode::CostSignal(PriceSignal::SaleMin)));
        assert_eq!(
            w.visible_cost,
            vec![PriceSignal::ListingMin, PriceSignal::SaleAvg],
            "table order"
        );
        assert_eq!(w.sort_cost, Some(PriceSignal::SaleMin));
        assert!(!w.hop && !w.worlds);
        // The revenue side is read the same way, from the same table: the
        // visible `rev-*` columns and a `rev-*` sort target. Both were
        // placeholders until Scope vs home needed them.
        assert_eq!(w.visible_rev, vec![PriceSignal::SaleMin]);
        assert_eq!(w.sort_rev, None);
        assert!(!w.scope_vs_home);
        let w = signal_wants(&visible, Some(SortMode::RevSignal(PriceSignal::SaleAvg)));
        assert_eq!(w.sort_rev, Some(PriceSignal::SaleAvg));
        assert_eq!(w.sort_cost, None);
        let w = signal_wants(&HashSet::new(), Some(SortMode::HopGain));
        assert!(w.hop && !w.worlds);
        let visible: HashSet<&'static str> = [COL_HOP_WORLDS].into_iter().collect();
        let w = signal_wants(&visible, None);
        assert!(w.worlds && !w.hop);
        // Scope vs home is wanted by its column OR its sort target, and by
        // nothing else — `hop` and `worlds` are the neighbouring flags a
        // copy-paste would reach for.
        assert!(!w.scope_vs_home);
        assert!(
            signal_wants(
                &[COL_SCOPE_VS_HOME].into_iter().collect(),
                Some(SortMode::Profit)
            )
            .scope_vs_home
        );
        assert!(signal_wants(&HashSet::new(), Some(SortMode::ScopeVsHome)).scope_vs_home);
        assert_eq!(
            signal_wants(&HashSet::new(), Some(SortMode::Profit)),
            SignalWants::default()
        );
    }

    #[test]
    fn buy_stats_fetch_only_when_a_sale_cost_signal_is_needed() {
        let listing = ProfitFormula::recipe_from_query(None, None, None);
        let plain = RecipeNeeds::default();
        assert_eq!(buy_stats_scope_key(&listing, &plain, "Aether".into()), None);
        let median = ProfitFormula::recipe_from_query(Some(PriceSignal::SaleMedian), None, None);
        assert_eq!(
            buy_stats_scope_key(&median, &plain, "Aether".into()),
            Some(("Aether".into(), 7))
        );
        // A visible / sorted sale-cost column forces the body under a listing basis.
        let mut wants_col = RecipeNeeds::default();
        wants_col.cost_signals.insert(PriceSignal::SaleMin);
        assert_eq!(
            buy_stats_scope_key(&listing, &wants_col, "Aether".into()),
            Some(("Aether".into(), 7))
        );
        // A revenue signal never does: it reads the sell-world body.
        let rev = ProfitFormula::recipe_from_query(None, Some(PriceSignal::SaleMedian), None);
        assert_eq!(buy_stats_scope_key(&rev, &plain, "Aether".into()), None);
    }

    #[test]
    fn buy_stats_key_is_none_when_buy_scope_is_the_sell_world() {
        let f = ProfitFormula::recipe_from_query(
            Some(PriceSignal::SaleMedian),
            None,
            Some(BuyScope::World),
        );
        let same = RecipeNeeds {
            buy_scope_is_sell_world: true,
            ..RecipeNeeds::default()
        };
        assert_eq!(buy_stats_scope_key(&f, &same, "Gilgamesh".into()), None);
        let other = RecipeNeeds::default();
        assert_eq!(
            buy_stats_scope_key(&f, &other, "Gilgamesh".into()),
            Some(("Gilgamesh".into(), 7))
        );
        // Only a World scope can alias; a datacenter never does.
        let dc = ProfitFormula::recipe_from_query(Some(PriceSignal::SaleMedian), None, None);
        assert_eq!(
            buy_stats_scope_key(&dc, &same, "Aether".into()),
            Some(("Aether".into(), 7))
        );
    }

    /// The sell-scope resource key goes through `needed_bodies`, so the
    /// fetch gate lives in exactly one place — the rule `buy_stats_scope_key`
    /// and `stats_30_key` already follow.
    #[test]
    fn the_sell_scope_bodies_are_only_requested_when_a_wider_scope_is() {
        let world = ProfitFormula::recipe_from_query(None, None, None);
        let needs = RecipeNeeds::default();
        assert_eq!(sell_scope_key(&world, &needs, "Aether"), None);

        // Datacenter, listing revenue: the cheapest map only.
        // (`ProfitFormula` is `Copy`; a `.clone()` here is a
        // `clippy::clone_on_copy` failure under Task 9's `-D warnings`.)
        let dc = seat_sell_scope(world, Some(SellScope(Scope::Datacenter)));
        assert_eq!(
            sell_scope_key(&dc, &needs, "Aether"),
            Some(("Aether".to_string(), true, false, 7))
        );

        // A place that has not resolved is not a market. `revenue_place`
        // reads `UNRESOLVED_PLACE` until a sell world exists, and a body
        // fetched under that name is a guaranteed miss wearing a label the
        // player reads as a place.
        assert_eq!(sell_scope_key(&dc, &needs, UNRESOLVED_PLACE), None);
        assert_eq!(sell_scope_key(&dc, &needs, ""), None);

        // Datacenter, sale revenue: both halves.
        let dc_stats = seat_sell_scope(
            ProfitFormula::recipe_from_query(None, Some(PriceSignal::SaleMedian), None),
            Some(SellScope(Scope::Datacenter)),
        );
        assert_eq!(
            sell_scope_key(&dc_stats, &needs, "Aether"),
            Some(("Aether".to_string(), true, true, 7))
        );

        // The scope matched the buy scope, whose cheapest body is
        // unconditional: only the statistics half is left to fetch.
        let deduped = RecipeNeeds {
            sell_scope_is_buy_scope: true,
            ..RecipeNeeds::default()
        };
        assert_eq!(
            sell_scope_key(&dc_stats, &deduped, "Aether"),
            Some(("Aether".to_string(), false, true, 7))
        );
        // …and with a sale COST signal the buy side already fetched those
        // statistics, so there is nothing left at all.
        let both = seat_sell_scope(
            ProfitFormula::recipe_from_query(
                Some(PriceSignal::SaleMin),
                Some(PriceSignal::SaleMedian),
                Some(BuyScope::Datacenter),
            ),
            Some(SellScope(Scope::Datacenter)),
        );
        assert_eq!(sell_scope_key(&both, &deduped, "Aether"), None);

        // But if the buy scope ALIASES the sell world, `BuyScopeStats` is
        // never in the set and there is nothing to reuse — which is why the
        // page fills `buy_scope_is_sell_world` from its real gate rather
        // than letting `Default` answer `false`.
        //
        // `Some(BuyScope::World)`, spelled out: `BuyScope::default()` is the
        // DATACENTER, so the brief's `None` here left the alias rule unfired
        // and `BuyScopeStats` in the set — the same default trap that bit
        // Task 2's dedupe case 3, in the same test position.
        //
        // The page cannot produce this exact tuple (a datacenter's name is
        // never the sell world's, so `sell_scope_is_buy_scope` and a
        // World-aliased buy scope cannot both hold); it is kept for the same
        // reason Task 2 kept its case 3 — it is the only case here that
        // kills a `buy_covers` that ignores set membership.
        let aliased = RecipeNeeds {
            sell_scope_is_buy_scope: true,
            buy_scope_is_sell_world: true,
            ..RecipeNeeds::default()
        };
        let world_buy = seat_sell_scope(
            ProfitFormula::recipe_from_query(
                Some(PriceSignal::SaleMin),
                Some(PriceSignal::SaleMedian),
                Some(BuyScope::World),
            ),
            Some(SellScope(Scope::Datacenter)),
        );
        assert_eq!(
            sell_scope_key(&world_buy, &aliased, "Aether"),
            Some(("Aether".to_string(), false, true, 7))
        );
    }

    /// The page consults the gate rather than a constant, fills the needs
    /// from its real page state, and does not smuggle in a third viewport
    /// read. `-D warnings` proves only that *something* calls each one.
    #[test]
    fn the_page_wires_the_sell_scope_to_what_it_fetches() {
        // Squeezed throughout: every needle below is a multi-argument call
        // or a chained condition rustfmt is free to wrap, and a needle
        // written as one line then pins text the formatter never emits.
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(&format!(
                "{}(&formula,&needs,&{})",
                "sell_scope_key", "place"
            )),
            "the resource key must come from `sell_scope_key`"
        );
        // A COUNT, not an existence check: `buy_sale_stats_scope` has
        // carried this exact line since Phase C, so `contains` alone is
        // satisfied before this task writes anything and can never fail.
        assert_eq!(
            squeezed
                .matches(&format!(
                    "{}:{}.get(),",
                    "buy_scope_is_sell_world", "buy_scope_is_sell_world"
                ))
                .count(),
            3,
            "the sell-scope and sell-window needs must read the page's real \
             alias gate too, not `RecipeNeeds::default()`'s `false`"
        );
        assert!(
            squeezed.contains(&format!(
                "{}(ProfitFormula::recipe_from_query(cost_basis(),revenue_metric(),buy_scope()),sell_scope(),)",
                "seat_sell_scope"
            )),
            "`formula_page` must seat the selected sell scope"
        );
        // `NeededSignals::rev`'s first production reader. It was written by
        // `needed_signals` and read by nothing that ships until this line,
        // and the dead-code lint cannot say so — the derived `Debug` and
        // `PartialEq` count as reads — so a forgotten wiring would leave
        // CI green and the feature doing nothing.
        assert!(
            squeezed.contains(&format!("{}:signals.{},", "rev_signals", "rev")),
            "the sell-scope needs must carry `NeededSignals::rev`, or a \
             visible `rev-sale-*` column never fetches its body"
        );
        // The two places must be ONE place. `revenue_place`'s datacenter
        // arm falls back to the region when no datacenter has resolved
        // yet; `sell_scope_key` sends a name to the API and
        // `sell_scope_is_buy_scope` compares a name against the buy
        // scope's. If either of those reads anything but `revenue_place`,
        // the page fetches one market, dedupes against a second and labels
        // a third — with no test able to see it, because each half is
        // internally consistent.
        assert!(
            squeezed.contains(&format!("let{}={}.get();", "place", "revenue_place")),
            "the name `sell_scope_key` sends is `revenue_place`, fallback arm \
             included — not `sell_place`, and not a second resolution"
        );
        // The whole condition, not just the equality: an unresolved name
        // compared against another unresolved name answers `true`, and the
        // dedupe then reuses a body `needed_bodies` never put in the set.
        assert!(
            squeezed.contains(&format!(
                "{p}(&{r}.get())&&{p}(&{b}.get())&&{r}.get()=={b}.get()",
                p = "place_resolved",
                r = "revenue_place",
                b = "buy_scope_name"
            )),
            "the dedupe gate compares `revenue_place` against the buy \
             scope's name, and only once both have resolved"
        );
        // Both new props must carry the page's real values. Nothing else
        // here would notice a literal at the call site: a
        // `sell_scope_bodies=None` simply never raises the banner, and a
        // `sell_scope_is_buy_scope=false` is Task 8's dedupe silently
        // reading the wrong body.
        assert!(
            squeezed.contains(&format!("{}=bodies", "sell_scope_bodies")),
            "the table must be handed the resource's payload"
        );
        assert!(
            squeezed.contains(&format!("{s}={s}.get()", s = "sell_scope_is_buy_scope")),
            "…and the page's real dedupe gate, not a constant"
        );
        // The dependency gates do not depend on physical viewport width.
        assert!(!production_source().contains("wide_viewport"));
    }

    /// A sell-scope body that was asked for and did not arrive must be
    /// said, not silently re-priced: revenue falls through `SignalView`'s
    /// base layer to the buy scope while the strip, the picker heading and
    /// the live sentence all still name the scope. Both halves count —
    /// `listings_failed` as much as `stats_failed`, because the listing
    /// half is the one a listing-min URL depends on.
    #[test]
    fn a_failed_sell_scope_body_says_so_instead_of_silently_repricing() {
        let none = SellScopeBodies {
            listings: None,
            stats: None,
            listings_failed: false,
            stats_failed: false,
        };
        // The signal argument decides the listings-failed case, so every
        // assertion below names it. `true` = a sale signal, which reads the
        // statistics; `false` = listing-min, which cannot.
        for sale in [false, true] {
            assert_eq!(scope_fallback(&None, sale), None);
            assert_eq!(scope_fallback(&Some(none.clone()), sale), None);
            // Only the STATISTICS missed. `SignalView::quality` still holds
            // the scope's own cheapest listing, so revenue is priced at the
            // very place every label names and it is the *signal* that
            // degraded, not the market. Task 7 shipped one string for both
            // arms, saying prices "fall back to where ingredients are
            // priced" — false here, in seven locales.
            assert_eq!(
                scope_fallback(
                    &Some(SellScopeBodies {
                        stats_failed: true,
                        ..none.clone()
                    }),
                    sale
                ),
                Some(ScopeFallback::ScopeListings)
            );
            // Both gone: nothing here can price revenue, whatever the signal.
            assert_eq!(
                scope_fallback(
                    &Some(SellScopeBodies {
                        listings_failed: true,
                        stats_failed: true,
                        ..none.clone()
                    }),
                    sale
                ),
                Some(ScopeFallback::BuyScope)
            );
        }
        // The cheapest map missed and the statistics arrived. This is the
        // case Task 8 shipped wrong, and the one `SignalView::quality`
        // settles: it applies a non-zero stat row REGARDLESS of which layer
        // produced the listing, so a sale signal is still priced from this
        // market's own history and only a listing signal leaves it.
        let listings_only = Some(SellScopeBodies {
            listings_failed: true,
            ..none
        });
        assert_eq!(
            scope_fallback(&listings_only, true),
            Some(ScopeFallback::ScopeStats),
            "a sale signal reads the statistics, which arrived — the numbers \
             never left this market"
        );
        assert_eq!(
            scope_fallback(&listings_only, false),
            Some(ScopeFallback::BuyScope),
            "a listing signal cannot be rescued by statistics it never reads"
        );
        // Scoped to the ARM, not to the file: two existence checks would be
        // satisfied by a build that swapped the two keys, which is exactly
        // the defect being fixed wearing the other arm's clothes (Task 6's
        // review, minor 3). `view!` bodies are untouched by rustfmt, so the
        // squeezed text is stable.
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(&format!(
                "ScopeFallback::BuyScope=>view!{{{{t!(i18n,{},",
                "recipe_analyzer_sell_scope_unavailable"
            )),
            "the failed-cheapest-map arm must say the numbers left the place \
             the labels name"
        );
        assert!(
            squeezed.contains(&format!(
                "ScopeFallback::ScopeListings=>view!{{{{t!(i18n,{},",
                "recipe_analyzer_sell_scope_stats_unavailable"
            )),
            "…and the stats-only arm must say they stayed there"
        );
        assert!(
            squeezed.contains(&format!(
                "ScopeFallback::ScopeStats=>view!{{{{t!(i18n,{},",
                "recipe_analyzer_sell_scope_listings_unavailable"
            )),
            "…and the listings-only arm must say they stayed there too, via \
             the sale history — the arm Task 8 first shipped as ToBuyScope"
        );
        // Squeezed: the call is multi-line, so a raw needle would search for
        // text rustfmt will never emit — the failure this phase already
        // shipped once.
        assert!(
            squeezed.contains(&format!(
                "{}(&sell_scope_bodies,formula.get_untracked().revenue_signal().sale_stat().is_some(),)",
                "scope_fallback"
            )),
            "…off the same helper this test pins, and told which revenue \
             signal is in play — without that argument the listings-only arm \
             cannot be distinguished from the both-failed one"
        );

        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            let line = || view! { <div class="text-amber-400 text-sm">"amber"</div> };
            for stats_error in [false, true] {
                let today = view! {
                    <div class="flex flex-col gap-6">{stats_error.then(line)}</div>
                }
                .to_html();
                let with_second_line = view! {
                    <div class="flex flex-col gap-6">
                        {match false {
                            false => stats_error.then(line).into_any(),
                            true => view! {
                                {stats_error.then(line)}
                                <div class="text-amber-400 text-sm">"scope"</div>
                            }
                            .into_any(),
                        }}
                    </div>
                }
                .to_html();
                assert_eq!(
                    today, with_second_line,
                    "one `match` child renders the no-payload page exactly as \
                     it renders today (stats_error={stats_error})"
                );
                // The control the assertion above would be worthless
                // without: two `Option` children really do differ.
                let two_children = view! {
                    <div class="flex flex-col gap-6">
                        {stats_error.then(line)}
                        {false.then(line)}
                    </div>
                }
                .to_html();
                assert_ne!(
                    today, two_children,
                    "a second `Option` child writes a second `<!>` marker"
                );
            }
        });
        // Two halves rather than one literal: the call grew a second
        // argument, and pinning the whole expression here would duplicate
        // the call-shape needle above and break on every future argument.
        // What this assertion is FOR is the `None` arm — one child, not two.
        let squeezed_page = production_squeezed();
        assert!(
            squeezed_page.contains(&format!("match{}(&sell_scope_bodies,", "scope_fallback")),
            "the amber block must be one match on the fallback helper"
        );
        assert!(
            squeezed_page.contains("){None=>stats_line.into_any(),"),
            "production must route both amber lines through ONE child, or \
             the no-payload DOM grows a hydration marker"
        );
    }

    /// Every `.rs` under `src/`, paired with its production half, read off
    /// disk so a file added later is covered without anyone remembering to
    /// list it.
    ///
    /// The single-seam invariant this feeds is a **crate** property, not a
    /// file property. `with_sell_scope` is `pub` and `analyzer_kit` is
    /// reachable from everywhere, so a second production caller added in
    /// (say) `analyzer_kit/signals.rs` would satisfy `dead_code` — the
    /// method is live by now — and be completely invisible to a needle
    /// that reads only this file. `pub(in ...)` cannot close it either:
    /// `formula.rs` is not an ancestor of `routes::recipe_analyzer`.
    ///
    /// A file is split at its first `#[cfg(test)]` **only** when what
    /// follows really is a trailing test module; otherwise the whole file
    /// counts as production. Two files in this crate put a `#[cfg(test)]`
    /// helper ahead of real code (`components/data_table.rs`,
    /// `components/crafting_cost.rs`), and a blind split would hide
    /// everything after it. Over-counting is the safe direction for a test
    /// whose job is to find a caller nobody declared.
    fn crate_production_halves() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
                .expect("the crate's src tree is readable")
                .map(|e| e.expect("a readable directory entry").path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, out);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).expect("a readable source file");
                // Normalised so the assertion below reads the same on
                // Windows as it does in CI.
                let full = path.to_string_lossy().replace('\\', "/");
                let name = match full.rsplit_once("/src/") {
                    Some((_, rel)) => rel.to_string(),
                    None => full,
                };
                let production = match src.split_once(&format!("#[cfg({})]", "test")) {
                    Some((head, rest))
                        if rest.trim_start().starts_with(&format!("mod {}", "test")) =>
                    {
                        head.to_string()
                    }
                    _ => src,
                };
                out.push((name, production));
            }
        }
        let mut out = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut out,
        );
        // Components moved into crates must remain covered by this invariant.
        let frontend = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        for entry in std::fs::read_dir(frontend).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            if (name.starts_with("ultros-ui") || name == "ultros-frontend-core")
                && path.join("src").is_dir()
            {
                walk(&path.join("src"), &mut out);
            }
        }
        assert!(
            out.len() > 100,
            "the walk must reach the whole crate, not one directory"
        );
        out
    }

    /// **The Phase F pin.** The page's ledger and the table's ledger are two
    /// different constructions and only the table's prices rows, so a scope
    /// seated on the page alone yields a column of dashes behind a green
    /// suite — which is exactly how Phase E2's median tell shipped. Four
    /// assertions, in order of how hard they are to fool:
    ///
    /// 1. `with_sell_scope` has ONE caller in the crate's production half,
    ///    and it is in this file. A second one means somebody re-inlined
    ///    the seating and the two paths can drift again.
    /// 2. `seat_sell_scope` has exactly three call sites here: its own
    ///    definition, the page's `formula_page`, and the TABLE's
    ///    `formula`. Unwire the table and this drops to two.
    /// 3. The two seatings are TOLD APART, so the count cannot be
    ///    satisfied by a wrapper. `fn table_formula(..) { seat_sell_scope(..) }`
    ///    keeps the count at three while the table stops calling it, so
    ///    the counts only bite when something also pins the two call
    ///    *shapes*.
    /// 4. A pricing pass whose formula came out of that function — the same
    ///    call `run_with` makes — actually fills the column. This is the
    ///    behavioural half: the counts could all hold while the seating
    ///    did nothing.
    ///
    /// Assertion 3's needles are matched against `production_squeezed()`,
    /// not `production_source()`. Both seatings are calls rustfmt is
    /// obliged to break one-argument-per-line: the first argument alone,
    /// `ProfitFormula::recipe_from_query(cost_basis(), revenue_metric(),
    /// buy_scope()),`, is 76 characters at indent 12, so the call cannot
    /// fit in 100 columns and a single-line needle would pin text the
    /// formatter will never emit.
    #[test]
    fn the_tables_own_formula_is_what_fills_the_scope_column() {
        // The needle carries the leading dot so it counts CALLS: a bare
        // `with_sell_scope(` also matches the method's own definition in
        // `formula.rs`, which would make the "nowhere else" half of this
        // assertion unwritable.
        let call = format!(".{}(", "with_sell_scope");
        let callers: Vec<(String, usize)> = crate_production_halves()
            .into_iter()
            .map(|(name, production)| (name, production.matches(&call).count()))
            .filter(|(_, n)| *n > 0)
            .collect();
        assert_eq!(
            callers,
            vec![("routes/recipe_analyzer.rs".to_string(), 1)],
            "`with_sell_scope` is called from exactly one place in the whole \
             crate — `seat_sell_scope` — and from nowhere else, or the page \
             and the table can seat the scope differently again. Note the \
             split rule in `crate_production_halves`: a file whose first \
             `#[cfg(test)]` is not a trailing test module counts WHOLE, so a \
             call added inside such a file's tests is reported here as a \
             production caller"
        );

        let production = production_source();
        assert_eq!(
            production
                .matches(&format!("{}(", "with_sell_scope"))
                .count(),
            1,
            "`with_sell_scope` is called in exactly one place: `seat_sell_scope`"
        );
        assert_eq!(
            production
                .matches(&format!("{}(", "seat_sell_scope"))
                .count(),
            3,
            "its definition, the page's `formula_page`, and the TABLE's \
             `formula` memo — if this reads 2, the table is unwired and the \
             column ships as dashes"
        );
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(
                "seat_sell_scope(ProfitFormula::recipe_from_query(cost_basis(),\
                 revenue_metric(),buy_scope()),sell_scope,)"
            ),
            "the TABLE's formula memo must seat the scope from its own props"
        );
        assert!(
            squeezed.contains(
                "seat_sell_scope(ProfitFormula::recipe_from_query(cost_basis(),\
                 revenue_metric(),buy_scope()),sell_scope(),)"
            ),
            "…and the page's `formula_page` from its own signals"
        );

        // The behavioural half. `run_with` builds its formula with the same
        // function, so this exercises the production seating rather than a
        // hand-written `with_sell_scope`.
        let wanted = NeededSignals {
            scope_vs_home: true,
            ..NeededSignals::default()
        };
        let rows = run_with(
            PriceSignal::ListingMin,
            PriceSignal::ListingMin,
            &RunOpts {
                needs: wanted.clone(),
                sell_scope: Some(Scope::Region),
                scope_bodies: true,
                ..RunOpts::default()
            },
        );
        assert!(
            rows.iter()
                .any(|r| matches!(r.scope_vs_home, ScopeVsHome::Pair { .. })),
            "a pass seated through `seat_sell_scope` must fill the column"
        );
    }

    /// Which body the table prices revenue from. The middle case — the
    /// scope resolved to the buy scope's place, so the buy-side body stands
    /// in — is a silent re-price if it is wrong, and it is unreachable from
    /// a unit test while it lives inside the component, so it does not.
    #[test]
    fn the_table_resolves_the_revenue_side_from_the_pages_scope() {
        // NO `use RevenueSource::*;` here. Its `Scope` and `BuyScope`
        // variants land in the TYPE namespace and shadow the `Scope` alias
        // and the `BuyScope` enum this module imports from
        // `analyzer_kit::formula`, and `Scope::World` then fails to resolve
        // with `E0433: Scope is a variant, not a module`. Spell the
        // variants out.
        use RevenueSource::{BuyScope as FromBuyScope, Missing, Scope as FromScope, SellWorld};
        // Default scope: the sell world's own bodies, whatever else is true.
        for is_buy in [false, true] {
            for have in [false, true] {
                assert_eq!(
                    revenue_listings_source(Scope::World, is_buy, have),
                    SellWorld
                );
                assert_eq!(revenue_stats_source(Scope::World, is_buy, have), SellWorld);
            }
        }
        // Wider, body present: the scope's own, even if it also happens to
        // be the buy scope's place.
        assert_eq!(
            revenue_listings_source(Scope::Region, false, true),
            FromScope
        );
        assert_eq!(
            revenue_listings_source(Scope::Region, true, true),
            FromScope
        );
        // Wider, no body, but the place IS the buy scope: reuse it. That is
        // the dedupe `needed_bodies` counted on when it skipped the fetch.
        assert_eq!(
            revenue_listings_source(Scope::Datacenter, true, false),
            FromBuyScope
        );
        assert_eq!(
            revenue_stats_source(Scope::Datacenter, true, false),
            FromBuyScope
        );
        // Wider, no body, not the buy scope: nothing. `SignalView` falls to
        // its base layer for listings and `rev-sale-*` cells go "—" — and
        // Task 7's banner is what tells the player.
        assert_eq!(
            revenue_listings_source(Scope::Region, false, false),
            Missing
        );
        assert_eq!(revenue_stats_source(Scope::Region, false, false), Missing);

        // Squeezed, per `production_squeezed()`'s doc: both are three-argument
        // calls rustfmt breaks onto one line per argument, so `…_source(`
        // and `sell_scope_value` never share a source line.
        //
        // The needle runs to the CLOSING paren, not to the first argument.
        // `revenue_listings_source` and `revenue_stats_source` are
        // byte-identical delegations, so swapping the two call sites is a
        // genuine no-op; the third argument is the only thing that tells
        // them apart, and swapping THAT is a silent re-price — the scope's
        // cheapest map dropped whenever the statistics half is absent, and
        // used whenever it is present. A needle that stopped at
        // `(sell_scope_value,` could not see it.
        let squeezed = production_squeezed();
        assert!(
            squeezed.contains(&format!(
                "{}(sell_scope_value,sell_scope_is_buy_scope,{}.is_some(),)",
                "revenue_listings_source", "scope_prices"
            )),
            "the cheapest map's `have_body` must be the cheapest map's own"
        );
        assert!(
            squeezed.contains(&format!(
                "{}(sell_scope_value,sell_scope_is_buy_scope,{}.is_some(),)",
                "revenue_stats_source", "scope_stats_index"
            )),
            "…and the statistics index's must be the statistics index's own"
        );
        // …and the four arms each reach the value they name. The rule above
        // is a pure function with a truth table; the arm -> value mapping
        // lives inside the component and no unit test can render it, so a
        // swapped arm — `Scope => sell_world_prices`, the silent re-price
        // this whole task exists to prevent — is invisible to everything
        // else in this suite. A source read is worth exactly this much, and
        // it is more than nothing.
        assert!(
            squeezed.contains(
                "RevenueSource::SellWorld=>sell_world_prices.clone(),\
                 RevenueSource::BuyScope=>Some(prices.clone()),\
                 RevenueSource::Scope=>scope_prices,\
                 RevenueSource::Missing=>None,"
            ),
            "the cheapest-map arms must each read the body they name"
        );
        assert!(
            squeezed.contains(
                "RevenueSource::SellWorld=>(sell_window_index.clone(),sell_window_index.is_some()),\
                 RevenueSource::BuyScope=>(buy_stats_index.clone(),buy_stats_loaded),\
                 RevenueSource::Scope=>(scope_stats_index,true),\
                 RevenueSource::Missing=>(None,false),"
            ),
            "…and the statistics arms must publish the loaded flag that goes \
             with the body they read, or a failed scope fetch leaves the \
             strip's dot lit over fallen-back numbers"
        );
        // The two consumers of that flag. Substituting `sell_stats_loaded`
        // back into either is a one-token edit that nothing else in this
        // suite can see — both were live survivors of the mutation campaign
        // until these two needles existed — and each is a real defect: the
        // first lets the header marks name a sale signal the rows fell back
        // from, the second lets the strip's amber dot stay dark while they
        // did.
        assert!(
            squeezed.contains(".effective(buy_stats_loaded,revenue_stats_loaded)"),
            "the table's formula must downgrade on the body REVENUE reads"
        );
        assert!(
            squeezed.contains("stats_loaded.set((buy_stats_loaded,revenue_stats_loaded))"),
            "…and the pair it publishes to the strip must say the same thing"
        );
    }

    #[test]
    fn capped_flags_index_by_signal() {
        let capped = [PriceSignal::SaleAvg, PriceSignal::SaleMin]
            .into_iter()
            .collect();
        assert_eq!(capped_flags(&capped), [false, true, false, true]);
        assert_eq!(capped_flags(&BTreeSet::new()), [false; 4]);
    }

    #[test]
    fn worlds_tooltip_groups_by_datacenter_in_first_appearance_order() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            let entries = vec![
                (5, Some(("Cactuar".to_string(), "Aether".to_string())), 2),
                (9, Some(("Behemoth".to_string(), "Primal".to_string())), 1),
                (
                    7,
                    Some(("Adamantoise".to_string(), "Aether".to_string())),
                    1,
                ),
                (999, None, 1),
            ];
            let text = worlds_tooltip(i18n, &entries, 2);
            let aether = text.find("Aether").unwrap();
            let primal = text.find("Primal").unwrap();
            let cactuar = text.find("• Cactuar · ingredients: 2").unwrap();
            let adamantoise = text.find("• Adamantoise · ingredients: 1").unwrap();
            assert!(
                aether < cactuar && cactuar < adamantoise && adamantoise < primal,
                "{text}"
            );
            assert!(text.contains("• 999 · ingredients: 1"), "{text}");
            assert!(text.contains("Datacenters: 2"), "{text}");
            assert!(
                text.ends_with("buy side only · sub-craft materials not counted"),
                "{text}"
            );
        });
    }

    /// The enrichment key is the item the recipe produces plus the quality
    /// the row's *statistics* resolved to, so Trend, Drift and the 7-day
    /// numbers beside them all describe the same market.
    #[test]
    fn recipe_spark_key_is_item_and_stat_quality() {
        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(1)
            .map(|r| r.key_id.0)
            .collect();
        let mut r = Arc::try_unwrap(row(keys[0], 0, 0, 1.0, 1)).ok().unwrap();
        assert_eq!(
            recipe_spark_key(&(0, Arc::new(r.clone()))),
            (r.recipe.item_result, false)
        );
        r.stat_hq = true;
        assert_eq!(
            recipe_spark_key(&(3, Arc::new(r.clone()))),
            (r.recipe.item_result, true),
            "the key follows the quality the row's statistics came from"
        );
    }

    /// One series in, one keyed value out: the colour driver is computed
    /// here, so the cell never scans the points.
    #[test]
    fn a_series_becomes_a_keyed_spark_value() {
        let up = SparklineSeries {
            item_id: 42,
            hq: true,
            world_id: 1,
            points: vec![100, 0, 150],
            first_price: 100,
            last_price: 150,
        };
        let (key, value) = spark_entry(up);
        assert_eq!(key, (42, true));
        assert_eq!(value.points, vec![100, 0, 150]);
        assert_eq!(value.delta_pct, Some(50.0));
        // Nothing traded anywhere in the window (`first_price` is the first
        // non-zero point): no percentage, so the sparkline reads neutral and
        // Drift shows the dash.
        let quiet = SparklineSeries {
            item_id: 7,
            hq: false,
            world_id: 1,
            points: vec![0, 0],
            first_price: 0,
            last_price: 0,
        };
        assert_eq!(spark_entry(quiet).1.delta_pct, None);
    }

    /// The visible window is one request, derived from the grid's own
    /// geometry rather than a literal, and under the endpoint's 200-key cap.
    #[test]
    fn the_recipe_window_is_one_request_per_scroll_settle() {
        let rendered = row_range(6000.0, 600.0, RECIPE_ROW_HEIGHT, 500, GRID_OVERSCAN);
        let rendered = rendered.1 - rendered.0;
        assert_eq!(rendered, 16);
        let keys: Vec<SparkKey> = (0..rendered + 2 * PREFETCH_MARGIN)
            .map(|i| (i as i32, false))
            .collect();
        assert_eq!(keys.len(), 76);
        assert_eq!(
            chunk_keys(&keys, RECIPE_ENRICHMENT.max_keys_per_request).len(),
            1
        );
        assert_eq!(RECIPE_TREND_FEED.hours(), 168);
    }

    /// Rows for the fetch-window tests: one per fixture recipe, so every
    /// key is a distinct row rather than a repeat of the same item.
    fn window_rows() -> Vec<(usize, RecipeRow)> {
        let recipes = fixture_recipes();
        let base = Arc::try_unwrap(row(recipes[0].key_id.0, 0, 0, 1.0, 1))
            .ok()
            .unwrap();
        recipes
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut d = base.clone();
                d.recipe = r;
                (i, Arc::new(d))
            })
            .collect()
    }

    /// The window the lazy fetch actually asks for. Task 5 added the
    /// `visible_range` prop and proved only that it is additive on the
    /// server render; nothing exercised a real range. Both failure
    /// directions matter here: a range that never moves means the columns
    /// below the fold never load, and a range that spans the table means
    /// one scroll settle fetches every row on the page.
    #[test]
    fn the_visible_range_follows_the_scroll_and_bounds_the_fetch() {
        let at = |scroll, count| row_range(scroll, 600.0, RECIPE_ROW_HEIGHT, count, GRID_OVERSCAN);
        assert_eq!(at(0.0, 500), (0, 12));
        assert_eq!(at(6000.0, 500), (71, 87));
        assert_eq!(at(12000.0, 500), (146, 162));
        assert_eq!(at(39800.0, 500), (493, 500));
        assert_eq!(at(0.0, 4), (0, 4));
        assert_eq!(at(0.0, 0), (0, 0));
        let rows = window_rows();
        let range = at(6000.0, rows.len());
        let keys = visible_keys(
            &rows,
            range,
            PREFETCH_MARGIN,
            &HashSet::new(),
            recipe_spark_key,
        );
        let expected: Vec<SparkKey> = rows[41..117]
            .iter()
            .map(|(_, r)| (r.recipe.item_result, r.stat_hq))
            .collect();
        assert_eq!(keys, expected);
        assert_eq!(keys.len(), 76);
        assert!(
            keys.len() < rows.len(),
            "a scroll settle must not fetch the whole table"
        );
        // Settling again in the same place: every key is claimed already, so
        // the hook has nothing left to ask for.
        let seen: HashSet<SparkKey> = keys.into_iter().collect();
        assert!(visible_keys(&rows, range, PREFETCH_MARGIN, &seen, recipe_spark_key).is_empty());
    }

    /// The pinned pair's gate as the page composes it: `needed_bodies`
    /// names the 30-day sell-world body, and the loader's scope is the sell
    /// world — `None` before one resolves.
    fn stats_30_key(
        formula: &ProfitFormula,
        needs: &RecipeNeeds,
        world: Option<&str>,
    ) -> Option<String> {
        needed_bodies(formula, needs)
            .contains(&BodyRole::SellWorldStats(STATS_30_WINDOW_DAYS))
            .then(|| world.map(str::to_string))
            .flatten()
    }

    #[test]
    fn the_thirty_day_body_is_only_requested_when_a_30d_column_is() {
        let f = ProfitFormula::recipe_from_query(None, None, None);
        let idle = RecipeNeeds::default();
        assert_eq!(stats_30_key(&f, &idle, Some("Gilgamesh")), None);
        let wants = RecipeNeeds {
            stats_30: true,
            ..RecipeNeeds::default()
        };
        assert_eq!(
            stats_30_key(&f, &wants, Some("Gilgamesh")),
            Some("Gilgamesh".into())
        );
        // No sell world resolved yet: nothing to fetch from.
        assert_eq!(stats_30_key(&f, &wants, None), None);

        // Visibility and the sort target are separate paths into the gate,
        // and each 30-day column reaches it on its own.
        for token in [COL_VOLUME_30D, COL_VWAP_30D] {
            let on = parse_visible_cols(
                ColumnQuery {
                    cols: Some(token),
                    ..Default::default()
                },
                &OPTIONAL_COLUMN_ORDER,
                &DEFAULT_COLS,
            );
            assert!(stats_30_wanted(&on, None), "{token} visible");
        }
        for mode in [SortMode::Volume30, SortMode::Vwap30] {
            assert!(stats_30_wanted(&HashSet::new(), Some(mode)), "{mode}");
        }
        // The off direction: neither a plain page nor another sort target
        // reaches the 438 KB body.
        assert!(!stats_30_wanted(&HashSet::new(), None));
        assert!(!stats_30_wanted(&HashSet::new(), Some(SortMode::Profit)));
        let default_page = parse_visible_cols(
            ColumnQuery::default(),
            &OPTIONAL_COLUMN_ORDER,
            &DEFAULT_COLS,
        );
        assert!(!stats_30_wanted(&default_page, None));

        // End to end, the way the page composes them: the visible columns
        // and the sort target are what the fetch key is built from.
        let from = |visible: &HashSet<&'static str>, sort| {
            stats_30_key(
                &f,
                &RecipeNeeds {
                    stats_30: stats_30_wanted(visible, sort),
                    ..RecipeNeeds::default()
                },
                Some("Gilgamesh"),
            )
        };
        let vwap_on = parse_visible_cols(
            ColumnQuery {
                cols: Some(COL_VWAP_30D),
                ..Default::default()
            },
            &OPTIONAL_COLUMN_ORDER,
            &DEFAULT_COLS,
        );
        assert_eq!(from(&vwap_on, None), Some("Gilgamesh".into()));
        assert_eq!(
            from(&HashSet::new(), Some(SortMode::Volume30)),
            Some("Gilgamesh".into())
        );
        assert_eq!(from(&default_page, None), None);
    }

    #[test]
    fn the_sparkline_fetch_only_runs_for_requested_columns() {
        for token in [COL_TREND, COL_DRIFT] {
            let on = parse_visible_cols(
                ColumnQuery {
                    cols: Some(token),
                    ..Default::default()
                },
                &OPTIONAL_COLUMN_ORDER,
                &DEFAULT_COLS,
            );
            assert!(spark_rows_wanted(&on), "{token} visible");
        }
        // The default page wants neither, toggle or no toggle.
        assert!(!spark_rows_wanted(&parse_visible_cols(
            ColumnQuery::default(),
            &OPTIONAL_COLUMN_ORDER,
            &DEFAULT_COLS
        )));
        // An empty mirror is what the hook sees then, and it selects no
        // keys at all: its effect returns before it schedules a fetch.
        let empty: Vec<(usize, RecipeRow)> = Vec::new();
        assert!(
            visible_keys(
                &empty,
                row_range(0.0, 600.0, RECIPE_ROW_HEIGHT, 0, GRID_OVERSCAN),
                PREFETCH_MARGIN,
                &HashSet::new(),
                recipe_spark_key,
            )
            .is_empty()
        );
    }

    /// Explicitly inserted columns remain usable on mobile without requiring
    /// a filter or a sort parameter to force their providers awake.
    #[test]
    fn explicit_market_columns_fetch_without_viewport_or_query_overrides() {
        for token in [COL_VOLUME_30D, COL_VWAP_30D, COL_TREND, COL_DRIFT] {
            let visible = parse_visible_cols(
                ColumnQuery {
                    cols: Some(token),
                    ..Default::default()
                },
                &OPTIONAL_COLUMN_ORDER,
                &DEFAULT_COLS,
            );
            let queried = recipe_query_columns(visible.clone(), &HashSet::new(), None);
            assert_eq!(queried, visible);
            assert_eq!(
                stats_30_wanted(&queried, None),
                matches!(token, COL_VOLUME_30D | COL_VWAP_30D),
                "{token}: explicitly inserted 30-day columns fetch on every screen",
            );
            assert_eq!(
                spark_rows_wanted(&queried),
                matches!(token, COL_TREND | COL_DRIFT),
                "{token}: explicitly inserted trend columns fetch on every screen",
            );
        }
        for mode in [SortMode::Volume30, SortMode::Vwap30] {
            assert!(stats_30_wanted(&HashSet::new(), Some(mode)));
        }
        let default_page = parse_visible_cols(
            ColumnQuery::default(),
            &OPTIONAL_COLUMN_ORDER,
            &DEFAULT_COLS,
        );
        assert!(!stats_30_wanted(&default_page, None));
        assert!(!spark_rows_wanted(&default_page));

        let f = ProfitFormula::recipe_from_query(None, None, None);
        let needs = RecipeNeeds {
            stats_30: stats_30_wanted(&HashSet::from([COL_VOLUME_30D]), None),
            ..RecipeNeeds::default()
        };
        assert!(
            needed_bodies(&f, &needs).contains(&BodyRole::SellWorldStats(STATS_30_WINDOW_DAYS))
        );
        assert_eq!(
            stats_30_key(&f, &needs, Some("Gilgamesh")),
            Some("Gilgamesh".into())
        );
    }

    #[test]
    fn the_page_wires_both_gates_to_query_dependencies() {
        let production = production_source();
        let squeezed: String = production.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(squeezed.contains("stats_30:stats_30_wanted(&query_cols.get(),sort_mode.get())"));
        assert!(squeezed.contains("query_cols.with(spark_rows_wanted)"));
        assert!(
            !production.contains("wide_viewport"),
            "Physical screen width must not disable an inserted column's provider",
        );
    }

    /// Every sale-signal label follows the page window: the basis picker,
    /// the header pills' names, the sub-labels, the help lines and the
    /// window-and-place line. With no page window in context they say what
    /// they always said.
    #[test]
    fn sale_signal_labels_follow_the_page_window() {
        let _ = any_spawner::Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<crate::i18n::Locale>());
            let i18n = use_i18n();
            assert_eq!(
                signal_label(i18n, PriceSignal::SaleMedian, Window::D7),
                "Sale median (7d)"
            );
            assert_eq!(
                signal_label(i18n, PriceSignal::SaleMedian, Window::D30),
                "Sale median (30d)"
            );
            assert_eq!(
                signal_label(i18n, PriceSignal::ListingMin, Window::D30),
                "Cheapest listing"
            );
            assert_eq!(
                short_signal(i18n, PriceSignal::SaleMin, Window::D90),
                "90d min"
            );
            assert_eq!(
                short_signal(i18n, PriceSignal::SaleMedian, Window::D7),
                "7d median"
            );
            assert_eq!(
                short_signal(i18n, PriceSignal::ListingMin, Window::D90),
                "listing"
            );
            assert!(signal_help(i18n, PriceSignal::SaleAvg, Window::D30).contains("30 days"));
            assert_eq!(
                window_and_place(Window::D30, "Gilgamesh"),
                "30d · Gilgamesh"
            );
            assert_eq!(window_and_place(Window::D7, "Gilgamesh"), "7d · Gilgamesh");
            let options = cost_basis_options(i18n, Window::D1);
            assert_eq!(
                options.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
                ["listing-min", "sale-median", "sale-min", "sale-avg"]
            );
            assert_eq!(options[1].1, "Sale median (1d)");
            // No page window in context: seven days, as before the window.
            assert_eq!(label_sale_median(i18n), "Sale median (7d)");
            assert_eq!(label_rev_gil(i18n), "Gil traded (7d)");
            assert_eq!(label_cost_gil(i18n), "Thinnest ingredient market (7d)");
        });
    }

    /// The loader is told which sell-world windows the page fetches on its
    /// own gate: the seven-day context body always, the page window when
    /// a sale signal reads the sell world there.
    #[test]
    fn the_page_provides_the_context_body_and_the_window_body() {
        assert_eq!(provided_windows(None), vec![Window::D7]);
        assert_eq!(
            provided_windows(Some(&("Gilgamesh".into(), 30))),
            vec![Window::D7, Window::D30]
        );
        assert_eq!(
            provided_windows(Some(&("Gilgamesh".into(), 14))),
            vec![Window::D7]
        );
    }

    /// The sell world's window body is a formula body only off the
    /// seven-day window and only when a sale signal reads the sell world.
    #[test]
    fn the_sell_window_body_is_only_requested_off_the_context_window() {
        let listing = ProfitFormula::recipe_from_query(None, None, None);
        let median = ProfitFormula::recipe_from_query(None, Some(PriceSignal::SaleMedian), None);
        let at = |days| RecipeNeeds {
            window: days,
            ..RecipeNeeds::default()
        };
        assert_eq!(sell_window_key(&median, &at(7), Some("Gilgamesh")), None);
        assert_eq!(sell_window_key(&listing, &at(30), Some("Gilgamesh")), None);
        assert_eq!(
            sell_window_key(&median, &at(30), Some("Gilgamesh")),
            Some(("Gilgamesh".into(), 30))
        );
        assert_eq!(sell_window_key(&median, &at(30), None), None);
        // A visible gil column asks for it under a listing basis too.
        let gil = RecipeNeeds {
            rev_gil: true,
            ..at(90)
        };
        assert_eq!(
            sell_window_key(&listing, &gil, Some("Gilgamesh")),
            Some(("Gilgamesh".into(), 90))
        );
        // At a wider sell scope the scope's body serves revenue, not the
        // sell world's…
        let wider = median.with_sell_scope(SellScope(Scope::Region));
        assert_eq!(sell_window_key(&wider, &at(30), Some("Gilgamesh")), None);
        // …unless the buy side aliases the sell world under a sale cost
        // signal, which reads the sell world's body at the window.
        let aliased = ProfitFormula::recipe_from_query(
            Some(PriceSignal::SaleMin),
            None,
            Some(BuyScope::World),
        )
        .with_sell_scope(SellScope(Scope::Region));
        let needs = RecipeNeeds {
            buy_scope_is_sell_world: true,
            ..at(30)
        };
        assert_eq!(
            sell_window_key(&aliased, &needs, Some("Gilgamesh")),
            Some(("Gilgamesh".into(), 30))
        );
        // The gil wants reach the gate from visibility and the sort target.
        assert!(rev_gil_wanted(&HashSet::from([COL_REV_GIL]), None));
        assert!(rev_gil_wanted(&HashSet::new(), Some(SortMode::RevGil)));
        assert!(!rev_gil_wanted(&HashSet::new(), None));
        assert!(cost_gil_wanted(&HashSet::from([COL_COST_GIL]), None));
        assert!(cost_gil_wanted(&HashSet::new(), Some(SortMode::CostGil)));
        assert!(!cost_gil_wanted(&HashSet::new(), Some(SortMode::RevGil)));
        // Hop gain and Scope vs home price the sell world's own market
        // under a sale signal; the page hands their wants to the gate.
        assert!(
            production_squeezed().contains("hop:signals.hop,scope_vs_home:signals.scope_vs_home,"),
            "the sell-window needs must carry the two home-side wants"
        );
        let hop = RecipeNeeds {
            hop: true,
            ..at(30)
        };
        let sale_cost = ProfitFormula::recipe_from_query(Some(PriceSignal::SaleMedian), None, None);
        assert_eq!(
            sell_window_key(&sale_cost, &hop, Some("Gilgamesh")),
            Some(("Gilgamesh".into(), 30))
        );
        // …and a hidden query on either column keeps its body requested.
        let queried = recipe_query_columns(
            HashSet::new(),
            &HashSet::from([COL_COST_GIL.to_string()]),
            Some(&format!("grid:{COL_REV_GIL}")),
        );
        assert!(cost_gil_wanted(&queried, None) && rev_gil_wanted(&queried, None));
    }

    /// The gil cells: a row from the body, "—" without one, and
    /// "unavailable" when that side's body failed; sorted "—" last.
    #[test]
    fn gil_cells_distinguish_failed_bodies_from_missing_rows() {
        let recipe = fixture_recipes()[0];
        let mut r = row(recipe.key_id.0, 100, 10, 1.0, 7);
        let ctx = test_ctx();
        assert_eq!(
            cell_rev_gil(&r, &ctx),
            CellValue::LateCount(Enrich::Missing)
        );
        assert_eq!(
            cell_cost_gil(&r, &ctx),
            CellValue::LateCount(Enrich::Missing)
        );
        {
            let r = Arc::make_mut(&mut r);
            r.rev_gil = Some(1_234);
            r.cost_gil = Some(56);
        }
        assert_eq!(
            cell_rev_gil(&r, &ctx),
            CellValue::LateCount(Enrich::Ready(1_234))
        );
        assert_eq!(
            cell_cost_gil(&r, &ctx),
            CellValue::LateCount(Enrich::Ready(56))
        );
        Arc::make_mut(&mut r).stats_failed = StatFailures {
            buy: true,
            sell: false,
            revenue: true,
        };
        assert_eq!(
            cell_rev_gil(&r, &ctx),
            CellValue::LateCount(Enrich::Unavailable)
        );
        assert_eq!(
            cell_cost_gil(&r, &ctx),
            CellValue::LateCount(Enrich::Unavailable)
        );
        let keys: Vec<i32> = fixture_recipes()
            .iter()
            .take(3)
            .map(|r| r.key_id.0)
            .collect();
        let mut rows = vec![
            row(keys[0], 1, 0, 1.0, 1),
            row(keys[1], 1, 0, 1.0, 1),
            row(keys[2], 1, 0, 1.0, 1),
        ];
        Arc::make_mut(&mut rows[0]).rev_gil = Some(10);
        Arc::make_mut(&mut rows[1]).rev_gil = Some(20);
        let order = |dir| {
            sort_recipes(&rows, SortMode::RevGil, dir, None)
                .into_iter()
                .map(|(_, r)| r.recipe.key_id.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(SortDir::Desc), vec![keys[1], keys[0], keys[2]]);
        assert_eq!(order(SortDir::Asc), vec![keys[0], keys[1], keys[2]]);
    }

    /// `rev-gil` is the output's gil traded for the quality the price used;
    /// `cost-gil` is the least gil traded among the ingredient lines the
    /// pass bought on the market — both qualities, or HQ alone under
    /// Require HQ — and neither exists without its side's body.
    #[test]
    fn gil_traded_reads_the_priced_quality_and_the_thinnest_ingredient_market() {
        static RECIPE: Recipe = Recipe {
            key_id: xiv_gen::RecipeId(9999100),
            item_result: 9999101,
            amount_result: 1,
            ingredient: [9999102, 9999103, 0, 0, 0, 0, 0, 0],
            amount_ingredient: [1, 1, 0, 0, 0, 0, 0, 0],
            craft_type: 0,
            recipe_level_table: 0,
        };
        let listings = CheapestListingsMap::from(CheapestListings {
            cheapest_listings: [
                (RECIPE.item_result, false, 1_000),
                (RECIPE.item_result, true, 1_500),
                (9999102, false, 10),
                (9999102, true, 20),
                (9999103, false, 10),
                (9999103, true, 20),
                (9999104, false, 5),
            ]
            .into_iter()
            .map(|(item_id, hq, cheapest_price)| CheapestListingItem {
                item_id,
                hq,
                cheapest_price,
                world_id: 1,
            })
            .collect(),
        });
        let stats: StatsIndex = [
            (RECIPE.item_result, false, 8_000u64),
            (RECIPE.item_result, true, 9_000),
            (9999102, false, 300),
            (9999102, true, 700),
            (9999103, false, 50),
            (9999103, true, 60),
            (9999104, false, 3),
        ]
        .into_iter()
        .map(|(item_id, hq, gil_volume)| {
            (
                (item_id, hq),
                ItemSaleStats {
                    item_id,
                    hq,
                    gil_volume,
                    ..Default::default()
                },
            )
        })
        .collect();
        let run_with = |require_hq: bool,
                        buy_stats: Option<&StatsIndex>,
                        prices: &CheapestListingsMap,
                        sub_recipes: &HashMap<ItemId, Vec<&'static Recipe>>|
         -> RecipeProfitData {
            let formula = ProfitFormula::recipe_from_query(None, None, None);
            let (rows, _) = price_rows(&PriceInputs {
                listing_stats_match: true,
                stats_failed: StatFailures::default(),
                recipes: &[&RECIPE],
                recipe_level_tables: &xiv_gen_db::data().recipe_level_tables,
                recipes_by_output: sub_recipes,
                buy_listings: prices,
                sell_listings: Some(prices),
                buy_stats,
                sell_stats: &stats,
                sell_window_stats: Some(&stats),
                revenue_listings: Some(prices),
                revenue_stats: Some(&stats),
                raw_sales: &HashMap::new(),
                formula,
                levels: &CrafterLevels::default(),
                job_filter: None,
                use_subcrafts: !sub_recipes.is_empty(),
                require_hq,
                filter_outliers: false,
                sold_only: false,
                last_sold_within_secs: None,
                now_unix: 1_700_000_000,
                shards: ShardsMode::ExcludeShards,
                on_hand: None,
                needs: &needed_signals(&formula, &SignalWants::default(), false),
                home_world_id: 1,
                dc_of: &|_| None,
            });
            rows.into_iter().next().expect("the fixture is profitable")
        };
        let run =
            |require_hq, buy_stats| run_with(require_hq, buy_stats, &listings, &HashMap::new());
        let nq = run(false, Some(&stats));
        assert!(!nq.stat_hq, "the cheaper NQ listing wins the price");
        assert_eq!(
            nq.rev_gil,
            Some(8_000),
            "the priced quality's gil, never the other quality's"
        );
        assert_eq!(
            nq.cost_gil,
            Some(110),
            "the thinnest line over both qualities: min(300 + 700, 50 + 60)"
        );
        assert_eq!(nq.revenue_world_id, 1);
        let hq = run(true, Some(&stats));
        assert_eq!(
            hq.rev_gil,
            Some(8_000),
            "Require HQ prices ingredients, not the output"
        );
        assert_eq!(hq.cost_gil, Some(60), "HQ rows only under Require HQ");
        assert_eq!(
            run(false, None).cost_gil,
            None,
            "no buy-scope body, no figure"
        );
        assert_eq!(run(false, None).rev_gil, Some(8_000));
        let mut nq_only = listings.clone();
        nq_only.map.retain(|key, _| !key.hq);
        assert_eq!(
            run_with(true, Some(&stats), &nq_only, &HashMap::new()).cost_gil,
            Some(50),
            "the cost pass falls back to NQ, so the liquidity must follow it"
        );
        static SUB: Recipe = Recipe {
            key_id: xiv_gen::RecipeId(9999110),
            item_result: 9999103,
            amount_result: 1,
            ingredient: [9999104, 0, 0, 0, 0, 0, 0, 0],
            amount_ingredient: [1, 0, 0, 0, 0, 0, 0, 0],
            craft_type: 0,
            recipe_level_table: 0,
        };
        let nested = run_with(
            false,
            Some(&stats),
            &listings,
            &HashMap::from([(ItemId(9999103), vec![&SUB])]),
        );
        assert_eq!(nested.cost, 15);
        assert_eq!(
            nested.cost_gil,
            Some(3),
            "the winning subcraft's leaf is the bottleneck"
        );
    }
}
