//! Device documents live in IndexedDB. The server knows the page address
//! and can quote public item IDs. Only the explicit Make online action sends
//! the list to the existing authenticated sync endpoint.
use super::*;
pub(in crate::topcoat) mod recipes;
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::sync::OnceLock;

static BUNDLE: OnceLock<&str> = OnceLock::new();

/// Local cargo-leptos builds may omit the extra bundle. Keep the existing
/// editor for those builds and any instance missing part of its assets.
pub(crate) fn configure(dir: &str) {
    let dir = std::path::Path::new(dir).join("device");
    if [
        "editor.js",
        "device-view.js",
        "device-crafting.js",
        "guest-list-store.mjs",
        "device_lists.js",
        "device_lists_bg.wasm",
        "workspace.css",
    ]
    .iter()
    .all(|asset| dir.join(asset).is_file())
    {
        let _ = BUNDLE.set(concat!("/pkg/", env!("GIT_HASH"), "/device/editor.js"));
    }
}
pub(in crate::topcoat) fn bundle() -> Option<&'static str> {
    if ultros_server_core::lists_readonly::lists_readonly() {
        return None;
    }
    BUNDLE.get().copied()
}

pub(in crate::topcoat) async fn render(site: &Site<'_>, id: &str) -> Option<Page> {
    bundle()?;
    // Device IDs may contain the literal colon or the percent-encoded one.
    let uuid = id
        .strip_prefix("device:")
        .or_else(|| id.strip_prefix("device%3A"))
        .or_else(|| id.strip_prefix("device%3a"))?;
    if uuid.len() != 36
        || !uuid.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    let content = markup! {
        <section id="tc-device" data-home=(site.home.unwrap_or(""))>
            <div class="tc-title"><h1>"Device list"</h1><a href="/list">"All lists"</a></div>
            <p role="status">"Opening the list saved in this browser…"</p>
            <noscript>"Turn on JavaScript to read device storage."</noscript>
            <a href=(format!("{}?full=1",site.path))>"Open the full editor →"</a>
        </section>
    };
    Some(site.page(
        "Device list".into(),
        "A shopping list saved in this browser.".into(),
        content,
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lookup {
    ids: Vec<i32>,
    market: Option<String>,
}

/// Shared by device lists, guest alerts and inventory. Lookups work even
/// when the optional device-list WASM bundle is unavailable. Neither
/// quantity, acquired count, target price, nor local identity is part of it.
pub(crate) async fn items(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(input): Json<Lookup>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if input.ids.is_empty()
        || input.ids.len() > crate::market_client::MAX_PRICE_IDS
        || input.ids.iter().any(|id| *id <= 0)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let prices = if let Some(name) = input.market {
        let Some(market) = state.world_helper.lookup_world_by_name(&name) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        match crate::web::agent::prices_for_items(&state, market.get_name(), input.ids.clone())
            .await
        {
            Ok(quotes) => Some(quotes),
            Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    } else {
        None
    };
    let catalog = &xiv_gen_db::data().items;
    let rows = input
        .ids
        .into_iter()
        .filter_map(|id| {
            let item = catalog.get(&xiv_gen::ItemId(id))?;
            let price = prices
                .as_ref()
                .map(|quotes| quotes.find_matching_listings(id));
            Some(serde_json::json!({
                "id":id,"name":item_name(id),"canHq":item.can_be_hq,
                "nq":price.as_ref().and_then(|p|p.lq),"hq":price.and_then(|p|p.hq),
            }))
        })
        .collect::<Vec<_>>();
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie"),
        ],
        Json(rows),
    )
        .into_response()
}
