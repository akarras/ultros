//! A compact gear set and its bill of materials. Both use one selected-market
//! price snapshot and (only if different) one home-world snapshot.
use super::*;
use crate::web::oauth::AuthDiscordUser;
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use axum::{
    Form,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ultros_api_types::{
    cheapest_listings::{CheapestListingData, CheapestListingsMap},
    list::{AddCraftTarget, AddCraftTargetsRequest, ListPermission},
};
use ultros_app::{
    JobSetGroup, MaterialEntry, aggregate_set_targets,
    i18n::{Locale, td_string},
    materials_for_targets, slot_label_from_name,
};

pub(super) async fn detail(
    site: &Site<'_>,
    user: Option<&UserData>,
    abbr: &str,
    group: JobSetGroup,
    market: &str,
) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let data = site.data;
    let english = xiv_gen_db::data();
    let display_job = job_display_label(locale, data, abbr);
    let display_job = display_job.as_str();
    let targets = aggregate_set_targets(&group, &english.recipes);
    let mut materials = materials_for_targets(&targets, &english.recipes, &english.items);
    if !is_en {
        for m in &mut materials {
            m.name = i18n::item_name_in(data, m.id.0).to_owned();
        }
        materials.sort_by(|a, b| {
            a.is_shard
                .cmp(&b.is_shard)
                .then(b.amount.cmp(&a.amount))
                .then(a.name.cmp(&b.name))
        });
    }
    let craftable = targets.len();
    let material_count = materials.len();
    let level = group.ilvl;
    let q = &site.query;
    let save = q.get("save") == "1";
    let viewer = user.filter(|_| save);
    let local_request = if save && lists::device::bundle().is_some() {
        serde_json::to_string(&request(&targets)).ok()
    } else {
        None
    };
    let lists = if let Some(account) = viewer {
        crate::web::read_lists(&site.state.db, account.id as i64)
            .await
            .ok()?
            .into_iter()
            .filter(|entry| entry.permission >= ListPermission::Write)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let ilvl_prefix = if is_en {
        "IL"
    } else {
        td_string!(locale, item_explorer_ilvl_prefix)
    };
    let title = format!("{} · {ilvl_prefix} {level}", group.stem);
    let heading = title.as_str();
    let home = site.home.filter(|name| *name != market);
    let total = group.items.len();
    let market_options = discovery::market_options_html(&site.state.world_helper, market, false);
    let back_label = if is_en {
        format!("← {abbr} gear sets")
    } else {
        format!(
            "← {}",
            td_string!(locale, job_set_detail_back).replace("%job%", display_job)
        )
    };
    let pieces_label = if is_en {
        format!("{total}{}", if total == 1 { " piece" } else { " pieces" })
    } else {
        td_string!(locale, job_set_card_pieces).replace("%count%", &total.to_string())
    };
    let craftable_label = if is_en {
        format!("{craftable} craftable")
    } else {
        format!("{} · {craftable}", td_string!(locale, craftable))
    };
    let equip_label = group.level_equip.map(|equip| {
        if is_en {
            format!(" · Requires level {equip}")
        } else {
            format!(
                " · {}",
                td_string!(locale, job_set_card_equip_level).replace("%level%", &equip.to_string())
            )
        }
    });
    let compare_label = home.map(|home| {
        if is_en {
            format!(" · Comparing {market} with {home}")
        } else {
            format!(" · {market} / {home}")
        }
    });
    let market_label = if is_en {
        "Market"
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let update_label = if is_en {
        "Update"
    } else {
        td_string!(locale, refresh)
    };
    let gear_set_aria = if is_en {
        "Gear set"
    } else {
        td_string!(locale, job_set_default)
    };
    let equipment_label = if is_en {
        "Equipment"
    } else {
        td_string!(locale, search_type_job_equipment)
    };
    let materials_tab = if is_en {
        format!("Materials · {material_count}")
    } else {
        format!(
            "{} · {material_count}",
            td_string!(locale, job_set_detail_materials_heading)
        )
    };
    let save_project_tab = if is_en {
        "Save crafting project"
    } else {
        td_string!(locale, recipe_save_mode_craft_project)
    };
    let create_targets_heading = if is_en {
        "Create crafting targets"
    } else {
        td_string!(locale, craft_targets_heading)
    };
    let create_targets_desc = if is_en {
        "Add one target for each craftable piece. Shared materials are grouped using the destination list’s crafting options.".to_owned()
    } else {
        td_string!(locale, add_set_craft_summary, count = craftable)
    };
    let add_targets_error = if is_en {
        "Couldn’t add targets. Check the signed-in account and list permissions."
    } else {
        td_string!(locale, add_to_list_error_toast)
    };
    let create_list_label = if is_en {
        "Create a writable list"
    } else {
        td_string!(locale, create_new_list)
    };
    let account_list_label = if is_en {
        "Account list"
    } else {
        td_string!(locale, add_recipe_destination_list)
    };
    let choose_list_label = if is_en {
        "Choose list"
    } else {
        td_string!(locale, add_recipe_choose_list)
    };
    let add_targets_btn = if is_en {
        format!("Add {craftable} targets")
    } else {
        td_string!(locale, add_set_mode_craft_full).to_owned()
    };
    let cancel_label = td_string!(locale, cancel);
    let sign_in_save_label = if is_en {
        "Sign in to save an account project"
    } else {
        td_string!(locale, add_recipe_sign_in_cta)
    };
    let save_device_label = if is_en {
        "Save a project on this device"
    } else {
        td_string!(locale, recipe_save_sign_in_optional)
    };
    let content = markup! {
        <section id="tc-set">
            <div class="tc-title">
                <div>
                    <small>
                        <a href=(q.nav(format!("/items/jobset/{abbr}?market={market}")))>(back_label)</a>
                        " · "(market)
                    </small>
                    <h1>(heading)</h1>
                    <p class="tc-deck">
                        (pieces_label)" · "(craftable_label)
                        if let Some(text)=equip_label{(text)}
                        if let Some(text)=compare_label{(text)}
                    </p>
                </div>
                <form method="get" class="tc-controls">
                    (q.lang_field())
                    <label>(market_label)<select name="market" data-place="true">
                        (::topcoat::view::Unescaped::new_unchecked(market_options))
                    </select></label>
                    <button type="submit">(update_label)</button>
                </form>
            </div>
            if craftable>0{
                <nav class="tc-tabs" aria-label=(gear_set_aria)>
                    <a href="#tc-pieces">(equipment_label)</a>
                    <a href="#tc-set-materials">(materials_tab)</a>
                    <a href=(format!("{}#tc-set-save",q.url(&[("save","1"),("status","")])))>(save_project_tab)</a>
                </nav>
            }
            if save && craftable>0{
                <section id="tc-set-save">
                    <h2>(create_targets_heading)</h2>
                    <p>(create_targets_desc)</p>
                    if !q.get("status").is_empty(){<p role="alert">(add_targets_error)</p>}
                    if let Some(account)=viewer{
                        if lists.is_empty(){<a href=(q.nav("/list"))>(create_list_label)</a>}
                        else{
                            <form class="tc-controls" method="post" action=(format!("/market-beta/gear/{abbr}/{level}/save"))>
                                (q.lang_field())
                                <input type="hidden" name="viewer" value=(account.id)>
                                <input type="hidden" name="market" value=(market)>
                                <label>(account_list_label)<select name="list" required="required">
                                    <option value="">(choose_list_label)</option>
                                    for option in &lists{<option value=(option.list.id)>(&option.list.name)</option>}
                                </select></label>
                                <button type="submit">(add_targets_btn)</button>
                                <a href=(q.url(&[("save",""),("status","")]))>(cancel_label)</a>
                            </form>
                        }
                    }else{
                        <a href=(q.login_to(&format!("/items/jobset/{abbr}/set/{level}")))>(sign_in_save_label)</a>
                    }
                    if let Some(input)=local_request{
                        <div class="tc-device-targets" data-craft-request=(input)>
                            <a href=(q.url(&[("full","1")]))>(save_device_label)</a>
                        </div>
                    }
                    <p id="tc-set-status" role="status"></p>
                </section>
            }
        </section>
    };
    let page_desc = if is_en {
        format!("{abbr} equipment and crafting prices for {market}.")
    } else {
        td_string!(locale, job_set_detail_desc).replace("%set%", &group.stem)
    };
    let mut page = site.page(title, page_desc, content);
    page.classic_href = q.url(&[("full", "1"), ("market", ""), ("world", market)]);
    page.styles = &["gear"];
    page.placement = Placement::Gear;
    let state = site.state.clone();
    let market = market.to_owned();
    let home = home.map(str::to_owned);
    let fallback_error = if is_en {
        "<p role=\"alert\">Unable to load gear prices. Reload to retry.</p>".to_owned()
    } else {
        let mut html = String::from("<p role=\"alert\">");
        discovery::write_escaped_html(&mut html, td_string!(locale, guest_workspace_prices_failed));
        html.push_str("</p>");
        html
    };
    let lang = q.explicit_lang();
    page.deferred = Some(
        async move {
            render(
                &state, locale, lang, data, group, targets, materials, market, home,
            )
            .await
            .unwrap_or(fallback_error)
        }
        .boxed()
        .shared(),
    );
    Some(page)
}

struct Quotes<'a> {
    name: &'a str,
    prices: Option<CheapestListingsMap>,
}

impl Quotes<'_> {
    fn best(&self, id: i32, hq: bool) -> Option<CheapestListingData> {
        let prices = self.prices.as_ref()?.find_matching_listings(id);
        if hq { prices.hq } else { prices.chosen(false) }
    }

    fn total(&self, locale: Locale, items: impl Iterator<Item = (i32, i32)>, hq: bool) -> String {
        let (mut sum, mut priced, mut n) = (0i64, 0, 0);
        for (id, count) in items {
            if count <= 0 {
                continue;
            }
            n += 1;
            if let Some(entry) = self.best(id, hq) {
                sum += i64::from(entry.price) * i64::from(count);
                priced += 1;
            }
        }
        if priced == 0 {
            "—".to_owned()
        } else if n == priced {
            i18n::gil_in(locale, sum)
        } else {
            format!("{} ({priced}/{n})", i18n::gil_in(locale, sum))
        }
    }
}

#[component]
async fn cost(cx: &Cx, value: String, label: String) -> ::topcoat::Result<impl View> {
    Ok(view! {<td data-column=(label) class=(if value=="—"{"tc-dim"}else{"tc-gil"})>(value)</td>})
}

#[allow(clippy::too_many_arguments)]
async fn render(
    state: &WebState,
    locale: Locale,
    lang: Option<Locale>,
    data: &'static xiv_gen::Data,
    group: JobSetGroup,
    targets: Vec<(i32, i32)>,
    materials: Vec<MaterialEntry>,
    market: String,
    home: Option<String>,
) -> Option<String> {
    let is_en = locale == Locale::en;
    let ids = group
        .items
        .iter()
        .map(|p| p.id.0)
        .chain(materials.iter().map(|m| m.id.0))
        .collect::<Vec<_>>();
    let (selected, local) = tokio::join!(prices_for_items(state, &market, ids.clone()), async {
        prices_for_items(state, home.as_deref()?, ids).await.ok()
    });
    let prices = Quotes {
        name: &market,
        prices: selected.ok(),
    };
    let local = home.as_deref().map(|name| Quotes {
        name,
        prices: local,
    });
    let columns = std::iter::once(&prices)
        .chain(local.as_ref())
        .collect::<Vec<_>>();
    let english = xiv_gen_db::data();
    let recipes = targets
        .iter()
        .filter_map(|&(rid, _)| {
            let recipe = english.recipes.get(&xiv_gen::RecipeId(rid))?;
            Some((recipe.item_result, rid))
        })
        .collect::<BTreeMap<_, _>>();
    let prices = &prices;
    let market = market.as_str();
    let equipment_heading = if is_en {
        "Equipment"
    } else {
        td_string!(locale, search_type_job_equipment)
    };
    let equipment_hint = if is_en {
        "Best price includes either quality. Partial totals show the number priced."
    } else {
        td_string!(locale, job_set_detail_tool_context)
    };
    let add_set_label = if is_en {
        "Add gear set"
    } else {
        td_string!(locale, job_set_detail_add_set_button)
    };
    let item_col = td_string!(locale, item);
    let slot_col = if is_en {
        "Slot"
    } else {
        td_string!(locale, filter_category_label)
    };
    let world_col = if is_en {
        "Best world"
    } else {
        td_string!(locale, world)
    };
    let best_col = if is_en {
        "Best"
    } else {
        td_string!(locale, price)
    };
    let hq_col = td_string!(locale, hq);
    let recipe_col = if is_en {
        "Recipe"
    } else {
        td_string!(locale, search_type_recipe)
    };
    let set_total_label = if is_en {
        "Set total"
    } else {
        td_string!(locale, job_set_detail_set_total)
    };
    let materials_heading = if is_en {
        "Materials"
    } else {
        td_string!(locale, job_set_detail_materials_heading)
    };
    let on_hand_label = if is_en {
        "On hand"
    } else {
        td_string!(locale, on_hand_heading)
    };
    let apply_owned_label = if is_en {
        "Apply on-hand items"
    } else {
        td_string!(locale, recipe_analyzer_filter_use_on_hand_label)
    };
    let materials_hint = if is_en {
        "One recipe per craftable piece. Based on the cheapest listed units, before taxes. Subcrafts and travel are available in the project."
    } else {
        td_string!(locale, job_set_detail_materials_desc)
    };
    let crystals_heading = if is_en {
        "Crystals, shards and clusters"
    } else {
        td_string!(locale, job_set_detail_materials_crystals)
    };
    let ingredients_heading = if is_en {
        "Ingredients"
    } else {
        td_string!(locale, lists_workspace_ingredients)
    };
    let add_crystals_label = if is_en {
        "Add crystals"
    } else {
        td_string!(locale, job_set_detail_add_materials_button)
    };
    let add_ingredients_label = if is_en {
        "Add ingredients"
    } else {
        td_string!(locale, job_set_detail_add_materials_button)
    };
    let material_col = if is_en {
        "Material"
    } else {
        td_string!(locale, recipe_breakdown_col_ingredient)
    };
    let need_col = if is_en {
        "Need"
    } else {
        td_string!(locale, lists_workspace_needed)
    };
    let to_buy_col = if is_en {
        "To buy"
    } else {
        td_string!(locale, list_view_remaining)
    };
    let unit_col = if is_en {
        "Unit"
    } else {
        td_string!(locale, recipe_breakdown_col_unit)
    };
    let total_col = if is_en {
        "Total"
    } else {
        td_string!(locale, recipe_breakdown_col_total)
    };
    let subtotal_label = if is_en {
        "Subtotal"
    } else {
        td_string!(locale, recipe_breakdown_col_total)
    };
    let with_crystals_label = if is_en {
        "With crystals"
    } else {
        td_string!(locale, job_set_detail_materials_total_with_crystals)
    };
    let cx = &Cx::new();
    Some(view!{
        <section id="tc-pieces">
            <div class="tc-title">
                <h2>(equipment_heading)</h2>
                <span class="tc-dim">(equipment_hint)</span>
            </div>
            for book in &columns{
                if book.prices.is_none(){
                    if is_en {
                        <p class="tc-note" role="alert">"Couldn’t load prices in "(book.name)". Reload to retry."</p>
                    } else {
                        <p class="tc-note" role="alert">(td_string!(locale, guest_workspace_prices_failed))" ("(book.name)")"</p>
                    }
                }
            }
            <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">(add_set_label)</button>
            <div class="tc-scroll" role="region" tabindex="0" aria-label=(if is_en { "Equipment prices" } else { equipment_heading })>
                <table class="tc-compact" data-list-batch="true">
                    <thead><tr>
                        <th>(item_col)</th><th>(slot_col)</th><th>(world_col)</th>
                        for book in &columns{<th>(book.name)" · "(best_col)</th><th>(book.name)" · "(hq_col)</th>}
                        <th>(recipe_col)</th>
                    </tr></thead>
                    <tbody>
                        for piece in &group.items{
                            let piece_name = i18n::item_name_in(data, piece.id.0);
                            let slot = if is_en {
                                slot_label_from_name(&piece.name).unwrap_or("—")
                            } else {
                                data.items
                                    .get(&piece.id)
                                    .or_else(|| english.items.get(&piece.id))
                                    .and_then(|item| i18n::item_category_name_in(data, item))
                                    .unwrap_or("—")
                            };
                            <tr><th scope="row" data-list-item=(piece.id.0) data-list-quality=(list_quality(piece.id.0,None))>
                                <div class="tc-list-choice"><a href=(shell::nav_href(format!("/item/{market}/{}",piece.id.0),lang))><img alt="" width="28" height="28" loading="lazy" src=(icon(piece.id.0))>(piece_name)</a><button (crate::topcoat::add_action_in(cx, locale, data, piece.id.0))></button></div>
                            </th>
                            <td data-column=(slot_col)>(slot)</td>
                            <td data-column=(world_col)>(prices.best(piece.id.0,false).map(|v|world_name_by_id(&state.world_helper,v.world_id)).unwrap_or("—".into()))</td>
                            for book in &columns{
                                for hq in [false,true]{cost(label:format!("{} · {}",book.name,if hq{hq_col}else{best_col}),value:book.total(locale, std::iter::once((piece.id.0,1)),hq))}
                            }
                            <td data-column=(recipe_col)>
                                if let Some(id)=recipes.get(&piece.id.0){<a href=(shell::nav_href(format!("/recipe/{id}?world={market}"),lang))>"#"(id)</a>}
                                else{"—"}
                            </td></tr>
                        }
                    </tbody>
                    <tfoot><tr><th>(set_total_label)</th><td></td><td></td>
                        for book in &columns{
                            for hq in [false,true]{cost(label:format!("{} · {}",book.name,if hq{hq_col}else{best_col}),value:book.total(locale, group.items.iter().map(|p|(p.id.0,1)),hq))}
                        }
                        <td></td>
                    </tr></tfoot>
                </table>
            </div>
        </section>
        if !materials.is_empty(){
            <section id="tc-set-materials">
                <div class="tc-title">
                    <h2>(materials_heading)</h2>
                    <div class="tc-controls">
                        <button hidden="hidden" type="button" data-stock-open="true">(on_hand_label)</button>
                        <button hidden="hidden" type="button" id="tc-set-owned">(apply_owned_label)</button>
                    </div>
                </div>
                <p class="tc-dim">(materials_hint)</p>
                <p id="tc-gear-note" role="status"></p>
                for include_shards in [false,true]{
                    if materials.iter().any(|m|m.is_shard==include_shards){
                        <h3>(if include_shards{crystals_heading}else{ingredients_heading})</h3>
                        <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">(if include_shards{add_crystals_label}else{add_ingredients_label})</button>
                        <div class="tc-scroll" role="region" tabindex="0" aria-label=(if include_shards { if is_en { "Crystal prices" } else { crystals_heading } } else if is_en { "Ingredient prices" } else { ingredients_heading })>
                            <table class="tc-compact" data-list-batch="true">
                                <thead><tr><th>(material_col)</th><th>(need_col)</th><th>(to_buy_col)</th>
                                    for book in &columns{<th>(book.name)" · "(unit_col)</th><th>(book.name)" · "(total_col)</th>}
                                </tr></thead>
                                <tbody>
                                    for m in materials.iter().filter(|v|v.is_shard==include_shards){
                                        <tr data-amount=(m.amount)>
                                            <th scope="row" data-list-item=(m.id.0) data-list-quantity=(m.amount) data-list-quality=(list_quality(m.id.0,None))>
                                                <div class="tc-list-choice"><a href=(shell::nav_href(format!("/item/{market}/{}",m.id.0),lang))><img alt="" width="28" height="28" loading="lazy" src=(icon(m.id.0))>(&m.name)</a><button (crate::topcoat::add_action_in(cx, locale, data, m.id.0))></button></div>
                                            </th>
                                            <td data-column=(need_col)>(i18n::gil_in(locale, m.amount))</td><td data-column=(to_buy_col) data-remaining="true">(i18n::gil_in(locale, m.amount))</td>
                                            for book in &columns{
                                                if let Some(row)=book.best(m.id.0,false){
                                                    <td class="tc-gil" data-column=(format!("{} · {unit_col}",book.name)) data-price=(row.price)>(i18n::gil_in(locale, row.price))</td>
                                                    <td class="tc-gil" data-column=(format!("{} · {total_col}",book.name))>(i18n::gil_in(locale, i64::from(row.price)*i64::from(m.amount)))</td>
                                                }else{<td data-column=(format!("{} · {unit_col}",book.name)) data-price="">"—"</td><td data-column=(format!("{} · {total_col}",book.name))>"—"</td>}
                                            }
                                        </tr>
                                    }
                                </tbody>
                                <tfoot><tr><th>(subtotal_label)</th><td></td><td></td>
                                    for book in &columns{
                                        <td></td>
                                        cost(label:book.name.to_string(),value:book.total(locale, materials.iter().filter(|m|m.is_shard==include_shards).map(|m|(m.id.0,m.amount)),false))
                                    }
                                </tr></tfoot>
                            </table>
                        </div>
                    }
                }
                <dl class="tc-stats">
                    for book in &columns{
                        <div><dt>(book.name)" · "(with_crystals_label)</dt>
                            <dd class="tc-gil">(book.total(locale, materials.iter().map(|m|(m.id.0,m.amount)),false))</dd>
                        </div>
                    }
                </dl>
            </section>
        }
    }.single().await.ok()?.render(cx))
}

fn request(targets: &[(i32, i32)]) -> AddCraftTargetsRequest {
    AddCraftTargetsRequest {
        targets: targets
            .iter()
            .map(|&(recipe_id, count)| AddCraftTarget { recipe_id, count })
            .collect(),
        ..Default::default()
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Save {
    lang: Option<String>,
    viewer: u64,
    list: i32,
    market: String,
}

pub(crate) async fn save(
    State(state): State<WebState>,
    Path((job, level)): Path<(String, i32)>,
    user: AuthDiscordUser,
    headers: HeaderMap,
    Form(input): Form<Save>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none()
        || ultros_server_core::lists_readonly::lists_readonly()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let data = xiv_gen_db::data();
    let Some(abbr) = resolve_job(data, &job) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some((abbr, groups)) = ultros_app::marketable_job_sets(data, &abbr) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(group) = groups.into_iter().find(|g| g.ilvl == level) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(scope) = state.world_helper.lookup_world_by_name(&input.market) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let request = request(&aggregate_set_targets(&group, &data.recipes));
    if user.id == input.viewer
        && crate::web::post_targets_to_list(
            State(state.list_sync.clone()),
            Path(input.list),
            user,
            axum::Json(request),
        )
        .await
        .is_ok()
    {
        return shell::form_redirect(
            &format!("/list/{}?mode=build&status=saved", input.list),
            input.lang.as_deref(),
        )
        .into_response();
    }
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("market", scope.get_name())
        .finish();
    shell::form_redirect(
        &format!("/items/jobset/{abbr}/set/{level}?{query}&save=1&status=failed#tc-set-save"),
        input.lang.as_deref(),
    )
    .into_response()
}
