//! Item verdicts are an explicit tab. Selling only uses the displayed book.
//! Fetch a crafting snapshot only for a craftable item on this tab.
use super::*;
use crate::web::agent::{
    is_shard_item, prices_for_items, recipes_by_output, shared_heavy_semaphore, vendor_price_map,
};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use inventory::Stock;
use ultros_api_types::{
    CurrentlyShownItem,
    cheapest_listings::{CheapestListingMapKey, CheapestListingsMap},
    world_helper::AnyResult,
};
use ultros_app::i18n::{Locale, td_string};
use ultros_calc::verdict::{
    BuyPrice, BuySource, CraftVerdict, FloorWarning, ListingSample, SaleRate, SaleSample,
    buy_price, craft_unit_cost, craft_verdict, headline_hq, sell_verdict_for_quality,
};
use ultros_crafting::cost::{
    CraftingCostOptions, IngredientsIter, ShardsMode, StockSnapshot, compute_cost,
};
use xiv_gen::{Item, ItemId};

struct CraftQuote {
    recipe: i32,
    hq: bool,
    unit: i32,
    saved: i32,
    buy: Option<BuyPrice>,
    result: CraftVerdict,
}

const SUBCRAFT_DEPTH: u8 = 2;

/// Visit all alternative recipes breadth first. Repeated ingredients are
/// expanded at their shallowest depth, even if another path reached them
/// first via a subcraft. The output itself is needed for the buy price.
pub(super) fn craft_price_items(output: i32) -> Vec<i32> {
    let recipes = recipes_by_output();
    let mut seen = std::collections::HashSet::from([output]);
    let mut items = vec![output];
    let mut start = 0;
    for _ in 0..=SUBCRAFT_DEPTH {
        let end = items.len();
        for index in start..end {
            let Some(options) = recipes.get(&ItemId(items[index])) else {
                continue;
            };
            for recipe in options {
                for (id, _) in IngredientsIter::new(recipe) {
                    if seen.insert(id.0) {
                        items.push(id.0);
                    }
                }
            }
        }
        if items.len() == end {
            break;
        }
        start = end;
    }
    items
}

async fn craft_quote(
    state: &WebState,
    zone: &str,
    item_id: i32,
    hq: bool,
    exclude_shards: bool,
    stock: Option<Stock>,
) -> Option<CraftQuote> {
    let scope = state.world_helper.lookup_world_by_name(zone)?;
    let permit = shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    let selection = tokio::task::spawn_blocking(move || craft_price_items(item_id))
        .await
        .ok()?;
    let prices = prices_for_items(state, scope.get_name(), selection)
        .await
        .ok()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        cheapest_craft(&prices, item_id, hq, exclude_shards, stock.as_ref())
    })
    .await
    .ok()
    .flatten()
}

/// The cheapest recipe for one item. `prices` must cover `craft_price_items`.
fn cheapest_craft(
    prices: &CheapestListingsMap,
    item_id: i32,
    hq: bool,
    exclude_shards: bool,
    stock: Option<&Stock>,
) -> Option<CraftQuote> {
    let recipes = recipes_by_output();
    let vendors = vendor_price_map();
    let (recipe, unit, missing, saved) = recipes
        .get(&ItemId(item_id))?
        .iter()
        .map(|recipe| {
            let snapshot = StockSnapshot::new(stock);
            let opts = CraftingCostOptions {
                require_hq: hq,
                max_subcraft_depth: SUBCRAFT_DEPTH,
                shards: if exclude_shards {
                    ShardsMode::ExcludeShards
                } else {
                    ShardsMode::IncludeMarket
                },
                on_hand: &snapshot,
                vendor_prices: Some(vendors),
            };
            let cost = compute_cost(recipe, prices, recipes, &opts, &is_shard_item);
            (
                recipe.key_id.0,
                craft_unit_cost(cost.cost, recipe.amount_result),
                cost.unpriced_market_lines,
                craft_unit_cost(cost.on_hand_savings, recipe.amount_result),
            )
        })
        .min_by_key(|&(recipe, unit, missing, _)| (missing > 0, unit, recipe))?;
    let market = |hq| {
        prices
            .map
            .get(&CheapestListingMapKey { item_id, hq })
            .map(|offer| offer.price)
            .filter(|p| *p > 0)
    };
    let buy = buy_price(
        hq,
        market(true),
        market(false),
        vendors.get(&item_id).copied(),
    );
    let result = craft_verdict(unit, buy.map(|price| price.price), missing);
    Some(CraftQuote {
        recipe,
        hq,
        unit,
        saved,
        buy,
        result,
    })
}

/// What one unit costs to make, and how that compares with buying it. Nothing
/// when a material has no price: a lower bound is not a cost.
pub(super) fn craft_cost(
    prices: &CheapestListingsMap,
    item_id: i32,
    hq: bool,
    exclude_shards: bool,
) -> Option<(i32, CraftVerdict)> {
    cheapest_craft(prices, item_id, hq, exclude_shards, None)
        .filter(|quote| quote.unit > 0 && quote.result != CraftVerdict::UnpricedIngredients)
        .map(|quote| (quote.unit, quote.result))
}

/// Where to price materials: the reader's saved zone, or else the data center
/// around a single world. No one shops for ingredients on one world only.
pub(super) fn material_zone<'a>(site: &'a Site<'_>, scope: AnyResult<'a>) -> &'a str {
    let worlds = &site.state.world_helper;
    if let Some(saved) =
        cookie(site.headers, "PRICE_ZONE").and_then(|zone| worlds.lookup_world_by_name(&zone))
    {
        return zone_name(saved);
    }
    match scope {
        AnyResult::World(_) => worlds
            .get_datacenters(&scope)
            .first()
            .map_or(zone_name(scope), |dc| dc.name.as_str()),
        _ => zone_name(scope),
    }
}

// `AnyResult::get_name` ties the name to the enum, not to the world list.
fn zone_name(scope: AnyResult<'_>) -> &str {
    match scope {
        AnyResult::Region(region) => &region.name,
        AnyResult::Datacenter(dc) => &dc.name,
        AnyResult::World(world) => &world.name,
    }
}

pub(super) fn excludes_shards(site: &Site<'_>) -> bool {
    match site.query.get("exclude-shards") {
        "1" | "true" => true,
        "0" | "false" => false,
        _ => {
            cookie(site.headers, ultros_app::craft_options::COOKIE_NAME)
                .and_then(|v| v.parse::<ultros_app::craft_options::CraftOptions>().ok())
                .unwrap_or_default()
                .exclude_shards
        }
    }
}

fn buy_label(locale: Locale, source: BuySource) -> String {
    let is_en = locale == Locale::en;
    match source {
        BuySource::Vendor => {
            if is_en {
                "Vendor".into()
            } else {
                td_string!(locale, item_verdict_buy_vendor).to_owned()
            }
        }
        BuySource::Market { nq_fallback: true } => {
            if is_en {
                "Market · NQ fallback".into()
            } else {
                format!(
                    "{} · {}",
                    td_string!(locale, recipe_breakdown_source_market),
                    td_string!(locale, lists_workspace_nq)
                )
            }
        }
        BuySource::Market { nq_fallback: false } => {
            td_string!(locale, recipe_breakdown_source_market).to_owned()
        }
    }
}

pub(super) async fn render(
    site: &Site<'_>,
    item: &Item,
    name: &str,
    data: &CurrentlyShownItem,
    filter: Option<bool>,
    full: &str,
) -> Option<String> {
    let worlds = &site.state.world_helper;
    let scope = worlds.lookup_world_by_name(name)?;
    let sell_world = scope.as_world().map(|world| world.id).or_else(|| {
        let id = worlds.lookup_world_by_name(site.home?)?.as_world()?.id;
        scope.all_worlds().any(|world| world.id == id).then_some(id)
    });
    // Listings have already been filtered. A hidden home world isn't a
    // market with zero offers and must never produce a selling estimate.
    let hidden = market::excluded_worlds(&site.query);
    let excluded = sell_world.is_some_and(|id| hidden.contains(&id));
    let sell_world = sell_world.filter(|_| !excluded);
    let vendor = Some(item.price_mid as i32).filter(|p| *p > 0);
    let sales: Vec<_> = data
        .sales
        .iter()
        .map(|s| SaleSample {
            world_id: s.world_id,
            price_per_item: s.price_per_item,
            quantity: s.quantity,
            hq: s.hq,
            sold_at: s.sold_date.and_utc().timestamp(),
        })
        .collect();
    let hq = filter.unwrap_or_else(|| headline_hq(&sales, vendor));
    let sell = sell_world.map(|world| {
        let listings: Vec<_> = data
            .listings
            .iter()
            .filter(|(l, _)| l.world_id == world && l.hq == hq)
            .map(|(l, _)| ListingSample {
                world_id: world,
                price_per_unit: l.price_per_unit,
                quantity: l.quantity,
                hq: l.hq,
            })
            .collect();
        (
            site.world(world),
            sell_verdict_for_quality(
                &listings,
                &sales,
                world,
                vendor,
                chrono::Utc::now().timestamp(),
                hq,
            ),
        )
    });
    let id = item.key_id.0;
    let zone = material_zone(site, scope).to_owned();
    let exclude_shards = excludes_shards(site);
    let toggle_shards_href = format!(
        "{}#item-verdicts",
        site.query.url(&[
            ("view", "verdicts"),
            ("exclude-shards", if exclude_shards { "0" } else { "1" }),
        ])
    );
    let has_recipes = recipes_by_output().contains_key(&ItemId(id));
    let craft = if has_recipes {
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            craft_quote(site.state, &zone, id, hq, exclude_shards, None),
        )
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let hq_label = site.quality(hq);
    let verdict_heading = td_string!(locale, item_view_nav_sell_craft);
    let advanced_label = if is_en {
        "Advanced options ↗︎".to_owned()
    } else {
        format!("{} ↗︎", td_string!(locale, online_more))
    };
    let craft_heading = td_string!(locale, item_verdict_craft_heading);
    let toggle_shards_label = if exclude_shards {
        if is_en {
            "Include shards"
        } else {
            td_string!(locale, add_recipe_include_crystals)
        }
    } else if is_en {
        "Exclude shards"
    } else {
        td_string!(locale, craft_summary_exclude_crystals)
    };
    let on_hand_btn = td_string!(locale, craft_step_on_hand);
    let apply_on_hand_btn = if is_en {
        "Apply on-hand items"
    } else {
        td_string!(locale, on_hand_heading)
    };
    let retry_label = td_string!(locale, connected_regions_retry);
    let cx = &Cx::new();
    let html = view! {
        <section id="item-verdicts" aria-labelledby="tc-verdict-heading">
            <div class="tc-title">
                <h2 id="tc-verdict-heading">(verdict_heading)" · "(hq_label)</h2>
                <a href=(format!("{full}#item-verdicts"))>(advanced_label)</a>
            </div>
            <div class="tc-verdicts">
                <section id="tc-sell">
                    if let Some((world, verdict))=sell {
                        let sell_title = if is_en {
                            format!("Selling on {world}")
                        } else {
                            td_string!(locale, item_verdict_sell_heading, world = &world)
                        };
                        let no_listings_msg = if is_en {
                            format!("No {hq_label} listings on {world}.")
                        } else {
                            td_string!(locale, item_verdict_no_listings, quality = hq_label, world = &world)
                        };
                        <h3>(sell_title)</h3>
                        <dl>
                            if let Some(board)=verdict.board {
                                <div><dt>(if is_en{"Lowest listing"}else{td_string!(locale, price_basis_listing_min)})</dt><dd class="tc-gil">(site.gil(board.floor))</dd></div>
                                <div><dt>(if is_en{"Quick sale estimate"}else{td_string!(locale, item_verdict_fast)})</dt><dd class="tc-gil tc-price">(site.gil(board.fast))</dd></div>
                                if let Some(price)=board.patient {
                                    <div><dt>(if is_en{"Just below next price gap"}else{td_string!(locale, item_verdict_patient)})</dt><dd class="tc-gil">(site.gil(price))</dd></div>
                                }
                            }
                            if let Some(real)=verdict.real_price {
                                <div><dt>(if is_en{"Recent sale estimate"}else{td_string!(locale, market_sale_estimate)}) if verdict.real_price_scope_wide {" · "(name)}</dt><dd class="tc-gil">(site.gil(real))</dd></div>
                            }
                            if let SaleRate::UnitsPerDay(rate)=verdict.rate {
                                <div><dt>(if is_en{"Units sold per day"}else{td_string!(locale, analyzer_col_sales_per_day)})</dt><dd>(format!("{rate:.1}"))</dd></div>
                            }
                            if let Some(days)=verdict.board.and_then(|b|b.days_of_stock) {
                                <div><dt>(td_string!(locale, market_days_of_stock))</dt><dd>(format!("{days:.1}"))</dd></div>
                            }
                        </dl>
                        if let Some(board)=verdict.board {
                            if let Some(warning)=board.warning {
                                <p class="tc-loss">(match warning{
                                    FloorWarning::AboveRecentSales => if is_en {
                                        "The lowest listing is high compared with recent sales.".to_owned()
                                    } else {
                                        td_string!(locale, item_verdict_floor_above_real).to_owned()
                                    },
                                    FloorWarning::UnderRealPrice{percent} => if is_en {
                                        format!("The lowest listing is {percent:.0}% below the recent sale estimate.")
                                    } else {
                                        td_string!(locale, item_verdict_floor_under_real, percent = format!("{percent:.0}"))
                                    },
                                })</p>
                            }
                            if is_en {
                                <p>(site.gil(board.wall.units))" of "(site.gil(board.listed_units))" units in the cheapest group of listings."
                                    if let Some(days)=board.patient_eta_days {" "(format!("At the recent pace, that group would take {days:.1} days to sell."))}
                                </p>
                            } else {
                                <p>(td_string!(locale, item_verdict_wall_counts, listings = site.gil(board.wall.listings), units = site.gil(board.wall.units)))
                                    if let Some(days)=board.patient_eta_days {" · "(td_string!(locale, item_verdict_eta_days, days = format!("{days:.1}")))}
                                </p>
                            }
                        } else {
                            <p>(no_listings_msg)</p>
                        }
                        if verdict.real_price.is_none() {
                            <p>(if is_en{"No recent sale estimate for this quality."}else{td_string!(locale, item_verdict_no_recent_sales)})</p>
                        }
                        <p>"Listing prices are before tax. A lower price doesn’t guarantee a sale."</p>
                    } else {
                        <h3>(if is_en{"Selling"}else{td_string!(locale, item_view_nav_sell)})</h3>
                        if excluded {
                            if is_en {
                                <p>"Your selling world is hidden. "<a href=(format!("{}#item-verdicts",site.query.url(&[("exclude-worlds",""),("page","")])))>"Show all worlds to see its prices"</a></p>
                            } else {
                                <p>(td_string!(locale, item_view_no_listings_match_exclusions))" "<a href=(format!("{}#item-verdicts",site.query.url(&[("exclude-worlds",""),("page","")])))>(td_string!(locale, item_view_reset_exclusions))</a></p>
                            }
                        } else if is_en {
                            <p>"Choose a single world above or set a home world in "(name)" to estimate your selling price."</p>
                        } else {
                            <p>(td_string!(locale, item_verdict_sell_pick_world))</p>
                        }
                    }
                </section>
                <section id="tc-craft">
                    <div class="tc-title">
                        <h3>(craft_heading)" · "(&zone)</h3>
                        if has_recipes {
                            <a class="tc-view-button" data-topcoat-link="never" href=(&toggle_shards_href)>
                                (toggle_shards_label)
                            </a>
                        }
                    </div>
                    if let Some(quote)=craft {
                        craft_card(locale:locale,q:&site.query,quote:quote,zone:&zone,exclude_shards:exclude_shards,included:false)
                        <div id="tc-stock-craft" class="tc-stock-controls tc-controls"
                            data-endpoint=(format!("/market-beta/inventory/craft{}",site.query.nav(format!("?world={zone}&item={id}&hq={}&crystals={}",u8::from(hq),u8::from(!exclude_shards)))))>
                            <button type="button" data-stock-open="true" hidden="hidden">(on_hand_btn)</button>
                            <button type="button" data-stock-start="true" hidden="hidden">(apply_on_hand_btn)</button>
                            <span id="tc-stock-note" role="status" class="tc-dim"></span>
                        </div>
                    } else if has_recipes {
                        <p>"Crafting prices are temporarily unavailable. "<a href=(site.query.url(&[]))>(retry_label)</a></p>
                    } else {
                        <p>"No crafting recipe produces this item."</p>
                    }
                </section>
            </div>
        </section>
    }.single().await.ok()?.render(cx);
    Some(html)
}

#[component]
async fn craft_card(
    cx: &Cx,
    locale: Locale,
    q: &Query,
    quote: CraftQuote,
    zone: &str,
    exclude_shards: bool,
    included: bool,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let unit_label = if is_en {
        "Craft per unit"
    } else {
        td_string!(locale, item_verdict_craft_unit)
    };
    let unpriced_label = if is_en {
        "Unpriced"
    } else {
        td_string!(locale, recipe_breakdown_source_unpriced)
    };
    let saved_label = if is_en {
        "Saved per unit from stock"
    } else {
        td_string!(locale, recipe_breakdown_on_hand_savings)
    };
    let conclusion = match quote.result {
        CraftVerdict::CraftSaves {
            gil: amount,
            percent,
        } => {
            if is_en {
                format!(
                    "Crafting saves {} gil per unit ({percent:.0}%).",
                    i18n::gil_in(locale, amount)
                )
            } else {
                format!(
                    "{} {} {} ({percent:.0}%)",
                    td_string!(locale, item_verdict_craft_saves),
                    i18n::gil_in(locale, amount),
                    td_string!(locale, grid_unit_gil)
                )
            }
        }
        CraftVerdict::BuyCheaper {
            gil: amount,
            percent,
        } => {
            if is_en {
                format!(
                    "Buying saves {} gil per unit ({percent:.0}%).",
                    i18n::gil_in(locale, amount)
                )
            } else {
                format!(
                    "{} {} {} ({percent:.0}%)",
                    td_string!(locale, item_verdict_buy_cheaper),
                    i18n::gil_in(locale, amount),
                    td_string!(locale, grid_unit_gil)
                )
            }
        }
        CraftVerdict::AboutEven => {
            if is_en {
                "Buying and crafting cost about the same.".to_owned()
            } else {
                td_string!(locale, item_verdict_about_even).to_owned()
            }
        }
        CraftVerdict::UnpricedIngredients if quote.unit == 0 => {
            if is_en {
                "No ingredient prices are available to compare.".to_owned()
            } else {
                td_string!(locale, item_verdict_incomplete).to_owned()
            }
        }
        CraftVerdict::UnpricedIngredients => {
            if is_en {
                "Missing ingredient prices. The craft estimate is a lower bound.".to_owned()
            } else {
                td_string!(locale, item_verdict_incomplete).to_owned()
            }
        }
        CraftVerdict::NoBuyPrice => {
            if is_en {
                "No purchase price is available for comparison.".to_owned()
            } else {
                td_string!(locale, item_verdict_no_buy_price).to_owned()
            }
        }
    };
    let footnote = if is_en {
        format!(
            "Up to two levels of subcrafts. {}{}",
            if exclude_shards {
                "Crystals excluded."
            } else {
                "Crystals included."
            },
            if included {
                " On-hand items applied."
            } else {
                " On-hand items excluded."
            }
        )
    } else {
        let mut parts = vec![
            td_string!(locale, item_verdict_incl_subcrafts),
            if exclude_shards {
                td_string!(locale, item_verdict_crystals_excluded)
            } else {
                td_string!(locale, add_recipe_include_crystals)
            },
        ];
        if included {
            parts.push(td_string!(locale, recipe_breakdown_source_on_hand));
        }
        parts.join(" · ")
    };
    let view_recipe = if is_en {
        "View recipe →".to_owned()
    } else {
        format!("{} →", td_string!(locale, item_verdict_recipe_link))
    };
    Ok(view! {
        <div id="tc-craft-quote" data-included=(included.to_string())>
                        <dl>
                            if quote.result==CraftVerdict::UnpricedIngredients && quote.unit==0 {
                                <div><dt>(unit_label)</dt><dd>(unpriced_label)</dd></div>
                            } else {
                                <div><dt>(if quote.result==CraftVerdict::UnpricedIngredients && is_en {"Craft per unit · minimum"}else{unit_label})</dt><dd class="tc-gil">(i18n::gil_in(locale, quote.unit))</dd></div>
                            }
                            if included && quote.saved>0 {
                                <div><dt>(saved_label)</dt><dd class="tc-gil tc-gain">(i18n::gil_in(locale, quote.saved))</dd></div>
                            }
                            if let Some(buy)=quote.buy {
                                <div><dt>(buy_label(locale, buy.source))</dt><dd class="tc-gil">(i18n::gil_in(locale, buy.price))</dd></div>
                            }
                        </dl>
                        <p class="tc-conclusion">(conclusion)</p>
                        <p>(footnote)</p>
                        <a href=(q.nav(format!("/recipe/{}?market={zone}&shards-exclude={exclude_shards}&require-hq={}&output-hq={}{}",quote.recipe,quote.hq,quote.hq,if included {"&stock=1"}else{""})))>(view_recipe)</a>
        </div>
    })
}

#[allow(dead_code)]
pub(super) async fn with_stock(state: &WebState, uri: &Uri, stock: Stock) -> Option<String> {
    with_stock_in(state, uri, &HeaderMap::new(), stock).await
}

#[allow(dead_code)]
pub(super) async fn with_stock_in(
    state: &WebState,
    uri: &Uri,
    headers: &HeaderMap,
    stock: Stock,
) -> Option<String> {
    let q = Query::parse(uri);
    let locale = i18n::resolve_locale(&q, headers, "");
    let market = state.world_helper.lookup_world_by_name(q.get("world"))?;
    let zone = market.get_name();
    let item = q.get("item").parse().ok()?;
    if !recipes_by_output().contains_key(&ItemId(item)) {
        return None;
    }
    let exclude = q.get("crystals") == "0";
    let quote = craft_quote(state, zone, item, q.get("hq") == "1", exclude, Some(stock)).await?;
    let cx = &Cx::new();
    Some(
        view! {craft_card(locale:locale,q:&q,quote:quote,zone:zone,exclude_shards:exclude,included:true)}
            .single()
            .await
            .ok()?
            .render(cx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::cheapest_listings::{CheapestListingData, PriceSummary};
    use ultros_calc::pricing::PriceLookup;
    use ultros_crafting::cost::EmptyOnHand;

    #[test]
    fn selected_prices_cover_every_recipe_and_subcraft_lookup() {
        // Observe what the actual cost engine asks for. Keep every input
        // buyable and inventory empty so all alternative paths are visited.
        struct Checked<'a>(&'a [i32]);
        impl PriceLookup for Checked<'_> {
            fn find_matching_listings(&self, item_id: i32) -> PriceSummary {
                assert!(
                    self.0.contains(&item_id),
                    "missing {item_id} pricing {}",
                    self.0[0]
                );
                let offer = |price| Some(CheapestListingData { price, world_id: 1 });
                PriceSummary {
                    lq: offer(100),
                    hq: offer(150),
                }
            }
        }
        let recipes = recipes_by_output();
        assert!(!recipes.is_empty());
        let opts = CraftingCostOptions {
            require_hq: false,
            max_subcraft_depth: SUBCRAFT_DEPTH,
            shards: ShardsMode::IncludeMarket,
            on_hand: &EmptyOnHand,
            vendor_prices: None,
        };
        for (output, choices) in recipes {
            let selection = craft_price_items(output.0);
            assert_eq!(selection.first(), Some(&output.0));
            for recipe in choices {
                compute_cost(recipe, &Checked(&selection), recipes, &opts, &|_| false);
            }
        }
    }
}
