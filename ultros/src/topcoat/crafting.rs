//! Shop details and quick unit estimates. The full recipe planner handles
//! stack combinations, on-hand inventory, routes and project saves.
use super::*;
use crate::web::agent::{is_shard_item, prices_for_items, vendor_price_map};
use planning::{MAX_UNITS, can_hq, flag, per_unit};
use ultros_api_types::cheapest_listings::{CheapestListingData, CheapestListingsMap};
use ultros_app::i18n::{Locale, td_string};
use xiv_gen::{ENpcResidentId, ItemId, RecipeId, RecipeLevelTableId};

pub(super) fn is_estimate(q: &Query) -> bool {
    !q.get("market").is_empty() || !q.get("batches").is_empty()
}

pub(super) fn recipe_label_in(
    locale: Locale,
    data: &'static xiv_gen::Data,
    recipe: &xiv_gen::Recipe,
) -> String {
    let is_en = locale == Locale::en;
    let (_, job_name) = i18n::craft_type_info_in(data, recipe.craft_type);
    let job = if job_name.is_empty() {
        if is_en {
            "Crafting"
        } else {
            td_string!(locale, craft_choice_craft)
        }
    } else {
        job_name
    };
    let table_id = RecipeLevelTableId(recipe.recipe_level_table);
    let level = data
        .recipe_level_tables
        .get(&table_id)
        .or_else(|| xiv_gen_db::data().recipe_level_tables.get(&table_id))
        .map(|r| {
            if is_en {
                format!(" · Lv.\u{a0}{}", r.class_job_level)
            } else {
                format!(
                    " · {}\u{a0}{}",
                    td_string!(locale, related_leve_lvl_prefix),
                    r.class_job_level
                )
            }
        })
        .unwrap_or_default();
    if is_en {
        format!(
            "{job}{level} · Yields\u{a0}{} · #{}",
            recipe.amount_result, recipe.key_id.0
        )
    } else {
        format!(
            "{job}{level} · {} · #{}",
            td_string!(locale, related_recipe_yield_note, n = recipe.amount_result),
            recipe.key_id.0
        )
    }
}

/// An estimate uses whole batches. The planner buys only the requested units
/// when switching to finished items, so keep the original demand for the same
/// number of crafts (e.g. two crafts of three to satisfy an order for four).
fn target_units(requested: Option<i64>, batches: i64, yield_amount: i64) -> i64 {
    requested
        .filter(|n| per_unit(*n, yield_amount) == batches)
        .unwrap_or_else(|| (batches * yield_amount).min(MAX_UNITS))
}

fn resume_market(resume: &mut Query, world: &str, kind: &str) {
    let moved = world != resume.get("world");
    if moved || kind != resume.get("buy-scope") {
        for key in ["route", "visits", "unavailable"] {
            resume.0.remove(key);
        }
    }
    // Receipts belong to the starting world across all three buying scopes.
    if moved {
        resume.0.remove("purchases");
    }
    resume.0.insert("world".into(), world.into());
    resume.0.insert("buy-scope".into(), kind.into());
}

struct Quote {
    board: Option<(CheapestListingData, bool)>,
    vendor: Option<i32>,
}

impl Quote {
    fn new(
        offers: Option<&CheapestListingsMap>,
        item: i32,
        hq: Option<bool>,
        vendors: bool,
    ) -> Self {
        let board = offers.and_then(|map| {
            let prices = map.find_matching_listings(item);
            let offer = match hq {
                Some(true) => prices.hq,
                Some(false) => prices.lq,
                None => prices.chosen(false),
            }?;
            (offer.price > 0).then_some((offer, hq.unwrap_or(Some(offer) != prices.lq)))
        });
        let vendor = if vendors && hq != Some(true) {
            vendor_price_map().get(&item).copied()
        } else {
            None
        };
        Self { board, vendor }
    }

    fn unit(&self) -> Option<i32> {
        self.board
            .map(|(o, _)| o.price)
            .into_iter()
            .chain(self.vendor)
            .min()
    }
    fn uses_shop(&self) -> bool {
        self.vendor.is_some() && self.unit() == self.vendor
    }
}

pub(super) async fn recipe(site: &Site<'_>, id: &str, zone: &str) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let id = id.parse::<i32>().ok()?;
    let data = site.data;
    let en = xiv_gen_db::data();
    let recipe = data
        .recipes
        .get(&RecipeId(id))
        .or_else(|| en.recipes.get(&RecipeId(id)))?;
    if recipe.item_result <= 0 || recipe.amount_result <= 0 {
        return None;
    }
    let result = recipe.item_result;
    let title = site.item_name(result);
    // Keep the originating plan in ordinary form fields. These are public
    // options and opt-in flags only, never a player's stock or paid offers.
    let mut resume = site.query.clone();
    let market = resume.0.remove("market").unwrap_or_default();
    let batches = resume
        .0
        .remove("batches")
        .and_then(|n| n.parse::<i64>().ok());
    if !planning::valid(&resume) {
        return None;
    }
    let yield_amount = i64::from(recipe.amount_result);
    let requested = resume
        .get("quantity")
        .parse::<i64>()
        .ok()
        .map(|n| n.clamp(1, MAX_UNITS));
    let max_batches = per_unit(MAX_UNITS, yield_amount);
    let batches = batches
        .unwrap_or_else(|| per_unit(requested.unwrap_or(1), yield_amount))
        .clamp(1, max_batches);
    let produced = batches * yield_amount;
    let target = target_units(requested, batches, yield_amount);
    let input_hq = flag(&resume, "require-hq", false);
    let output_hq = flag(&resume, "output-hq", false) && can_hq(result);
    let exclude = flag(&resume, "shards-exclude", false);
    let vendors = flag(&resume, "include-vendors", true);
    let scope = site
        .state
        .world_helper
        .lookup_world_by_name(if market.is_empty() {
            site.home.unwrap_or(zone)
        } else {
            &market
        })?;
    let name = scope.get_name();
    let kind = if scope.as_world().is_some() {
        "world"
    } else if scope.as_region().is_some() {
        "region"
    } else {
        "datacenter"
    };
    let world = scope
        .all_worlds()
        .find(|w| w.name == resume.get("world"))
        .or_else(|| planning::starting_world(scope, site.home))?;
    resume_market(&mut resume, &world.name, kind);
    resume.0.insert("quantity".into(), target.to_string());
    let plan = resume.url(&[
        ("shards-exclude", if exclude { "true" } else { "false" }),
        ("save", ""),
        ("project", ""),
    ]);
    let mut ingredients = BTreeMap::new();
    for (item, quantity) in recipe.ingredient.into_iter().zip(recipe.amount_ingredient) {
        if item > 0 && quantity > 0 && !(exclude && is_shard_item(ItemId(item))) {
            *ingredients.entry(item).or_insert(0i64) += batches * i64::from(quantity);
        }
    }
    // Price both alternatives in one bounded request, without the full books.
    let ids = ingredients.keys().copied().chain([result]).collect();
    let offers = prices_for_items(site.state, name, ids).await.ok();
    let finished = Quote::new(offers.as_ref(), result, Some(output_hq), vendors);
    let mut total = 0;
    let mut missing = 0;
    let rows = ingredients
        .into_iter()
        .map(|(item, qty)| {
            let hq = (input_hq && can_hq(item)).then_some(true);
            let quote = Quote::new(offers.as_ref(), item, hq, vendors);
            let cost = quote.unit().map(|price| qty * i64::from(price));
            if let Some(value) = cost {
                total += value;
            } else {
                missing += 1;
            }
            (item, qty, hq, quote, cost)
        })
        .collect::<Vec<_>>();
    let unpriced = missing > 0 && missing == rows.len();
    let output_link = if finished.uses_shop() {
        format!("/item/{name}/{result}?view=sources#tc-vendors")
    } else {
        format!(
            "/item/{name}/{result}?quality={}#listings",
            if output_hq { "hq" } else { "nq" }
        )
    };
    let plan_cta = if is_en {
        "Plan purchases →".to_owned()
    } else {
        format!("{} →", td_string!(locale, craft_shop_footer_open))
    };
    let batches_label = if is_en {
        "Batches"
    } else {
        td_string!(locale, lists_workspace_recipe_crafts)
    };
    let buy_in_label = if is_en {
        "Buy in"
    } else {
        td_string!(locale, recipe_analyzer_buy_from_label)
    };
    let crystals_label = td_string!(locale, job_set_detail_materials_crystals);
    let include_label = if is_en {
        "Include"
    } else {
        td_string!(locale, add_recipe_include_crystals)
    };
    let exclude_label = if is_en {
        "Exclude"
    } else {
        td_string!(locale, list_view_exclusions_label)
    };
    let recalc_label = if is_en {
        "Recalculate"
    } else {
        td_string!(locale, recipe_planner_retry)
    };
    let cost_label = if missing > 0 && !unpriced {
        if is_en {
            "Partial cost"
        } else {
            td_string!(locale, lists_estimate_label)
        }
    } else if is_en {
        "Estimated cost"
    } else {
        td_string!(locale, lists_estimate_label)
    };
    let craft_unit_label = if is_en {
        "Craft per unit"
    } else {
        td_string!(locale, item_verdict_craft_unit)
    };
    let buy_label = td_string!(locale, craft_choice_buy);
    let source_shop = if is_en {
        "NPC"
    } else {
        td_string!(locale, recipe_breakdown_source_vendor)
    };
    let source_market = if is_en {
        "market"
    } else {
        td_string!(locale, recipe_breakdown_source_market)
    };
    let ingredients_heading = td_string!(locale, recipe_breakdown_ingredients);
    let output_market_cta = if is_en {
        "Output market →".to_owned()
    } else {
        format!("{} →", td_string!(locale, recipe_breakdown_source_market))
    };
    let add_ingredients_label = if is_en {
        "Add ingredients"
    } else {
        td_string!(locale, job_set_detail_add_materials_button)
    };
    let vendors_cta = if is_en {
        "Vendors →".to_owned()
    } else {
        format!("{} →", td_string!(locale, item_explorer_vendor))
    };
    let npc_shop_badge = if is_en {
        "NPC shop"
    } else {
        td_string!(locale, recipe_breakdown_source_vendor)
    };
    let market_badge = td_string!(locale, recipe_breakdown_source_market);
    let unpriced_badge = if is_en {
        "Unpriced"
    } else {
        td_string!(locale, recipe_breakdown_source_unpriced)
    };
    let hq_suffix = format!(" · {}", site.quality(true));
    let headers = [
        td_string!(locale, recipe_breakdown_col_ingredient),
        td_string!(locale, lists_workspace_needed),
        if is_en {
            "Market / unit"
        } else {
            td_string!(locale, recipe_breakdown_col_unit)
        },
        if is_en {
            "NPC / unit"
        } else {
            td_string!(locale, recipe_breakdown_source_vendor)
        },
        if is_en {
            "Estimate"
        } else {
            td_string!(locale, cart_est_cost)
        },
    ];
    let content = markup! {cx;
        <section id="tc-estimate">
            <div class="tc-title">
                <div class="tc-identity"><img alt="" src=(icon(result)) width="44" height="44"><div><small>(recipe_label_in(locale, data, recipe))</small><h1>(title)</h1></div></div>
                <a class="tc-button" id="tc-estimate-plan" href=(format!("/recipe/{id}{plan}"))>(plan_cta)</a>
            </div>
            <form method="get" class="tc-controls">
                for (key,value) in &resume.0{
                    if !matches!(key.as_str(),"shards-exclude"|"save"|"project"|"full"){
                        <input type="hidden" name=(key) value=(value)>
                    }
                }
                <label>(batches_label)<input type="number" min="1" max=(max_batches) name="batches" value=(batches) required="required"></label>
                <label>(buy_in_label)<select name="market" data-place="true">
                    <option value=(name)>(name)</option>
                    for region in &site.state.world_helper.world_data().regions {
                        <optgroup label=(&region.name)>
                            <option value=(&region.name)>(&region.name)</option>
                            for dc in &region.datacenters{
                                <option value=(&dc.name)>(&dc.name)" · DC"</option>
                                for world in &dc.worlds{<option value=(&world.name)>(&world.name)</option>}
                            }
                        </optgroup>
                    }
                </select></label>
                <label>(crystals_label)<select name="shards-exclude"><option value="false" selected=(!exclude)>(include_label)</option><option value="true" selected=(exclude)>(exclude_label)</option></select></label>
                <button>(recalc_label)</button>
            </form>
            if offers.is_none(){<p class="tc-note" role="status">"Market prices are unavailable. Only eligible vendor prices are shown."</p>}
            <dl class="tc-stats">
                <div><dt>(if is_en{"Output units"}else{td_string!(locale, lists_workspace_finished)})</dt><dd>(site.gil(produced))</dd></div>
                <div><dt>(cost_label)</dt>
                    if unpriced{<dd>"—"</dd>}else{<dd class="tc-gil">(site.gil(total))</dd>}
                </div>
                <div><dt>(craft_unit_label)</dt>
                    if missing==0{<dd class="tc-gil">(site.gil(per_unit(total,produced)))</dd>}else{<dd>"—"</dd>}
                </div>
                <div><dt>(buy_label)" "(site.quality(output_hq))" · "(if finished.uses_shop(){source_shop}else{source_market})</dt>
                    if let Some(price)=finished.unit(){<dd class="tc-gil"><a href=(site.query.nav(output_link))>(site.gil(price))</a></dd>}else{<dd>"—"</dd>}
                </div>
            </dl>
            if unpriced{
                <p class="tc-loss" role="status">"No ingredient prices in "(name)". Try a different market."
                    if !vendors{" "<a href=(site.query.url(&[("include-vendors","true")]))>(if is_en{"Include NPC shops"}else{td_string!(locale, craft_summary_include_vendors)})</a>}
                </p>
            }else if missing!=0{
                if is_en {
                    <p class="tc-loss" role="status">(missing)(if missing==1{" ingredient has no price."}else{" ingredients have no price."})" The estimate covers priced materials only."</p>
                } else {
                    <p class="tc-loss" role="status">(td_string!(locale, craft_summary_unpriced, count = missing))</p>
                }
            }
            <p class="tc-dim">"Unit prices in "(name)". "(if input_hq{"HQ ingredients where possible. "}else{""})(if !vendors{"NPCs excluded. "}else{""})
                "Use the planner for whole stacks, subcrafts and stock."
                if produced!=target{" Your plan requests "(site.gil(target))" units."}
            </p>
            <div class="tc-title tc-material-heading">
                <h2>(ingredients_heading)" · "(rows.len())</h2>
                <a href=(site.query.nav(format!("/item/{name}/{result}")))>(output_market_cta)</a>
            </div>
            <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">(add_ingredients_label)</button>
            <div class="tc-scroll"><table data-list-batch="true" id="tc-estimate-table" role="table">
                <thead role="rowgroup"><tr role="row">
                    for label in headers{<th role="columnheader" scope="col">(label)</th>}
                </tr></thead>
                <tbody role="rowgroup">
                for (item,qty,hq,quote,cost) in rows{
                    <tr role="row">
                        <th role="rowheader" scope="row" data-list-item=(item) data-list-quantity=(qty) data-list-quality=(list_quality(item,hq))>
                            <div class="tc-list-choice"><a href=(site.query.nav(format!("/item/{name}/{item}{}",if hq==Some(true){"?quality=hq"}else{""})))><img src=(icon(item)) width="28" height="28" alt="">(site.item_name(item))</a><span class="tc-row-tools"><button (site.copy_action(cx,item))></button><button (site.add_action(cx,item))></button></span></div>
                        </th>
                        <td role="cell" data-label="Needed">(site.gil(qty))</td>
                        <td role="cell" data-label="Market / unit">
                            if let Some((offer,high))=quote.board{
                                <a href=(site.query.nav(format!("/item/{}/{item}?quality={}#listings",site.world(offer.world_id),if high{"hq"}else{"nq"})))>
                                    <span class="tc-gil">(site.gil(offer.price))</span>
                                    <small>(site.world(offer.world_id)) if high{(&hq_suffix)}</small>
                                </a>
                            }else{"—"}
                        </td>
                        <td role="cell" data-label="NPC / unit">
                            if let Some(price)=quote.vendor{
                                <a href=(site.query.nav(format!("/item/{name}/{item}?view=sources#tc-vendors")))><span class="tc-gil">(site.gil(price))</span><small>(&vendors_cta)</small></a>
                            }else{"—"}
                        </td>
                        <td role="cell" data-label="Estimate">
                            if let Some(value)=cost{
                                <span class="tc-price tc-gil">(site.gil(value))</span>
                                <small>(if quote.uses_shop(){npc_shop_badge}else{market_badge})</small>
                            }else{<span class="tc-loss">(unpriced_badge)</span>}
                        </td>
                    </tr>
                }
                </tbody>
            </table></div>
        </section>
    };
    let page_title = if is_en {
        format!("{title} recipe")
    } else {
        format!("{title} · {}", td_string!(locale, recipe_analyzer))
    };
    let page_desc = if is_en {
        format!("Ingredient quantities and estimated market prices for {title}.")
    } else {
        format!(
            "{title} · {}",
            td_string!(locale, recipe_analyzer_meta_desc)
        )
    };
    let mut page = site.page(page_title, page_desc, content);
    page.styles = &["plan"];
    page.placement = Placement::Recipe;
    Some(page)
}

pub(super) async fn vendor(site: &Site<'_>, id: &str) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let npc = ENpcResidentId(id.parse().ok()?);
    let data = site.data;
    let en = xiv_gen_db::data();
    let localized_resident = data.e_npc_residents.get(&npc);
    let en_resident = en.e_npc_residents.get(&npc);
    let _resident = localized_resident.or(en_resident)?;
    let title = localized_resident
        .map(|r| r.singular.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            en_resident
                .map(|r| r.singular.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("NPC");
    let placements = data
        .npc_placements
        .get(&npc)
        .filter(|p| !p.is_empty())
        .or_else(|| en.npc_placements.get(&npc))
        .map(Vec::as_slice)
        .unwrap_or_default();
    let shops = {
        let localized = ultros_app::shops_for_npc(data, npc);
        if localized.is_empty() {
            ultros_app::shops_for_npc(en, npc)
        } else {
            localized
        }
    };
    let exchanges = {
        let localized = ultros_app::exchanges_for_npc(data, npc);
        if localized.is_empty() {
            ultros_app::exchanges_for_npc(en, npc)
        } else {
            localized
        }
    };
    let collectables = {
        let localized = ultros_app::collectables_for_npc(data, npc);
        if localized.is_empty() {
            ultros_app::collectables_for_npc(en, npc)
        } else {
            localized
        }
    };
    let auto_open = shops.len() + exchanges.len() + collectables.len() <= 3;
    let classic_label = if is_en {
        "Classic shops"
    } else {
        td_string!(locale, labs_topcoat_return)
    };
    let locations_heading = if is_en {
        "Locations"
    } else {
        td_string!(locale, npc_location_title)
    };
    let no_shops_msg = if is_en {
        "No shops or exchanges are recorded for this NPC."
    } else {
        td_string!(locale, npc_no_items)
    };
    let gil_shop_fallback = if is_en {
        "Gil shop"
    } else {
        td_string!(locale, npc_sells_title)
    };
    let exchange_fallback = if is_en {
        "Exchange"
    } else {
        td_string!(locale, npc_exchanges_title)
    };
    let col_item = td_string!(locale, item);
    let col_vendor_gil = if is_en {
        "Vendor gil"
    } else {
        td_string!(locale, vendor_resale_vendor_price)
    };
    let scrip_cta = if is_en {
        "Compare scrip sources →".to_owned()
    } else {
        format!(
            "{} →",
            td_string!(locale, npc_collectables_scrip_sources_link)
        )
    };
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let content = view! {
        <section>
            <div class="tc-title">
                <div><small>"NPC · #"(id)</small><h1>(title)</h1></div>
                <a class="tc-view-button" href=(site.query.nav(format!("/npc/{id}?full=1")))>(classic_label)</a>
            </div>
            <section id="tc-locations">
                <h2>(locations_heading)</h2>
                if placements.is_empty() {
                    <p class="tc-dim">(td_string!(locale, npc_location_none_long))</p>
                }
                npc_maps(locale:locale,data:data,places:placements,name:title)
            </section>
            if shops.is_empty() && exchanges.is_empty() && collectables.is_empty(){
                <p class="tc-note">(no_shops_msg)</p>
            }
            for (shop,items) in shops {
                let shop_name = data
                    .gil_shops
                    .get(&shop.key_id)
                    .map(|s| s.name.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| (!shop.name.is_empty()).then_some(shop.name.as_str()))
                    .unwrap_or(gil_shop_fallback);
                let items_summary = if is_en {
                    format!("{shop_name} · {} items", items.len())
                } else {
                    format!(
                        "{shop_name} · {}",
                        td_string!(locale, item_explorer_results_count, n = items.len())
                    )
                };
                <details class="tc-group" open=(auto_open)>
                    <summary>(items_summary)</summary>
                    <div class="tc-scroll"><table>
                        <thead><tr><th>(col_item)</th><th>(col_vendor_gil)</th><th>"Access"</th></tr></thead>
                        <tbody>
                        for row in items{
                            let price_item = data
                                .items
                                .get(&xiv_gen::ItemId(row.item))
                                .or_else(|| en.items.get(&xiv_gen::ItemId(row.item)));
                            <tr><th data-list-item=(row.item) data-list-quality=(list_quality(row.item,None))><div class="tc-list-choice"><a (crate::topcoat::intent(cx, site.query.nav(format!("/item/{}",row.item))))><img src=(icon(row.item)) width="28" height="28" alt="" loading="lazy">(site.item_name(row.item))</a><span class="tc-row-tools"><button (site.copy_action(cx,row.item))></button><button (site.add_action(cx,row.item))></button></span></div></th>
                            <td class=(if price_item.is_some(){"tc-gil"}else{""})>(price_item.map(|item|site.gil(item.price_mid)).unwrap_or_else(||"—".into()))</td>
                            <td>(sources::access_in(locale, row.availability))</td></tr>
                        }
                        </tbody>
                    </table></div>
                </details>
            }
            for shop in exchanges {
                let shop_name = data
                    .special_shops
                    .get(&shop.key_id)
                    .map(|s| s.name.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| (!shop.name.is_empty()).then_some(shop.name.as_str()))
                    .unwrap_or(exchange_fallback);
                let offer_count = shop.entries().count();
                let offers_summary = if is_en {
                    format!("{shop_name} · {offer_count} offers")
                } else {
                    format!(
                        "{shop_name} · {}",
                        td_string!(locale, social_card_npc_subtitle_exchanges, n = offer_count)
                    )
                };
                <details class="tc-group" open=(auto_open)>
                    <summary>(offers_summary)</summary>
                    <div class="tc-scroll"><table><thead><tr><th>"Receive"</th><th>(td_string!(locale, recipe_breakdown_cost))</th></tr></thead><tbody>
                        for trade in shop.entries(){
                            <tr><th>for (item,amount) in trade.receive {<a (crate::topcoat::intent(cx, site.query.nav(format!("/item/{}",item.0))))><img src=(icon(item.0)) width="24" height="24" alt="" loading="lazy">(amount)" × "(site.item_name(item.0))</a>}</th>
                            <td>for (item,amount) in trade.cost {<div class="tc-cost-item"><a (crate::topcoat::intent(cx, site.query.nav(format!("/item/{}",item.0))))><img src=(icon(item.0)) width="20" height="20" alt="" loading="lazy">(amount)" × "(site.item_name(item.0))</a></div>}</td></tr>
                        }
                    </tbody></table></div>
                </details>
            }
            for group in collectables {
                let group_title = group
                    .reward
                    .map(|item| site.item_name(item.0))
                    .unwrap_or(&group.shop_name);
                let group_summary = if is_en {
                    format!("{group_title} · {} turn-ins", group.items.len())
                } else {
                    format!(
                        "{group_title} · {}",
                        td_string!(
                            locale,
                            social_card_npc_subtitle_collectables,
                            n = group.items.len()
                        )
                    )
                };
                <details class="tc-group" open=(auto_open)>
                    <summary>(group_summary)</summary>
                    <div class="tc-links">
                        if let Some(href) = group.reward.and_then(ultros_app::scrip_sources_href) {
                            <a class="tc-view-button" (crate::topcoat::intent(cx, site.query.nav(href)))>(&scrip_cta)</a>
                        }
                        for (item,amount) in group.items{
                            <a class="tc-material" (crate::topcoat::intent(cx, site.query.nav(format!("/item/{}",item.0))))><img src=(icon(item.0)) width="24" height="24" alt="" loading="lazy">(site.item_name(item.0)) if amount>0 {" · "(amount)}</a>
                        }
                    </div>
                </details>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let page_title = if is_en {
        format!("{title} shops")
    } else {
        td_string!(locale, npc_page_title, name = title)
    };
    let page_desc = if is_en {
        format!("Locations, purchases, exchanges and collectable rewards for {title}.")
    } else {
        let zone_name = placements
            .first()
            .map(|place| sources::location_in(locale, data, place))
            .unwrap_or_else(|| td_string!(locale, npc_location_unknown).to_owned());
        td_string!(
            locale,
            npc_page_desc,
            name = title,
            zone = zone_name.as_str()
        )
    };
    let mut page = site.page(page_title, page_desc, content);
    if !placements.is_empty() {
        page.styles = &["map"];
    }
    page.placement = Placement::Vendor;
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::cheapest_listings::CheapestListingMapKey;

    #[test]
    fn estimate_round_trip_keeps_exact_demand_until_batch_count_changes() {
        assert_eq!(target_units(Some(4), 2, 3), 4);
        assert_eq!(target_units(Some(4), 3, 3), 9);
        assert_eq!(target_units(None, 2, 3), 6);
        assert_eq!(target_units(None, 5000, 2), MAX_UNITS);
        assert_eq!(per_unit(300, 3), 100);
        assert_eq!(per_unit(301, 3), 101);
    }

    #[test]
    fn estimate_keeps_receipts_when_only_the_buying_scope_changes() {
        let mut resume = Query::parse(
            &"/recipe/43?world=Gilgamesh&buy-scope=world&purchases=1&stock=1&route=home"
                .parse()
                .unwrap(),
        );
        resume_market(&mut resume, "Gilgamesh", "world");
        assert_eq!(resume.get("route"), "home");
        for kind in ["region", "datacenter", "world"] {
            resume_market(&mut resume, "Gilgamesh", kind);
            assert_eq!(resume.get("buy-scope"), kind);
            assert_eq!(resume.get("route"), "");
            assert_eq!(resume.get("purchases"), "1");
        }
        resume_market(&mut resume, "Cactuar", "world");
        assert_eq!(resume.get("purchases"), "");
        assert_eq!(resume.get("stock"), "1");
    }

    #[test]
    fn price_and_link_use_the_same_world_and_quality() {
        let row = |hq, price, world_id| {
            (
                CheapestListingMapKey { item_id: 5057, hq },
                CheapestListingData { price, world_id },
            )
        };
        let offers = CheapestListingsMap {
            map: [row(false, 90, 63), row(true, 60, 79)].into(),
        };
        let either = Quote::new(Some(&offers), 5057, None, false);
        let nq = Quote::new(Some(&offers), 5057, Some(false), false);
        assert_eq!(either.unit(), Some(60));
        assert_eq!(
            either.board.map(|(p, hq)| (p.world_id, hq)),
            Some((79, true))
        );
        assert_eq!(nq.unit(), Some(90));
        assert_eq!(nq.board.map(|(p, hq)| (p.world_id, hq)), Some((63, false)));
        let no_hq = Quote::new(None, 5057, Some(true), true);
        assert_eq!(no_hq.unit(), None);
        assert!(!no_hq.uses_shop());
    }
}
