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
    i18n::{Locale, td_string},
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

pub(super) fn signal_label_in(locale: Locale, key: &str) -> &'static str {
    if locale == Locale::en {
        return SIGNALS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(SIGNALS[0].1, |(_, label)| *label);
    }
    match key {
        "sale-median" => td_string!(locale, market_stat_sale_median),
        "sale-min" => td_string!(locale, market_stat_sale_min),
        "sale-avg" => td_string!(locale, market_stat_sale_avg),
        _ => td_string!(locale, market_listing_basis),
    }
}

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

/// Columns whose own prices, sales or routes are only worked out on request.
pub(super) fn priced(key: &str) -> bool {
    comparison_cost(key).is_some()
        || matches!(
            key,
            "travel"
                | "trip_worlds"
                | "trip_stops"
                | "scope_delta"
                | "cost_gil"
                | "rev_gil"
                | "min_price"
                | "median_price"
                | "avg_price"
                | "listing_world"
                | "listing_dc"
        )
}

/// Cost comparisons in the order they claim the sub-craft cap. A filter
/// needs a value on every row, so its comparisons come before ones that
/// are only displayed, where a blank cell and a hint are enough.
fn claim_order<'a>(
    rules: impl Iterator<Item = &'a str>,
    columns: impl Iterator<Item = &'a str>,
) -> Vec<PriceSignal> {
    let mut order = Vec::new();
    for signal in rules.chain(columns).filter_map(comparison_cost) {
        if !order.contains(&signal) {
            order.push(signal);
        }
    }
    order
}

/// Filters on a cost comparison the sub-craft cap left out.
fn capped_rules<'a>(
    rules: impl Iterator<Item = &'a str>,
    capped: &std::collections::BTreeSet<PriceSignal>,
) -> Vec<&'a str> {
    rules
        .filter(|key| comparison_cost(key).is_some_and(|s| capped.contains(&s)))
        .collect()
}

#[cfg(test)]
fn skipped_filters_note(skipped: &[&str]) -> Option<String> {
    skipped_filters_note_in(Locale::en, skipped)
}

fn skipped_filters_note_in(locale: Locale, skipped: &[&str]) -> Option<String> {
    let schema = columns::columns_in(locale, "recipe-analyzer");
    let labels = skipped
        .iter()
        .map(|key| {
            schema
                .iter()
                .find(|c| c.key == *key)
                .map_or(*key, |c| c.label)
        })
        .collect::<Vec<_>>();
    if labels.is_empty() {
        return None;
    }
    if locale != Locale::en {
        return Some(format!(
            "{} ({})",
            td_string!(locale, analyzer_picker_subcraft_cap_hint),
            labels.join(", ")
        ));
    }
    let (subject, object) = match labels.as_slice() {
        [one] => (format!("The {one} filter is"), "it"),
        many => (format!("The {} filters are", many.join(", ")), "them"),
    };
    Some(format!(
        "With subcrafts, only two extra cost estimates can run. {subject} not applied. Hide another cost estimate or turn off subcrafts to use {object}."
    ))
}

// A listing needs the matching sale median when hiding suspicious prices.
// The seven-day home sales used for velocity may cover a different market or window.
fn revenue_window(
    formula: ProfitFormula,
    days: u16,
    filters: &TableFilter,
    sales_filter: bool,
    has: impl Fn(&str) -> bool,
) -> Option<(BuyScope, u16)> {
    (sales_filter
        || !filters.show_suspicious
        || formula.revenue_signal().sale_stat().is_some()
        || ["min_price", "median_price", "avg_price", "rev_gil"]
            .into_iter()
            .any(has))
    .then_some((formula.sell_scope(), days))
}

fn history_unavailable_note_in(
    locale: Locale,
    fell_back: bool,
    sales_paused: bool,
    suspicious_paused: bool,
) -> String {
    if locale != Locale::en {
        return if fell_back {
            td_string!(locale, recipe_analyzer_sale_stats_unavailable)
        } else {
            td_string!(locale, market_history_unavailable)
        }
        .to_owned();
    }
    let mut note = String::from("Sale history is unavailable right now.");
    if fell_back {
        note.push_str(" Prices use current listings.");
    }
    if sales_paused {
        note.push_str(" Sold and last-sold filters are paused.");
    }
    if suspicious_paused {
        note.push_str(" Suspicious listings cannot be hidden.");
    }
    if !fell_back && !sales_paused && !suspicious_paused {
        note.push_str(" Some sale columns are blank.");
    }
    note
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
    pricing: Pricing,
    filters: TableFilter,
) -> Option<Ranked> {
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
    let locale = q.locale;
    let loc_data = q.data;
    let is_en = locale == Locale::en;
    let mut cols = columns::select_in(locale, "recipe-analyzer", columns::RECIPES, q)?;
    // Hidden predicates and the active sort need the same price sources. A
    // column that asks for one here belongs in `priced` above.
    for column in columns::RECIPES {
        let key = column.column.key;
        if (q.rules.contains_key(key) || q.get("rank") == key) && !cols.iter().any(|c| c.key == key)
        {
            cols.push(column.column);
        }
    }
    let has = |key: &str| cols.iter().any(|f| f.key == key);
    let wants = SignalWants {
        visible_cost: claim_order(
            q.rules.keys().map(String::as_str),
            cols.iter().map(|f| f.key),
        ),
        sort_cost: comparison_cost(q.get("rank")),
        hop: has("travel"),
        worlds: has("trip_worlds") || has("trip_stops"),
        scope_vs_home: has("scope_delta"),
        ..Default::default()
    };
    let last_sold_seconds = recipe_report::last_sold_seconds(q.get("last-sold"));
    let sold_only = q.get("sold-only") == "1";
    let sales_filter = sold_only || last_sold_seconds.is_some();
    let days = market::days(q, "recipe-analyzer");
    let filter_outliers = q.get("outliers") == "1";
    let mut demand = recipe_feeds::Demand::new(buy_scope, sale);
    let needs = needed_signals(&formula, &wants, q.get("subcrafts") == "1");
    if has("cost_gil") || needs.cost.iter().any(|s| s.sale_stat().is_some()) {
        demand.require(buy_scope, days);
    }
    if let Some((scope, window)) = revenue_window(formula, days, &filters, sales_filter, has) {
        demand.require(scope, window);
    }
    if (wants.hop && formula.cost_signal().sale_stat().is_some())
        || (wants.scope_vs_home && formula.revenue_signal().sale_stat().is_some())
    {
        demand.require(BuyScope::World, days);
    }
    let sources = demand.fetch(state, q, world).await?;
    // Like the classic grid, a sale price whose history failed to load
    // falls back to the listing. Sale and suspicious listing filters have no
    // evidence to read and pass every row, so the notice names them.
    let history_unavailable = sources.history_unavailable();
    let revenue_loaded = sources.stats(sale, days).is_some();
    let priced = formula.effective(sources.stats(buy_scope, days).is_some(), revenue_loaded);
    // On the recursive path the classic grid bounds price comparisons.
    // `quotes` applies the cap to the formula it prices with, so read it
    // from the same one. Filtered comparisons claim the slots first
    // (`claim_order`), so a filter only misses out when the ranking and
    // travel columns already use them. Never turn a capped comparison into
    // a silent missing-value filter: skip that rule and say so.
    let priced_needs = needed_signals(&priced, &wants, q.get("subcrafts") == "1");
    let skipped = capped_rules(q.rules.keys().map(String::as_str), &priced_needs.capped);
    let grid = if skipped.is_empty() {
        columns::grid(columns::RECIPES, q, "recipe-analyzer", |r| r.item_id)?
    } else {
        let mut applied = q.clone();
        applied
            .rules
            .retain(|key, _| !skipped.contains(&key.as_str()));
        columns::grid(columns::RECIPES, &applied, "recipe-analyzer", |r| r.item_id)?
    };
    let skipped_note = skipped_filters_note_in(locale, &skipped);
    let capped = wants
        .visible_cost
        .iter()
        .any(|s| priced_needs.capped.contains(s));
    let recent = if filter_outliers || sources.stats(BuyScope::World, 7).is_none() {
        let response = state
            .market_client
            .recent_sales(world, None, &Default::default())
            .await
            .ok();
        match response {
            Some(response) => decode_market_json::<RecentSales>(response)
                .await
                .ok()
                .map(|r| r.sales),
            None => None,
        }
    } else {
        Some(Vec::new())
    };
    let recent_unavailable = recent.is_none();
    // A download cannot carry the notice that explains a degraded ranking.
    if q.export && (history_unavailable || recent_unavailable || !skipped.is_empty()) {
        return None;
    }
    let recent = recent.unwrap_or_default();
    let history_note = history_unavailable.then(|| {
        history_unavailable_note_in(
            locale,
            priced != formula,
            !revenue_loaded && sales_filter,
            !revenue_loaded && !filters.show_suspicious,
        )
    });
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
                if r.item_result <= 0 || !filters.matches_item(r.item_result) {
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
            formula: priced,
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
        let mut hidden_flagged = 0;
        rows.retain(|r| {
            // No threshold means "Any". Even an explicit zero needs an output price.
            let matches = min_profit.is_none_or(|v| r.line.is_some_and(|line| line.profit >= v))
                && min_roi.is_none_or(|v| r.line.is_some_and(|line| line.roi >= v))
                && r.recent_sales_count >= min_sales
                && filters.matches_cost(i64::from(r.crafting_cost))
                && filters.matches_velocity(r.daily_sales);
            if matches && !filters.model.partial && r.missing > 0 {
                // Check column filters too. page() will only see the retained rows.
                hidden_estimates += usize::from(grid.matches(r));
                return false;
            }
            if matches && r.suspicious && !filters.show_suspicious {
                hidden_flagged += usize::from(grid.matches(r));
                return false;
            }
            matches
        });
        let rank = q.get("rank");
        // Classic compares output availability before the selected metric,
        // then recipe ID. An input estimate is independent of output price.
        let extra = grid.rank.is_some();
        let compare = |a: &RecipeQuote, b: &RecipeQuote| {
            if extra {
                return a.recipe_id.cmp(&b.recipe_id);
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
        };
        let (rows, total) =
            grid.page_for(rows, 0, usize::MAX, |r| u8::from(r.line.is_none()), compare);
        let mut ranked = Ranked::new(
            rows,
            total,
            &q,
            "recipe-analyzer",
            columns::RECIPES,
            move |r: &RecipeQuote, values, q| {
                let job_abbr = crafter_job_abbr_in(loc_data, r.job);
                let source = if r.line.is_none() {
                    if is_en {
                        " · No sales in window".into()
                    } else {
                        format!(" · {}", td_string!(locale, analyzer_price_no_sales))
                    }
                } else if r.revenue_world_id != 0 && r.revenue_world_id != home_world_id {
                    let place = world_name_by_id(&world_helper, r.revenue_world_id);
                    if is_en {
                        format!(
                            " · {} on {place}",
                            if r.fell_back {
                                "Fallback listing"
                            } else {
                                "Listing"
                            }
                        )
                    } else {
                        format!(
                            " · {} ({place})",
                            if r.fell_back {
                                td_string!(locale, market_listing_fallback)
                            } else {
                                td_string!(locale, market_listing)
                            }
                        )
                    }
                } else if r.fell_back {
                    if is_en {
                        " · Listing fallback".into()
                    } else {
                        td_string!(locale, market_listing_fallback_badge).to_owned()
                    }
                } else {
                    String::new()
                };
                let mut warning = partial_warning_in(locale, usize::from(r.missing));
                if r.suspicious {
                    warning.push_str(if is_en {
                        " · Unusually high listing"
                    } else {
                        " · "
                    });
                    if !is_en {
                        warning.push_str(td_string!(locale, market_listing_suspicious));
                    }
                } else if r.unverified {
                    warning.push_str(if is_en {
                        " · Unverified listing"
                    } else {
                        " · "
                    });
                    if !is_en {
                        warning.push_str(td_string!(locale, market_listing_unverified));
                    }
                }
                let trip = match &r.travel_worlds {
                    Some(worlds) if worlds.is_empty() => {
                        if is_en {
                            " · No travel needed".to_string()
                        } else {
                            format!(" · {}", td_string!(locale, recipe_planner_route_stay_home))
                        }
                    }
                    Some(worlds) => {
                        let places = worlds
                            .iter()
                            .map(|(world, count)| {
                                format!("{} ({count})", world_name_by_id(&world_helper, *world))
                            })
                            .collect::<Vec<_>>();
                        if is_en {
                            format!(
                                " · Shopping stops by ingredient count · {}",
                                places.join(", ")
                            )
                        } else {
                            format!(
                                " · {} · {}",
                                td_string!(locale, analyzer_col_hop_worlds),
                                places.join(", ")
                            )
                        }
                    }
                    None => String::new(),
                };
                let mut detail = if is_en {
                    format!("{job_abbr} · Yields {}", r.yield_amount)
                } else {
                    format!(
                        "{job_abbr} · {}",
                        td_string!(locale, recipe_analyzer_yield_note, n = r.yield_amount)
                    )
                };
                if let (Some(line), Some(per_day)) = (r.line, r.profit_per_day) {
                    if is_en {
                        detail.push_str(&format!(
                            " · {}% return · {} gil tax · {} gil/day",
                            line.roi,
                            gil(line.tax),
                            gil(per_day)
                        ));
                    } else {
                        detail.push_str(&format!(
                            " · {}% {} · {} {} · {} {}",
                            line.roi,
                            td_string!(locale, roi),
                            i18n::gil_in(locale, line.tax),
                            td_string!(locale, analyzer_col_tax),
                            i18n::gil_in(locale, per_day),
                            td_string!(locale, grid_unit_per_day)
                        ));
                    }
                } else if is_en {
                    detail.push_str(&format!(
                        " · {} gil craft cost per unit",
                        gil(r.crafting_cost)
                    ));
                } else {
                    let cost_text = i18n::gil_in(locale, r.crafting_cost);
                    detail.push_str(&format!(
                        " · {}: {}",
                        td_string!(locale, cost_per_unit),
                        td_string!(locale, lists_workspace_gil, price = cost_text.as_str())
                    ));
                }
                if r.line
                    .is_some_and(|l| l.roi == ultros_calc::analysis::ROI_DISPLAY_CEILING)
                    && is_en
                {
                    detail.push_str(&format!(
                        " · Return capped at {}% for rankings and filters",
                        gil(ultros_calc::analysis::ROI_DISPLAY_CEILING)
                    ));
                }
                detail.push_str(&source);
                detail.push_str(&warning);
                if r.unverified {
                    if is_en {
                        detail.push_str(". No matching sales comparison for this listing and quality. Check recent sales before crafting.");
                    } else {
                        detail.push_str(". ");
                        detail.push_str(td_string!(locale, analyzer_listing_unverified_help));
                    }
                }
                detail.push_str(&trip);
                Row {
                    item: r.item_id,
                    hq: Some(r.hq),
                    list_quantity: None,
                    meta: format!(
                        "{job_abbr} {} · {}{source}",
                        r.recipe_level,
                        quality_in(locale, r.hq)
                    ),
                    values,
                    detail,
                    warning,
                    batch: None,
                    trace: None,
                    listing_world: None,
                    action: (!q.export).then(|| {
                        (
                            format!("/recipe/{}{planner}&output-hq={}", r.recipe_id, r.hq),
                            if is_en {
                                "Plan craft"
                            } else {
                                td_string!(locale, craft_targets_open_plan)
                            },
                        )
                    }),
                }
            },
        );
        ranked.hidden_estimates = hidden_estimates;
        ranked.hidden_flagged = hidden_flagged;
        ranked.capped_costs = capped;
        let mut notes = Vec::<String>::new();
        if let Some(note) = &history_note {
            notes.push(note.clone());
        }
        if recent_unavailable {
            notes.push(
                if is_en {
                    "Recent sales are unavailable right now. Sales rates show as zero."
                } else {
                    td_string!(locale, analyzer_recent_sample_unavailable)
                }
                .to_owned(),
            );
        } else if context.is_none() {
            notes.push(
                if is_en {
                    "Seven-day history is unavailable. Sales rates use recent sales."
                } else {
                    td_string!(locale, market_recent_fallback_title)
                }
                .to_owned(),
            );
        }
        if let Some(note) = &skipped_note {
            notes.push(note.clone());
        } else if capped {
            notes.push(
                if is_en {
                    "With subcrafts, only two extra cost estimates can run. Hide another estimate to see missing costs."
                } else {
                    td_string!(locale, analyzer_picker_subcraft_cap_hint)
                }
                .to_owned(),
            );
        }
        if sale != BuyScope::World {
            notes.push(if is_en {
                "Wider selling prices are estimates. List on your home world. Sales rates use home sales.".to_owned()
            } else {
                let place = if sale == BuyScope::Region {
                    td_string!(locale, analyzer_scope_region)
                } else {
                    td_string!(locale, analyzer_scope_datacenter)
                };
                td_string!(locale, recipe_analyzer_sell_scope_note, place = place)
            });
        }
        if !notes.is_empty() {
            ranked.notice = Some(notes.join(" "));
        }
        Some(ranked)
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

    #[test]
    fn filtered_cost_comparisons_claim_the_subcraft_cap_before_displayed_ones() {
        let order = claim_order(
            ["avg_cost", "profit"].into_iter(),
            ["profit", "list_cost", "min_cost", "avg_cost"].into_iter(),
        );
        assert_eq!(
            order,
            [
                PriceSignal::SaleAvg,
                PriceSignal::ListingMin,
                PriceSignal::SaleMin
            ]
        );
        // The selected cost (median) plus two extras fit. The displayed-only
        // lowest sale is capped and the filtered mean sale is not.
        let formula = ProfitFormula::recipe_from_query(
            Some("sale-median".parse().unwrap()),
            None,
            Some(BuyScope::Datacenter),
        );
        let wants = SignalWants {
            visible_cost: order,
            ..Default::default()
        };
        let needs = needed_signals(&formula, &wants, true);
        assert!(needs.cost.contains(&PriceSignal::SaleAvg));
        assert!(needs.capped.contains(&PriceSignal::SaleMin));
        assert!(capped_rules(["avg_cost", "profit"].into_iter(), &needs.capped).is_empty());
        assert_eq!(
            capped_rules(["min_cost", "avg_cost"].into_iter(), &needs.capped),
            ["min_cost"]
        );
    }

    #[test]
    fn hiding_suspicious_listings_requests_the_sell_market_and_page_window() {
        for (scope, days) in [
            (BuyScope::World, 7),
            (BuyScope::World, 30),
            (BuyScope::Datacenter, 30),
            (BuyScope::Region, 7),
            (BuyScope::Region, 30),
        ] {
            let formula =
                ProfitFormula::recipe_from_query(None, Some(PriceSignal::ListingMin), None)
                    .with_sell_scope(SellScope(scope));
            for (hide, expected) in [(true, Some((scope, days))), (false, None)] {
                let mut q = Query::parse(
                    &format!("/?hide-suspicious={hide}&window={days}")
                        .parse()
                        .unwrap(),
                );
                legacy::translate("recipe-analyzer", &mut q, None).unwrap();
                let filters = table_filter("recipe-analyzer", &q);
                let days = market::days(&q, "recipe-analyzer");
                assert_eq!(
                    revenue_window(formula, days, &filters, false, |_| false),
                    expected
                );
            }
        }
    }

    #[test]
    fn degraded_recipe_notes_name_what_changed() {
        assert_eq!(skipped_filters_note(&[]), None);
        let one = skipped_filters_note(&["min_cost"]).unwrap();
        assert!(one.contains("filter is not applied"), "{one}");
        assert!(one.ends_with("to use it."), "{one}");
        let two = skipped_filters_note(&["min_cost", "avg_cost"]).unwrap();
        assert!(two.contains("filters are not applied"), "{two}");
        let note = |fallback, sales, suspicious| {
            history_unavailable_note_in(Locale::en, fallback, sales, suspicious)
        };
        assert!(note(true, false, false).contains("current listings"));
        assert!(note(false, true, false).contains("last-sold filters are paused"));
        assert!(note(false, false, true).contains("Suspicious listings cannot be hidden"));
        assert!(note(false, false, false).contains("blank"));
    }
}
