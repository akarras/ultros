//! Adapter for a server-rendered recipe ranking. No Leptos runtime or
//! reactive contexts are needed. The regular grid owns all pricing rules.
use super::*;
pub use ultros_frontend_core::global_state::crafter_levels::CrafterLevels;

/// The URL accepts both day counts and durations such as "1d 12h".
pub fn last_sold_seconds(raw: &str) -> Option<u64> {
    last_sold_within_secs(Some(raw))
}

pub struct Inputs<'a> {
    pub recipes: &'a [&'static Recipe],
    pub recipes_by_output: &'a HashMap<ItemId, Vec<&'static Recipe>>,
    pub home_world_id: i32,
    pub locations: &'a HashMap<i32, Arc<(String, String)>>,
    pub buy: &'a CheapestListingsMap,
    pub home: &'a CheapestListingsMap,
    pub revenue: &'a CheapestListingsMap,
    pub buy_stats: Option<&'a StatsIndex>,
    pub home_stats: Option<&'a StatsIndex>,
    pub revenue_stats: Option<&'a StatsIndex>,
    pub context_stats: Option<&'a StatsIndex>,
    pub recent: &'a [SaleData],
    pub formula: ProfitFormula,
    pub levels: &'a CrafterLevels,
    pub job: Option<&'a str>,
    pub use_subcrafts: bool,
    pub require_hq: bool,
    pub include_crystals: bool,
    pub filter_outliers: bool,
    pub sold_only: bool,
    pub last_sold_seconds: Option<u64>,
    pub wants: SignalWants,
    pub on_hand: Option<&'a HashMap<i32, i32>>,
}

/// Only the flat numbers that the server can rank or show in a cell.
/// A missing output sale leaves the cost visible and the entire ledger absent.
pub struct RecipeQuote {
    pub recipe_id: i32,
    pub item_id: i32,
    pub job: &'static str,
    pub recipe_level: i32,
    pub yield_amount: i32,
    pub hq: bool,
    /// The exact output quality on the selected world, before price signals.
    pub listing: Option<i32>,
    /// The cheapest listing in the buying area, independent of home and revenue.
    pub location: Option<Arc<(String, String)>>,
    pub last_sold: Option<i64>,
    pub crafting_cost: i32,
    /// Missing material quotes make the cost a lower bound.
    pub missing: u16,
    pub line: Option<ProfitLine>,
    pub daily_sales: f32,
    pub profit_per_day: Option<i32>,
    pub recent_sales_count: usize,
    pub average: Option<i32>,
    pub units: Option<u64>,
    pub scope_delta: Option<i32>,
    pub revenue_volume: Option<u64>,
    pub ingredient_volume: Option<u64>,
    pub travel_worlds: Option<Vec<(i32, u16)>>,
    pub travel_locations: Option<Vec<Arc<(String, String)>>>,
    pub confidence: ConfidenceBand,
    pub vwap: i32,
    pub cost_alt: [Option<i32>; 4],
    pub rev_alt: [Option<i32>; 4],
    pub fell_back: bool,
    /// A listing with no matching sales comparison for this market and quality.
    pub unverified: bool,
    pub suspicious: bool,
    pub revenue_world_id: i32,
    pub hop_saving: Option<i32>,
    pub travel_required: bool,
}

pub fn quotes(input: Inputs<'_>) -> Vec<RecipeQuote> {
    let needs = needed_signals(&input.formula, &input.wants, input.use_subcrafts);
    let mut raw_sales = HashMap::<i32, Vec<&SaleData>>::new();
    for row in input.recent {
        raw_sales.entry(row.item_id).or_default().push(row);
    }
    let empty = StatsIndex::new();
    let context = PriceInputs {
        listing_stats_match: true,
        stats_failed: StatFailures::default(),
        recipes: input.recipes,
        recipe_level_tables: &xiv_gen_db::data().recipe_level_tables,
        recipes_by_output: input.recipes_by_output,
        buy_listings: input.buy,
        sell_listings: Some(input.home),
        buy_stats: input.buy_stats,
        sell_stats: input.context_stats.unwrap_or(&empty),
        sell_window_stats: input.home_stats,
        revenue_listings: Some(input.revenue),
        revenue_stats: input.revenue_stats,
        raw_sales: &raw_sales,
        formula: input.formula,
        levels: input.levels,
        job_filter: input.job,
        use_subcrafts: input.use_subcrafts,
        require_hq: input.require_hq,
        filter_outliers: input.filter_outliers,
        sold_only: input.sold_only,
        last_sold_within_secs: input.last_sold_seconds,
        now_unix: hour_now_unix(),
        shards: if input.include_crystals {
            ShardsMode::IncludeMarket
        } else {
            ShardsMode::ExcludeShards
        },
        on_hand: input.on_hand,
        needs: &needs,
        home_world_id: input.home_world_id,
        dc_of: &|id| input.locations.get(&id).map(|p| p.1.as_str()),
    };
    price_rows_with(&context, |row| {
        Some(RecipeQuote {
            recipe_id: row.recipe.key_id.0,
            item_id: row.recipe.item_result,
            job: craft_type_acronym(row.recipe.craft_type),
            recipe_level: row.required_level,
            yield_amount: row.recipe.amount_result.max(1),
            hq: row.stat_hq,
            listing: recipe_market_subject(&row, Some(input.home)).listing_price,
            location: input.locations.get(&row.cheapest_world_id).cloned(),
            last_sold: (row.last_sold_unix > 0).then_some(row.last_sold_unix),
            crafting_cost: row.cost,
            missing: row.unpriced,
            line: row.line,
            daily_sales: row.daily_sales,
            profit_per_day: row
                .profit()
                .map(|profit| profit_per_day_from_rate(profit, row.daily_sales)),
            recent_sales_count: row.total_sales,
            units: row.has_sell_stats.then_some(row.units_sold),
            average: (row.total_sales > 0).then_some(row.avg_price),
            scope_delta: scope_vs_home_delta(&row),
            revenue_volume: row.rev_gil,
            ingredient_volume: row.cost_gil,
            confidence: row.confidence,
            vwap: row.vwap,
            cost_alt: row.cost_alt,
            rev_alt: row.rev_alt,
            fell_back: row.fell_back(),
            unverified: row.listing_assessment == ListingAssessment::Unverified,
            suspicious: row.listing_assessment == ListingAssessment::Suspicious,
            revenue_world_id: row.revenue_world_id,
            hop_saving: match row.hop {
                Some(HopGain::Gain(saving)) => Some(saving),
                _ => None,
            },
            travel_required: matches!(row.hop, Some(HopGain::Needed)),
            travel_locations: row.worlds.as_ref().map(|w| {
                w.worlds
                    .iter()
                    .filter_map(|(id, _)| input.locations.get(id).cloned())
                    .collect()
            }),
            travel_worlds: row.worlds.map(|w| w.worlds),
        })
    })
    .0
}
