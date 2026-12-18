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
    response::{IntoResponse, Redirect, Response},
};
use ultros_api_types::{
    cheapest_listings::{CheapestListingData, CheapestListingsMap},
    list::{AddCraftTarget, AddCraftTargetsRequest, ListPermission},
};
use ultros_app::{
    JobSetGroup, MaterialEntry, aggregate_set_targets, materials_for_targets, slot_label_from_name,
};

pub(super) async fn detail(
    site: &Site<'_>,
    user: Option<&UserData>,
    abbr: &str,
    group: JobSetGroup,
    market: &str,
) -> Option<Page> {
    let data = xiv_gen_db::data();
    let targets = aggregate_set_targets(&group, &data.recipes);
    let materials = materials_for_targets(&targets, &data.recipes, &data.items);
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
    let title = format!("{} · IL {level}", group.stem);
    let heading = title.as_str();
    let home = site.home.filter(|name| *name != market);
    let total = group.items.len();
    let content = markup! {
        <section id="tc-set">
            <div class="tc-title">
                <div>
                    <a href=(format!("/items/jobset/{abbr}?market={market}"))>"← "(abbr)" gear sets"</a>
                    <h1>(heading)</h1>
                    <span class="tc-dim">(total)" pieces · "(craftable)" craftable"
                        if let Some(equip)=group.level_equip{" · Requires level "(equip)}
                    </span>
                </div>
                <form method="get" class="tc-controls">
                    <label>"Market"<select name="market" data-place="true">
                        for region in &site.state.world_helper.world_data().regions {
                            <optgroup label=(&region.name)>
                                <option value=(&region.name) selected=(region.name==market)>(&region.name)" · Region"</option>
                                for dc in &region.datacenters {
                                    <option value=(&dc.name) selected=(dc.name==market)>(&dc.name)" · DC"</option>
                                    for w in &dc.worlds{<option value=(&w.name) selected=(w.name==market)>(&w.name)</option>}
                                }
                            </optgroup>
                        }
                    </select></label>
                    <button type="submit">"Update"</button>
                </form>
            </div>
            if craftable>0{
                <nav class="tc-tabs" aria-label="Gear set">
                    <a href="#tc-pieces">"Equipment"</a>
                    <a href="#tc-set-materials">"Materials · "(material_count)</a>
                    <a href=(format!("{}#tc-set-save",q.url(&[("save","1"),("status","")])))>"Save crafting project"</a>
                </nav>
            }
            if save && craftable>0{
                <section id="tc-set-save">
                    <h2>"Create crafting targets"</h2>
                    <p>"Add one target for each craftable piece. Shared materials are grouped using the destination list’s crafting options."</p>
                    if !q.get("status").is_empty(){<p role="alert">"Couldn’t add targets. Check the signed-in account and list permissions."</p>}
                    if let Some(account)=viewer{
                        if lists.is_empty(){<a href="/list">"Create a writable list"</a>}
                        else{
                            <form class="tc-controls" method="post" action=(format!("/market-beta/gear/{abbr}/{level}/save"))>
                                <input type="hidden" name="viewer" value=(account.id)>
                                <input type="hidden" name="market" value=(market)>
                                <label>"Account list"<select name="list" required="required">
                                    <option value="">"Choose list"</option>
                                    for option in &lists{<option value=(option.list.id)>(&option.list.name)</option>}
                                </select></label>
                                <button type="submit">"Add "(craftable)" targets"</button>
                                <a href=(q.url(&[("save",""),("status","")]))>"Cancel"</a>
                            </form>
                        }
                    }else{
                        <a href=(format!("/login?next=/items/jobset/{abbr}/set/{level}"))>"Sign in to save an account project"</a>
                    }
                    if let Some(input)=local_request{
                        <div class="tc-device-targets" data-craft-request=(input)>
                            <a href=(q.url(&[("full","1")]))>"Save a project on this device"</a>
                        </div>
                    }
                    <p id="tc-set-status" role="status"></p>
                </section>
            }
        </section>
    };
    let mut page = site.page(
        title,
        format!("{abbr} equipment and crafting prices for {market}."),
        content,
    );
    page.styles = &["gear"];
    page.placement = Placement::Gear;
    let state = site.state.clone();
    let market = market.to_owned();
    let home = home.map(str::to_owned);
    page.deferred = Some(
        async move {
            render(&state, group, targets, materials, market, home)
                .await
                .unwrap_or_else(|| {
                    "<p role=\"alert\">Unable to load gear prices. Reload to retry.</p>".to_owned()
                })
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

    fn total(&self, items: impl Iterator<Item = (i32, i32)>, hq: bool) -> String {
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
            gil(sum)
        } else {
            format!("{} ({priced}/{n})", gil(sum))
        }
    }
}

#[component]
async fn cost(cx: &Cx, value: String, label: String) -> ::topcoat::Result<impl View> {
    Ok(view! {<td data-column=(label) class=(if value=="—"{"tc-dim"}else{"tc-gil"})>(value)</td>})
}

async fn render(
    state: &WebState,
    group: JobSetGroup,
    targets: Vec<(i32, i32)>,
    materials: Vec<MaterialEntry>,
    market: String,
    home: Option<String>,
) -> Option<String> {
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
    let recipes = targets
        .iter()
        .filter_map(|&(rid, _)| {
            let recipe = xiv_gen_db::data().recipes.get(&xiv_gen::RecipeId(rid))?;
            Some((recipe.item_result, rid))
        })
        .collect::<BTreeMap<_, _>>();
    let prices = &prices;
    let market = market.as_str();
    let cx = &Cx::new();
    Some(view!{
        <section id="tc-pieces">
            <div class="tc-title">
                <h2>"Equipment"</h2>
                <span class="tc-dim">"Best price includes either quality. Partial totals show the number priced."</span>
            </div>
            for book in &columns{
                if book.prices.is_none(){<p class="tc-note" role="alert">"Couldn’t load prices in "(book.name)". Reload to retry."</p>}
            }
            <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">"Add gear set"</button>
            <div class="tc-scroll" role="region" tabindex="0" aria-label="Equipment prices">
                <table class="tc-compact" data-list-batch="true">
                    <thead><tr>
                        <th>"Item"</th><th>"Slot"</th><th>"Best world"</th>
                        for book in &columns{<th>(book.name)" · Best"</th><th>(book.name)" · HQ"</th>}
                        <th>"Recipe"</th>
                    </tr></thead>
                    <tbody>
                        for piece in &group.items{
                            <tr><th scope="row" data-list-item=(piece.id.0) data-list-quality=(list_quality(piece.id.0,None))>
                                <div class="tc-list-choice"><a href=(format!("/item/{market}/{}",piece.id.0))><img alt="" width="28" height="28" loading="lazy" src=(icon(piece.id.0))>(&piece.name)</a><button (crate::topcoat::add_action(cx,piece.id.0))></button></div>
                            </th>
                            <td data-column="Slot">(slot_label_from_name(&piece.name).unwrap_or("—"))</td>
                            <td data-column="Best world">(prices.best(piece.id.0,false).map(|v|world_name_by_id(&state.world_helper,v.world_id)).unwrap_or("—".into()))</td>
                            for book in &columns{
                                for hq in [false,true]{cost(label:format!("{} · {}",book.name,if hq{"HQ"}else{"Best"}),value:book.total(std::iter::once((piece.id.0,1)),hq))}
                            }
                            <td data-column="Recipe">
                                if let Some(id)=recipes.get(&piece.id.0){<a href=(format!("/recipe/{id}?world={market}"))>"#"(id)</a>}
                                else{"—"}
                            </td></tr>
                        }
                    </tbody>
                    <tfoot><tr><th>"Set total"</th><td></td><td></td>
                        for book in &columns{
                            for hq in [false,true]{cost(label:format!("{} · {}",book.name,if hq{"HQ"}else{"Best"}),value:book.total(group.items.iter().map(|p|(p.id.0,1)),hq))}
                        }
                        <td></td>
                    </tr></tfoot>
                </table>
            </div>
        </section>
        if !materials.is_empty(){
            <section id="tc-set-materials">
                <div class="tc-title">
                    <h2>"Materials"</h2>
                    <div class="tc-controls">
                        <button hidden="hidden" type="button" data-stock-open="true">"On hand"</button>
                        <button hidden="hidden" type="button" id="tc-set-owned">"Apply on-hand items"</button>
                    </div>
                </div>
                <p class="tc-dim">"One recipe per craftable piece. Based on the cheapest listed units, before taxes. Subcrafts and travel are available in the project."</p>
                <p id="tc-gear-note" role="status"></p>
                for include_shards in [false,true]{
                    if materials.iter().any(|m|m.is_shard==include_shards){
                        <h3>(if include_shards{"Crystals, shards and clusters"}else{"Ingredients"})</h3>
                        <button type="button" class="tc-view-button tc-list-batch" aria-haspopup="dialog">(if include_shards{"Add crystals"}else{"Add ingredients"})</button>
                        <div class="tc-scroll" role="region" tabindex="0" aria-label=(if include_shards{"Crystal prices"}else{"Ingredient prices"})>
                            <table class="tc-compact" data-list-batch="true">
                                <thead><tr><th>"Material"</th><th>"Need"</th><th>"To buy"</th>
                                    for book in &columns{<th>(book.name)" · Unit"</th><th>(book.name)" · Total"</th>}
                                </tr></thead>
                                <tbody>
                                    for m in materials.iter().filter(|v|v.is_shard==include_shards){
                                        <tr data-amount=(m.amount)>
                                            <th scope="row" data-list-item=(m.id.0) data-list-quantity=(m.amount) data-list-quality=(list_quality(m.id.0,None))>
                                                <div class="tc-list-choice"><a href=(format!("/item/{market}/{}",m.id.0))><img alt="" width="28" height="28" loading="lazy" src=(icon(m.id.0))>(&m.name)</a><button (crate::topcoat::add_action(cx,m.id.0))></button></div>
                                            </th>
                                            <td data-column="Need">(gil(m.amount))</td><td data-column="To buy" data-remaining="true">(gil(m.amount))</td>
                                            for book in &columns{
                                                if let Some(row)=book.best(m.id.0,false){
                                                    <td class="tc-gil" data-column=(format!("{} · Unit",book.name)) data-price=(row.price)>(gil(row.price))</td>
                                                    <td class="tc-gil" data-column=(format!("{} · Total",book.name))>(gil(i64::from(row.price)*i64::from(m.amount)))</td>
                                                }else{<td data-column=(format!("{} · Unit",book.name)) data-price="">"—"</td><td data-column=(format!("{} · Total",book.name))>"—"</td>}
                                            }
                                        </tr>
                                    }
                                </tbody>
                                <tfoot><tr><th>"Subtotal"</th><td></td><td></td>
                                    for book in &columns{
                                        <td></td>
                                        cost(label:book.name.to_string(),value:book.total(materials.iter().filter(|m|m.is_shard==include_shards).map(|m|(m.id.0,m.amount)),false))
                                    }
                                </tr></tfoot>
                            </table>
                        </div>
                    }
                }
                <dl class="tc-stats">
                    for book in &columns{
                        <div><dt>(book.name)" · With crystals"</dt>
                            <dd class="tc-gil">(book.total(materials.iter().map(|m|(m.id.0,m.amount)),false))</dd>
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
    let Some((abbr, groups)) = ultros_app::marketable_job_sets(data, &job) else {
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
        return Redirect::to(&format!("/list/{}?mode=build&status=saved", input.list))
            .into_response();
    }
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("market", scope.get_name())
        .finish();
    Redirect::to(&format!(
        "/items/jobset/{abbr}/set/{level}?{query}&save=1&status=failed#tc-set-save"
    ))
    .into_response()
}
