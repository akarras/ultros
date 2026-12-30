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
use ultros_app::i18n::{Locale, td_string};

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
    let locale = site.locale;
    let heading = if locale == Locale::en {
        "Device list"
    } else {
        td_string!(locale, guest_workspace_directory_label)
    };
    let all_lists = if locale == Locale::en {
        "All lists"
    } else {
        td_string!(locale, guest_workspace_back)
    };
    let opening = if locale == Locale::en {
        "Opening the list saved in this browser…"
    } else {
        td_string!(locale, guest_workspace_opening)
    };
    let full_editor = if locale == Locale::en {
        "Open the full editor →"
    } else {
        td_string!(locale, online_open)
    };
    let desc = if locale == Locale::en {
        "A shopping list saved in this browser."
    } else {
        td_string!(locale, guest_workspace_saved)
    };
    let content = markup! {
        <section id="tc-device" data-home=(site.home.unwrap_or("")) data-zone=(&site.zone)>
            <div class="tc-title"><h1>(heading)</h1><a href=(site.query.nav("/list"))>(all_lists)</a></div>
            <p role="status">(opening)</p>
            <noscript>"Turn on JavaScript to read device storage."</noscript>
            <a href=(site.query.nav(format!("{}?full=1",site.path)))>(full_editor)</a>
        </section>
    };
    Some(site.page(heading.into(), desc.into(), content))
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
    uri: Uri,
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
    let locale = request_locale(&uri, &headers);
    let localized = i18n::data_for_locale(locale);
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
                "id":id,"name":i18n::item_name_in(localized, id),"canHq":item.can_be_hq,
                "nq":price.as_ref().and_then(|p|p.lq),"hq":price.and_then(|p|p.hq),
            }))
        })
        .collect::<Vec<_>>();
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie, Accept-Language"),
        ],
        Json(rows),
    )
        .into_response()
}
