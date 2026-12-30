//! Whole-stack recipe planning. Keep links compatible with the interactive
//! planner and run its existing cost/route engine once per requested quote.
use super::*;
use crate::web::agent::{
    is_shard_item, recipes_by_output, shared_heavy_semaphore, vendor_price_map,
};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use axum::{
    Form, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use std::{collections::BTreeSet, sync::OnceLock};
use ultros_api_types::{
    list::ListPermission,
    world::World,
    world_helper::{AnyResult, AnySelector},
};
use ultros_app::{
    craft_options::{COOKIE_NAME, CraftOptions},
    i18n::{Locale, td_string},
    planner_inputs as links,
};
use ultros_calc::{
    recipe_planner::{self as planner, Material, Offer, Recipe, RouteContext},
    recipe_work as work,
};
use xiv_gen::ItemId;

mod results;
const MATERIAL_LIMIT: usize = 128;
pub(super) const MAX_UNITS: i64 = 9999;

fn catalog() -> &'static BTreeMap<i32, Recipe> {
    static RECIPES: OnceLock<BTreeMap<i32, Recipe>> = OnceLock::new();
    RECIPES.get_or_init(|| links::catalog(xiv_gen_db::data()))
}

fn crystals() -> &'static BTreeSet<i32> {
    static CRYSTALS: OnceLock<BTreeSet<i32>> = OnceLock::new();
    CRYSTALS.get_or_init(|| {
        xiv_gen_db::data()
            .items
            .keys()
            .filter(|id| is_shard_item(**id))
            .map(|id| id.0)
            .collect()
    })
}

pub(super) fn flag(q: &Query, key: &str, default: bool) -> bool {
    match q.get(key) {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => default,
    }
}

pub(super) fn valid(q: &Query) -> bool {
    q.supports(&[
        "quantity",
        "world",
        "buy-scope",
        "craft",
        "owned",
        "require-hq",
        "include-vendors",
        "output-source",
        "output-hq",
        "shards-exclude",
        "visits",
        "route",
        "unavailable",
        "subcrafts",
        "save",
        "project",
        "stock",
        "purchases",
        "world-cost",
        "dc-cost",
    ]) && matches!(q.get("buy-scope"), "" | "world" | "datacenter" | "region")
        && matches!(q.get("output-source"), "" | "craft" | "buy")
        && ["owned", "craft", "unavailable"]
            .iter()
            .all(|key| q.get(key).split(',').count() <= MATERIAL_LIMIT)
        && [
            "require-hq",
            "include-vendors",
            "output-hq",
            "shards-exclude",
            "subcrafts",
            "stock",
            "purchases",
        ]
        .iter()
        .all(|key| matches!(q.get(key), "" | "0" | "1" | "true" | "false"))
}

struct Plan {
    locale: Locale,
    query: Query,
    root: &'static Recipe,
    quantity: i64,
    home: i32,
    world: String,
    scope: String,
    kind: &'static str,
    vendors: bool,
    exclude: bool,
    buy: bool,
    input_hq: bool,
    output_hq: bool,
    weights: planner::TravelWeights,
}

pub(super) fn can_hq(item: i32) -> bool {
    xiv_gen_db::data()
        .items
        .get(&ItemId(item))
        .is_some_and(|i| i.can_be_hq)
}

/// Prefer the player's actual starting world when a link names a whole DC or region.
pub(super) fn starting_world<'a>(scope: AnyResult<'a>, home: Option<&str>) -> Option<&'a World> {
    home.and_then(|name| {
        scope
            .all_worlds()
            .find(|w| w.name.eq_ignore_ascii_case(name))
    })
    .or_else(|| scope.all_worlds().next())
}

pub(super) fn per_unit(total: i64, quantity: i64) -> i64 {
    total / quantity + i64::from(total % quantity != 0)
}

fn analyzer_link(world: &str, q: &Query) -> String {
    // Match the Classic recipe return link. Keep allocations, receipts and
    // planner-only options out of the analyzer's query.
    let filters = Query::default().url(&[
        ("buy-scope", q.get("buy-scope")),
        ("require-hq", q.get("require-hq")),
        ("subcrafts", q.get("subcrafts")),
        ("shards-exclude", q.get("shards-exclude")),
    ]);
    q.nav(format!("/recipe-analyzer/{world}{filters}"))
        .into_owned()
}

impl Plan {
    fn new(
        state: &WebState,
        mut q: Query,
        id: i32,
        home: Option<&str>,
        headers: &HeaderMap,
        locale: Locale,
    ) -> Option<Self> {
        if !valid(&q) {
            return None;
        }
        let root = catalog()
            .get(&id)
            .filter(|r| r.output > 0 && r.yield_amount > 0)?;
        let helper = &state.world_helper;
        let selected = if q.get("world").is_empty() {
            home
        } else {
            Some(q.get("world"))
        };
        let chosen = selected.and_then(|name| helper.lookup_world_by_name(name));
        let world = if let Some(scope) = chosen {
            starting_world(scope, home)?
        } else {
            helper.iter().find_map(|w| w.as_world())?
        };
        let kind = match q.get("buy-scope") {
            "world" => "world",
            "region" => "region",
            "" if chosen.as_ref().is_some_and(|x| x.as_region().is_some()) => "region",
            _ => "datacenter",
        };
        let scope = match kind {
            "world" => world.name.clone(),
            "region" => helper.get_region(world.into()).name.clone(),
            _ => helper
                .lookup_selector(AnySelector::Datacenter(world.datacenter_id))?
                .get_name()
                .to_owned(),
        };
        q.0.insert("world".into(), world.name.clone());
        q.0.insert("buy-scope".into(), kind.into());
        let options = cookie(headers, COOKIE_NAME)
            .and_then(|v| v.parse::<CraftOptions>().ok())
            .unwrap_or_default();
        let default = options.travel_weights();
        let cost = |key: &str, fallback| {
            q.get(key)
                .parse::<i64>()
                .unwrap_or(fallback)
                .clamp(0, ultros_app::craft_options::MAX_HOP_GIL)
        };
        let weights = planner::TravelWeights {
            world_hop: cost("world-cost", default.world_hop),
            dc_hop: cost("dc-cost", default.dc_hop),
        };
        let quantity = q
            .get("quantity")
            .parse::<i64>()
            .unwrap_or(1)
            .clamp(1, MAX_UNITS);
        let exclude = flag(&q, "shards-exclude", options.exclude_shards);
        q.0.insert("shards-exclude".into(), exclude.to_string());
        Some(Self {
            locale,
            root,
            quantity,
            home: world.id,
            world: world.name.clone(),
            scope,
            kind,
            exclude,
            weights,
            vendors: flag(&q, "include-vendors", true),
            buy: q.get("output-source") == "buy",
            input_hq: flag(&q, "require-hq", false),
            output_hq: flag(&q, "output-hq", false) && can_hq(root.output),
            query: q,
        })
    }

    fn quality(&self, item: i32) -> Option<bool> {
        links::plan_quality(
            item,
            self.root.output,
            self.output_hq,
            self.input_hq,
            can_hq(item),
        )
    }

    fn expand(&self, stock: &inventory::Stock) -> Result<Vec<Material>, String> {
        let q = &self.query;
        let choices = links::pairs(Some(q.get("craft").into()))
            .into_iter()
            .filter_map(|(i, v)| i32::try_from(v).ok().map(|n| (i, n)))
            .collect();
        let mut owned = links::pairs(Some(q.get("owned").into()));
        if flag(q, "stock", false) {
            for (&id, &qty) in stock {
                owned.entry(id).or_insert(i64::from(qty));
            }
        }
        let all = BTreeSet::new();
        planner::expand(
            self.root,
            self.quantity,
            catalog(),
            &choices,
            &owned,
            if self.exclude { crystals() } else { &all },
        )
    }

    fn link(&self, changes: &[(&str, &str)], anchor: &str) -> String {
        let mut params = Vec::from(changes);
        params.extend([("save", ""), ("project", "")]);
        format!("{}#{anchor}", self.query.url(&params))
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PrivatePlan {
    #[serde(default)]
    stock: inventory::Stock,
    #[serde(default)]
    purchases: Vec<Paid>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Paid {
    id: String,
    item: i32,
    world: i32,
    price: i64,
    quantity: i64,
    #[serde(default)]
    hq: bool,
}

fn bind_purchases(
    items: &[Material],
    input: Vec<Paid>,
    region_worlds: &[i32],
) -> Option<BTreeMap<i32, Vec<Offer>>> {
    let leaves = items
        .iter()
        .filter(|i| i.recipe.is_none() && i.remaining() > 0)
        .map(|i| i.item)
        .collect::<BTreeSet<_>>();
    let mut bound = BTreeMap::<i32, Vec<Offer>>::new();
    let mut seen = BTreeSet::new();
    for paid in input {
        let id = paid.id.parse::<i64>().ok()?;
        if id <= 0
            || !seen.insert((paid.item, id))
            || !(1..=9999).contains(&paid.quantity)
            || !(1..=i64::from(i32::MAX)).contains(&paid.price)
        {
            return None;
        }
        if leaves.contains(&paid.item) && region_worlds.contains(&paid.world) {
            bound.entry(paid.item).or_default().push(Offer {
                id,
                world: paid.world,
                quantity: paid.quantity,
                price: paid.price,
            });
        }
    }
    Some(bound)
}

async fn calculate(state: &WebState, plan: Plan, private: PrivatePlan) -> Option<String> {
    let craft = match plan.expand(&private.stock) {
        Ok(rows) => Some(rows),
        // A stale or cyclic subcraft only invalidates the comparison when
        // the shopping target is the finished item.
        Err(_) if plan.buy => None,
        Err(message) => {
            let reset_label = if plan.locale == Locale::en {
                "Reset subcrafts"
            } else {
                td_string!(plan.locale, recipe_planner_reset_defaults)
            };
            return Some(markup! {
                <div id="tc-plan-results"><p class="tc-note" role="alert">(message)" "<a href=(plan.link(&[("craft","")],"tc-plan"))>(reset_label)</a></p></div>
            });
        }
    };
    let mut ids = craft
        .iter()
        .flatten()
        .filter(|m| m.recipe.is_none() && m.remaining() > 0)
        .map(|m| m.item)
        .collect::<Vec<_>>();
    ids.push(plan.root.output);
    let (materials, craft_materials) = if plan.buy {
        (links::output_demand(plan.root.output, plan.quantity), craft)
    } else {
        (craft?, None)
    };
    let scope = state.world_helper.lookup_world_by_name(&plan.scope)?;
    let worlds = scope.all_worlds().map(|w| w.id).collect::<Vec<_>>();
    let bought_quality = private
        .purchases
        .iter()
        .filter_map(|p| p.id.parse::<i64>().ok().map(|id| ((p.item, id), p.hq)))
        .collect::<Vec<_>>();
    // Narrowing the market limits new offers only. A stack already bought
    // anywhere in this starting world's region still counts toward demand.
    let locked = if private.purchases.is_empty() {
        BTreeMap::new()
    } else {
        let region = state.world_helper.get_region(scope);
        let region_worlds = AnyResult::Region(region)
            .all_worlds()
            .map(|w| w.id)
            .collect::<Vec<_>>();
        bind_purchases(&materials, private.purchases, &region_worlds)?
    };
    let permit = shared_heavy_semaphore()
        .clone()
        .acquire_owned()
        .await
        .ok()?;
    // One bounded query, independent of the number of stops. Skip the
    // retainer join and recent sales from the general listing endpoint.
    let listings = state
        .db
        .get_listings_for_items_in_worlds(&worlds, &ids)
        .await
        .ok()?;
    let helper = state.world_helper.clone();
    let (plan, materials, calculation, high_quality) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut high_quality = BTreeSet::new();
        let mut offers = BTreeMap::<i32, Vec<Offer>>::new();
        for row in listings {
            if row.price_per_unit > 0
                && row.quantity > 0
                && plan.quality(row.item_id).is_none_or(|hq| hq == row.hq)
            {
                if row.hq {
                    high_quality.insert((row.item_id, row.id));
                }
                offers.entry(row.item_id).or_default().push(Offer {
                    id: row.id,
                    world: row.world_id,
                    quantity: i64::from(row.quantity),
                    price: i64::from(row.price_per_unit),
                });
            }
        }
        for (key, hq) in bought_quality {
            if hq {
                high_quality.insert(key);
            } else {
                high_quality.remove(&key);
            }
        }
        let vendors = if plan.vendors {
            ids.into_iter()
                .filter(|&item| plan.quality(item) != Some(true))
                .filter_map(|i| vendor_price_map().get(&i).map(|&p| (i, i64::from(p))))
                .collect()
        } else {
            BTreeMap::new()
        };
        let context = RouteContext {
            home: plan.home,
            datacenters: helper
                .world_data()
                .regions
                .iter()
                .flat_map(|r| &r.datacenters)
                .flat_map(|d| &d.worlds)
                .map(|w| (w.id, w.datacenter_id))
                .collect(),
            locked,
            unavailable: links::pair_set(Some(plan.query.get("unavailable").into())),
            weights: plan.weights,
        };
        let finished = Some(work::FinishedInput {
            item: plan.root.output,
            quantity: plan.quantity,
            offers: offers.get(&plan.root.output).cloned().unwrap_or_default(),
        });
        let output = work::compute(work::Request {
            materials: materials.clone(),
            offers,
            vendors,
            context,
            finished,
            route: links::route_set(Some(plan.query.get("route"))),
            visits: plan.query.get("visits").parse().ok(),
            buy_output: plan.buy,
            craft_materials,
        });
        (plan, materials, output, high_quality)
    })
    .await
    .ok()?;
    results::render(&plan, &materials, &calculation, state, &high_quality).await
}

pub(super) async fn quote(
    state: &WebState,
    id: i32,
    headers: &HeaderMap,
    uri: &Uri,
    input: PrivatePlan,
) -> Option<String> {
    if input.purchases.len() > 512 || !inventory::valid(&input.stock) {
        return None;
    }
    let q = Query::parse(uri);
    let locale = i18n::resolve_locale(&q, headers, "");
    let plan = Plan::new(state, q, id, None, headers, locale)?;
    calculate(state, plan, input).await
}

/// Changes to a public plan are ordinary forms. Private counts are never
/// submitted to this handler, only explicitly edited link parameters.
pub(crate) async fn adjust(
    Path(id): Path<i32>,
    headers: HeaderMap,
    uri: Uri,
    Form(fields): Form<BTreeMap<String, String>>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut q = Query::parse(&uri);
    if !valid(&q) || !catalog().contains_key(&id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut owned = links::pairs(Some(q.get("owned").into()));
    let mut craft = links::pairs(Some(q.get("craft").into()));
    for (key, raw) in fields {
        let Some((kind, item)) = key.split_once('_') else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let Some(item) = item.parse::<i32>().ok().filter(|n| *n > 0) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let raw = if raw.is_empty() && kind == "qty" {
            "0"
        } else {
            raw.as_str()
        };
        let Some(value) = raw
            .parse::<i64>()
            .ok()
            .filter(|n| (0..=1_000_000_000).contains(n))
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let map = match kind {
            "qty" => &mut owned,
            "make"
                if value == 0
                    || catalog()
                        .get(&(value as i32))
                        .is_some_and(|r| r.output == item) =>
            {
                &mut craft
            }
            _ => return StatusCode::BAD_REQUEST.into_response(),
        };
        if value == 0 {
            map.remove(&item);
        } else {
            map.insert(item, value);
        }
    }
    for (key, map) in [("owned", owned), ("craft", craft)] {
        if map.len() > MATERIAL_LIMIT {
            return StatusCode::BAD_REQUEST.into_response();
        }
        if map.is_empty() {
            q.0.remove(key);
        } else {
            q.0.insert(
                key.to_owned(),
                map.iter()
                    .map(|(i, n)| format!("{i}:{n}"))
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
    }
    Redirect::to(&format!(
        "/recipe/{id}{}#tc-plan-materials",
        q.url(&[("project", ""), ("save", "")])
    ))
    .into_response()
}

#[derive(serde::Deserialize)]
pub(crate) struct Save {
    viewer: u64,
    list: i32,
}

pub(crate) async fn save(
    State(state): State<WebState>,
    State(sync): State<crate::lists::ListSync>,
    Path(id): Path<i32>,
    user: crate::web::oauth::AuthDiscordUser,
    headers: HeaderMap,
    uri: Uri,
    Form(input): Form<Save>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let q = Query::parse(&uri);
    let locale = i18n::resolve_locale(&q, &headers, "");
    let Some(plan) = Plan::new(&state, q, id, None, &headers, locale) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let q = &plan.query;
    let result = if input.viewer != user.id {
        "changed"
    } else if plan.buy || plan.expand(&inventory::Stock::new()).is_err() {
        "invalid"
    } else {
        let request = links::recipe_project_request(
            id,
            plan.quantity,
            Some(q.get("craft").into()),
            Some(q.get("owned").into()),
            plan.exclude,
            plan.vendors,
            catalog(),
        );
        if crate::web::post_targets_to_list(State(sync), Path(input.list), user, Json(request))
            .await
            .is_ok()
        {
            return Redirect::to(&q.nav(format!(
                "/list/{}?mode=build&status=saved#tc-goal-{id}",
                input.list
            )))
            .into_response();
        }
        "failed"
    };
    Redirect::to(&format!(
        "/recipe/{id}{}#tc-plan-save",
        q.url(&[("save", "1"), ("project", result)])
    ))
    .into_response()
}

#[component]
async fn plan_draft(cx: &Cx, locale: Locale, action: &'static str) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let undo_label = if is_en {
        "Undo edits"
    } else {
        td_string!(locale, list_shop_undo)
    };
    Ok(view! {
        <div class="tc-plan-pending tc-controls" hidden="hidden">
            <span role="status">"Totals and links still use the last plan. Choose "(action)" to apply edits."</span>
            <button type="button">(undo_label)</button>
        </div>
    })
}

pub(super) async fn render(
    site: &Site<'_>,
    id: &str,
    user: Option<&UserData>,
    zone: &str,
) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let id = id.parse::<i32>().ok()?;
    let request = Plan::new(
        site.state,
        site.query.clone(),
        id,
        site.home.or(Some(zone)),
        site.headers,
        locale,
    )?;
    let plan = &request;
    let q = &plan.query;
    let title = site.item_name(plan.root.output);
    let recipe = site
        .data
        .recipes
        .get(&xiv_gen::RecipeId(id))
        .or_else(|| xiv_gen_db::data().recipes.get(&xiv_gen::RecipeId(id)))?;
    let show_save = q.get("save") == "1" && !plan.buy;
    let local_request = if show_save
        && lists::device::bundle().is_some()
        && plan.expand(&inventory::Stock::new()).is_ok()
    {
        serde_json::to_string(&links::recipe_project_request(
            id,
            plan.quantity,
            Some(q.get("craft").into()),
            Some(q.get("owned").into()),
            plan.exclude,
            plan.vendors,
            catalog(),
        ))
        .ok()
    } else {
        None
    };
    let lists = if let Some(viewer) = user.filter(|_| show_save) {
        crate::web::read_lists(&site.state.db, viewer.id as i64)
            .await
            .ok()?
            .into_iter()
            .filter(|v| matches!(v.permission, ListPermission::Write | ListPermission::Owner))
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    let runs = per_unit(plan.quantity, plan.root.yield_amount);
    let produced = runs * plan.root.yield_amount;
    let base = format!("/recipe/{id}");
    let estimate = q.url(&[
        ("market", &plan.scope),
        ("batches", &runs.to_string()),
        ("project", ""),
        ("save", ""),
    ]);
    let public = q.url(&[
        ("purchases", ""),
        ("stock", ""),
        ("save", ""),
        ("project", ""),
        ("full", ""),
    ]);
    let actions = q.url(&[("save", ""), ("project", "")]);
    let private = flag(q, "stock", false) || flag(q, "purchases", false);
    let submit_plan = if is_en {
        "Plan purchases"
    } else {
        td_string!(locale, craft_shop_footer_open)
    };
    let options_heading = if is_en {
        "Options"
    } else {
        td_string!(locale, recipe_planner_settings)
    };
    let world_hop_label = if is_en {
        "World hop · gil"
    } else {
        td_string!(locale, recipe_planner_world_hop_cost)
    };
    let dc_hop_label = if is_en {
        "Data center hop · gil"
    } else {
        td_string!(locale, recipe_planner_dc_hop_cost)
    };
    let hop_help = if is_en {
        "Travel costs affect route ranking only. Your shopping total includes purchases alone."
    } else {
        td_string!(locale, recipe_planner_hop_cost_help)
    };
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-plan" data-recipe=(id) data-stock=(flag(q,"stock",false).to_string())
                data-purchases=(flag(q,"purchases",false).to_string())
                data-world=(&plan.world)
                data-endpoint=(format!("/market-beta/recipe/{id}/quote{actions}"))
                data-input-hq=(plan.input_hq.to_string()) data-output-hq=(plan.output_hq.to_string())
                data-buy=(plan.buy.to_string())>
            <div class="tc-title">
                <div class="tc-identity"><img src=(icon(plan.root.output)) width="44" height="44" alt="">
                    <div><small>(crafting::recipe_label_in(locale, site.data, recipe))</small><h1>(title)</h1></div>
                </div>
                <nav class="tc-controls tc-plan-nav" aria-label="Recipe tools">
                    <a href=(q.nav(format!("/item/{}/{}?quality={}",plan.scope,plan.root.output,if plan.output_hq{"hq"}else{"nq"})))>(if is_en{"Item market"}else{td_string!(locale, recipe_breakdown_source_market)})</a>
                    <a href=(analyzer_link(&plan.world, q))>(td_string!(locale, recipe_analyzer))</a>
                    <a id="tc-plan-estimate" href=(&estimate) aria-label="Quick estimate">(if is_en{"Estimate"}else{td_string!(locale, cart_est_cost)})</a>
                    <a id="tc-plan-share" href=(format!("{base}{public}")) aria-label="Share plan">(if is_en{"Share"}else{td_string!(locale, lists_share_list)})</a>
                </nav>
            </div>
            <form action=(format!("{base}#tc-trip")) class="tc-controls tc-plan-controls" method="get" id="tc-plan-options">
                <input type="hidden" name="purchases" value="1" disabled=(!flag(q,"purchases",false))>
                for (k,v) in &q.0{
                    if matches!(k.as_str(),"owned"|"craft"|"stock"|"unavailable"|"route"|"visits"|"lang"|"subcrafts"){
                        <input type="hidden" name=(k) value=(v)>
                    }
                }
                <label>(if is_en{"Output units"}else{td_string!(locale, craft_targets_count_label)})<input name="quantity" type="number" min="1" max=(MAX_UNITS) required="required" value=(plan.quantity)></label>
                <label>"Source"<select name="output-source">
                    <option value="craft" selected=(!plan.buy)>(if is_en{"Craft item"}else{td_string!(locale, craft_choice_craft)})</option><option value="buy" selected=(plan.buy)>(if is_en{"Buy finished"}else{td_string!(locale, add_set_mode_buy_finished)})</option>
                </select></label>
                <label>(if is_en{"Start on"}else{td_string!(locale, list_shop_home_label)})<select name="world" data-place="true">
                    world_options(site:site,selected:plan.world.as_str())
                </select></label>
                <label>(if is_en{"Buy within"}else{td_string!(locale, recipe_analyzer_buy_from_label)})<select name="buy-scope">
                    for (k,v) in [
                        ("world", td_string!(locale, analyzer_scope_world)),
                        ("datacenter", if is_en{"Data center"}else{td_string!(locale, analyzer_scope_datacenter)}),
                        ("region", td_string!(locale, analyzer_scope_region)),
                    ]{
                        <option value=(k) selected=(plan.kind==k)>(v)</option>
                    }
                </select></label>
                <button type="submit">(submit_plan)</button>
                <details class="tc-plan-more">
                    <summary>(options_heading)" · "(site.quality(plan.output_hq)) if plan.input_hq{" · "(if is_en{"HQ ingredients"}else{td_string!(locale, recipe_analyzer_filter_require_hq_label)})}
                        " · "(if plan.vendors{if is_en{"NPCs"}else{td_string!(locale, recipe_breakdown_source_vendor)}}else{"No NPCs"})" · "(if plan.exclude{if is_en{"No crystals"}else{td_string!(locale, add_recipe_no_crystals)}}else{td_string!(locale, job_set_detail_materials_crystals)})
                    </summary>
                    <div class="tc-controls">
                        for (key,label,active,yes,no) in [
                            (
                                "require-hq",
                                td_string!(locale, recipe_breakdown_ingredients),
                                plan.input_hq,
                                if is_en{"Only HQ when possible"}else{td_string!(locale, lists_workspace_hq_available)},
                                td_string!(locale, list_shop_any_quality),
                            ),
                            (
                                "output-hq",
                                if is_en{"Finished item"}else{td_string!(locale, lists_workspace_finished)},
                                plan.output_hq,
                                site.quality(true),
                                site.quality(false),
                            ),
                            (
                                "include-vendors",
                                if is_en{"NPC shops"}else{td_string!(locale, craft_summary_include_vendors)},
                                plan.vendors,
                                if is_en{"Include"}else{td_string!(locale, recipe_breakdown_source_vendor)},
                                if is_en{"Exclude"}else{td_string!(locale, list_view_exclusions_label)},
                            ),
                            (
                                "shards-exclude",
                                td_string!(locale, job_set_detail_materials_crystals),
                                plan.exclude,
                                if is_en{"Exclude"}else{td_string!(locale, craft_summary_exclude_crystals)},
                                if is_en{"Include"}else{td_string!(locale, add_recipe_include_crystals)},
                            ),
                        ]{
                            if key!="output-hq"||can_hq(plan.root.output){
                                <label>(label)<select name=(key)><option value="false" selected=(!active)>(no)</option><option value="true" selected=(active)>(yes)</option></select></label>
                            }
                        }
                        <label>(world_hop_label)<input name="world-cost" min="0" max="10000000" type="number" value=(plan.weights.world_hop)></label>
                        <label>(dc_hop_label)<input name="dc-cost" min="0" max="10000000" type="number" value=(plan.weights.dc_hop)></label>
                        <button type="submit">(if is_en{"Update plan"}else{td_string!(locale, recipe_planner_retry)})</button>
                    </div>
                    <p class="tc-dim">(hop_help)</p>
                </details>
                plan_draft(locale:locale,action:submit_plan)
            </form>
            <div class="tc-controls tc-plan-actions">
                if !plan.buy{
                    <button type="button" data-stock-open="true" hidden="hidden" aria-label="On hand · Edit inventory">(td_string!(locale, craft_step_on_hand))</button>
                    if flag(q,"stock",false){<a href=(plan.link(&[("stock","")],"tc-plan"))>"Ignore stock"</a>}
                    else{<button type="button" id="tc-plan-stock" hidden="hidden" aria-label="Use stock from on-hand inventory">(if is_en{"Use stock"}else{td_string!(locale, recipe_analyzer_filter_use_on_hand_label)})</button>}
                    if !show_save{<a href=(format!("{}#tc-plan-save",q.url(&[("save","1"),("project","")])))>(if is_en{"Save project"}else{td_string!(locale, recipe_save_mode_craft_project)})</a>}
                }
                <a id="tc-plan-refresh" href=(format!("{base}{actions}")) aria-label="Refresh prices">(td_string!(locale, refresh))</a>
                if private{<a id="tc-plan-public" href=(format!("{base}{public}"))>(if is_en{"Reset private inputs"}else{td_string!(locale, recipe_planner_reset_defaults)})</a>}
                <span class="tc-dim" id="tc-plan-message" role="status"></span>
            </div>
            if !plan.buy && produced>plan.quantity {
                if is_en {
                    <p class="tc-dim">(site.gil(runs))(if runs==1{" craft yields "}else{" crafts yield "})(site.gil(produced))" units · "(site.gil(produced-plan.quantity))" extra."</p>
                } else {
                    <p class="tc-dim">(td_string!(locale, craft_target_yield_note, crafts = site.gil(runs), surplus = site.gil(produced - plan.quantity)))</p>
                }
            }
            if flag(q,"subcrafts",false) && !plan.buy && q.get("craft").is_empty(){
                <p class="tc-note">"Your analyzer priced subcrafts. Choose Craft in the materials table to include them in this plan."</p>
            }
            if show_save{
                <section id="tc-plan-save">
                    <h2>(if is_en{"Save crafting project"}else{td_string!(locale, recipe_save_mode_craft_project)})</h2>
                    if let Some(viewer)=user{
                        if !q.get("project").is_empty(){
                            <p role="alert">"Couldn’t save this plan. Check the account, recipe and list permissions."</p>
                        }
                        if lists.is_empty(){<p><a href=(q.nav("/list"))>"Create a writable account list first"</a></p>}
                        else{
                            <p>"Add "(site.gil(plan.quantity))" × "(title)" with the selected subcrafts, vendor and crystal settings. This updates these options for the list. Private stock and purchase checkmarks stay in this tab."</p>
                            <form class="tc-controls" action=(format!("/market-beta/recipe/{id}/save{actions}")) method="post">
                                <input type="hidden" name="viewer" value=(viewer.id)>
                                <label>(if is_en{"Account list"}else{td_string!(locale, lists)})<select name="list" required="required">
                                    <option value="">"Choose list"</option>
                                    for option in &lists{<option value=(option.list.id)>(&option.list.name)</option>}
                                </select></label>
                                <button type="submit">(if is_en{"Add project"}else{td_string!(locale, recipe_breakdown_add_to_craft_list)})</button>
                                <a href=(plan.link(&[],"tc-plan"))>(td_string!(locale, cancel))</a>
                            </form>
                        }
                    }else{
                        <a href=(format!("/login{}",Query::default().url(&[("next",&format!("{base}{}#tc-plan-save",q.url(&[("project","")])))])))>(if is_en{"Sign in with Discord to save an account project"}else{td_string!(locale, sign_in_discord)})</a>
                    }
                    if let Some(input)=local_request{
                        <div class="tc-device-targets" data-craft-request=(input)>
                            <a href=(q.url(&[("full","1")]))>"Save a project on this device"</a>
                        </div>
                    }else{<p><a href=(q.url(&[("full","1")]))>"Use the full editor for a device project"</a></p>}
                </section>
            }
            if private {
                <div id="tc-plan-private">
                    <noscript>"Enable JavaScript to apply quantities or purchases from this browser, or reset private inputs above."</noscript>
                </div>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let page_title = if is_en {
        format!("{title} recipe planner")
    } else {
        format!("{title} · {}", td_string!(locale, recipe_analyzer))
    };
    let page_desc = if is_en {
        format!("Compare stack prices, vendors, subcrafts and travel for {title}.")
    } else {
        format!(
            "{title} · {}",
            td_string!(locale, recipe_analyzer_meta_desc)
        )
    };
    let mut page = site.page(page_title, page_desc, content);
    page.styles = &["plan"];
    page.placement = Placement::Recipe;
    if !private {
        let state = site.state.clone();
        let err_html = if is_en {
            "<p role=\"alert\">Couldn’t load ingredient prices. Refresh prices to retry.</p>"
                .to_owned()
        } else {
            format!(
                "<p role=\"alert\">{}</p>",
                td_string!(locale, recipe_planner_update_failed)
            )
        };
        page.deferred = Some(
            async move {
                calculate(&state, request, PrivatePlan::default())
                    .await
                    .unwrap_or(err_html)
            }
            .boxed()
            .shared(),
        );
    }
    Some(page)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzer_return_keeps_only_market_filters_and_language() {
        let query = Query::parse(
            &"/recipe/43?world=Gilgamesh&buy-scope=region&require-hq=true&subcrafts=true\
              &shards-exclude=false&lang=ja&stock=1&purchases=1&owned=5111:2&quantity=5"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            analyzer_link("Gilgamesh", &query),
            "/recipe-analyzer/Gilgamesh?buy-scope=region&require-hq=true&subcrafts=true&shards-exclude=false&lang=ja"
        );
    }

    fn paid(id: &str) -> Paid {
        Paid {
            id: id.into(),
            item: 5057,
            world: 79,
            quantity: 10,
            price: 956,
            hq: true,
        }
    }

    #[test]
    fn paid_stacks_keep_exact_ids_and_ignore_unrelated_items_and_regions() {
        let needs = links::output_demand(5057, 10);
        let rows = bind_purchases(&needs, vec![paid("9007199254740993")], &[63, 79]).unwrap();
        let stack = &rows[&5057][0];
        assert_eq!(
            (stack.id, stack.price * stack.quantity),
            (9_007_199_254_740_993, 9560)
        );
        let home_only = planner::shop(
            &needs,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::from([63]),
            &RouteContext {
                home: 63,
                locked: rows,
                ..Default::default()
            },
        );
        assert_eq!((home_only.cost, home_only.missing), (9560, 0));
        assert_eq!(home_only.worlds, BTreeSet::from([79]));
        assert!(
            bind_purchases(&needs, vec![paid("1")], &[21])
                .unwrap()
                .is_empty()
        );
        assert!(
            bind_purchases(&[], vec![paid("2")], &[79])
                .unwrap()
                .is_empty()
        );
        assert!(bind_purchases(&needs, vec![paid("3"), paid("3")], &[79]).is_none());
        assert!(bind_purchases(&needs, vec![paid("-1")], &[79]).is_none());
        assert!(
            bind_purchases(
                &needs,
                vec![Paid {
                    quantity: 10_000,
                    ..paid("5")
                }],
                &[79]
            )
            .is_none()
        );
    }
}
