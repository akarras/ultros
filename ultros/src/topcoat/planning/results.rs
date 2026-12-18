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

fn source_link(plan: &Plan, source: &str, selected: &ShoppingPlan) -> String {
    if (source == "buy") == plan.buy {
        return "#tc-plan-materials".into();
    }
    // The comparison is priced at the selected stops. Carry them into the
    // other source so a click can't silently switch to a different trip.
    plan.link(
        &[
            ("output-source", source),
            ("route", &links::write_route(&selected.worlds)),
            ("visits", ""),
            ("purchases", ""),
        ],
        "tc-plan-results",
    )
}

fn item_link(scope: &str, item: i32, hq: Option<bool>) -> String {
    let filter = match hq {
        Some(true) => "?quality=hq",
        Some(false) => "?quality=nq",
        None => "",
    };
    format!("/item/{scope}/{item}{filter}#listings")
}

fn step_link(plan: &Plan, step: &Material) -> String {
    let Some(id) = step.recipe.filter(|id| *id != plan.root.id) else {
        return "#tc-plan".into();
    };
    let query = plan.query.url(&[
        (
            "quantity",
            &step.remaining().clamp(1, MAX_UNITS).to_string(),
        ),
        (
            "output-hq",
            if plan.quality(step.item) == Some(true) {
                "true"
            } else {
                "false"
            },
        ),
        ("purchases", ""),
        ("project", ""),
        ("save", ""),
    ]);
    format!("/recipe/{id}{query}")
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
    let crafting = output
        .craft_comparison
        .as_ref()
        .map(|p| (p.cost, p.missing));
    // The alternative is priced with today's listings. When buying finished
    // items the selected spend also includes any stacks already paid for.
    let buying = if plan.buy {
        Some((selected.cost, selected.missing))
    } else {
        output.finished.as_ref().map(|p| (p.cost, p.missing()))
    };
    let savings = match (crafting, buying) {
        (Some((make, 0)), Some((buy, 0))) => Some(buy - make),
        _ => None,
    };
    let plans = &output.cards.plans;
    Ok(view! {
        <section id="tc-trip" aria-label="Shopping options">
            <div class="tc-title">
                <h2>"Shopping in "(&plan.scope)" · "(gil(plan.quantity))" × "(quality(plan.output_hq))</h2>
                <nav class="tc-controls" aria-label="Planner sections">
                    <a href="#tc-plan-materials">(if plan.buy{"Finished item"}else{"Materials"})</a>
                    <a href="#tc-stops">"Itinerary"</a>
                    <button type="button" class="tc-secondary" data-plan-copy="true" hidden="hidden">"Copy steps"</button>
                </nav>
            </div>
            <output class="tc-steps-feedback"></output>
            <div class="tc-plan-comparison">
                for (key,label,price) in [("craft","Craft item",crafting),("buy","Buy finished",buying)]{
                    <a aria-current=(((key=="buy")==plan.buy).to_string()) href=(source_link(plan,key,selected))>
                        (label)
                        if let Some((cost,missing))=price{
                            if missing==0 || cost>0{<strong class="tc-gil">(gil(cost))</strong>}
                            if missing>0{<small class="tc-loss">"Short "(gil(missing))" units"</small>}
                        }else{<small class="tc-loss">"No price"</small>}
                    </a>
                }
                if let Some(amount)=savings{
                    if amount!=0{
                        <p>(if amount>0{"Crafting saves "}else{"Buying saves "})<strong class="tc-gil tc-gain">(gil(amount.abs()))</strong>" at these stops."</p>
                    }else{<p>"Same spend at these stops."</p>}
                }else{<p class="tc-dim">"A complete comparison needs enough stock on both sides."</p>}
            </div>
            if selected.missing>0{
                <p role="status" class="tc-note tc-loss">"Short by "(gil(selected.missing))" units. Totals cover available purchases only. "<a href="#tc-shortfall">"See missing items"</a></p>
            }
            <dl class="tc-stats">
                <div><dt>(if selected.missing>0 {"Partial spend"}else{"Planned spend"})</dt><dd class="tc-gil">(gil(selected.cost))</dd></div>
                <div><dt>"Per requested unit"</dt>
                    if selected.missing==0{<dd class="tc-gil">(gil(per_unit(selected.cost,plan.quantity)))</dd>}else{<dd>"—"</dd>}
                </div>
                <div><dt>"Other worlds"</dt><dd>(selected.worlds.len())</dd></div>
                <div><dt>"Travel weight"</dt><dd class="tc-gil">(gil(selected.effective.saturating_sub(selected.cost)))</dd></div>
            </dl>
            if plans.len()>1 || !plan.query.get("route").is_empty() || !plan.query.get("visits").is_empty(){
                <div class="tc-title">
                    <h3>"Choose a route"</h3>
                    if !plan.query.get("route").is_empty() || !plan.query.get("visits").is_empty(){
                        <a href=(plan.link(&[("route",""),("visits","")],"tc-trip"))>"Choose automatically"</a>
                    }
                </div>
                <nav class="tc-route-choices" aria-label="Choose a shopping route">
                    for (index,route) in plans.iter().enumerate(){
                        <a aria-current=((output.selected_index==Some(index)).to_string())
                            href=(plan.link(&[("route",&links::write_route(&route.worlds)),("visits","")],"tc-trip"))>
                            <span>(hops(route))</span>
                            <strong class="tc-gil">(gil(route.cost))</strong>
                            <small>(if route.worlds.is_empty(){plan.world.clone()}else{route_name(route,state)})</small>
                            if route.missing>0{<small class="tc-loss">"Missing "(gil(route.missing))</small>}
                            else if output.cards.best_value==Some(index){<small class="tc-gain">"Best with travel"</small>}
                            else if output.cards.cheapest==Some(index){<small class="tc-gain">"Lowest spend"</small>}
                            else if output.cards.pinned==Some(index){<small>"Pinned route"</small>}
                            if let Some(line)=planner::marginal_saving_line(plans,index){
                                if let planner::SavingLine::Saved(amount)=line{
                                    <small>"Save "<span class="tc-gil">(gil(amount))</span>" vs previous"</small>
                                }else if let planner::SavingLine::Dearer(amount)=line{
                                    <small><span class="tc-gil">(gil(amount))</span>" more than previous"</small>
                                }
                            }
                        </a>
                    }
                </nav>
            }
            if selected.approximate{<p class="tc-note">"Large order. The stack combination is an estimate."</p>}
            <p class="tc-dim">"Whole stacks included. Unit cost rounds up. Travel weight ranks routes. Prices exclude taxes, teleport fees and the resale value of leftovers."</p>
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
    market: String,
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
                market: item_link(&plan.scope, m.item, plan.quality(m.item)),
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
                if !plan.buy && !choices.is_empty(){<a href=(plan.link(&[("craft","")],"tc-plan-materials"))>"Buy all intermediates"</a>}
            </div>
            if lines.is_empty(){<p class="tc-note">"No purchases required with these options."</p>}
            else{
                <form method="post" action=(format!("/market-beta/recipe/{}/adjust{query}",plan.root.id))>
                    <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">(if plan.buy{"Add finished item"}else{"Add missing materials"})</button>
                    <div class="tc-scroll" role="region" aria-label="Materials and costs" tabindex="0">
                        <table data-list-batch="true" id="tc-plan-table" role="table">
                            <thead role="rowgroup"><tr role="row">
                                for label in ["Item","Needed","Owned","Source","Buy / craft","Extra","Spend"]{<th role="columnheader" scope="col">(label)</th>}
                            </tr></thead>
                            <tbody role="rowgroup">
                                for row in &lines{
                                    <tr data-material=(row.m.item) role="row">
                                        if row.qty>0{
                                            <th role="rowheader" scope="row" data-list-item=(row.m.item) data-list-quantity=(row.qty) data-list-quality=(row.hq)>
                                                <div class="tc-list-choice"><a href=(&row.market)><img width="25" height="25" loading="lazy" src=(icon(row.m.item)) alt="">(item_name(row.m.item))</a><button (crate::topcoat::add_action(cx,row.m.item))></button></div>
                                            </th>
                                        }else{
                                            <th role="rowheader" scope="row"><a href=(&row.market)><img width="25" height="25" loading="lazy" src=(icon(row.m.item)) alt="">(item_name(row.m.item))</a></th>
                                        }
                                        <td role="cell" data-label="Needed">(gil(row.m.needed))</td>
                                        <td role="cell" data-label="Owned">
                                            if plan.buy{"—"}else{
                                                <input aria-label=(format!("Owned {} in this shared plan",item_name(row.m.item)))
                                                    type="number" min="0" max="1000000000" name=(format!("qty_{}",row.m.item))
                                                    value=(row.explicit.map(|n|n.to_string()).unwrap_or_default()) placeholder=(gil(row.m.owned))>
                                            }
                                        </td>
                                        <td role="cell" data-label="Source">
                                            if !row.options.is_empty(){
                                                <select name=(format!("make_{}",row.m.item)) aria-label=(format!("Source for {}",item_name(row.m.item)))>
                                                    <option value="0" selected=(row.m.recipe.is_none())>"Buy"
                                                        if let Some(p)=row.bought{
                                                            (if p.vendor_quantity==0{" · Market"}else if p.offers.is_empty(){" · NPC shop"}else{" · Shop + market"})
                                                        }
                                                    </option>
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
                                            <td role="cell" data-label="Crafts">(gil(row.m.crafts))<span class="tc-plan-suffix">(if row.m.crafts==1{" craft"}else{" crafts"})</span></td>
                                            <td role="cell" data-label="Extra">(gil(row.m.surplus))</td><td role="cell" data-label="Spend">"—"</td>
                                        }else if let Some(p)=row.bought{
                                            <td role="cell" data-label="Buy">(gil(p.quantity)) if p.missing()>0{<small class="tc-loss">"Short "(gil(p.missing()))</small>}</td>
                                            <td role="cell" data-label="Extra">(gil((p.quantity-row.qty).max(0)))</td>
                                            <td role="cell" data-label="Spend"><span class="tc-price tc-gil">(gil(p.cost))</span></td>
                                        }else{
                                            <td role="cell" data-label="Buy">"—"</td><td role="cell" data-label="Extra">"—"</td><td role="cell" data-label="Spend">"—"</td>
                                        }
                                    </tr>
                                }
                            </tbody>
                        </table>
                    </div>
                    if !plan.buy{
                        <div class="tc-controls tc-material-controls">
                            <button type="submit">"Update materials"</button>
                            if manual{<a href=(plan.link(&[("owned","")],"tc-plan-materials"))>"Clear allocations"</a>}
                            <span class="tc-dim">"Owned amounts entered here are shared in plan links. Clear a field to use your private stock instead."</span>
                        </div>
                        plan_draft(action:"Update materials")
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
            <p id="tc-paid-balance" hidden="hidden" data-total=(selected.cost)>
                "Paid "<strong class="tc-gil"></strong>" · Still to spend "<strong class="tc-gil"></strong>
            </p>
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
                                <a href=(item_link(&name(*world),*item,Some(high_quality.contains(&(*item,o.id)))))>(item_name(*item)) if high_quality.contains(&(*item,o.id)){" HQ"}</a>
                                <span>(gil(o.quantity))" × "<span class="tc-gil">(gil(o.price))</span></span>
                                <strong class="tc-gil">(gil(o.price*o.quantity))</strong>
                                <a class="tc-omit-stop" aria-label=(format!("Unavailable · Exclude {} on {}",item_name(*item),name(*world)))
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
                                <a href=(format!("/item/{}/{}?view=sources#tc-vendors",plan.scope,item))>(item_name(*item))" · Vendors"</a>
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
                <div class="tc-stop" id="tc-shortfall">
                    <h3>"Still needed"</h3>
                    <ul>
                        for (item,p) in selected.purchases.iter().filter(|(_,p)|p.missing()>0) {
                            <li><a href=(item_link(&plan.scope,*item,plan.quality(*item)))>(item_name(*item))</a><span class="tc-loss">(gil(p.missing()))" missing"</span></li>
                        }
                    </ul>
                </div>
            }
            if !crafts.is_empty(){
                <h3>"Craft in this order"</h3>
                <ol class="tc-craft-order">
                    for m in crafts{
                        <li>
                            <a href=(step_link(plan,m))>(item_name(m.item))</a>
                            " · "(gil(m.crafts))(if m.crafts==1{" craft"}else{" crafts"})
                            if m.surplus>0{" · "(gil(m.surplus))" left over"}
                            if m.remaining()>MAX_UNITS{" · plan up to "(gil(MAX_UNITS))" units at a time"}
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
