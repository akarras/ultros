use super::*;
use ::topcoat::{
    context::Cx,
    view::{Unescaped, View, ViewExt, component, view},
};
use chrono::{DateTime, Utc};
use ultros_app::craft_project::{CraftStepView, CraftTargetView};
use ultros_app::i18n::{Locale, td_string};

fn moment_in(locale: Locale, at: DateTime<Utc>) -> Unescaped<String> {
    if locale == Locale::en {
        return moment(at);
    }
    let iso = at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let label = i18n::format_date_short(locale, at);
    Unescaped::new_unchecked(format!(
        "<time datetime=\"{iso}\" title=\"{iso}\">{label}</time>"
    ))
}

fn recipe_craft_abbr(
    data: &'static xiv_gen::Data,
    recipe_id: i32,
    fallback: &'static str,
) -> &'static str {
    data.recipes
        .get(&xiv_gen::RecipeId(recipe_id))
        .map(|r| i18n::craft_type_info_in(data, r.craft_type).0)
        .filter(|abbr| !abbr.is_empty())
        .unwrap_or(fallback)
}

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
    let locale = site.locale;
    let title = if mode == "optimize" { "craft" } else { mode };
    let notice = status_in(locale, response);
    let back_lists = if locale == Locale::en {
        "← Lists".to_owned()
    } else {
        format!("← {}", td_string!(locale, lists))
    };
    let account_list = if locale == Locale::en {
        "Account list"
    } else {
        td_string!(locale, online_connected)
    };
    let settings_summary = if locale == Locale::en {
        "List name and market"
    } else {
        td_string!(locale, list_view_settings)
    };
    let list_name_label = if locale == Locale::en {
        "List name"
    } else {
        td_string!(locale, list_view_settings_rename_label)
    };
    let market_label = if locale == Locale::en {
        "Market"
    } else {
        td_string!(locale, list_recovery_scope)
    };
    let region_label = if locale == Locale::en {
        "Region"
    } else {
        td_string!(locale, region)
    };
    let dc_label = if locale == Locale::en {
        "DC"
    } else {
        td_string!(locale, datacenter)
    };
    let update_list_btn = if locale == Locale::en {
        "Update list"
    } else {
        td_string!(locale, save)
    };
    let cx = &Cx::new();
    Some(view! {
        <section class="tc-project" id="tc-project" data-list=(id) data-trip=(&p.trip.suffix)>
            <div class="tc-title">
                <div><a href=(site.query.nav("/list"))>(back_lists)</a><h1>(&entry.list.name)</h1>
                    <span class="tc-dim">(market)" · "(access_in(locale, entry))" · "(account_list)</span>
                </div>
                list_tools(id:id,trip:&p.trip,owner:editable && entry.permission==ListPermission::Owner,offline:false,locale:locale)
            </div>
            list_sections(site:site,trip:&p.trip,market:market,mode:title,targets:p.targets.len())
            if !notice.is_empty(){<p class="tc-note" role="status">(notice)</p>}
            if mode=="build" && editable && entry.permission==ListPermission::Owner{
                <details class="tc-list-settings">
                    <summary>(settings_summary)" · "(market)</summary>
                    <form id="tc-list-settings" class="tc-controls" method="post" action=(action(p))>
                        <input type="hidden" name="viewer" value=(p.viewer)>
                        travel_fields(trip:&p.trip)
                        <input type="hidden" name="version" value=(&p.version)>
                        <input type="hidden" name="mode" value="build">
                        <input type="hidden" name="action" value="settings">
                        <label>(list_name_label)<input name="name" maxlength="100" required="required" value=(&entry.list.name)></label>
                        <label>(market_label)<select name="market" data-place="true">
                            for region in &site.state.world_helper.world_data().regions{
                                <optgroup label=(&region.name)>
                                    <option selected=(region.name==market) value=(&region.name)>(&region.name)" · "(region_label)</option>
                                    for dc in &region.datacenters{
                                        <option selected=(dc.name==market) value=(&dc.name)>(&dc.name)" · "(dc_label)</option>
                                        for w in &dc.worlds{
                                            <option selected=(w.name==market) value=(&w.name)>(&w.name)</option>
                                        }
                                    }
                                </optgroup>
                            }
                        </select></label>
                        <button type="submit">(update_list_btn)</button>
                    </form>
                </details>
            }
        </section>
    }.single().await.ok()?.render(cx))
}

/// The item's name where the sentence already says it, so it can be the link.
fn mention_in<'a>(
    data: &'static xiv_gen::Data,
    item: Option<i32>,
    message: &'a str,
) -> Option<(i32, &'a str, &'static str, &'a str)> {
    let item = item?;
    let localized = i18n::item_name_in(data, item);
    let english = item_name(item);
    let (at, len) = if !localized.is_empty()
        && let Some(pos) = message.find(localized)
    {
        (pos, localized.len())
    } else if !english.is_empty()
        && let Some(pos) = message.find(english)
    {
        (pos, english.len())
    } else {
        return None;
    };
    let (before, rest) = message.split_at(at);
    let (_, after) = rest.split_at(len);
    Some((item, before, localized, after))
}

pub(super) async fn activity(site: &Site<'_>, p: &Project) -> Option<String> {
    let locale = site.locale;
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
    let heading = if locale == Locale::en {
        "List activity"
    } else {
        td_string!(locale, list_view_activity_heading)
    };
    let most_recent = if locale == Locale::en {
        "Most recent"
    } else {
        td_string!(locale, refresh)
    };
    let empty_msg = if locale == Locale::en {
        "No recent changes."
    } else {
        td_string!(locale, list_view_no_activity)
    };
    let older_changes = if locale == Locale::en {
        "Older changes →"
    } else {
        "→"
    };
    Some(markup! {
        <section class="tc-project tc-log">
            <div class="tc-title"><h2>(heading)</h2>
                if cursor.is_some(){<a href=(format!("?mode=activity{}",p.trip.link_suffix()))>(most_recent)</a>}
            </div>
            if events.is_empty(){<p class="tc-note">(empty_msg)</p>}
            <ol>
                for entry in events.iter().take(40){
                    <li>
                        <span class="tc-initial" aria-hidden="true">(community::initial(&entry.actor_username))</span>
                        if let Some((item,before,name,after))=mention_in(site.data, entry.item_id, &entry.message) {
                            <span>(before)<a href=(p.trip.nav(format!("/item/{item}")))><img loading="lazy" alt="" width="22" height="22" src=(icon(item))>(name)</a>(after)</span>
                        } else {
                            <span>
                                if !entry.message.is_empty(){(&entry.message)}
                                else{(&entry.actor_username)" · "(entry.kind.replace('_'," "))}
                                if let Some(item)=entry.item_id{
                                    " · "<a href=(p.trip.nav(format!("/item/{item}")))><img loading="lazy" alt="" width="22" height="22" src=(icon(item))>(site.item_name(item))</a>
                                }
                            </span>
                        }
                        (moment_in(locale, entry.created_at.to_utc()))
                    </li>
                }
            </ol>
            if events.len()>40{<a class="tc-view-button" href=(format!("?mode=activity&before={}{}",events[39].id,p.trip.link_suffix()))>(older_changes)</a>}
        </section>
    })
}

pub(super) async fn search(site: &Site<'_>, p: &Project, term: &str) -> Option<String> {
    let locale = site.locale;
    let fallback_job = if locale == Locale::en {
        "Craft"
    } else {
        td_string!(locale, craft_choice_craft)
    };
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
        for hit in site
            .state
            .search_service
            .search_in_locale_blocking(
                ultros_app::social_card::game_language(locale),
                term.to_owned(),
                24,
            )
            .await
        {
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
                    let abbr = site.craft_type_info(recipe.craft_type).0;
                    let job = if abbr.is_empty() { fallback_job } else { abbr };
                    matches.push((id, recipe.key_id.0, job, recipe.amount_result));
                }
                if matches.len() >= 12 {
                    break;
                }
            }
        }
    }
    let search_aria = if locale == Locale::en {
        "Add recipe target"
    } else {
        td_string!(locale, lists_workspace_add_recipe)
    };
    let add_recipe_label = if locale == Locale::en {
        "Add a recipe"
    } else {
        td_string!(locale, lists_workspace_add_recipe)
    };
    let placeholder = if locale == Locale::en {
        "Item name or recipe #"
    } else {
        td_string!(locale, lists_workspace_recipe_placeholder)
    };
    let find_recipes_btn = if locale == Locale::en {
        "Find recipes"
    } else {
        td_string!(locale, lists_workspace_search_recipes)
    };
    let find_items_btn = if locale == Locale::en {
        "Find items"
    } else {
        td_string!(locale, lists_workspace_add_item)
    };
    let clear_search = if locale == Locale::en {
        "Clear search"
    } else {
        td_string!(locale, search_box_clear_tooltip)
    };
    let units_label = if locale == Locale::en {
        "Units"
    } else {
        td_string!(locale, a11y_units)
    };
    let add_target_btn = if locale == Locale::en {
        "Add target"
    } else {
        td_string!(locale, inline_recipe_add_target)
    };
    let cx = &Cx::new();
    Some(view! {
        <section class="tc-project" id="tc-find-recipe">
            <form class="tc-controls" method="get" action="#tc-find-recipe" role="search" aria-label=(search_aria)>
                travel_fields(trip:&p.trip)
                <label>(add_recipe_label)<input name="q" type="search" value=(term) maxlength="160" placeholder=(placeholder)></label>
                <button type="submit" name="mode" value="build">(find_recipes_btn)</button>
                <button type="submit" name="mode" value="shop" formaction="#tc-find-item" class="tc-cross-search">(find_items_btn)</button>
                if !term.is_empty(){<a href=(format!("?mode=build{}",p.trip.link_suffix()))>(clear_search)</a>}
            </form>
            if !term.is_empty(){
                if matches.is_empty(){
                    <p class="tc-note">(if locale == Locale::en {
                        format!("No craftable items found for “{term}”.")
                    } else {
                        td_string!(locale, lists_workspace_no_recipes).to_owned()
                    })</p>
                }
                for (item,rid,job,yield_amount) in &matches{
                    <form class="tc-controls tc-add-goal" method="post" action=(action(p))>
                        <input type="hidden" name="viewer" value=(p.viewer)>
                        travel_fields(trip:&p.trip)
                        <input type="hidden" name="version" value=(&p.version)>
                        <input type="hidden" name="mode" value="build">
                        <input type="hidden" name="action" value="add">
                        <input type="hidden" name="recipe" value=(rid)>
                        <a href=(p.trip.nav(format!("/recipe/{rid}")))><img loading="lazy" width="28" height="28" src=(icon(*item)) alt="">(site.item_name(*item))</a>
                        <span class="tc-dim">(job)" · #"(rid)" · "(if locale == Locale::en {
                            format!("Yields {yield_amount}")
                        } else {
                            td_string!(locale, recipe_analyzer_yield_note, n = yield_amount)
                        })</span>
                        <label>(units_label)<input name="count" type="number" value="1" min="1" max="9999" required="required"></label>
                        <button type="submit">(add_target_btn)</button>
                    </form>
                }
            }
        </section>
    }.single().await.ok()?.render(cx))
}

fn label_in(locale: Locale, r: &StepReadiness) -> String {
    if locale == Locale::en {
        return match r {
            StepReadiness::Done => "Done".into(),
            StepReadiness::Buying => "Buy".into(),
            StepReadiness::Ready { craftable_now } => {
                format!("Ready × {}", i18n::gil_in(locale, *craftable_now))
            }
            StepReadiness::NeedMaterials { missing_kinds: 1 } => "Need 1 material".into(),
            StepReadiness::NeedMaterials { missing_kinds: n } => format!("Need {n} materials"),
        };
    }
    match r {
        StepReadiness::Done => td_string!(locale, craft_readiness_done).into(),
        StepReadiness::Buying => td_string!(locale, craft_choice_buy).into(),
        StepReadiness::Ready { craftable_now } => td_string!(
            locale,
            craft_readiness_ready,
            count = i18n::gil_in(locale, *craftable_now)
        ),
        StepReadiness::NeedMaterials { missing_kinds: n } => {
            td_string!(locale, craft_readiness_need_mats, count = n)
        }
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
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let data = i18n::data_for_locale(locale);
    let name = i18n::item_name_in(data, g.item_id);
    let craft_abbr = recipe_craft_abbr(data, g.recipe_id, g.craft_type_abbr);
    let target_units_label = if locale == Locale::en {
        "Target units"
    } else {
        td_string!(locale, craft_targets_count_label)
    };
    let completed_label = if locale == Locale::en {
        "Completed"
    } else {
        td_string!(locale, craft_mark_done)
    };
    let save_label = if locale == Locale::en {
        "Save"
    } else {
        td_string!(locale, save)
    };
    let market_prices = if locale == Locale::en {
        "Market prices"
    } else {
        td_string!(locale, market_price)
    };
    let remove_ellipsis = if locale == Locale::en {
        "Remove…"
    } else {
        td_string!(locale, lists_workspace_remove)
    };
    let remove_target = if locale == Locale::en {
        "Remove target"
    } else {
        td_string!(locale, craft_remove_target)
    };
    let remove_hint = if locale == Locale::en {
        "This drops its progress too. Shared materials are worked out again."
    } else {
        td_string!(locale, craft_targets_manual_only_note)
    };
    Ok(view! {
        <article class="tc-goal" id=(format!("tc-goal-{}",g.recipe_id))>
            <div class="tc-identity">
                <img src=(icon(g.item_id)) width="36" height="36" loading="lazy" alt="">
                <div>
                    <a href=(p.trip.nav(format!("/recipe/{}?quantity={}",g.recipe_id,g.count)))>(name)</a>
                    <small>(craft_abbr)" · Lv. "(g.recipe_level)" · #"(g.recipe_id)</small>
                </div>
            </div>
            <div class="tc-step-meta"><span class=(tone(&g.readiness))>(label_in(locale, &g.readiness))</span>
                <small>
                    if locale == Locale::en {
                        (i18n::gil_in(locale, g.completed_crafts))" of "(i18n::gil_in(locale, g.crafts))(if g.crafts==1{" craft"}else{" crafts"})
                        if g.yield_amount>1{" · Yields "(g.yield_amount)}
                        if g.surplus>0{" · "(i18n::gil_in(locale, g.surplus))" extra"}
                    } else {
                        (td_string!(locale, craft_step_crafted_progress, done = i18n::gil_in(locale, g.completed_crafts), total = i18n::gil_in(locale, g.crafts)))
                        if g.yield_amount>1{" · "(td_string!(locale, recipe_analyzer_yield_note, n = g.yield_amount))}
                        if g.surplus>0{" · "(td_string!(locale, craft_step_surplus, surplus = i18n::gil_in(locale, g.surplus)))}
                    }
                </small>
                if let Some(price)=g.buy_finished_cost{
                    <small>
                        if locale == Locale::en {
                            "Buy finished "<span class="tc-gil">(i18n::gil_in(locale, price))</span>
                        } else {
                            (td_string!(locale, craft_target_buy_finished, gil = i18n::gil_in(locale, price)))
                        }
                    </small>
                }
            </div>
            if editable{
                <form class="tc-controls" method="post" action=(action(p))>
                    fields(p:p,mode:mode,op:"target")
                    <input type="hidden" name="recipe" value=(g.recipe_id)>
                    <input type="hidden" name="filter" value=(filter)>
                    <label>(target_units_label)<input type="number" name="count" required="required" value=(g.count) min="1" max="1000000"></label>
                    <label>(completed_label)<input type="number" name="complete" required="required" value=(g.completed) min="0" max="1000000"></label>
                    <button type="submit">(save_label)</button>
                </form>
                <details class="tc-menu tc-remove-goal" name="row-menu">
                    <summary aria-label=(if locale == Locale::en {
                        format!("More for {name}")
                    } else {
                        format!("{} · {name}", td_string!(locale, online_more))
                    })></summary>
                    <div>
                        <a href=(p.trip.nav(format!("/item/{}",g.item_id)))>(market_prices)</a>
                        <details>
                            <summary>(remove_ellipsis)</summary>
                            <form method="post" action=(action(p))>
                                fields(p:p,mode:mode,op:"remove")
                                <input type="hidden" name="recipe" value=(g.recipe_id)>
                                <p>(remove_hint)</p>
                                <button type="submit" class="tc-loss">(remove_target)</button>
                            </form>
                        </details>
                    </div>
                </details>
            }else{
                <span>(if locale == Locale::en {
                    format!("{} / {} completed", i18n::gil_in(locale, g.completed), i18n::gil_in(locale, g.count))
                } else {
                    td_string!(locale, craft_targets_completed_of, completed = i18n::gil_in(locale, g.completed), total = i18n::gil_in(locale, g.count))
                })</span>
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
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let data = i18n::data_for_locale(locale);
    let name = i18n::item_name_in(data, s.item_id);
    let craft_abbr = recipe_craft_abbr(data, s.recipe_id, s.craft_type_abbr);
    let mut recipes = recipes_by_output()
        .get(&ItemId(s.item_id))
        .cloned()
        .unwrap_or_default();
    recipes.sort_by_key(|r| r.key_id.0);
    let buying = s.mode == CraftMode::Buy;
    let buy_word = if locale == Locale::en {
        "Buy"
    } else {
        td_string!(locale, craft_choice_buy)
    };
    let craft_word = if locale == Locale::en {
        "Craft"
    } else {
        td_string!(locale, craft_choice_craft)
    };
    let source_label = if locale == Locale::en {
        "Source"
    } else {
        td_string!(locale, recipe_save_mode_label)
    };
    let on_hand_label = if locale == Locale::en {
        "On hand"
    } else {
        td_string!(locale, craft_step_on_hand)
    };
    let crafts_done_label = if locale == Locale::en {
        "Crafts done"
    } else {
        td_string!(locale, craft_mark_done)
    };
    let save_label = if locale == Locale::en {
        "Save"
    } else {
        td_string!(locale, save)
    };
    let materials_summary = if locale == Locale::en {
        "Ingredients and uses".to_owned()
    } else {
        td_string!(
            locale,
            craft_step_ingredients_toggle,
            count = s.ingredients.len()
        )
    };
    let col_ingredient = if locale == Locale::en {
        "Ingredient"
    } else {
        td_string!(locale, recipe_breakdown_col_ingredient)
    };
    let col_per_craft = if locale == Locale::en {
        "Per craft"
    } else {
        td_string!(locale, recipe_breakdown_col_qty)
    };
    let col_required = if locale == Locale::en {
        "Required"
    } else {
        td_string!(locale, api_docs_required_field)
    };
    let col_available = if locale == Locale::en {
        "Available"
    } else {
        td_string!(locale, craft_step_on_hand)
    };
    let col_short = if locale == Locale::en {
        "Short"
    } else {
        td_string!(locale, list_view_remaining)
    };
    let open_recipe_label = if locale == Locale::en {
        "Open recipe ↗︎"
    } else {
        td_string!(locale, lists_recipe_preview_action)
    };
    let used_by_label = if locale == Locale::en {
        "Used by"
    } else {
        td_string!(locale, craft_targets_heading)
    };
    let fallback_recipe_code = if locale == Locale::en {
        "Recipe"
    } else {
        td_string!(locale, craft_choice_craft)
    };
    Ok(view! {
        <article class="tc-work-step" id=(format!("tc-step-{}",s.item_id))>
            <div class="tc-step-line">
                <div class="tc-identity">
                    <img alt="" loading="lazy" src=(icon(s.item_id)) width="32" height="32">
                    <div>
                        <a href=(p.trip.nav(format!("/item/{}",s.item_id)))>(name)</a>
                        <small>
                            if locale == Locale::en {
                                "Step "(s.step_number)" · "(craft_abbr)" "(s.recipe_level)" · "(i18n::gil_in(locale, s.needed))" needed"
                            } else {
                                (td_string!(locale, craft_step_label, num = s.step_number))" · "(craft_abbr)" "(s.recipe_level)" · "(td_string!(locale, craft_step_summary, needed = i18n::gil_in(locale, s.needed), crafts = i18n::gil_in(locale, s.crafts)))
                            }
                        </small>
                    </div>
                </div>
                <div class="tc-step-meta">
                    <span class=(tone(&s.readiness))>(label_in(locale, &s.readiness))</span>
                    <small>
                        if locale == Locale::en {
                            (i18n::gil_in(locale, s.remaining))" remaining"
                            if !buying && s.yield_amount>1{" · "(i18n::gil_in(locale, s.crafts))(if s.crafts==1{" craft of "}else{" crafts of "})(s.yield_amount)}
                            if !buying && s.surplus>0{" · "(i18n::gil_in(locale, s.surplus))" extra"}
                        } else {
                            (td_string!(locale, list_view_count_remaining, count = i18n::gil_in(locale, s.remaining)))
                            if !buying && s.yield_amount>1{" · "(td_string!(locale, recipe_analyzer_yield_note, n = s.yield_amount))}
                            if !buying && s.surplus>0{" · "(td_string!(locale, craft_step_surplus, surplus = i18n::gil_in(locale, s.surplus)))}
                        }
                    </small>
                    <small>(buy_word)" " if let Some(price)=s.buy_cost{<span class="tc-gil">(i18n::gil_in(locale, price))</span>}else{"—"}
                        " · "(craft_word)" " if let Some(price)=s.craft_cost{<span class="tc-gil">(i18n::gil_in(locale, price))</span>}else{"—"}</small>
                </div>
                if editable{
                    <form class="tc-controls" method="post" action=(action(p))>
                        fields(p:p,mode:"craft",op:"source")
                        <input type="hidden" name="item" value=(s.item_id)>
                        <input type="hidden" name="filter" value=(filter)>
                        <label>(source_label)<select name="source">
                            <option value="0" selected=(buying)>(buy_word)</option>
                            for recipe in &recipes{
                                <option value=(recipe.key_id.0) selected=(!buying && s.recipe_id==recipe.key_id.0)>
                                    (craft_word)" · "({
                                        let code = i18n::craft_type_info_in(data, recipe.craft_type).0;
                                        if code.is_empty() { fallback_recipe_code } else { code }
                                    })" #"(recipe.key_id.0)
                                </option>
                            }
                        </select></label>
                        <label>(on_hand_label)<input type="number" name="stock" required="required" value=(s.on_hand) min="0" max="1000000"></label>
                        if !buying{
                            <label>(crafts_done_label)<input type="number" name="complete" required="required" value=(s.crafted) min="0" max=(s.crafts)></label>
                        }
                        <button type="submit">(save_label)</button>
                    </form>
                }else{
                    <span>(if locale == Locale::en {
                        format!("{} on hand · {} crafts done", i18n::gil_in(locale, s.on_hand), i18n::gil_in(locale, s.crafted))
                    } else {
                        format!(
                            "{}: {} · {}",
                            on_hand_label,
                            i18n::gil_in(locale, s.on_hand),
                            td_string!(locale, craft_step_crafted_progress, done = i18n::gil_in(locale, s.crafted), total = i18n::gil_in(locale, s.crafts))
                        )
                    })</span>
                }
            </div>
            <details class="tc-step-materials"><summary>(materials_summary)</summary>
                <div class="tc-scroll" tabindex="0" role="region" aria-label=(if locale == Locale::en {
                    format!("Ingredients for {name}")
                } else {
                    format!("{} · {name}", td_string!(locale, recipe_breakdown_ingredients))
                })>
                    <table class="tc-compact"><thead><tr><th>(col_ingredient)</th><th>(col_per_craft)</th><th>(col_required)</th><th>(col_available)</th><th>(col_short)</th></tr></thead>
                        <tbody>
                            for ingredient in &s.ingredients{
                                <tr><th scope="row">
                                    <a href=(p.trip.nav(format!("/item/{}",ingredient.item_id)))>(i18n::item_name_in(data, ingredient.item_id))</a>
                                    if ingredient.is_crafted_step{" · "<a href=(format!("#tc-step-{}",ingredient.item_id))>(if locale == Locale::en { "Step" } else { td_string!(locale, recipe_breakdown_source_subcraft) })</a>}
                                </th>
                                <td data-column="Per craft">(i18n::gil_in(locale, ingredient.per_craft))</td><td data-column="Required">(i18n::gil_in(locale, ingredient.needed_total))</td>
                                <td data-column="Available">(i18n::gil_in(locale, ingredient.available))</td>
                                <td data-column="Short" class=(if ingredient.available<ingredient.needed_total{"tc-loss"}else{"tc-gain"})>(i18n::gil_in(locale, (ingredient.needed_total-ingredient.available).max(0)))</td></tr>
                            }
                        </tbody>
                    </table>
                </div>
                <div class="tc-controls">
                    <a href=(p.trip.nav(format!("/recipe/{}?quantity={}",s.recipe_id,s.remaining.max(1))))>(open_recipe_label)</a>
                    if !s.consumers.is_empty(){
                        <span>(used_by_label)</span>
                        for parent in &s.consumers{
                            <a href=(if p.targets.iter().any(|t|t.key.recipe_id==parent.recipe_id){
                                format!("?mode=craft{}#tc-goal-{}",p.trip.link_suffix(),parent.recipe_id)
                            }else{format!("?mode=craft{}#tc-step-{}",p.trip.link_suffix(),parent.item_id)})>(i18n::gil_in(locale, parent.units_used))" × "(i18n::item_name_in(data, parent.item_id))</a>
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
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let data = i18n::data_for_locale(locale);
    let heading = if locale == Locale::en {
        "Compare sourcing options"
    } else {
        td_string!(locale, craft_summary_optimize)
    };
    let back_steps = if locale == Locale::en {
        "Back to steps"
    } else {
        td_string!(locale, craft_steps_section_title)
    };
    let hint = if locale == Locale::en {
        "Based on available stacks, shops and your current materials. Unpriced units can make a partial total look cheaper."
    } else {
        td_string!(locale, fc_crafting_missing_prices)
    };
    let col_approach = if locale == Locale::en {
        "Approach"
    } else {
        td_string!(locale, recipe_save_mode_label)
    };
    let col_spend = if locale == Locale::en {
        "Spend"
    } else {
        td_string!(locale, recipe_breakdown_cost)
    };
    let col_missing = if locale == Locale::en {
        "Missing units"
    } else {
        td_string!(locale, list_view_remaining)
    };
    let row_recommended = if locale == Locale::en {
        "Recommended"
    } else {
        td_string!(locale, grid_view_recommended)
    };
    let row_craft = if locale == Locale::en {
        "Craft intermediates"
    } else {
        td_string!(locale, craft_choice_craft)
    };
    let row_buy = if locale == Locale::en {
        "Buy intermediates"
    } else {
        td_string!(locale, craft_choice_buy)
    };
    let no_changes = if locale == Locale::en {
        "No changes suggested."
    } else {
        td_string!(locale, craft_summary_optimize_none)
    };
    let buy_word = if locale == Locale::en {
        "Buy"
    } else {
        td_string!(locale, craft_choice_buy)
    };
    let keep_plan = if locale == Locale::en {
        "Keep current plan"
    } else {
        td_string!(locale, cancel)
    };
    let no_rec = if locale == Locale::en {
        "No recommendation available for this project."
    } else {
        td_string!(locale, craft_summary_optimize_none)
    };
    Ok(view! {
        <section id="tc-proposal">
            <div class="tc-title"><h2>(heading)</h2><a href=(format!("?mode=craft{}",p.trip.link_suffix()))>(back_steps)</a></div>
            if let Some(choice)=recommendation{
                <p class="tc-dim">(hint)</p>
                <div class="tc-scroll" tabindex="0" role="region" aria-label=(heading)>
                    <table class="tc-compact"><thead><tr><th>(col_approach)</th><th>(col_spend)</th><th>(col_missing)</th></tr></thead>
                        <tbody>
                            for (title,total,missing) in [
                                (row_recommended,choice.plan.total_cost,choice.plan.total_missing),
                                (row_craft,choice.plan.craft_all_cost,choice.plan.craft_all_missing),
                                (row_buy,choice.plan.buy_all_cost,choice.plan.buy_all_missing)
                            ]{
                                <tr><th scope="row">(title)</th><td data-column="Spend" class="tc-gil">(i18n::gil_in(locale, total))</td><td data-column="Missing units">(i18n::gil_in(locale, missing))</td></tr>
                            }
                        </tbody>
                    </table>
                </div>
                if choice.revisions.is_empty(){<p class="tc-note">(no_changes)</p>}
                else{
                    <ul>
                        for (item,_,recipe) in &choice.revisions{
                            <li><a href=(p.trip.nav(format!("/item/{item}")))>(i18n::item_name_in(data, *item))</a>" · "
                                if let Some(id)=recipe{
                                    <a href=(p.trip.nav(format!("/recipe/{id}")))>(if locale == Locale::en {
                                        format!("Craft recipe #{id}")
                                    } else {
                                        format!("{} #{id}", td_string!(locale, craft_choice_craft))
                                    })</a>
                                }
                                else{(buy_word)}
                            </li>
                        }
                    </ul>
                    if editable{
                        <form class="tc-controls" method="post" action=(action(p))>
                            fields(p:p,mode:"optimize",op:"optimize")
                            <input type="hidden" name="proposal" value=(&choice.key)>
                            <button type="submit">(if locale == Locale::en {
                                format!("Apply {} changes", choice.revisions.len())
                            } else {
                                format!("{} ({})", td_string!(locale, lists_shop_confirm_route), choice.revisions.len())
                            })</button>
                            <a href=(format!("?mode=craft{}",p.trip.link_suffix()))>(keep_plan)</a>
                        </form>
                    }
                }
            }else{<p class="tc-note">(no_rec)</p>}
        </section>
    })
}

/// What can be done next, and whether crafting is worth it at all.
async fn plate(v: &CraftProjectState, mode: &str, locale: Locale) -> Option<Unescaped<String>> {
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
    let headline = if locale == Locale::en {
        if finished {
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
                i18n::gil_in(locale, short),
                if short == 1 { "material" } else { "materials" }
            )
        } else {
            format!(
                "{} of {} finished.",
                stats.targets_done, stats.targets_total
            )
        }
    } else if finished {
        td_string!(locale, craft_readiness_done).to_owned()
    } else if mode == "craft" && ready > 0 {
        td_string!(
            locale,
            craft_readiness_ready,
            count = i18n::gil_in(locale, ready as u64)
        )
    } else if mode == "craft" && short > 0 {
        td_string!(
            locale,
            list_view_count_remaining,
            count = i18n::gil_in(locale, short)
        )
    } else {
        td_string!(
            locale,
            craft_targets_completed_of,
            completed = stats.targets_done,
            total = stats.targets_total
        )
    };
    let missing = stats.unpriced_leaves;
    let localized_worth = if locale != Locale::en {
        worth.map(|(_, saving, rest)| {
            if rest.is_empty() {
                td_string!(
                    locale,
                    estimate_craft_costs_more,
                    gil = i18n::gil_in(locale, saving)
                )
            } else {
                td_string!(
                    locale,
                    estimate_craft_saves,
                    gil = i18n::gil_in(locale, saving)
                )
            }
        })
    } else {
        None
    };
    let stack_note = if locale == Locale::en {
        "Costs are for whole stacks and the full project, before tax."
    } else {
        td_string!(locale, list_shop_whole_stacks)
    };
    Some(Unescaped::new_unchecked(markup! {
        <div class="tc-verdict tc-worth">
            <p>
                if !compare {<strong>(headline)</strong>}
                if let Some(ref text) = localized_worth {
                    if compare {<strong>(text)</strong>} else {" "(text)}
                } else if let Some((text,saving,rest))=worth {
                    if compare {<strong>(text)<span class="tc-gil">(i18n::gil_in(locale, saving))</span>(rest)</strong>}
                    else {(text)<span class="tc-gil">(i18n::gil_in(locale, saving))</span>(rest)}
                }
            </p>
            if missing>0{
                if locale == Locale::en {
                    <p class="tc-loss">(missing)(if missing==1{" material isn’t"}else{" materials aren’t"})" fully on sale, so materials will cost more than shown."</p>
                } else {
                    <p class="tc-loss">(td_string!(locale, craft_summary_unpriced, count = missing))" · "(td_string!(locale, fc_crafting_missing_prices))</p>
                }
            }
            <p class="tc-dim">(stack_note)</p>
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
    locale: Locale,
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
    let plate = plate(v, mode, locale).await?;
    let review_full = if locale == Locale::en {
        "Review project in the full editor"
    } else {
        td_string!(locale, online_open)
    };
    let no_targets = if locale == Locale::en {
        "No crafting targets yet. "
    } else {
        td_string!(locale, craft_targets_heading)
    };
    let find_recipes = if locale == Locale::en {
        "Find recipes"
    } else {
        td_string!(locale, lists_workspace_search_recipes)
    };
    let add_recipe_hint = if locale == Locale::en {
        "Add a recipe to put its ingredients in Shop and track your steps in Craft."
    } else {
        td_string!(locale, add_recipe_craft_hint)
    };
    let finished_items = if locale == Locale::en {
        "Finished items"
    } else {
        td_string!(locale, craft_targets_section_title)
    };
    let steps_done_label = if locale == Locale::en {
        "Steps done"
    } else {
        td_string!(locale, craft_summary_steps_progress)
    };
    let mats_acquired_label = if locale == Locale::en {
        "Materials acquired"
    } else {
        td_string!(locale, craft_summary_mats_acquired)
    };
    let mats_cost_label = if stats.unpriced_leaves > 0 {
        if locale == Locale::en {
            "Materials, so far"
        } else {
            td_string!(locale, craft_summary_materials_cost)
        }
    } else if locale == Locale::en {
        "Materials"
    } else {
        td_string!(locale, craft_summary_materials_cost)
    };
    let bought_finished_label = if locale == Locale::en {
        "Bought finished"
    } else {
        td_string!(locale, craft_summary_vs_buy_finished)
    };
    let crafting_order = if locale == Locale::en {
        "Crafting order"
    } else {
        td_string!(locale, craft_steps_section_title)
    };
    let compare_craft_buy = if locale == Locale::en {
        "Compare craft vs. buy"
    } else {
        td_string!(locale, craft_summary_optimize)
    };
    let shop_materials = if locale == Locale::en {
        "Shop for materials →"
    } else {
        td_string!(locale, craft_summary_go_shop)
    };
    let filter_steps_aria = if locale == Locale::en {
        "Filter crafting steps"
    } else {
        td_string!(locale, craft_steps_section_title)
    };
    let tab_all = if locale == Locale::en {
        "All"
    } else {
        td_string!(locale, item_view_quality_all)
    };
    let tab_open = if locale == Locale::en {
        "Unfinished"
    } else {
        td_string!(locale, list_view_remaining)
    };
    let tab_ready = if locale == Locale::en {
        "Ready now"
    } else {
        td_string!(locale, craft_choice_craft)
    };
    let tab_buy = if locale == Locale::en {
        "Buying"
    } else {
        td_string!(locale, craft_readiness_buying)
    };
    let no_steps = if locale == Locale::en {
        "No intermediate steps in this view."
    } else {
        td_string!(locale, craft_steps_empty)
    };
    let estimates_heading = if locale == Locale::en {
        "Estimates"
    } else {
        td_string!(locale, lists_estimate_label)
    };
    let crystals_label = if locale == Locale::en {
        "Crystals"
    } else {
        td_string!(locale, lists_workspace_crystals)
    };
    let npc_shops_label = if locale == Locale::en {
        "NPC shops"
    } else {
        td_string!(locale, craft_summary_include_vendors)
    };
    let include_label = if locale == Locale::en {
        "Include"
    } else {
        td_string!(locale, lists_workspace_add)
    };
    let exclude_label = if locale == Locale::en {
        "Exclude"
    } else {
        td_string!(locale, list_view_exclusions_label)
    };
    let save_label = if locale == Locale::en {
        "Save"
    } else {
        td_string!(locale, save)
    };
    let cx = &Cx::new();
    Some(view!{
        <section class="tc-project" id="tc-project-body">
            if let Some(error)=&v.error{<p class="tc-note" role="alert">(error)" · "<a href=(format!("?full=1{}",p.trip.link_suffix()))>(review_full)</a></p>}
            if !v.has_targets{
                <p class="tc-note">(no_targets)(if locale != Locale::en { " · " } else { "" })
                    if editable && mode!="build"{<a href=(format!("?mode=build{}#tc-find-recipe",p.trip.link_suffix()))>(find_recipes)</a>}
                    else if editable {(add_recipe_hint)}
                </p>
            }else{
                (plate)
                <dl class="tc-stats">
                    <div><dt>(finished_items)</dt><dd>(if locale == Locale::en {
                        format!("{} of {}", stats.targets_done, stats.targets_total)
                    } else {
                        format!("{} / {}", stats.targets_done, stats.targets_total)
                    })</dd></div>
                    <div><dt>(steps_done_label)</dt><dd>(if locale == Locale::en {
                        format!("{} of {}", stats.steps_done, stats.steps_total)
                    } else {
                        format!("{} / {}", stats.steps_done, stats.steps_total)
                    })</dd></div>
                    <div><dt>(mats_acquired_label)</dt><dd>(if locale == Locale::en {
                        format!("{} of {}", i18n::gil_in(locale, stats.leaves_acquired), i18n::gil_in(locale, stats.leaves_needed))
                    } else {
                        format!("{} / {}", i18n::gil_in(locale, stats.leaves_acquired), i18n::gil_in(locale, stats.leaves_needed))
                    })</dd></div>
                    <div><dt>(mats_cost_label)</dt>
                        if let Some(cost)=stats.materials_cost{<dd class="tc-gil">(i18n::gil_in(locale, cost))</dd>}else{<dd>"—"</dd>}
                    </div>
                    <div><dt>(bought_finished_label)</dt>
                        if let Some(cost)=stats.buy_finished_cost{<dd class="tc-gil">(i18n::gil_in(locale, cost))</dd>}else{<dd>"—"</dd>}
                    </div>
                </dl>
            }
            if v.has_targets && mode=="optimize"{
                proposals(p:p,recommendation:suggestion,editable:editable,locale:locale)
            }
            if v.has_targets && mode=="craft"{
                <div class="tc-title"><h2>(crafting_order)" · "(count)</h2>
                    <div class="tc-controls">
                        <a class="tc-view-button" href=(format!("?mode=optimize{}",p.trip.link_suffix()))>(compare_craft_buy)</a>
                        <a href=(format!("?mode=shop{}",p.trip.link_suffix()))>(shop_materials)</a>
                    </div>
                </div>
                <nav class="tc-tabs" aria-label=(filter_steps_aria)>
                    for (key,name) in [("",tab_all),("open",tab_open),("ready",tab_ready),("buy",tab_buy)]{
                        <a aria-current=((filter==key).to_string()) href=(format!("?mode=craft&filter={key}{}#tc-project-body",p.trip.link_suffix()))>(name)</a>
                    }
                </nav>
                if count==0{<p class="tc-dim">(no_steps)</p>}
                else{<div class="tc-work-rows">
                    for item in &v.steps{
                        if visible(&item.readiness,filter){step(p:p,s:item,editable:editable,filter:filter,locale:locale)}
                    }
                </div>}
            }
            if v.has_targets && mode!="optimize"{
                <div class="tc-title"><h2>(finished_items)</h2>
                    if mode=="build"{
                        <div class="tc-controls">
                            <a class="tc-view-button" href=(format!("?mode=craft{}",p.trip.link_suffix()))>(crafting_order)</a>
                            <a href=(format!("?mode=optimize{}",p.trip.link_suffix()))>(compare_craft_buy)</a>
                        </div>
                    }
                </div>
                <div class="tc-work-rows">
                    for target in &v.targets{
                        goal(p:p,g:target,mode:mode,editable:editable,filter:filter,locale:locale)
                    }
                </div>
            }
            if mode=="build" && editable{
                <form id="tc-project-options" class="tc-controls" action=(action(p)) method="post">
                    fields(p:p,mode:"build",op:"options")
                    <h2>(estimates_heading)</h2>
                    <label>(crystals_label)<select name="crystals">
                        <option value="include" selected=(!options.exclude_crystals)>(include_label)</option>
                        <option value="exclude" selected=(options.exclude_crystals)>(exclude_label)</option>
                    </select></label>
                    <label>(npc_shops_label)<select name="vendors">
                        <option value="include" selected=(options.include_vendors)>(include_label)</option>
                        <option value="exclude" selected=(!options.include_vendors)>(exclude_label)</option>
                    </select></label>
                    <button type="submit" class="tc-secondary">(save_label)</button>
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
