//! Shop details and quick unit estimates. The full recipe planner handles
//! stack combinations, on-hand inventory, routes and project saves.
use super::*;
use crate::web::agent::{craft_type_info, is_shard_item, prices_for_items, vendor_price_map};
use planning::{MAX_UNITS, can_hq, flag, per_unit};
use ultros_api_types::cheapest_listings::{CheapestListingData, CheapestListingsMap};
use xiv_gen::{ENpcResidentId, ItemId, RecipeId, RecipeLevelTableId};

pub(super) fn is_estimate(q: &Query) -> bool {
    !q.get("market").is_empty() || !q.get("batches").is_empty()
}

pub(super) fn recipe_label(recipe: &xiv_gen::Recipe) -> String {
    let job = craft_type_info(recipe.craft_type).map_or("Crafting", |(_, name)| name);
    let level = xiv_gen_db::data()
        .recipe_level_tables
        .get(&RecipeLevelTableId(recipe.recipe_level_table))
        .map(|r| format!(" · Lv.\u{a0}{}", r.class_job_level))
        .unwrap_or_default();
    format!(
        "{job}{level} · Yields\u{a0}{} · #{}",
        recipe.amount_result, recipe.key_id.0
    )
}

/// An estimate uses whole batches. The planner buys only the requested units
/// when switching to finished items, so keep the original demand for the same
/// number of crafts (e.g. two crafts of three to satisfy an order for four).
fn target_units(requested: Option<i64>, batches: i64, yield_amount: i64) -> i64 {
    requested
        .filter(|n| per_unit(*n, yield_amount) == batches)
        .unwrap_or_else(|| (batches * yield_amount).min(MAX_UNITS))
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
    let id = id.parse::<i32>().ok()?;
    let data = xiv_gen_db::data();
    let recipe = data.recipes.get(&RecipeId(id))?;
    if recipe.item_result <= 0 || recipe.amount_result <= 0 {
        return None;
    }
    let result = recipe.item_result;
    let title = item_name(result);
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
    if world.name != resume.get("world") || kind != resume.get("buy-scope") {
        for key in ["route", "visits", "unavailable", "purchases"] {
            resume.0.remove(key);
        }
    }
    resume.0.insert("world".into(), world.name.clone());
    resume.0.insert("buy-scope".into(), kind.into());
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
    let content = markup! {cx;
        <section id="tc-estimate">
            <div class="tc-title">
                <div class="tc-identity"><img alt="" src=(icon(result)) width="44" height="44"><div><small>(recipe_label(recipe))</small><h1>(title)</h1></div></div>
                <a class="tc-button" id="tc-estimate-plan" href=(format!("/recipe/{id}{plan}"))>"Plan purchases →"</a>
            </div>
            <form method="get" class="tc-controls">
                for (key,value) in &resume.0{
                    if !matches!(key.as_str(),"shards-exclude"|"save"|"project"|"full"){
                        <input type="hidden" name=(key) value=(value)>
                    }
                }
                <label>"Batches"<input type="number" min="1" max=(max_batches) name="batches" value=(batches) required="required"></label>
                <label>"Buy in"<select name="market" data-place="true">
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
                <label>"Crystals"<select name="shards-exclude"><option value="false" selected=(!exclude)>"Include"</option><option value="true" selected=(exclude)>"Exclude"</option></select></label>
                <button>"Recalculate"</button>
            </form>
            if offers.is_none(){<p class="tc-note" role="status">"Market prices are unavailable. Only eligible vendor prices are shown."</p>}
            <dl class="tc-stats">
                <div><dt>"Output units"</dt><dd>(gil(produced))</dd></div>
                <div><dt>(if missing>0 && !unpriced{"Partial cost"}else{"Estimated cost"})</dt>
                    if unpriced{<dd>"—"</dd>}else{<dd class="tc-gil">(gil(total))</dd>}
                </div>
                <div><dt>"Craft per unit"</dt>
                    if missing==0{<dd class="tc-gil">(gil(per_unit(total,produced)))</dd>}else{<dd>"—"</dd>}
                </div>
                <div><dt>"Buy "(quality(output_hq))" · "(if finished.uses_shop(){"NPC"}else{"market"})</dt>
                    if let Some(price)=finished.unit(){<dd class="tc-gil"><a href=(&output_link)>(gil(price))</a></dd>}else{<dd>"—"</dd>}
                </div>
            </dl>
            if unpriced{
                <p class="tc-loss" role="status">"No ingredient prices in "(name)". Try a different market."
                    if !vendors{" "<a href=(site.query.url(&[("include-vendors","true")]))>"Include NPC shops"</a>}
                </p>
            }else if missing!=0{
                <p class="tc-loss" role="status">(missing)(if missing==1{" ingredient has no price."}else{" ingredients have no price."})" The estimate covers priced materials only."</p>
            }
            <p class="tc-dim">"Unit prices in "(name)". "(if input_hq{"HQ ingredients where possible. "}else{""})(if !vendors{"NPCs excluded. "}else{""})
                "Use the planner for whole stacks, subcrafts and stock."
                if produced!=target{" Your plan requests "(gil(target))" units."}
            </p>
            <div class="tc-title tc-material-heading">
                <h2>"Ingredients · "(rows.len())</h2>
                <a href=(format!("/item/{name}/{result}"))>"Output market →"</a>
            </div>
            <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">"Add ingredients"</button>
            <div class="tc-scroll"><table data-list-batch="true" id="tc-estimate-table" role="table">
                <thead role="rowgroup"><tr role="row">
                    for label in ["Ingredient","Needed","Market / unit","NPC / unit","Estimate"]{<th role="columnheader" scope="col">(label)</th>}
                </tr></thead>
                <tbody role="rowgroup">
                for (item,qty,hq,quote,cost) in rows{
                    <tr role="row">
                        <th role="rowheader" scope="row" data-list-item=(item) data-list-quantity=(qty) data-list-quality=(list_quality(item,hq))>
                            <div class="tc-list-choice"><a href=(format!("/item/{name}/{item}{}",if hq==Some(true){"?quality=hq"}else{""}))><img src=(icon(item)) width="28" height="28" alt="">(item_name(item))</a><span class="tc-row-tools"><button (crate::topcoat::copy_action(cx,item))></button><button (crate::topcoat::add_action(cx,item))></button></span></div>
                        </th>
                        <td role="cell" data-label="Needed">(gil(qty))</td>
                        <td role="cell" data-label="Market / unit">
                            if let Some((offer,high))=quote.board{
                                <a href=(format!("/item/{}/{item}?quality={}#listings",site.world(offer.world_id),if high{"hq"}else{"nq"}))>
                                    <span class="tc-gil">(gil(offer.price))</span>
                                    <small>(site.world(offer.world_id)) if high{" · HQ"}</small>
                                </a>
                            }else{"—"}
                        </td>
                        <td role="cell" data-label="NPC / unit">
                            if let Some(price)=quote.vendor{
                                <a href=(format!("/item/{name}/{item}?view=sources#tc-vendors"))><span class="tc-gil">(gil(price))</span><small>"Vendors →"</small></a>
                            }else{"—"}
                        </td>
                        <td role="cell" data-label="Estimate">
                            if let Some(value)=cost{
                                <span class="tc-price tc-gil">(gil(value))</span>
                                <small>(if quote.uses_shop(){"NPC shop"}else{"Market"})</small>
                            }else{<span class="tc-loss">"Unpriced"</span>}
                        </td>
                    </tr>
                }
                </tbody>
            </table></div>
        </section>
    };
    let mut page = site.page(
        format!("{title} recipe"),
        format!("Ingredient quantities and estimated market prices for {title}."),
        content,
    );
    page.styles = &["plan"];
    page.placement = Placement::Recipe;
    Some(page)
}

pub(super) async fn vendor(site: &Site<'_>, id: &str) -> Option<Page> {
    let npc = ENpcResidentId(id.parse().ok()?);
    let data = xiv_gen_db::data();
    let resident = data.e_npc_residents.get(&npc)?;
    let title = if resident.singular.is_empty() {
        "NPC"
    } else {
        &resident.singular
    };
    let placements = data
        .npc_placements
        .get(&npc)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let shops = ultros_app::shops_for_npc(data, npc);
    let exchanges = ultros_app::exchanges_for_npc(data, npc);
    let collectables = ultros_app::collectables_for_npc(data, npc);
    let auto_open = shops.len() + exchanges.len() + collectables.len() <= 3;
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let content = view! {
        <section>
            <div class="tc-title">
                <div><small>"NPC · #"(id)</small><h1>(title)</h1></div>
                <a class="tc-view-button" href=(format!("/npc/{id}?full=1"))>"Classic shops"</a>
            </div>
            if !placements.is_empty(){
                <section id="tc-locations">
                    <h2>"Locations"</h2>
                    for place in placements {
                        if let Some((x,y))=sources::pin(data,place) {
                            <details class="tc-map">
                                <summary>(sources::location(data,place))<span>"Map"</span></summary>
                                map_view(place:place,coords:(x,y),name:title)
                            </details>
                        } else {
                            <p class="tc-dim">(sources::location(data,place))</p>
                        }
                    }
                </section>
            }
            if shops.is_empty() && exchanges.is_empty() && collectables.is_empty(){
                <p class="tc-note">"No shops or exchanges are recorded for this NPC."</p>
            }
            for (shop,items) in shops {
                <details class="tc-group" open=(auto_open)>
                    <summary>(if shop.name.is_empty(){"Gil shop"}else{shop.name.as_str()})" · "(items.len())" items"</summary>
                    <div class="tc-scroll"><table>
                        <thead><tr><th>"Item"</th><th>"Vendor gil"</th><th>"Access"</th></tr></thead>
                        <tbody>
                        for row in items{
                            <tr><th data-list-item=(row.item) data-list-quality=(list_quality(row.item,None))><div class="tc-list-choice"><a (crate::topcoat::intent(cx, format!("/item/{}",row.item)))><img src=(icon(row.item)) width="28" height="28" alt="" loading="lazy">(item_name(row.item))</a><span class="tc-row-tools"><button (crate::topcoat::copy_action(cx,row.item))></button><button (crate::topcoat::add_action(cx,row.item))></button></span></div></th>
                            <td class=(if data.items.contains_key(&xiv_gen::ItemId(row.item)){"tc-gil"}else{""})>(data.items.get(&xiv_gen::ItemId(row.item)).map(|item|gil(item.price_mid)).unwrap_or("—".into()))</td>
                            <td>(sources::access(row.availability))</td></tr>
                        }
                        </tbody>
                    </table></div>
                </details>
            }
            for shop in exchanges {
                <details class="tc-group" open=(auto_open)>
                    <summary>(if shop.name.is_empty(){"Exchange"}else{shop.name.as_str()})" · "(shop.entries().count())" offers"</summary>
                    <div class="tc-scroll"><table><thead><tr><th>"Receive"</th><th>"Cost"</th></tr></thead><tbody>
                        for trade in shop.entries(){
                            <tr><th>for (item,amount) in trade.receive {<a (crate::topcoat::intent(cx, format!("/item/{}",item.0)))><img src=(icon(item.0)) width="24" height="24" alt="" loading="lazy">(amount)" × "(item_name(item.0))</a>}</th>
                            <td>for (item,amount) in trade.cost {<div class="tc-cost-item"><a (crate::topcoat::intent(cx, format!("/item/{}",item.0)))><img src=(icon(item.0)) width="20" height="20" alt="" loading="lazy">(amount)" × "(item_name(item.0))</a></div>}</td></tr>
                        }
                    </tbody></table></div>
                </details>
            }
            for group in collectables {
                <details class="tc-group" open=(auto_open)>
                    <summary>(group.reward.map(|item|item_name(item.0)).unwrap_or(&group.shop_name))" · "(group.items.len())" turn-ins"</summary>
                    <div class="tc-links">
                        <a class="tc-view-button" (crate::topcoat::intent(cx, "/scrip-sources"))>"Compare scrip sources →"</a>
                        for (item,amount) in group.items{
                            <a class="tc-material" (crate::topcoat::intent(cx, format!("/item/{}",item.0)))><img src=(icon(item.0)) width="24" height="24" alt="" loading="lazy">(item_name(item.0)) if amount>0 {" · "(amount)}</a>
                        }
                    </div>
                </details>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        format!("{title} shops"),
        format!("Locations, purchases, exchanges and collectable rewards for {title}."),
        content,
    );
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
