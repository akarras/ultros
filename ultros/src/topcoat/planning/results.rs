use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use planner::{Purchase, ShoppingPlan};

fn hops(route: &ShoppingPlan) -> String {
    match (route.travel.dc_hops, route.travel.world_hops) {
        (0, 0) if route.worlds.is_empty() => "Home world".into(),
        (0, 0) => "Purchased stops".into(),
        (0, 1) => "1 world hop".into(),
        (0, n) => format!("{n} world hops"),
        (d, w) => format!("{d} DC · {w} world hops"),
    }
}

fn vendor_cost(p: &Purchase) -> i64 {
    p.cost - p.offers.iter().map(|o| o.quantity * o.price).sum::<i64>()
}

fn source_link(plan: &Plan, source: &str) -> String {
    plan.link(
        &[
            ("output-source", source),
            ("route", ""),
            ("visits", ""),
            ("purchases", ""),
        ],
        "tc-plan-results",
    )
}

fn unavailable_link(plan: &Plan, item: i32, world: i32) -> String {
    let mut pairs = links::pair_set(Some(plan.query.get("unavailable").into()));
    if !pairs.remove(&(item, world)) {
        pairs.insert((item, world));
    }
    let list = links::write_pair_set(&pairs).unwrap_or_default();
    plan.link(
        &[("unavailable", &list), ("route", ""), ("visits", "")],
        "tc-stops",
    )
}

fn route_name(route: &ShoppingPlan, state: &WebState) -> String {
    route
        .worlds
        .iter()
        .map(|&id| world_name_by_id(&state.world_helper, id))
        .collect::<Vec<_>>()
        .join(" · ")
}

#[component]
async fn routes(
    cx: &Cx,
    plan: &Plan,
    state: &WebState,
    output: &work::Output,
    selected: &ShoppingPlan,
) -> ::topcoat::Result<impl View> {
    let crafting = output.craft_comparison.as_ref();
    let buying = output.finished.as_ref();
    let savings = crafting
        .filter(|p| p.missing == 0)
        .zip(buying.filter(|p| p.missing() == 0))
        .map(|(a, b)| b.cost - a.cost);
    Ok(view! {
        <section id="tc-trip" aria-label="Shopping options">
            <div class="tc-title">
                <h2>"Shopping in "(&plan.scope)</h2>
                <nav class="tc-controls" aria-label="Planner sections">
                    <a href="#tc-plan-materials">"Materials"</a>
                    <a href="#tc-stops">"Itinerary"</a>
                    <button type="button" class="tc-secondary" data-plan-copy="true" hidden="hidden">"Copy steps"</button>
                </nav>
            </div>
            if selected.missing>0{
                <p role="status" class="tc-note tc-loss">"Short by "(gil(selected.missing))" units. Totals cover available purchases only."</p>
            }
            <dl class="tc-stats">
                <div><dt>(if selected.missing>0 {"Partial spend"}else{"Planned spend"})</dt><dd class="tc-gil">(gil(selected.cost))</dd></div>
                <div><dt>"Travel allowance"</dt><dd class="tc-gil">(gil(selected.effective.saturating_sub(selected.cost)))</dd></div>
                <div><dt>"Other worlds"</dt><dd>(selected.worlds.len())</dd></div>
                <div><dt>"Requested"</dt><dd>(gil(plan.quantity))" × "(quality(plan.output_hq))</dd></div>
            </dl>
            if output.cards.plans.len()>1 || !plan.query.get("route").is_empty(){
                <nav class="tc-route-choices" aria-label="Choose a shopping route">
                    for (index,route) in output.cards.plans.iter().enumerate(){
                        <a aria-current=((output.selected_index==Some(index)).to_string())
                            href=(plan.link(&[("route",&links::write_route(&route.worlds)),("visits","")],"tc-trip"))>
                            <span>(hops(route))</span>
                            <strong class="tc-gil">(gil(route.cost))</strong>
                            if !route.worlds.is_empty(){<small>(route_name(route,state))</small>}
                            if route.missing>0{<small class="tc-loss">"Missing "(gil(route.missing))</small>}
                            else if output.cards.best_value==Some(index){<small class="tc-gain">"Best with travel"</small>}
                            else if output.cards.cheapest==Some(index){<small class="tc-gain">"Lowest spend"</small>}
                            else if output.cards.pinned==Some(index){<small>"Pinned route"</small>}
                        </a>
                    }
                </nav>
                if !plan.query.get("route").is_empty() || !plan.query.get("visits").is_empty(){
                    <a href=(plan.link(&[("route",""),("visits","")],"tc-trip"))>"Choose automatically"</a>
                }
            }
            <div class="tc-plan-comparison">
                <a aria-current=((!plan.buy).to_string()) href=(source_link(plan,"craft"))>"Craft materials"
                    if let Some(p)=crafting{
                        <strong class="tc-gil">(gil(p.cost))</strong>
                        if p.missing>0{<small>"Short "(gil(p.missing))</small>}
                    }
                </a>
                <a aria-current=(plan.buy.to_string()) href=(source_link(plan,"buy"))>"Buy finished"
                    if let Some(p)=buying{
                        <strong class="tc-gil">(gil(p.cost))</strong>
                        if p.missing()>0{<small>"Short "(gil(p.missing()))</small>}
                    }
                </a>
                if let Some(amount)=savings{
                    if amount!=0{
                        <p>(if amount>0{"Crafting saves "}else{"Buying saves "})<strong class="tc-gil tc-gain">(gil(amount.abs()))</strong>" on this route."</p>
                    }else{<p>"Same spend on this route."</p>}
                }else{<p class="tc-dim">"A complete comparison needs enough stock on both sides."</p>}
            </div>
            if selected.approximate{<p class="tc-note">"Large order. The stack combination is an estimate."</p>}
            <p class="tc-dim">"Whole stacks included. Prices exclude taxes and teleport fees. Leftovers have no assumed resale value."</p>
        </section>
    })
}

struct Line<'a> {
    m: &'a Material,
    qty: i64,
    options: Vec<&'static xiv_gen::Recipe>,
    bought: Option<&'a Purchase>,
    explicit: Option<i64>,
    hq: &'static str,
}
fn material_rows<'a>(
    plan: &Plan,
    items: &'a [Material],
    selected: &'a ShoppingPlan,
) -> Vec<Line<'a>> {
    let manual = links::pairs(Some(plan.query.get("owned").into()));
    items
        .iter()
        .filter(|m| m.item != plan.root.output || plan.buy)
        .map(|m| {
            let bought = selected.purchases.get(&m.item);
            let mut options = if plan.buy {
                Vec::new()
            } else {
                recipes_by_output()
                    .get(&ItemId(m.item))
                    .cloned()
                    .unwrap_or_default()
            };
            options.sort_by_key(|r| r.key_id.0);
            Line {
                m,
                bought,
                options,
                qty: if m.recipe.is_none() { m.remaining() } else { 0 },
                explicit: manual.get(&m.item).copied(),
                hq: list_quality(m.item, plan.quality(m.item)),
            }
        })
        .collect()
}

#[component]
async fn materials(
    cx: &Cx,
    plan: &Plan,
    items: &[Material],
    selected: &ShoppingPlan,
) -> ::topcoat::Result<impl View> {
    let lines = material_rows(plan, items, selected);
    let manual = lines.iter().any(|line| line.explicit.is_some());
    let query = plan.query.url(&[("save", ""), ("project", "")]);
    let choices = links::pairs(Some(plan.query.get("craft").into()));
    Ok(view! {
        <section id="tc-plan-materials">
            <div class="tc-title">
                <h2>(if plan.buy{"Finished item"}else{"Materials"})</h2>
                if !choices.is_empty(){<a href=(plan.link(&[("craft","")],"tc-plan-materials"))>"Buy all intermediates"</a>}
            </div>
            if lines.is_empty(){<p class="tc-note">"No purchases required with these options."</p>}
            else{
                <form method="post" action=(format!("/market-beta/recipe/{}/adjust{query}",plan.root.id))>
                    <div class="tc-scroll" role="region" aria-label="Materials and costs" tabindex="0">
                        <table data-list-batch=(if plan.buy{"Add finished item"}else{"Add missing materials"}) id="tc-plan-table">
                            <thead><tr>
                                <th>"Item"</th><th>"Needed"</th><th>"Owned"</th><th>"Source"</th><th>"Buy"</th><th>"Extra"</th><th>"Spend"</th>
                            </tr></thead>
                            <tbody>
                                for row in &lines{
                                    <tr data-material=(row.m.item)>
                                        if row.qty>0{
                                            <th data-list-item=(row.m.item) data-list-quantity=(row.qty) data-list-quality=(row.hq)>
                                                <a href=(format!("/item/{}/{}",plan.scope,row.m.item))><img width="25" height="25" loading="lazy" src=(icon(row.m.item)) alt="">(item_name(row.m.item))</a>
                                            </th>
                                        }else{
                                            <th><a href=(format!("/item/{}/{}",plan.scope,row.m.item))><img width="25" height="25" loading="lazy" src=(icon(row.m.item)) alt="">(item_name(row.m.item))</a></th>
                                        }
                                        <td>(gil(row.m.needed))</td>
                                        <td>
                                            if plan.buy{"—"}else{
                                                <input aria-label=(format!("Allocated {} in this shared plan",item_name(row.m.item)))
                                                    type="number" min="0" max="1000000000" name=(format!("qty_{}",row.m.item))
                                                    value=(row.explicit.map(|n|n.to_string()).unwrap_or_default()) placeholder=(gil(row.m.owned))>
                                            }
                                        </td>
                                        <td>
                                            if !row.options.is_empty(){
                                                <select name=(format!("make_{}",row.m.item)) aria-label=(format!("How to obtain {}",item_name(row.m.item)))>
                                                    <option value="0" selected=(row.m.recipe.is_none())>"Buy"</option>
                                                    for recipe in &row.options{
                                                        <option value=(recipe.key_id.0) selected=(row.m.recipe==Some(recipe.key_id.0))>
                                                            "Craft · "(crate::web::agent::craft_type_info(recipe.craft_type).map_or("Recipe",|(_,name)|name))" #"(recipe.key_id.0)
                                                        </option>
                                                    }
                                                </select>
                                            }else if row.m.remaining()==0{"Owned"}
                                            else if row.bought.is_some_and(|p|p.vendor_quantity>0){
                                                (if row.bought.is_some_and(|p|!p.offers.is_empty()) {"Shop + market"}else{"NPC shop"})
                                            }else{"Market"}
                                        </td>
                                        if row.m.recipe.is_some(){
                                            <td>(gil(row.m.crafts))" crafts"</td><td>(gil(row.m.surplus))</td><td>"—"</td>
                                        }else if let Some(p)=row.bought{
                                            <td>(gil(p.quantity)) if p.missing()>0{<small class="tc-loss">"Short "(gil(p.missing()))</small>}</td>
                                            <td>(gil((p.quantity-row.qty).max(0)))</td>
                                            <td class="tc-gil">(gil(p.cost))</td>
                                        }else{<td>"—"</td><td>"—"</td><td>"—"</td>}
                                    </tr>
                                }
                            </tbody>
                        </table>
                    </div>
                    if !plan.buy{
                        <div class="tc-controls">
                            <button type="submit">"Update materials"</button>
                            if manual{<a href=(plan.link(&[("owned","")],"tc-plan-materials"))>"Clear allocations"</a>}
                            <span class="tc-dim">"Quantities entered here are included in shared links and replace saved stock for those materials. Clear a field to use saved stock again."</span>
                        </div>
                    }
                </form>
            }
        </section>
    })
}

#[component]
async fn itinerary(
    cx: &Cx,
    plan: &Plan,
    items: &[Material],
    selected: &ShoppingPlan,
    state: &WebState,
    high_quality: &BTreeSet<(i32, i64)>,
) -> ::topcoat::Result<impl View> {
    let mut stops = planner::itinerary(selected).into_iter().collect::<Vec<_>>();
    stops.sort_by_key(|(world, _)| (*world != plan.home, *world));
    let unavailable = links::pair_set(Some(plan.query.get("unavailable").into()));
    let vendor = selected
        .purchases
        .iter()
        .filter(|(_, p)| p.vendor_quantity > 0)
        .collect::<Vec<_>>();
    let name = |id| world_name_by_id(&state.world_helper, id);
    let crafts = items
        .iter()
        .rev()
        .filter(|m| m.recipe.is_some() && m.crafts > 0)
        .collect::<Vec<_>>();
    Ok(view! {
        <section id="tc-stops">
            <div class="tc-title">
                <h2>"Shopping itinerary"</h2>
                if !stops.is_empty() || flag(&plan.query,"purchases",false) {
                    <div class="tc-controls">
                        <button id="tc-refresh-stops" type="button" hidden="hidden">"Replan remaining stops"</button>
                        <button id="tc-unlock" type="button" hidden="hidden">"Clear purchases"</button>
                    </div>
                }
            </div>
            <p class="tc-dim" id="tc-purchase-message" role="status"></p>
            <p id="tc-paid-balance" hidden="hidden" data-total=(selected.cost)></p>
            if !unavailable.is_empty(){
                <div class="tc-controls">
                    <span>"Excluded stops"</span>
                    for (item,world) in unavailable{
                        <a href=(unavailable_link(plan,item,world))>"Restore "(item_name(item))" · "(name(world))</a>
                    }
                </div>
            }
            for (world,offers) in &stops{
                <div class="tc-stop">
                    <div class="tc-title">
                        <h3>(name(*world)) if *world==plan.home{" · Home"}</h3>
                        <strong class="tc-gil">(gil(offers.iter().map(|(_,o)|o.price*o.quantity).sum::<i64>()))</strong>
                    </div>
                    <ul>
                        for (item,o) in offers{
                            <li data-stop=(*world) data-item=(*item) data-quantity=(o.quantity) data-price=(o.price) data-listing=(o.id) data-hq=(high_quality.contains(&(*item,o.id)).to_string())>
                                <input type="checkbox" hidden="hidden" aria-label=(format!("Bought {} × {}{} at {} gil on {}",o.quantity,item_name(*item),if high_quality.contains(&(*item,o.id)){" HQ"}else{""},o.price,name(*world)))>
                                <a href=(format!("/item/{}/{}",name(*world),item))>(item_name(*item)) if high_quality.contains(&(*item,o.id)){" HQ"}</a>
                                <span>(gil(o.quantity))" × "<span class="tc-gil">(gil(o.price))</span></span>
                                <strong class="tc-gil">(gil(o.price*o.quantity))</strong>
                                <a class="tc-omit-stop" aria-label=(format!("Exclude {} on {}",item_name(*item),name(*world)))
                                    href=(unavailable_link(plan,*item,*world))>"Unavailable"</a>
                            </li>
                        }
                    </ul>
                </div>
            }
            if !vendor.is_empty(){
                <div class="tc-stop">
                    <div class="tc-title">
                        <h3>"NPC shops"</h3>
                        <strong class="tc-gil">(gil(vendor.iter().map(|(_,p)|vendor_cost(p)).sum::<i64>()))</strong>
                    </div>
                    <ul>
                        for (item,p) in vendor{
                            <li>
                                <a href=(format!("/item/{}/{}?view=sources#vendor-sources",plan.world,item))>(item_name(*item))</a>
                                <span>(gil(p.vendor_quantity))" × "<span class="tc-gil">(gil(vendor_cost(p)/p.vendor_quantity))</span></span>
                                <strong class="tc-gil">(gil(vendor_cost(p)))</strong>
                            </li>
                        }
                    </ul>
                </div>
            }else if stops.is_empty() && selected.missing==0{
                <p>"No shopping stops needed."</p>
            }
            if selected.missing>0{
                <div class="tc-stop">
                    <h3>"Still needed"</h3>
                    <ul>
                        for (item,p) in selected.purchases.iter().filter(|(_,p)|p.missing()>0) {
                            <li><a href=(format!("/item/{}/{item}",plan.scope))>(item_name(*item))</a><span class="tc-loss">(gil(p.missing()))" missing"</span></li>
                        }
                    </ul>
                </div>
            }
            if !crafts.is_empty(){
                <h3>"Craft in this order"</h3>
                <ol class="tc-craft-order">
                    for m in crafts{
                        <li>
                            <a href=(format!("/recipe/{}?quantity={}&world={}",m.recipe.unwrap_or_default(),m.remaining().max(1),plan.world))>(item_name(m.item))</a>
                            " · "(gil(m.crafts))(if m.crafts==1{" craft"}else{" crafts"})
                            if m.surplus>0{" · "(gil(m.surplus))" left over"}
                        </li>
                    }
                </ol>
            }
        </section>
    })
}

pub(super) async fn render(
    plan: &Plan,
    items: &[Material],
    output: &work::Output,
    state: &WebState,
    high_quality: &BTreeSet<(i32, i64)>,
) -> Option<String> {
    let selected = output.cards.plans.get(output.selected_index?)?;
    let cx = &Cx::new();
    Some(
        view! {
            <div id="tc-plan-results">
                routes(plan:plan,state:state,output:output,selected:selected)
                materials(plan:plan,items:items,selected:selected)
                itinerary(plan:plan,items:items,selected:selected,state:state,high_quality:high_quality)
            </div>
        }
        .single()
        .await
        .ok()?
        .render(cx),
    )
}
