//! Recipes share pricing with the advanced grid. Fetch each scope/window at
//! most once per scan, including when both sides refer to the same world.
use super::*;
use crate::web::agent::{
    decode_market_json, normalize_crafter_job, recipes_by_output, shared_heavy_semaphore,
};
use ultros_api_types::{
    recent_sales::RecentSales,
    sale_stats::{BulkSaleStats, BulkSaleStatsColumnar},
};
use ultros_app::{
    craft_options::{COOKIE_NAME, CraftOptions},
    recipe_report::{self, CrafterLevels, RecipeQuote},
};
use ultros_calc::{
    formula::{BuyScope, PriceSignal, ProfitFormula, SellScope},
    needed::{SignalWants, needed_signals},
    pricing::StatsIndex,
};

pub(super) const SIGNALS: &[(&str, &str)] = &[
    ("listing-min", "Lowest listing"),
    ("sale-median", "Median sale"),
    ("sale-min", "Lowest sale"),
    ("sale-avg", "Mean sale"),
];

pub(super) fn preferences(tool: &str, q: &mut Query, headers: &HeaderMap) -> CrafterLevels {
    if !matches!(tool, "recipe-analyzer" | "fc-crafting-analyzer") {
        return CrafterLevels::default();
    }
    let prefs = cookie(headers, COOKIE_NAME)
        .and_then(|v| v.parse::<CraftOptions>().ok())
        .unwrap_or_default();
    if tool == "fc-crafting-analyzer" {
        q.0.entry("crystals".into())
            .or_insert_with(|| u8::from(!prefs.exclude_shards).to_string());
        return CrafterLevels::default();
    }
    for (key, enabled) in [
        ("crystals", !prefs.exclude_shards),
        ("subcrafts", prefs.include_subcrafts),
        ("hq", prefs.require_hq),
    ] {
        if enabled && q.get(key).is_empty() {
            q.0.insert(key.into(), "1".into());
        }
    }
    if q.get("all-levels") == "1" {
        return CrafterLevels::default();
    }
    cookie(headers, "CRAFTER_LEVELS")
        .and_then(|v| v.parse().ok())
        .unwrap_or_default()
}

pub(in crate::topcoat) async fn stats(
    state: &WebState,
    name: &str,
    days: u16,
) -> Option<StatsIndex> {
    let response = state
        .market_client
        .sale_stats(name, Some(days), Some("columnar"), &Default::default())
        .await
        .ok()?;
    let columns: BulkSaleStatsColumnar = decode_market_json(response).await.ok()?;
    let count = columns.item_id.len();
    let stats = BulkSaleStats::from(columns);
    if stats.stats.len() != count {
        return None;
    }
    Some(
        stats
            .stats
            .into_iter()
            .map(|row| ((row.item_id, row.hq), row))
            .collect(),
    )
}

fn comparison_cost(key: &str) -> Option<PriceSignal> {
    match key {
        "list_cost" => Some(PriceSignal::ListingMin),
        "min_cost" => Some(PriceSignal::SaleMin),
        "avg_cost" => Some(PriceSignal::SaleAvg),
        "median_cost" => Some(PriceSignal::SaleMedian),
        _ => None,
    }
}

// Carry over only the planner's own inputs. A private quote may ask the
// planner to use this browser's inventory, never include counts in the URL.
pub(super) fn plan_options(q: &Query, world: &str, with_stock: bool) -> String {
    let scope = match q.get("buy") {
        "world" => "world",
        // Scrips can use partner regions. The result summary explains the
        // planner's narrower scope before the player follows a craft link.
        "region" | "connected" => "region",
        _ => "datacenter",
    };
    let flag = |enabled| if enabled { "true" } else { "false" };
    Query::default().url(&[
        ("world", world),
        ("buy-scope", scope),
        ("require-hq", flag(q.get("hq") == "1")),
        ("shards-exclude", flag(q.get("crystals") != "1")),
        ("subcrafts", flag(q.get("subcrafts") == "1")),
        (
            "include-vendors",
            if q.get("prices") == "listings" {
                "false"
            } else {
                ""
            },
        ),
        ("stock", if with_stock { "1" } else { "" }),
        ("lang", q.get("lang")),
    ])
}

pub(super) async fn calculate(
    state: &WebState,
    world: &str,
    q: &market::Scan,
    window: ResultWindow,
    pricing: Pricing,
    filters: TableFilter,
) -> Option<Table> {
    let _permit = shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    let home = state.world_helper.lookup_world_by_name(world)?;
    let home_world_id = home.as_world()?.id;
    let buy_scope = q.get("buy").parse::<BuyScope>().unwrap_or_default();
    let sell_scope = q.get("sell-scope").parse::<SellScope>().unwrap_or_default();
    let sale = sell_scope.scope();
    let formula = ProfitFormula::recipe_from_query(
        q.get("cost-basis").parse().ok(),
        q.get("revenue").parse().ok(),
        Some(buy_scope),
    )
    .with_sell_scope(sell_scope);
    let grid = columns::grid(columns::RECIPES, q, "recipe-analyzer", |r| r.item_id)?;
    let mut cols = columns::select(columns::RECIPES, q)?;
    // Hidden predicates and the active sort need the same price sources.
    for column in columns::RECIPES {
        let key = column.column.key;
        if (q.rules.contains_key(key) || q.get("rank") == key) && !cols.iter().any(|c| c.key == key)
        {
            cols.push(column.column);
        }
    }
    let has = |key| cols.iter().any(|f| f.key == key);
    let wants = SignalWants {
        visible_cost: cols.iter().filter_map(|f| comparison_cost(f.key)).collect(),
        sort_cost: comparison_cost(q.get("rank")),
        hop: has("travel"),
        worlds: has("trip_worlds") || has("trip_stops"),
        scope_vs_home: has("scope_delta"),
        ..Default::default()
    };
    let last_sold_seconds = recipe_report::last_sold_seconds(q.get("last-sold"));
    let sold_only = q.get("sold-only") == "1";
    let days = market::days(q, "recipe-analyzer");
    let filter_outliers = q.get("outliers") == "1";
    let mut demand = recipe_feeds::Demand::new(buy_scope, sale);
    let needs = needed_signals(&formula, &wants, q.get("subcrafts") == "1");
    // On the recursive path the classic grid bounds price comparisons.
    // Never turn a capped comparison into a silent missing-value filter.
    if q.rules
        .keys()
        .filter_map(|key| comparison_cost(key))
        .any(|s| needs.capped.contains(&s))
    {
        return None;
    }
    let capped = wants.visible_cost.iter().any(|s| needs.capped.contains(s));
    if has("cost_gil") || needs.cost.iter().any(|s| s.sale_stat().is_some()) {
        demand.require(buy_scope, days);
    }
    if sold_only
        || last_sold_seconds.is_some()
        || formula.revenue_signal().sale_stat().is_some()
        || ["min_price", "median_price", "avg_price", "rev_gil"]
            .into_iter()
            .any(has)
    {
        demand.require(sale, days);
    }
    if (wants.hop && formula.cost_signal().sale_stat().is_some())
        || (wants.scope_vs_home && formula.revenue_signal().sale_stat().is_some())
    {
        demand.require(BuyScope::World, days);
    }
    let sources = demand.fetch(state, q, world).await?;
    let recent = if filter_outliers || sources.stats(BuyScope::World, 7).is_none() {
        let response = state
            .market_client
            .recent_sales(world, None, &Default::default())
            .await
            .ok()?;
        decode_market_json::<RecentSales>(response)
            .await
            .ok()?
            .sales
    } else {
        Vec::new()
    };
    let locations =
        if q.snapshot.is_none() && (wants.worlds || has("listing_world") || has("listing_dc")) {
            report::locations(state)
        } else {
            Default::default()
        };
    let planner = plan_options(q, world, pricing.stock.is_some());
    let world_helper = state.world_helper.clone();
    let q = q.clone();
    let rank_recipes = move || {
        let context = sources.stats(BuyScope::World, 7);
        let data = xiv_gen_db::data();
        let min_level: i32 = q.get("min-level").parse().unwrap_or(0);
        let max_level: i32 = q.get("max-level").parse().unwrap_or(i32::MAX);
        let recipes: Vec<_> = data
            .recipes
            .values()
            .filter(|r| {
                if r.item_result <= 0 || !filters.matches_name(item_name(r.item_result)) {
                    return false;
                }
                let level = data
                    .recipe_level_tables
                    .get(&xiv_gen::RecipeLevelTableId(r.recipe_level_table))
                    .map_or(0, |l| i32::from(l.class_job_level));
                (min_level..=max_level).contains(&level)
            })
            .collect();
        let mut rows = recipe_report::quotes(recipe_report::Inputs {
            recipes: &recipes,
            recipes_by_output: recipes_by_output(),
            home_world_id,
            locations: q
                .snapshot
                .as_ref()
                .map_or(&locations, |market| &market.worlds),
            buy: sources.books.get(&buy_scope)?,
            home: sources.books.get(&BuyScope::World)?,
            revenue: sources.books.get(&sale)?,
            buy_stats: sources.stats(buy_scope, days),
            home_stats: sources.stats(BuyScope::World, days),
            revenue_stats: sources.stats(sale, days),
            context_stats: context,
            recent: &recent,
            formula,
            levels: &pricing.levels,
            job: normalize_crafter_job(q.get("job")).map(|(code, _)| code),
            use_subcrafts: q.get("subcrafts") == "1",
            require_hq: q.get("hq") == "1",
            include_crystals: q.get("crystals") == "1",
            filter_outliers,
            sold_only,
            last_sold_seconds,
            wants,
            on_hand: pricing.stock.as_ref(),
        });
        let min_profit = q.get("profit").parse::<i32>().ok();
        let min_roi = q.get("roi").parse::<i32>().ok();
        let min_sales: usize = q.get("sales").parse().unwrap_or(0);
        let mut hidden_estimates = 0;
        rows.retain(|r| {
            // No threshold means "Any". Even an explicit zero needs an output price.
            let matches = min_profit.is_none_or(|v| r.line.is_some_and(|line| line.profit >= v))
                && min_roi.is_none_or(|v| r.line.is_some_and(|line| line.roi >= v))
                && r.recent_sales_count >= min_sales
                && (filters.show_suspicious || !r.suspicious)
                && filters.matches_cost(i64::from(r.crafting_cost))
                && filters.matches_velocity(r.daily_sales);
            if matches && !filters.model.partial && r.missing > 0 {
                // Check column filters too. page() will only see the retained rows.
                hidden_estimates += usize::from(grid.matches(r));
                return false;
            }
            matches
        });
        let (offset, limit) = window.bounds(Some(SIZE));
        let rank = q.get("rank");
        let (rows, total) = grid.page(rows, offset, limit, |a, b| {
            // Match the native grid's two groups even when sorting by cost or
            // reversing the ranking. The second group has no output sale.
            let missing = a.line.is_none().cmp(&b.line.is_none());
            if !missing.is_eq() {
                return missing;
            }
            let by = match rank {
                "roi" => b.line.map(|l| l.roi).cmp(&a.line.map(|l| l.roi)),
                "profit_per_day" => b.profit_per_day.cmp(&a.profit_per_day),
                "daily_sales" => b.daily_sales.total_cmp(&a.daily_sales),
                "sales" => b.recent_sales_count.cmp(&a.recent_sales_count),
                "cost" => a.crafting_cost.cmp(&b.crafting_cost),
                "price" => b.line.map(|l| l.revenue).cmp(&a.line.map(|l| l.revenue)),
                "level" => b.recipe_level.cmp(&a.recipe_level),
                "units" => {
                    let missing = a.units.is_none().cmp(&b.units.is_none());
                    if !missing.is_eq() {
                        return missing;
                    }
                    b.units.cmp(&a.units)
                }
                _ => b.line.map(|l| l.profit).cmp(&a.line.map(|l| l.profit)),
            };
            filters.direction(by).then(a.recipe_id.cmp(&b.recipe_id))
        });
        let mut table = render_rows(
            rows,
            total,
            &q,
            columns::RECIPES,
            |r: RecipeQuote, values| {
                let source = if r.line.is_none() {
                    " · No sales in window".into()
                } else if r.revenue_world_id != 0 && r.revenue_world_id != home_world_id {
                    format!(
                        " · {} on {}",
                        if r.fell_back {
                            "Fallback listing"
                        } else {
                            "Listing"
                        },
                        world_name_by_id(&world_helper, r.revenue_world_id)
                    )
                } else if r.fell_back {
                    " · Listing fallback".into()
                } else {
                    String::new()
                };
                let mut warning = partial_warning(usize::from(r.missing));
                if r.suspicious {
                    warning.push_str(" · Unusually high listing");
                } else if r.unverified {
                    warning.push_str(" · Unverified listing");
                }
                let trip = match &r.travel_worlds {
                    Some(worlds) if worlds.is_empty() => " · No travel needed".to_string(),
                    Some(worlds) => {
                        let places = worlds
                            .iter()
                            .map(|(world, count)| {
                                format!("{} ({count})", world_name_by_id(&world_helper, *world))
                            })
                            .collect::<Vec<_>>();
                        format!(
                            " · Shopping stops by ingredient count · {}",
                            places.join(", ")
                        )
                    }
                    None => String::new(),
                };
                let mut detail = format!("{} · Yields {}", r.job, r.yield_amount);
                if let (Some(line), Some(per_day)) = (r.line, r.profit_per_day) {
                    detail.push_str(&format!(
                        " · {}% return · {} gil tax · {} gil/day",
                        line.roi,
                        gil(line.tax),
                        gil(per_day)
                    ));
                } else {
                    detail.push_str(&format!(
                        " · {} gil craft cost per unit",
                        gil(r.crafting_cost)
                    ));
                }
                if r.line
                    .is_some_and(|l| l.roi == ultros_calc::analysis::ROI_DISPLAY_CEILING)
                {
                    detail.push_str(&format!(
                        " · Return capped at {}% for rankings and filters",
                        gil(ultros_calc::analysis::ROI_DISPLAY_CEILING)
                    ));
                }
                detail.push_str(&source);
                detail.push_str(&warning);
                if r.unverified {
                    detail.push_str(". No matching sales comparison for this listing and quality. Check recent sales before crafting.");
                }
                detail.push_str(&trip);
                Row {
                    item: r.item_id,
                    hq: Some(r.hq),
                    meta: format!("{} {} · {}{source}", r.job, r.recipe_level, quality(r.hq)),
                    values,
                    detail,
                    warning,
                    trace: None,
                    listing_world: None,
                    action: (!q.export).then(|| {
                        (
                            format!("/recipe/{}{planner}&output-hq={}", r.recipe_id, r.hq),
                            "Plan craft",
                        )
                    }),
                }
            },
        )?;
        table.hidden_estimates = hidden_estimates;
        let mut notes = Vec::new();
        if context.is_none() {
            notes.push("Seven-day history is unavailable. Sales rates use recent sales.");
        }
        if capped {
            notes.push("With subcrafts, only two extra cost estimates can run. Hide another estimate to see missing costs.");
        }
        if sale != BuyScope::World {
            notes.push("Wider selling prices are estimates. List on your home world. Sales rates use home sales.");
        }
        if !notes.is_empty() {
            table.notice = Some(notes.join(" "));
        }
        Some(table)
    };
    tokio::task::spawn_blocking(rank_recipes).await.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planner_carries_craft_options_and_only_requests_stock_after_a_private_quote() {
        let q = Query::parse(
            &"/?buy=region&hq=1&crystals=1&subcrafts=1&on-hand=1&q=keep-private"
                .parse()
                .unwrap(),
        );
        let options = plan_options(&q, "Gilgamesh", false);
        assert_eq!(
            options,
            "?world=Gilgamesh&buy-scope=region&require-hq=true&shards-exclude=false&subcrafts=true"
        );
        assert_eq!(
            plan_options(&q, "Gilgamesh", true),
            format!("{options}&stock=1")
        );
        assert_eq!(
            plan_options(&Query::default(), "Cactuar", false),
            "?world=Cactuar&buy-scope=datacenter&require-hq=false&shards-exclude=true&subcrafts=false"
        );
        let q = Query::parse(&"/?buy=connected&prices=listings".parse().unwrap());
        assert_eq!(
            plan_options(&q, "Cactuar", false),
            "?world=Cactuar&buy-scope=region&require-hq=false&shards-exclude=true&subcrafts=false&include-vendors=false"
        );
        assert!(results_note("scrip-sources", &q).contains("home region"));
    }
}
