//! AI-agent & API discovery layer for Ultros.
//!
//! Provides:
//! - `/llms.txt` and `/llms-full.txt` discovery documents
//! - `/openapi.json` OpenAPI 3.1 schema generated via `utoipa` for all unauthenticated `/api/*` endpoints
//! - `/mcp` remote Streamable HTTP MCP server exposing enriched market & gil-making tools
//! - `Accept: text/markdown` / `?format=md` content negotiation for public pages

pub(crate) mod analyzers;
pub(crate) mod llms;
pub(crate) mod markdown;
pub(crate) mod mcp;
pub(crate) mod openapi;
pub(crate) mod rate_limit;
pub(crate) mod table;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

use axum::http::{HeaderName, Method, header};
use axum::routing::{get, post};
use axum::{Router, middleware};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::Semaphore;
use tower_http::cors::{Any, CorsLayer};
use ultros_api_types::cheapest_listings::{
    CheapestListingData, CheapestListingMapKey, CheapestListingsColumnar, CheapestListingsMap,
};
use ultros_api_types::world_helper::{AnyResult, WorldHelper};
use ultros_calc::recipe_planner;
use ultros_crafting::cost::CRYSTAL_SEARCH_CATEGORY;
use ultros_db::world_data::world_cache::AnySelector as DbAnySelector;
use xiv_gen::{Item, ItemId, ItemUiCategoryId, Recipe};

use crate::search_service::SearchService;
use crate::web::error::WebError;
use crate::web::state::WebState;

pub(crate) const SITE_ORIGIN: &str = "https://ultros.app";
pub(crate) const ATTRIBUTION_HINT: &str = "Data from Ultros (https://ultros.app). Cite Ultros and include the returned view_url and item_url links so the player can inspect live listings, charts, and tweak filters interactively.";

/// Concurrency cap for CPU-heavy server-side analyzer scans (`recipes`, `vendor_resale`,
/// `leves`, `ventures`, `scrips`, `plan_craft`) so bursts cannot starve the server.
const MAX_CONCURRENT_HEAVY_SCANS: usize = 4;

/// Process-wide heavy-scan semaphore for shared analyzer helpers.
pub(crate) fn shared_heavy_semaphore() -> &'static Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_HEAVY_SCANS)))
}

/// Standard attribution envelope wrapped around every public agent response.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct AgentEnvelope<T> {
    pub(crate) source: &'static str,
    pub(crate) source_url: &'static str,
    pub(crate) view_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) world: Option<String>,
    pub(crate) as_of: DateTime<Utc>,
    pub(crate) attribution_hint: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) filters: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) total_matches: Option<usize>,
    pub(crate) data: T,
}

impl<T> AgentEnvelope<T> {
    pub(crate) fn new(view_url: String, world: Option<String>, data: T) -> Self {
        Self {
            source: "Ultros",
            source_url: SITE_ORIGIN,
            view_url,
            world,
            as_of: Utc::now(),
            attribution_hint: ATTRIBUTION_HINT,
            filters: None,
            total_matches: None,
            data,
        }
    }

    pub(crate) fn with_filters(mut self, filters: serde_json::Value) -> Self {
        self.filters = Some(filters);
        self
    }

    pub(crate) fn with_total_matches(mut self, total: usize) -> Self {
        self.total_matches = Some(total);
        self
    }
}

/// Public CORS policy for read-only agent endpoints, discovery docs, and MCP.
///
/// Permissive (`Allow-Origin: *`, no credentials) on purpose: every route behind this
/// layer is 100% public, read-only, unauthenticated market data (never reads cookies or
/// mutates user state), so cross-origin web/agent clients cannot perform privileged actions
/// via DNS rebinding or CSRF.
pub(crate) fn public_cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            header::ACCEPT,
            header::CONTENT_TYPE,
            HeaderName::from_static("mcp-session-id"),
            HeaderName::from_static("mcp-protocol-version"),
        ])
        .expose_headers([
            HeaderName::from_static("mcp-session-id"),
            HeaderName::from_static("x-ratelimit-limit"),
            HeaderName::from_static("x-ratelimit-remaining"),
            header::RETRY_AFTER,
        ])
}

/// Discovery routes (`/llms.txt`, `/llms-full.txt`, `/openapi.json`) — light static docs.
pub(crate) fn discovery_router() -> Router<WebState> {
    Router::new()
        .route("/llms.txt", get(llms::llms_txt))
        .route("/llms-full.txt", get(llms::llms_full_txt))
        .route("/openapi.json", get(openapi::get_openapi_json))
        .layer(public_cors_layer())
}

/// Rate-limited, CORS-enabled remote Streamable HTTP MCP server.
/// Uses the shared `limiter` so MCP and Markdown negotiation enforce one unified budget.
pub(crate) fn agent_router(limiter: rate_limit::AgentRateLimiter) -> Router<WebState> {
    Router::new()
        .route(
            "/mcp",
            post(mcp::handle_mcp_post)
                .get(mcp::handle_mcp_get)
                .delete(mcp::handle_mcp_delete),
        )
        .route_layer(middleware::from_fn_with_state(
            limiter,
            rate_limit::rate_limit_middleware,
        ))
        .layer(public_cors_layer())
}

// --- Canonical URL helpers --------------------------------------------------

pub(crate) fn item_url(world: &str, item_id: i32) -> String {
    let mut u = url::Url::parse(SITE_ORIGIN).expect("valid static origin");
    u.set_path(&format!("/item/{world}/{item_id}"));
    u.to_string()
}

pub(crate) fn recipe_url(recipe_id: i32) -> String {
    format!("{SITE_ORIGIN}/recipe/{recipe_id}")
}

pub(crate) fn tool_url(tool: &str, world: &str, params: &[(&str, String)]) -> String {
    let mut u = url::Url::parse(SITE_ORIGIN).expect("valid static origin");
    u.set_path(&format!("/{tool}/{world}"));
    if !params.is_empty() {
        let mut pairs = u.query_pairs_mut();
        for (k, v) in params {
            if !v.is_empty() {
                pairs.append_pair(k, v);
            }
        }
    }
    u.to_string()
}

// --- Shared game-data lookups (initialized once per process) ----------------

/// Obtainable NPC gil-shop prices (`item_id -> unit gil price`), matching the frontend's
/// `vendor_price_map` so server-side recipe & vendor-resale numbers agree with the UI.
pub(crate) fn vendor_price_map() -> &'static HashMap<i32, i32> {
    static MAP: OnceLock<HashMap<i32, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let data = xiv_gen_db::data();
        let mut map = HashMap::new();
        for items in data.gil_shop_items.values() {
            for shop_item in items {
                if !shop_item.availability.is_obtainable() {
                    continue;
                }
                if let Some(item) = data.items.get(&ItemId(shop_item.item))
                    && item.price_mid > 0
                {
                    map.insert(shop_item.item, item.price_mid as i32);
                }
            }
        }
        map
    })
}

/// Output `ItemId` -> list of recipes that craft it (sorted by recipe id for determinism).
pub(crate) fn recipes_by_output() -> &'static HashMap<ItemId, Vec<&'static Recipe>> {
    static MAP: OnceLock<HashMap<ItemId, Vec<&'static Recipe>>> = OnceLock::new();
    MAP.get_or_init(|| {
        let data = xiv_gen_db::data();
        let mut map: HashMap<ItemId, Vec<&'static Recipe>> = HashMap::new();
        for recipe in data.recipes.values() {
            if recipe.item_result > 0 {
                map.entry(ItemId(recipe.item_result))
                    .or_default()
                    .push(recipe);
            }
        }
        for list in map.values_mut() {
            list.sort_by_key(|r| r.key_id.0);
        }
        map
    })
}

/// Static recipe graph for `ultros_calc::recipe_planner`, initialized once per process.
pub(crate) struct StaticPlannerGraph {
    pub(crate) recipes: BTreeMap<i32, recipe_planner::Recipe>,
    pub(crate) default_choices: BTreeMap<i32, i32>,
    pub(crate) shard_ids: BTreeSet<i32>,
}

pub(crate) fn static_planner_graph() -> &'static StaticPlannerGraph {
    static GRAPH: OnceLock<StaticPlannerGraph> = OnceLock::new();
    GRAPH.get_or_init(|| {
        let data = xiv_gen_db::data();
        let mut recipes = BTreeMap::new();
        let mut default_choices = BTreeMap::new();

        // Walk sorted by recipe id so default_choices is deterministic across runs.
        let mut all_recipes: Vec<&Recipe> = data
            .recipes
            .values()
            .filter(|r| r.item_result > 0)
            .collect();
        all_recipes.sort_by_key(|r| r.key_id.0);

        for recipe in all_recipes {
            let ingredients: Vec<(i32, i64)> = recipe
                .ingredient
                .iter()
                .zip(recipe.amount_ingredient.iter())
                .filter_map(|(&id, &amt)| (id > 0 && amt > 0).then_some((id, amt as i64)))
                .collect();
            recipes.insert(
                recipe.key_id.0,
                recipe_planner::Recipe {
                    id: recipe.key_id.0,
                    output: recipe.item_result,
                    yield_amount: recipe.amount_result.max(1) as i64,
                    ingredients,
                },
            );
            default_choices
                .entry(recipe.item_result)
                .or_insert(recipe.key_id.0);
        }

        let shard_ids = data
            .items
            .iter()
            .filter(|(_, item)| item.item_search_category == CRYSTAL_SEARCH_CATEGORY)
            .map(|(id, _)| id.0)
            .collect();

        StaticPlannerGraph {
            recipes,
            default_choices,
            shard_ids,
        }
    })
}

/// Lowercased exact item name -> ItemId (preferring marketable items on collisions).
pub(crate) fn item_name_index() -> &'static HashMap<String, i32> {
    static MAP: OnceLock<HashMap<String, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let data = xiv_gen_db::data();
        let mut map: HashMap<String, i32> = HashMap::new();
        for (id, item) in &data.items {
            if item.name.trim().is_empty() {
                continue;
            }
            let key = item.name.to_ascii_lowercase();
            let replace = match map.get(&key) {
                None => true,
                Some(existing_id) => {
                    let existing_marketable = data
                        .items
                        .get(&ItemId(*existing_id))
                        .is_some_and(|i| i.item_search_category > 0);
                    !existing_marketable && item.item_search_category > 0
                }
            };
            if replace {
                map.insert(key, id.0);
            }
        }
        map
    })
}

pub(crate) fn is_shard_item(item_id: ItemId) -> bool {
    static_planner_graph().shard_ids.contains(&item_id.0)
}

pub(crate) fn item_name(item_id: i32) -> &'static str {
    xiv_gen_db::data()
        .items
        .get(&ItemId(item_id))
        .map(|i| i.name.as_str())
        .unwrap_or("Unknown Item")
}

pub(crate) fn item_category_name(item: &Item) -> Option<&'static str> {
    xiv_gen_db::data()
        .item_ui_categorys
        .get(&ItemUiCategoryId(item.item_ui_category))
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
}

pub(crate) fn world_name_by_id(world_helper: &WorldHelper, world_id: i32) -> String {
    world_helper
        .lookup_selector(ultros_api_types::world_helper::AnySelector::World(world_id))
        .map(|r| r.get_name().to_string())
        .unwrap_or_else(|| format!("World #{world_id}"))
}

/// Resolve an item argument that may be either an integer item ID (`"44178"`) or an item name.
pub(crate) fn resolve_item_arg(raw: &str, search: &SearchService) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(id) = trimmed.parse::<i32>() {
        return xiv_gen_db::data()
            .items
            .contains_key(&ItemId(id))
            .then_some(id);
    }
    if let Some(&id) = item_name_index().get(&trimmed.to_ascii_lowercase()) {
        return Some(id);
    }
    // Fall back to the full-text SearchService for partial/fuzzy item names.
    search.search(trimmed).into_iter().find_map(|res| {
        if !res.result_type.eq_ignore_ascii_case("item") {
            return None;
        }
        res.url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(|seg| seg.parse::<i32>().ok())
    })
}

/// Canonical `(acronym, full_name)` for a `Recipe::craft_type` index.
pub(crate) fn craft_type_info(craft_type: i32) -> Option<(&'static str, &'static str)> {
    Some(match craft_type {
        0 => ("CRP", "Carpenter"),
        1 => ("BSM", "Blacksmith"),
        2 => ("ARM", "Armorer"),
        3 => ("GSM", "Goldsmith"),
        4 => ("LTW", "Leatherworker"),
        5 => ("WVR", "Weaver"),
        6 => ("ALC", "Alchemist"),
        7 => ("CUL", "Culinarian"),
        _ => return None,
    })
}

/// Normalize a user/AI job filter (acronym or full name, case-insensitive) into `(acronym, full_name)`.
pub(crate) fn normalize_crafter_job(input: &str) -> Option<(&'static str, &'static str)> {
    match input.trim().to_ascii_lowercase().as_str() {
        "crp" | "carpenter" => Some(("CRP", "Carpenter")),
        "bsm" | "blacksmith" => Some(("BSM", "Blacksmith")),
        "arm" | "armorer" | "armourer" => Some(("ARM", "Armorer")),
        "gsm" | "goldsmith" => Some(("GSM", "Goldsmith")),
        "ltw" | "leatherworker" => Some(("LTW", "Leatherworker")),
        "wvr" | "weaver" => Some(("WVR", "Weaver")),
        "alc" | "alchemist" => Some(("ALC", "Alchemist")),
        "cul" | "culinarian" => Some(("CUL", "Culinarian")),
        _ => None,
    }
}

/// Convert `WorldHelper`'s `AnyResult` into the `ultros_db` selector that `AnalyzerService` expects.
pub(crate) fn db_selector(result: &AnyResult<'_>) -> DbAnySelector {
    match result {
        AnyResult::Region(r) => DbAnySelector::Region(r.id),
        AnyResult::Datacenter(d) => DbAnySelector::Datacenter(d.id),
        AnyResult::World(w) => DbAnySelector::World(w.id),
    }
}

/// Load a crafting price snapshot through the configured market client.
pub(crate) async fn snapshot_cheapest_map(
    state: &WebState,
    selector: &DbAnySelector,
) -> Result<CheapestListingsMap, WebError> {
    let scope = state.world_cache.lookup_selector(selector)?;
    snapshot_map(
        state
            .market_client
            .price_snapshot(scope.get_name(), None)
            .await?,
    )
}

/// Quote both qualities, deduplicating shared pieces before crossing the
/// market service boundary. An empty selection never expands to all items.
pub(crate) async fn prices_for_items(
    state: &WebState,
    market: &str,
    mut ids: Vec<i32>,
) -> Result<CheapestListingsMap, WebError> {
    if ids.is_empty() {
        return snapshot_map(CheapestListingsColumnar::default());
    }
    ids.sort_unstable();
    ids.dedup();
    let selection = (ids.len() <= crate::market_client::MAX_PRICE_IDS).then_some(ids.as_slice());
    snapshot_map(
        state
            .market_client
            .price_snapshot(market, selection)
            .await?,
    )
}

// Avoid building a second vector of row structs, and never treat a partial
// snapshot as complete.
fn snapshot_map(columns: CheapestListingsColumnar) -> Result<CheapestListingsMap, WebError> {
    let CheapestListingsColumnar {
        item_id,
        hq,
        price,
        world_id,
    } = columns;
    let n = item_id.len();
    if hq.len() != n || price.len() != n || world_id.len() != n {
        return Err(WebError::TemporarilyUnavailable);
    }
    let map = item_id
        .into_iter()
        .zip(hq)
        .zip(price)
        .zip(world_id)
        .map(|(((item_id, hq), price), world_id)| {
            (
                CheapestListingMapKey { item_id, hq },
                CheapestListingData { price, world_id },
            )
        })
        .collect();
    Ok(CheapestListingsMap { map })
}

/// Every agent surface may cache a successful result. Propagate degraded market
/// responses as temporary failures rather than caching warm-up or fallback data.
pub(crate) async fn decode_market_json<T: serde::de::DeserializeOwned>(
    response: axum::response::Response,
) -> Result<T, WebError> {
    if !response.status().is_success()
        || response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("no-store"))
            })
    {
        return Err(WebError::TemporarilyUnavailable);
    }
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .map_err(|_| WebError::TemporarilyUnavailable)?;
    serde_json::from_slice(&bytes).map_err(|_| WebError::TemporarilyUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_keep_qualities_and_reject_incomplete_columns() {
        let mut columns = CheapestListingsColumnar {
            item_id: vec![5, 5],
            hq: vec![true, false],
            price: vec![47, 56],
            world_id: vec![8, 9],
        };
        let map = snapshot_map(columns.clone()).unwrap();
        let offers = map.find_matching_listings(5);
        assert_eq!(
            offers.lq,
            Some(CheapestListingData {
                price: 56,
                world_id: 9
            })
        );
        assert_eq!(
            offers.hq,
            Some(CheapestListingData {
                price: 47,
                world_id: 8
            })
        );
        columns.world_id.pop();
        assert!(snapshot_map(columns).is_err());
        assert!(
            snapshot_map(CheapestListingsColumnar::default())
                .unwrap()
                .map
                .is_empty()
        );
    }

    #[tokio::test]
    async fn market_warmup_is_not_a_cacheable_empty_result() {
        use axum::{Json, response::IntoResponse};
        let mut warming = Json(Vec::<i32>::new()).into_response();
        warming.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        assert!(matches!(
            decode_market_json::<Vec<i32>>(warming).await,
            Err(WebError::TemporarilyUnavailable)
        ));
        let ready = Json(Vec::<i32>::new()).into_response();
        assert!(
            decode_market_json::<Vec<i32>>(ready)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn canonical_urls_encode_world_and_query_params() {
        assert_eq!(
            item_url("Gilgamesh", 44178),
            "https://ultros.app/item/Gilgamesh/44178"
        );
        assert_eq!(recipe_url(35800), "https://ultros.app/recipe/35800");
        assert_eq!(
            tool_url(
                "recipe-analyzer",
                "Gilgamesh",
                &[
                    ("job", "CUL".into()),
                    ("subcrafts", "true".into()),
                    ("empty", String::new()),
                ],
            ),
            "https://ultros.app/recipe-analyzer/Gilgamesh?job=CUL&subcrafts=true"
        );
    }

    #[test]
    fn crafter_job_normalization_handles_acronyms_and_names() {
        assert_eq!(normalize_crafter_job("cul"), Some(("CUL", "Culinarian")));
        assert_eq!(
            normalize_crafter_job("Culinarian"),
            Some(("CUL", "Culinarian"))
        );
        assert_eq!(normalize_crafter_job("armourer"), Some(("ARM", "Armorer")));
        assert_eq!(normalize_crafter_job("unknown"), None);
    }

    #[test]
    fn static_game_data_caches_populate_deterministically() {
        assert!(!vendor_price_map().is_empty());
        assert!(!recipes_by_output().is_empty());
        let g = static_planner_graph();
        assert!(!g.recipes.is_empty());
        assert!(!g.default_choices.is_empty());
        assert!(!g.shard_ids.is_empty());
    }
}
