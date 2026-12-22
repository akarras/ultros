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
use ultros_api_types::{CurrentlyShownItem, cheapest_listings::CheapestListingMapKey};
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
fn craft_price_items(output: i32) -> Vec<i32> {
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
        let recipes = recipes_by_output();
        let vendors = vendor_price_map();
        let (recipe, unit, missing, saved) = recipes
            .get(&ItemId(item_id))?
            .iter()
            .map(|recipe| {
                let snapshot = StockSnapshot::new(stock.as_ref());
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

                let cost = compute_cost(recipe, &prices, recipes, &opts, &is_shard_item);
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
    })
    .await
    .ok()
    .flatten()
}

fn buy_label(source: BuySource) -> &'static str {
    match source {
        BuySource::Vendor => "Vendor",
        BuySource::Market { nq_fallback: true } => "Market · NQ fallback",
        BuySource::Market { nq_fallback: false } => "Market",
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
    let zone = cookie(site.headers, "PRICE_ZONE")
        .and_then(|z| {
            worlds
                .lookup_world_by_name(&z)
                .map(|w| w.get_name().to_string())
        })
        .unwrap_or_else(|| name.to_owned());
    let options = cookie(site.headers, ultros_app::craft_options::COOKIE_NAME)
        .and_then(|v| v.parse::<ultros_app::craft_options::CraftOptions>().ok())
        .unwrap_or_default();
    let exclude_shards = match site.query.get("exclude-shards") {
        "1" | "true" => true,
        "0" | "false" => false,
        _ => options.exclude_shards,
    };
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
    let cx = &Cx::new();
    let html = view! {
        <section id="item-verdicts" aria-labelledby="tc-verdict-heading">
            <div class="tc-title">
                <h2 id="tc-verdict-heading">"Sell & craft · "(quality(hq))</h2>
                <a href=(format!("{full}#item-verdicts"))>"Advanced options ↗︎"</a>
            </div>
            <div class="tc-verdicts">
                <section id="tc-sell">
                    if let Some((world, verdict))=sell {
                        <h3>"Selling on "(&world)</h3>
                        <dl>
                            if let Some(board)=verdict.board {
                                <div><dt>"Lowest listing"</dt><dd class="tc-gil">(gil(board.floor))</dd></div>
                                <div><dt>"Quick sale estimate"</dt><dd class="tc-gil tc-price">(gil(board.fast))</dd></div>
                                if let Some(price)=board.patient {
                                    <div><dt>"Just below next price gap"</dt><dd class="tc-gil">(gil(price))</dd></div>
                                }
                            }
                            if let Some(real)=verdict.real_price {
                                <div><dt>"Recent sale estimate" if verdict.real_price_scope_wide {" · "(name)}</dt><dd class="tc-gil">(gil(real))</dd></div>
                            }
                            if let SaleRate::UnitsPerDay(rate)=verdict.rate {
                                <div><dt>"Units sold per day"</dt><dd>(format!("{rate:.1}"))</dd></div>
                            }
                            if let Some(days)=verdict.board.and_then(|b|b.days_of_stock) {
                                <div><dt>"Days of stock"</dt><dd>(format!("{days:.1}"))</dd></div>
                            }
                        </dl>
                        if let Some(board)=verdict.board {
                            if let Some(warning)=board.warning {
                                <p class="tc-loss">(match warning{
                                    FloorWarning::AboveRecentSales=>"The lowest listing is high compared with recent sales.".to_owned(),
                                    FloorWarning::UnderRealPrice{percent}=>format!("The lowest listing is {percent:.0}% below the recent sale estimate."),
                                })</p>
                            }
                            <p>(gil(board.wall.units))" of "(gil(board.listed_units))" units in the cheapest group of listings."
                                if let Some(days)=board.patient_eta_days {" "(format!("At the recent pace, that group would take {days:.1} days to sell."))}
                            </p>
                        } else {
                            <p>"No "(quality(hq))" listings on "(&world)"."</p>
                        }
                        if verdict.real_price.is_none() { <p>"No recent sale estimate for this quality."</p> }
                        <p>"Listing prices are before tax. A lower price doesn’t guarantee a sale."</p>
                    } else {
                        <h3>"Selling"</h3>
                        if excluded {
                            <p>"Your selling world is hidden. "<a href=(format!("{}#item-verdicts",site.query.url(&[("exclude-worlds",""),("page","")])))>"Show all worlds to see its prices"</a></p>
                        } else {
                            <p>"Choose a single world above or set a home world in "(name)" to estimate your selling price."</p>
                        }
                    }
                </section>
                <section id="tc-craft">
                    <div class="tc-title">
                        <h3>"Craft or buy · "(&zone)</h3>
                        if has_recipes {
                            <a class="tc-view-button" data-topcoat-link="never" href=(&toggle_shards_href)>
                                (if exclude_shards { "Include shards" } else { "Exclude shards" })
                            </a>
                        }
                    </div>
                    if let Some(quote)=craft {
                        craft_card(quote:quote,zone:&zone,exclude_shards:exclude_shards,included:false)
                        <div id="tc-stock-craft" class="tc-stock-controls tc-controls"
                            data-endpoint=(format!("/market-beta/inventory/craft?world={zone}&item={id}&hq={}&crystals={}",u8::from(hq),u8::from(!exclude_shards)))>
                            <button type="button" data-stock-open="true" hidden="hidden">"On hand"</button>
                            <button type="button" data-stock-start="true" hidden="hidden">"Apply on-hand items"</button>
                            <span id="tc-stock-note" role="status" class="tc-dim"></span>
                        </div>
                    } else if has_recipes {
                        <p>"Crafting prices are temporarily unavailable. "<a href=(site.query.url(&[]))>"Retry"</a></p>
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
    quote: CraftQuote,
    zone: &str,
    exclude_shards: bool,
    included: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div id="tc-craft-quote" data-included=(included.to_string())>
                        <dl>
                            if quote.result==CraftVerdict::UnpricedIngredients && quote.unit==0 {
                                <div><dt>"Craft per unit"</dt><dd>"Unpriced"</dd></div>
                            } else {
                                <div><dt>(if quote.result==CraftVerdict::UnpricedIngredients {"Craft per unit · minimum"}else{"Craft per unit"})</dt><dd class="tc-gil">(gil(quote.unit))</dd></div>
                            }
                            if included && quote.saved>0 {
                                <div><dt>"Saved per unit from stock"</dt><dd class="tc-gil tc-gain">(gil(quote.saved))</dd></div>
                            }
                            if let Some(buy)=quote.buy {
                                <div><dt>(buy_label(buy.source))</dt><dd class="tc-gil">(gil(buy.price))</dd></div>
                            }
                        </dl>
                        <p class="tc-conclusion">
                            (match quote.result {
                                CraftVerdict::CraftSaves{gil:amount,percent}=>format!("Crafting saves {} gil per unit ({percent:.0}%).",gil(amount)),
                                CraftVerdict::BuyCheaper{gil:amount,percent}=>format!("Buying saves {} gil per unit ({percent:.0}%).",gil(amount)),
                                CraftVerdict::AboutEven=>"Buying and crafting cost about the same.".to_owned(),
                                CraftVerdict::UnpricedIngredients if quote.unit==0=>"No ingredient prices are available to compare.".to_owned(),
                                CraftVerdict::UnpricedIngredients=>"Missing ingredient prices. The craft estimate is a lower bound.".to_owned(),
                                CraftVerdict::NoBuyPrice=>"No purchase price is available for comparison.".to_owned(),
                            })
                        </p>
                        <p>"Up to two levels of subcrafts. "(if exclude_shards{"Crystals excluded."}else{"Crystals included."})(if included{" On-hand items applied."}else{" On-hand items excluded."})</p>
                        <a href=(format!("/recipe/{}?market={zone}&shards-exclude={exclude_shards}&require-hq={}&output-hq={}{}",quote.recipe,quote.hq,quote.hq,if included {"&stock=1"}else{""}))>"View recipe →"</a>
        </div>
    })
}

pub(super) async fn with_stock(state: &WebState, uri: &Uri, stock: Stock) -> Option<String> {
    let q = Query::parse(uri);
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
        view! {craft_card(quote:quote,zone:zone,exclude_shards:exclude,included:true)}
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
