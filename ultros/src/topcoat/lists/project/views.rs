use super::*;
use ::topcoat::{
    context::Cx,
    view::{Unescaped, View, ViewExt, component, view},
};
use ultros_app::craft_project::{CraftStepView, CraftTargetView};

fn action(project: &Project) -> String {
    format!("/market-beta/list/{}/project", project.id)
}

#[component]
async fn fields(cx: &Cx, p: &Project, mode: &str, op: &str) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <input type="hidden" name="viewer" value=(p.viewer)>
        travel_fields(trip:&p.trip)
        <input type="hidden" name="version" value=(&p.version)>
        <input type="hidden" name="mode" value=(mode)>
        <input type="hidden" name="action" value=(op)>
    })
}

pub(super) async fn header(
    site: &Site<'_>,
    entry: &ListWithPermission,
    p: &Project,
    market: &str,
    mode: &str,
    editable: bool,
    response: &str,
) -> Option<String> {
    let id = p.id;
    let title = if mode == "optimize" { "craft" } else { mode };
    let notice = status(response);
    let cx = &Cx::new();
    Some(view! {
        <section class="tc-project" id="tc-project" data-list=(id) data-trip=(&p.trip.suffix)>
            <div class="tc-title">
                <div><a href="/list">"← Lists"</a><h1>(&entry.list.name)</h1>
                    <span class="tc-dim">(market)" · "(access(entry))" · Account list"</span>
                </div>
                list_tools(id:id,trip:&p.trip,owner:editable && entry.permission==ListPermission::Owner,offline:false)
            </div>
            list_sections(site:site,trip:&p.trip,market:market,mode:title,targets:p.targets.len())
            if !notice.is_empty(){<p class="tc-note" role="status">(notice)</p>}
            if mode=="build" && editable && entry.permission==ListPermission::Owner{
                <details class="tc-list-settings">
                    <summary>"List name and market · "(market)</summary>
                    <form id="tc-list-settings" class="tc-controls" method="post" action=(action(p))>
                        <input type="hidden" name="viewer" value=(p.viewer)>
                        travel_fields(trip:&p.trip)
                        <input type="hidden" name="version" value=(&p.version)>
                        <input type="hidden" name="mode" value="build">
                        <input type="hidden" name="action" value="settings">
                        <label>"List name"<input name="name" maxlength="100" required="required" value=(&entry.list.name)></label>
                        <label>"Market"<select name="market" data-place="true">
                            for region in &site.state.world_helper.world_data().regions{
                                <optgroup label=(&region.name)>
                                    <option selected=(region.name==market) value=(&region.name)>(&region.name)" · Region"</option>
                                    for dc in &region.datacenters{
                                        <option selected=(dc.name==market) value=(&dc.name)>(&dc.name)" · DC"</option>
                                        for w in &dc.worlds{
                                            <option selected=(w.name==market) value=(&w.name)>(&w.name)</option>
                                        }
                                    }
                                </optgroup>
                            }
                        </select></label>
                        <button type="submit">"Update list"</button>
                    </form>
                </details>
            }
        </section>
    }.single().await.ok()?.render(cx))
}

/// The item's name where the sentence already says it, so it can be the link.
fn mention(item: Option<i32>, message: &str) -> Option<(i32, &str, &str, &str)> {
    let item = item?;
    let name = item_name(item);
    let at = message.find(name).filter(|_| !name.is_empty())?;
    let (before, rest) = message.split_at(at);
    let (name, after) = rest.split_at(name.len());
    Some((item, before, name, after))
}

pub(super) async fn activity(site: &Site<'_>, p: &Project) -> Option<String> {
    let cursor = site
        .query
        .get("before")
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0);
    let events = site
        .state
        .db
        .get_list_activity(p.id, p.viewer as i64, 41, cursor)
        .await
        .ok()?;
    Some(markup! {
        <section class="tc-project tc-log">
            <div class="tc-title"><h2>"List activity"</h2>
                if cursor.is_some(){<a href=(format!("?mode=activity{}",p.trip.suffix))>"Most recent"</a>}
            </div>
            if events.is_empty(){<p class="tc-note">"No recent changes."</p>}
            <ol>
                for entry in events.iter().take(40){
                    <li>
                        <span class="tc-initial" aria-hidden="true">(community::initial(&entry.actor_username))</span>
                        if let Some((item,before,name,after))=mention(entry.item_id,&entry.message) {
                            <span>(before)<a href=(format!("/item/{item}"))><img loading="lazy" alt="" width="22" height="22" src=(icon(item))>(name)</a>(after)</span>
                        } else {
                            <span>
                                if !entry.message.is_empty(){(&entry.message)}
                                else{(&entry.actor_username)" · "(entry.kind.replace('_'," "))}
                                if let Some(item)=entry.item_id{
                                    " · "<a href=(format!("/item/{item}"))><img loading="lazy" alt="" width="22" height="22" src=(icon(item))>(item_name(item))</a>
                                }
                            </span>
                        }
                        (moment(entry.created_at.to_utc()))
                    </li>
                }
            </ol>
            if events.len()>40{<a class="tc-view-button" href=(format!("?mode=activity&before={}{}",events[39].id,p.trip.suffix))>"Older changes →"</a>}
        </section>
    })
}

pub(super) async fn search(site: &Site<'_>, p: &Project, term: &str) -> Option<String> {
    let mut matches = Vec::new();
    if !term.is_empty() {
        let mut ids = Vec::new();
        if let Some(r) = term
            .trim_start_matches('#')
            .parse::<i32>()
            .ok()
            .and_then(|n| xiv_gen_db::data().recipes.get(&xiv_gen::RecipeId(n)))
        {
            ids.push(r.item_result);
        }
        for hit in site.state.search_service.search(term) {
            if let Some(id) = hit
                .url
                .strip_prefix("/item/")
                .and_then(|v| v.parse::<i32>().ok())
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        for id in ids {
            if let Some(recipes) = recipes_by_output().get(&ItemId(id)) {
                let mut choices = recipes.clone();
                choices.sort_by_key(|r| r.key_id.0);
                for recipe in choices {
                    let job = crate::web::agent::craft_type_info(recipe.craft_type)
                        .map_or("Craft", |(abbr, _)| abbr);
                    matches.push((id, recipe.key_id.0, job, recipe.amount_result));
                }
                if matches.len() >= 12 {
                    break;
                }
            }
        }
    }
    let cx = &Cx::new();
    Some(view! {
        <section class="tc-project" id="tc-find-recipe">
            <form class="tc-controls" method="get" action="#tc-find-recipe" role="search" aria-label="Add recipe target">
                travel_fields(trip:&p.trip)
                <label>"Add a recipe"<input name="q" type="search" value=(term) maxlength="160" placeholder="Item name or recipe #"></label>
                <button type="submit" name="mode" value="build">"Find recipes"</button>
                <button type="submit" name="mode" value="shop" formaction="#tc-find-item" class="tc-cross-search">"Find items"</button>
                if !term.is_empty(){<a href=(format!("?mode=build{}",p.trip.suffix))>"Clear search"</a>}
            </form>
            if !term.is_empty(){
                if matches.is_empty(){<p class="tc-note">"No craftable items found for “"(term)"”."</p>}
                for (item,rid,job,yield_amount) in &matches{
                    <form class="tc-controls tc-add-goal" method="post" action=(action(p))>
                        <input type="hidden" name="viewer" value=(p.viewer)>
                        travel_fields(trip:&p.trip)
                        <input type="hidden" name="version" value=(&p.version)>
                        <input type="hidden" name="mode" value="build">
                        <input type="hidden" name="action" value="add">
                        <input type="hidden" name="recipe" value=(rid)>
                        <a href=(format!("/recipe/{rid}"))><img loading="lazy" width="28" height="28" src=(icon(*item)) alt="">(item_name(*item))</a>
                        <span class="tc-dim">(job)" · #"(rid)" · Yields "(yield_amount)</span>
                        <label>"Units"<input name="count" type="number" value="1" min="1" max="9999" required="required"></label>
                        <button type="submit">"Add target"</button>
                    </form>
                }
            }
        </section>
    }.single().await.ok()?.render(cx))
}

fn label(r: &StepReadiness) -> String {
    match r {
        StepReadiness::Done => "Done".into(),
        StepReadiness::Buying => "Buy".into(),
        StepReadiness::Ready { craftable_now } => format!("Ready × {}", gil(*craftable_now)),
        StepReadiness::NeedMaterials { missing_kinds: 1 } => "Need 1 material".into(),
        StepReadiness::NeedMaterials { missing_kinds: n } => format!("Need {n} materials"),
    }
}

fn tone(r: &StepReadiness) -> &'static str {
    match r {
        StepReadiness::Ready { .. } | StepReadiness::Done => "tc-gain",
        _ => "tc-dim",
    }
}

fn visible(r: &StepReadiness, filter: &str) -> bool {
    match filter {
        "ready" => matches!(r, StepReadiness::Ready { .. }),
        "open" => !matches!(r, StepReadiness::Done),
        "buy" => matches!(r, StepReadiness::Buying),
        _ => true,
    }
}

#[component]
async fn goal(
    cx: &Cx,
    p: &Project,
    g: &CraftTargetView,
    mode: &str,
    editable: bool,
    filter: &str,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <article class="tc-goal" id=(format!("tc-goal-{}",g.recipe_id))>
            <div class="tc-identity">
                <img src=(icon(g.item_id)) width="36" height="36" loading="lazy" alt="">
                <div>
                    <a href=(format!("/recipe/{}?quantity={}",g.recipe_id,g.count))>(&g.item_name)</a>
                    <small>(g.craft_type_abbr)" · Lv. "(g.recipe_level)" · #"(g.recipe_id)</small>
                </div>
            </div>
            <div class="tc-step-meta"><span class=(tone(&g.readiness))>(label(&g.readiness))</span>
                <small>(gil(g.completed_crafts))" of "(gil(g.crafts))(if g.crafts==1{" craft"}else{" crafts"})
                    if g.yield_amount>1{" · Yields "(g.yield_amount)}
                    if g.surplus>0{" · "(gil(g.surplus))" extra"}
                </small>
                if let Some(price)=g.buy_finished_cost{<small>"Buy finished "<span class="tc-gil">(gil(price))</span></small>}
            </div>
            if editable{
                <form class="tc-controls" method="post" action=(action(p))>
                    fields(p:p,mode:mode,op:"target")
                    <input type="hidden" name="recipe" value=(g.recipe_id)>
                    <input type="hidden" name="filter" value=(filter)>
                    <label>"Target units"<input type="number" name="count" required="required" value=(g.count) min="1" max="1000000"></label>
                    <label>"Completed"<input type="number" name="complete" required="required" value=(g.completed) min="0" max="1000000"></label>
                    <button type="submit">"Save"</button>
                </form>
                <details class="tc-menu tc-remove-goal" name="row-menu">
                    <summary aria-label=(format!("More for {}",g.item_name))></summary>
                    <div>
                        <a href=(format!("/item/{}",g.item_id))>"Market prices"</a>
                        <details>
                            <summary>"Remove…"</summary>
                            <form method="post" action=(action(p))>
                                fields(p:p,mode:mode,op:"remove")
                                <input type="hidden" name="recipe" value=(g.recipe_id)>
                                <p>"This drops its progress too. Shared materials are worked out again."</p>
                                <button type="submit" class="tc-loss">"Remove target"</button>
                            </form>
                        </details>
                    </div>
                </details>
            }else{
                <span>(gil(g.completed))" / "(gil(g.count))" completed"</span>
            }
        </article>
    })
}

#[component]
async fn step(
    cx: &Cx,
    p: &Project,
    s: &CraftStepView,
    editable: bool,
    filter: &str,
) -> ::topcoat::Result<impl View> {
    let mut recipes = recipes_by_output()
        .get(&ItemId(s.item_id))
        .cloned()
        .unwrap_or_default();
    recipes.sort_by_key(|r| r.key_id.0);
    let buying = s.mode == CraftMode::Buy;
    Ok(view! {
        <article class="tc-work-step" id=(format!("tc-step-{}",s.item_id))>
            <div class="tc-step-line">
                <div class="tc-identity">
                    <img alt="" loading="lazy" src=(icon(s.item_id)) width="32" height="32">
                    <div>
                        <a href=(format!("/item/{}",s.item_id))>(&s.item_name)</a>
                        <small>"Step "(s.step_number)" · "(s.craft_type_abbr)" "(s.recipe_level)" · "(gil(s.needed))" needed"</small>
                    </div>
                </div>
                <div class="tc-step-meta">
                    <span class=(tone(&s.readiness))>(label(&s.readiness))</span>
                    <small>(gil(s.remaining))" remaining"
                        if !buying && s.yield_amount>1{" · "(gil(s.crafts))(if s.crafts==1{" craft of "}else{" crafts of "})(s.yield_amount)}
                        if !buying && s.surplus>0{" · "(gil(s.surplus))" extra"}
                    </small>
                    <small>"Buy " if let Some(price)=s.buy_cost{<span class="tc-gil">(gil(price))</span>}else{"—"}
                        " · Craft " if let Some(price)=s.craft_cost{<span class="tc-gil">(gil(price))</span>}else{"—"}</small>
                </div>
                if editable{
                    <form class="tc-controls" method="post" action=(action(p))>
                        fields(p:p,mode:"craft",op:"source")
                        <input type="hidden" name="item" value=(s.item_id)>
                        <input type="hidden" name="filter" value=(filter)>
                        <label>"Source"<select name="source">
                            <option value="0" selected=(buying)>"Buy"</option>
                            for recipe in &recipes{
                                <option value=(recipe.key_id.0) selected=(!buying && s.recipe_id==recipe.key_id.0)>
                                    "Craft · "(crate::web::agent::craft_type_info(recipe.craft_type).map_or("Recipe",|(code,_)|code))" #"(recipe.key_id.0)
                                </option>
                            }
                        </select></label>
                        <label>"On hand"<input type="number" name="stock" required="required" value=(s.on_hand) min="0" max="1000000"></label>
                        if !buying{
                            <label>"Crafts done"<input type="number" name="complete" required="required" value=(s.crafted) min="0" max=(s.crafts)></label>
                        }
                        <button type="submit">"Save"</button>
                    </form>
                }else{
                    <span>(gil(s.on_hand))" on hand · "(gil(s.crafted))" crafts done"</span>
                }
            </div>
            <details class="tc-step-materials"><summary>"Ingredients and uses"</summary>
                <div class="tc-scroll" tabindex="0" role="region" aria-label=(format!("Ingredients for {}",s.item_name))>
                    <table class="tc-compact"><thead><tr><th>"Ingredient"</th><th>"Per craft"</th><th>"Required"</th><th>"Available"</th><th>"Short"</th></tr></thead>
                        <tbody>
                            for ingredient in &s.ingredients{
                                <tr><th scope="row">
                                    <a href=(format!("/item/{}",ingredient.item_id))>(&ingredient.name)</a>
                                    if ingredient.is_crafted_step{" · "<a href=(format!("#tc-step-{}",ingredient.item_id))>"Step"</a>}
                                </th>
                                <td data-column="Per craft">(gil(ingredient.per_craft))</td><td data-column="Required">(gil(ingredient.needed_total))</td>
                                <td data-column="Available">(gil(ingredient.available))</td>
                                <td data-column="Short" class=(if ingredient.available<ingredient.needed_total{"tc-loss"}else{"tc-gain"})>(gil((ingredient.needed_total-ingredient.available).max(0)))</td></tr>
                            }
                        </tbody>
                    </table>
                </div>
                <div class="tc-controls">
                    <a href=(format!("/recipe/{}?quantity={}",s.recipe_id,s.remaining.max(1)))>"Open recipe ↗︎"</a>
                    if !s.consumers.is_empty(){
                        <span>"Used by"</span>
                        for parent in &s.consumers{
                            <a href=(if p.targets.iter().any(|t|t.key.recipe_id==parent.recipe_id){
                                format!("?mode=craft{}#tc-goal-{}",p.trip.suffix,parent.recipe_id)
                            }else{format!("?mode=craft{}#tc-step-{}",p.trip.suffix,parent.item_id)})>(gil(parent.units_used))" × "(&parent.name)</a>
                        }
                    }
                </div>
            </details>
        </article>
    })
}

#[component]
async fn proposals(
    cx: &Cx,
    p: &Project,
    recommendation: Option<&Proposal>,
    editable: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <section id="tc-proposal">
            <div class="tc-title"><h2>"Compare sourcing options"</h2><a href=(format!("?mode=craft{}",p.trip.suffix))>"Back to steps"</a></div>
            if let Some(choice)=recommendation{
                <p class="tc-dim">"Based on available stacks, shops and your current materials. Unpriced units can make a partial total look cheaper."</p>
                <div class="tc-scroll" tabindex="0" role="region" aria-label="Sourcing costs">
                    <table class="tc-compact"><thead><tr><th>"Approach"</th><th>"Spend"</th><th>"Missing units"</th></tr></thead>
                        <tbody>
                            for (title,total,missing) in [
                                ("Recommended",choice.plan.total_cost,choice.plan.total_missing),
                                ("Craft intermediates",choice.plan.craft_all_cost,choice.plan.craft_all_missing),
                                ("Buy intermediates",choice.plan.buy_all_cost,choice.plan.buy_all_missing)
                            ]{
                                <tr><th scope="row">(title)</th><td data-column="Spend" class="tc-gil">(gil(total))</td><td data-column="Missing units">(gil(missing))</td></tr>
                            }
                        </tbody>
                    </table>
                </div>
                if choice.revisions.is_empty(){<p class="tc-note">"No changes suggested."</p>}
                else{
                    <ul>
                        for (item,_,recipe) in &choice.revisions{
                            <li><a href=(format!("/item/{item}"))>(item_name(*item))</a>" · "
                                if let Some(id)=recipe{<a href=(format!("/recipe/{id}"))>"Craft recipe #"(id)</a>}
                                else{"Buy"}
                            </li>
                        }
                    </ul>
                    if editable{
                        <form class="tc-controls" method="post" action=(action(p))>
                            fields(p:p,mode:"optimize",op:"optimize")
                            <input type="hidden" name="proposal" value=(&choice.key)>
                            <button type="submit">"Apply "(choice.revisions.len())" changes"</button>
                            <a href=(format!("?mode=craft{}",p.trip.suffix))>"Keep current plan"</a>
                        </form>
                    }
                }
            }else{<p class="tc-note">"No recommendation available for this project."</p>}
        </section>
    })
}

/// What can be done next, and whether crafting is worth it at all.
async fn plate(v: &CraftProjectState, mode: &str) -> Option<Unescaped<String>> {
    let stats = &v.summary;
    let ready = v
        .steps
        .iter()
        .map(|s| &s.readiness)
        .chain(v.targets.iter().map(|t| &t.readiness))
        .filter(|r| matches!(r, StepReadiness::Ready { .. }))
        .count();
    let short = (stats.leaves_needed - stats.leaves_acquired).max(0);
    let finished = stats.targets_done == stats.targets_total;
    let worth = worth(v).filter(|_| !finished);
    // Choosing recipes is when the comparison matters. While crafting, the
    // next step does.
    let compare = worth.is_some() && mode != "craft";
    let headline = if finished {
        "Everything is crafted.".to_owned()
    } else if mode == "craft" && ready > 0 {
        format!(
            "{ready} {} be crafted now.",
            if ready == 1 {
                "recipe can"
            } else {
                "recipes can"
            }
        )
    } else if mode == "craft" && short > 0 {
        format!(
            "{} {} still to gather.",
            gil(short),
            if short == 1 { "material" } else { "materials" }
        )
    } else {
        format!(
            "{} of {} finished.",
            stats.targets_done, stats.targets_total
        )
    };
    let missing = stats.unpriced_leaves;
    Some(Unescaped::new_unchecked(markup! {
        <div class="tc-verdict tc-worth">
            <p>
                if !compare {<strong>(headline)</strong>}
                if let Some((text,saving,rest))=worth {
                    if compare {<strong>(text)<span class="tc-gil">(gil(saving))</span>(rest)</strong>}
                    else {(text)<span class="tc-gil">(gil(saving))</span>(rest)}
                }
            </p>
            if missing>0{<p class="tc-loss">(missing)(if missing==1{" material isn’t"}else{" materials aren’t"})" fully on sale, so materials will cost more than shown."</p>}
            <p class="tc-dim">"Costs are for whole stacks and the full project, before tax."</p>
        </div>
    }))
}

/// Crafting against buying the results, when the prices known settle it.
/// Missing materials only add to the cost of crafting, so buying can win on an
/// incomplete total. Crafting can't.
fn worth(v: &CraftProjectState) -> Option<(&'static str, i64, &'static str)> {
    if v.targets.iter().any(|t| t.buy_finished_cost.is_none()) {
        return None;
    }
    let materials = v.summary.materials_cost?;
    let finished = v.summary.buy_finished_cost?;
    let partial = v.summary.unpriced_leaves > 0;
    match finished - materials {
        n if n < 0 && partial => Some(("Buying these finished saves at least ", -n, "")),
        n if n < 0 => Some(("Buying these finished saves ", -n, "")),
        n if n > 0 && !partial => Some(("Crafting saves ", n, " over buying them finished.")),
        _ => None,
    }
}

pub(super) async fn body(
    p: &Project,
    v: &CraftProjectState,
    suggestion: Option<&Proposal>,
    editable: bool,
    mode: &str,
    filter: &str,
) -> Option<String> {
    let stats = &v.summary;
    let options = &v.options;
    let mut count = 0;
    if mode == "craft" {
        count = v
            .steps
            .iter()
            .filter(|s| visible(&s.readiness, filter))
            .count();
    }
    let plate = plate(v, mode).await?;
    let cx = &Cx::new();
    Some(view!{
        <section class="tc-project" id="tc-project-body">
            if let Some(error)=&v.error{<p class="tc-note" role="alert">(error)" · "<a href=(format!("?full=1{}",p.trip.suffix))>"Review project in the full editor"</a></p>}
            if !v.has_targets{
                <p class="tc-note">"No crafting targets yet. "
                    if editable && mode!="build"{<a href=(format!("?mode=build{}#tc-find-recipe",p.trip.suffix))>"Find recipes"</a>}
                    else if editable {"Add a recipe to put its ingredients in Shop and track your steps in Craft."}
                </p>
            }else{
                (plate)
                <dl class="tc-stats">
                    <div><dt>"Finished items"</dt><dd>(stats.targets_done)" of "(stats.targets_total)</dd></div>
                    <div><dt>"Steps done"</dt><dd>(stats.steps_done)" of "(stats.steps_total)</dd></div>
                    <div><dt>"Materials acquired"</dt><dd>(gil(stats.leaves_acquired))" of "(gil(stats.leaves_needed))</dd></div>
                    <div><dt>(if stats.unpriced_leaves>0{"Materials, so far"}else{"Materials"})</dt>
                        if let Some(cost)=stats.materials_cost{<dd class="tc-gil">(gil(cost))</dd>}else{<dd>"—"</dd>}
                    </div>
                    <div><dt>"Bought finished"</dt>
                        if let Some(cost)=stats.buy_finished_cost{<dd class="tc-gil">(gil(cost))</dd>}else{<dd>"—"</dd>}
                    </div>
                </dl>
            }
            if v.has_targets && mode=="optimize"{
                proposals(p:p,recommendation:suggestion,editable:editable)
            }
            if v.has_targets && mode=="craft"{
                <div class="tc-title"><h2>"Crafting order · "(count)</h2>
                    <div class="tc-controls">
                        <a class="tc-view-button" href=(format!("?mode=optimize{}",p.trip.suffix))>"Compare craft vs. buy"</a>
                        <a href=(format!("?mode=shop{}",p.trip.suffix))>"Shop for materials →"</a>
                    </div>
                </div>
                <nav class="tc-tabs" aria-label="Filter crafting steps">
                    for (key,name) in [("","All"),("open","Unfinished"),("ready","Ready now"),("buy","Buying")]{
                        <a aria-current=((filter==key).to_string()) href=(format!("?mode=craft&filter={key}{}#tc-project-body",p.trip.suffix))>(name)</a>
                    }
                </nav>
                if count==0{<p class="tc-dim">"No intermediate steps in this view."</p>}
                else{<div class="tc-work-rows">
                    for item in &v.steps{
                        if visible(&item.readiness,filter){step(p:p,s:item,editable:editable,filter:filter)}
                    }
                </div>}
            }
            if v.has_targets && mode!="optimize"{
                <div class="tc-title"><h2>"Finished items"</h2>
                    if mode=="build"{
                        <div class="tc-controls">
                            <a class="tc-view-button" href=(format!("?mode=craft{}",p.trip.suffix))>"Crafting order"</a>
                            <a href=(format!("?mode=optimize{}",p.trip.suffix))>"Compare craft vs. buy"</a>
                        </div>
                    }
                </div>
                <div class="tc-work-rows">
                    for target in &v.targets{
                        goal(p:p,g:target,mode:mode,editable:editable,filter:filter)
                    }
                </div>
            }
            if mode=="build" && editable{
                <form id="tc-project-options" class="tc-controls" action=(action(p)) method="post">
                    fields(p:p,mode:"build",op:"options")
                    <h2>"Estimates"</h2>
                    <label>"Crystals"<select name="crystals">
                        <option value="include" selected=(!options.exclude_crystals)>"Include"</option>
                        <option value="exclude" selected=(options.exclude_crystals)>"Exclude"</option>
                    </select></label>
                    <label>"NPC shops"<select name="vendors">
                        <option value="include" selected=(options.include_vendors)>"Include"</option>
                        <option value="exclude" selected=(!options.include_vendors)>"Exclude"</option>
                    </select></label>
                    <button type="submit" class="tc-secondary">"Save"</button>
                </form>
            }
        </section>
    }.single().await.ok()?.render(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(materials: i64, finished: Option<i64>, unpriced: usize) -> CraftProjectState {
        let target = CraftTargetView {
            buy_finished_cost: finished,
            ..oak()
        };
        let mut v = CraftProjectState {
            has_targets: true,
            targets: vec![target],
            ..Default::default()
        };
        v.summary.materials_cost = Some(materials);
        v.summary.buy_finished_cost = finished;
        v.summary.unpriced_leaves = unpriced;
        v
    }

    fn oak() -> CraftTargetView {
        CraftTargetView {
            recipe_id: 1,
            item_id: 2,
            item_name: "Oak Lumber".into(),
            craft_type_abbr: "CRP",
            recipe_level: 32,
            count: 4,
            completed: 0,
            crafts: 4,
            yield_amount: 1,
            surplus: 0,
            completed_crafts: 0,
            readiness: StepReadiness::Ready { craftable_now: 4 },
            buy_finished_cost: None,
        }
    }

    #[test]
    fn unknown_prices_never_make_crafting_look_cheaper() {
        assert_eq!(worth(&project(700, Some(1_000), 0)).unwrap().1, 300);
        assert!(worth(&project(700, Some(1_000), 2)).is_none());
        let (text, saved, _) = worth(&project(1_500, Some(1_000), 2)).unwrap();
        assert!(text.contains("at least"));
        assert_eq!(saved, 500);
        assert!(worth(&project(700, None, 0)).is_none());
    }
}
