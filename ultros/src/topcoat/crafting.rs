//! Shop details and quick unit estimates. The full recipe planner handles
//! stack combinations, on-hand inventory, routes and project saves.
use super::*;
use crate::web::agent::{craft_type_info, prices_for_items, vendor_price_map};
use xiv_gen::{ENpcResidentId, RecipeId};

pub(super) async fn recipe(site: &Site<'_>, id: &str, zone: &str) -> Option<Page> {
    let id = id.parse::<i32>().ok()?;
    let data = xiv_gen_db::data();
    let recipe = data.recipes.get(&RecipeId(id))?;
    if recipe.item_result <= 0 {
        return None;
    }
    let result = recipe.item_result;
    let title = item_name(result);
    let batches = site
        .query
        .get("batches")
        .parse::<i64>()
        .unwrap_or(1)
        .clamp(1, 999);
    let market = site.query.get("market");
    let scope = site
        .state
        .world_helper
        .lookup_world_by_name(if market.is_empty() {
            site.home.unwrap_or(zone)
        } else {
            market
        })?;
    let name = scope.get_name();
    let job = craft_type_info(recipe.craft_type)
        .map(|(_, name)| name)
        .unwrap_or("Crafting");
    let mut ingredients = BTreeMap::new();
    for (item, quantity) in recipe.ingredient.into_iter().zip(recipe.amount_ingredient) {
        if item > 0 && quantity > 0 {
            *ingredients.entry(item).or_insert(0i64) += batches * i64::from(quantity);
        }
    }
    // A quick estimate needs only the lowest prices, never complete books
    // and seller profiles for each ingredient in the region.
    let offers = prices_for_items(site.state, name, ingredients.keys().copied().collect())
        .await
        .ok();
    let kind = if scope.as_world().is_some() {
        "world"
    } else if scope.as_region().is_some() {
        "region"
    } else {
        "datacenter"
    };
    let (mut total, mut missing) = (0i64, 0);
    let rows = ingredients
        .into_iter()
        .map(|(item, quantity)| {
            let market = offers
                .as_ref()
                .and_then(|prices| prices.find_matching_listings(item).lowest_gil())
                .filter(|&price| price > 0);
            let vendor = vendor_price_map().get(&item).copied();
            let best = market
                .into_iter()
                .chain(vendor)
                .min()
                .map(|v| quantity * i64::from(v));
            if let Some(v) = best {
                total += v;
            } else {
                missing += 1;
            }
            let label = |v: Option<i32>| v.map(gil).unwrap_or("—".into());
            (
                item,
                quantity,
                label(market),
                label(vendor),
                best.map(gil).unwrap_or("—".into()),
            )
        })
        .collect::<Vec<_>>();
    let content = markup! {
        <section>
            <div class="tc-title">
                <div class="tc-identity"><img alt="" src=(icon(result))><div><small>(job)" · RECIPE #"(id)</small><h1>(title)</h1></div></div>
                <a class="tc-button" href=(format!("/recipe/{id}?world={name}&buy-scope={kind}&quantity={}&shards-exclude=false",batches*i64::from(recipe.amount_result)))>"Plan purchases →"</a>
            </div>
            <form method="get" class="tc-controls">
                <label>"Batches"<input type="number" min="1" max="999" name="batches" value=(batches)></label>
                <label>"Buy in"<select name="market">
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
                <button>"Recalculate"</button><a href=(format!("/item/{name}/{result}"))>"Output market ↗"</a>
            </form>
            if offers.is_none(){<p class="tc-note" role="status">"Market prices are unavailable. Only vendor costs are included."</p>}
            <dl class="tc-stats">
                <div><dt>"Output units"</dt><dd>(gil(batches*i64::from(recipe.amount_result)))</dd></div>
                <div><dt>"Materials"</dt><dd>(rows.len())</dd></div>
                <div><dt>(if missing>0{"Partial cost"}else{"Estimated cost"})</dt><dd class="tc-gil">(gil(total))</dd></div>
                <div><dt>"Unpriced materials"</dt><dd>(missing)</dd></div>
            </dl>
            <p class="tc-dim">"Uses the cheapest listed or vendor unit price. Actual stack sizes, travel, taxes and subcrafts can change your cost."</p>
            <div class="tc-scroll"><table data-list-batch="Add ingredients"><thead><tr><th>"Ingredient"</th><th>"Needed"</th><th>"Market"</th><th>"Vendor"</th><th>"Estimate"</th></tr></thead>
            <tbody>
                for (item,quantity,market,vendor,cost) in rows{
                    <tr><th data-list-item=(item) data-list-quantity=(quantity) data-list-quality=(list_quality(item,None))><a href=(format!("/item/{name}/{item}"))><img src=(icon(item)) alt="">(item_name(item))</a></th>
                    <td>(gil(quantity))</td><td class=(if market!="—"{"tc-gil"}else{""})>(market)</td><td class=(if vendor!="—"{"tc-gil"}else{""})>(vendor)</td><td class=(if cost!="—"{"tc-gil"}else{""})>(cost)</td></tr>
                }
            </tbody></table></div>
        </section>
    };
    let mut page = site.page(
        format!("{title} recipe"),
        format!("Ingredient quantities and estimated market prices for {title}."),
        content,
    );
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
    use ::topcoat::{
        context::Cx,
        view::{ViewExt, view},
    };
    let cx = &Cx::new();
    let content = view! {
        <section>
            <div class="tc-title">
                <div><small>"NPC · #"(id)</small><h1>(title)</h1></div>
                <a class="tc-button" href=(format!("/npc/{id}?full=1"))>"Classic shops"</a>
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
                <details class="tc-group">
                    <summary>(if shop.name.is_empty(){"Gil shop"}else{shop.name.as_str()})" · "(items.len())" items"</summary>
                    <div class="tc-scroll"><table>
                        <thead><tr><th>"Item"</th><th>"Vendor gil"</th><th>"Access"</th></tr></thead>
                        <tbody>
                        for row in items{
                            <tr><th data-list-item=(row.item) data-list-quality=(list_quality(row.item,None))><a href=(format!("/item/{}",row.item))><img src=(icon(row.item)) alt="" loading="lazy">(item_name(row.item))</a></th>
                            <td class=(if data.items.contains_key(&xiv_gen::ItemId(row.item)){"tc-gil"}else{""})>(data.items.get(&xiv_gen::ItemId(row.item)).map(|item|gil(item.price_mid)).unwrap_or("—".into()))</td>
                            <td>(sources::access(row.availability))</td></tr>
                        }
                        </tbody>
                    </table></div>
                </details>
            }
            for shop in exchanges {
                <details class="tc-group">
                    <summary>(if shop.name.is_empty(){"Exchange"}else{shop.name.as_str()})" · "(shop.entries().count())" offers"</summary>
                    <div class="tc-scroll"><table><thead><tr><th>"Receive"</th><th>"Cost"</th></tr></thead><tbody>
                        for trade in shop.entries(){
                            <tr><th>for (item,amount) in trade.receive {<a href=(format!("/item/{}",item.0))>(amount)" × "(item_name(item.0))</a>}</th>
                            <td>for (item,amount) in trade.cost {<div><a href=(format!("/item/{}",item.0))>(amount)" × "(item_name(item.0))</a></div>}</td></tr>
                        }
                    </tbody></table></div>
                </details>
            }
            for group in collectables {
                <details class="tc-group">
                    <summary>(group.reward.map(|item|item_name(item.0)).unwrap_or(&group.shop_name))" · "(group.items.len())" turn-ins"</summary>
                    <div class="tc-links">
                        for (item,amount) in group.items{
                            <a href=(format!("/item/{}",item.0))>(item_name(item.0)) if amount>0 {" · "(amount)}</a>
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
