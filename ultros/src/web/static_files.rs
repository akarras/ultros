//! Static-file serving for the web binary: the embedded/disk file lookup, plus the
//! `/favicon.ico`, `/robots.txt`, `/ads.txt`, `/static/*` and `/item-icon/{id}` handlers.

use axum::body::{self, Body};
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, HeaderValue, Response, StatusCode};
use axum::response::IntoResponse;
use axum_extra::TypedHeader;
use axum_extra::headers::ContentType;
use hyper::header;
use serde::Deserialize;
use ultros_api_types::icon_size::IconSize;
use ultros_xiv_icons::{get_item_image, get_map_image};

use crate::web::{encoded_body::EncodedBody, error::WebError};
use std::sync::{Arc, LazyLock};

#[cfg(any(not(debug_assertions), test))]
static STATIC_DIR: include_dir::Dir<'static> =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/static");

static APP_ICONS: include_dir::Dir<'static> = include_dir::include_dir!("$OUT_DIR/app-icons");

/// In release mode, return the files from a statically included dir
#[cfg(not(debug_assertions))]
pub(crate) fn get_static_file(path: &str) -> Option<&'static [u8]> {
    let file = STATIC_DIR.get_file(path)?;
    Some(file.contents())
}

/// In debug mode, just load the files from disk
#[cfg(debug_assertions)]
pub(crate) fn get_static_file(path: &str) -> Option<Vec<u8>> {
    use std::{io::Read, path::PathBuf};

    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("static")
        .join(path);
    let mut file = std::fs::File::open(file).ok()?;
    let mut vec = Vec::new();
    file.read_to_end(&mut vec).ok()?;
    Some(vec)
}

pub(crate) async fn get_file(path: &str) -> Result<impl IntoResponse + use<>, WebError> {
    // Prevent path traversal attacks
    if path.contains("..") || path.starts_with('/') || path.starts_with('\\') {
        return Err(WebError::NotFound);
    }

    let mime_type = mime_guess::from_path(path).first_or_text_plain();
    let file = APP_ICONS
        .get_file(path)
        .map(|file| body::Bytes::from_static(file.contents()))
        .or_else(|| get_static_file(path).map(body::Bytes::from));
    match file {
        None => Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::new(http_body_util::Empty::new()))?),
        Some(file) => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                HeaderValue::from_str(mime_type.as_ref()).unwrap(),
            )
            .header(
                header::CACHE_CONTROL,
                #[cfg(not(debug_assertions))]
                HeaderValue::from_str("public, max-age=86400").unwrap(),
                #[cfg(debug_assertions)]
                HeaderValue::from_str("none").unwrap(),
            )
            .body(Body::new(http_body_util::Full::from(file)))?),
    }
}

pub(crate) async fn favicon() -> impl IntoResponse {
    get_file("favicon.ico").await
}

pub(crate) async fn robots() -> impl IntoResponse {
    get_file("robots.txt").await
}

pub(crate) async fn ads_txt() -> impl IntoResponse {
    get_file("ads.txt").await
}

/// Keys come only from the embedded directory. Query strings, missing files
/// and user input can never add entries. The original bytes are borrowed.
#[cfg(any(not(debug_assertions), test))]
fn workspace_asset(path: &str) -> Option<&'static Arc<EncodedBody>> {
    use std::collections::HashMap;
    static ASSETS: LazyLock<HashMap<&'static str, Arc<EncodedBody>>> = LazyLock::new(|| {
        STATIC_DIR
            .files()
            .filter_map(|file| {
                let name = file.path().to_str()?;
                let public = name.starts_with("workspace")
                    && (name.ends_with(".js") || name.ends_with(".css"));
                public.then(|| (name, EncodedBody::asset(file.contents())))
            })
            .collect()
    });
    ASSETS.get(path)
}

#[derive(Deserialize, Default)]
pub(crate) struct AssetVersion {
    v: Option<String>,
}

fn cache_policy(version: Option<&str>) -> &'static str {
    if version == Some(env!("GIT_HASH")) {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=86400"
    }
}

async fn asset_response(
    asset: &Arc<EncodedBody>,
    headers: &HeaderMap,
    mime: &'static str,
) -> axum::response::Response {
    asset_response_cached(asset, headers, mime, "public, max-age=86400").await
}

async fn asset_response_cached(
    asset: &Arc<EncodedBody>,
    headers: &HeaderMap,
    mime: &'static str,
    cache: &'static str,
) -> axum::response::Response {
    asset
        .into_response_with_cache_control(
            headers,
            HeaderValue::from_static(mime),
            || HeaderValue::from_static(cache),
            &[],
        )
        .await
}

pub(crate) async fn static_path(
    Path(path): Path<String>,
    #[cfg(not(debug_assertions))] Query(query): Query<AssetVersion>,
    #[cfg(not(debug_assertions))] headers: HeaderMap,
) -> axum::response::Response {
    let path = path.trim_start_matches('/');
    // Keep loading from disk during development so edits appear on reload.
    #[cfg(not(debug_assertions))]
    if let Some(asset) = workspace_asset(path) {
        let mime = if path.ends_with(".css") {
            "text/css"
        } else {
            "text/javascript"
        };
        return asset_response_cached(asset, &headers, mime, cache_policy(query.v.as_deref()))
            .await;
    }
    get_file(path).await.into_response()
}

/// Only compile-time icondata symbols. Never embed page, viewer or market data.
pub(crate) async fn workspace_icons(
    Query(query): Query<AssetVersion>,
    headers: HeaderMap,
) -> axum::response::Response {
    static ICONS: LazyLock<Arc<EncodedBody>> =
        LazyLock::new(|| EncodedBody::asset(ultros_app::workspace::icons::sheet().as_bytes()));
    asset_response_cached(
        &ICONS,
        &headers,
        "image/svg+xml",
        cache_policy(query.v.as_deref()),
    )
    .await
}

/// Static Topcoat markup has no request context. Build and compress it once,
/// and only for browsers that actually open a picker. Each permitted name has
/// one fixed slot. Query strings and unknown names cannot populate the cache.
pub(crate) async fn workspace_control(
    Path(name): Path<String>,
    headers: HeaderMap,
) -> axum::response::Response {
    use crate::topcoat::{
        import_template, list_picker_template, picker_template, saved_views_template,
        stock_template,
    };
    use tokio::sync::OnceCell;
    async fn cached(
        cell: &OnceCell<Arc<EncodedBody>>,
        render: impl Future<Output = ::topcoat::Result<String>>,
    ) -> ::topcoat::Result<&Arc<EncodedBody>> {
        cell.get_or_try_init(|| async { render.await.map(EncodedBody::new) })
            .await
    }
    static WORLDS: OnceCell<Arc<EncodedBody>> = OnceCell::const_new();
    static IMPORT: OnceCell<Arc<EncodedBody>> = OnceCell::const_new();
    static ADD: OnceCell<Arc<EncodedBody>> = OnceCell::const_new();
    static STOCK: OnceCell<Arc<EncodedBody>> = OnceCell::const_new();
    static VIEWS: OnceCell<Arc<EncodedBody>> = OnceCell::const_new();
    let template = match name.as_str() {
        "worlds.html" => cached(&WORLDS, picker_template()).await,
        "import.html" => cached(&IMPORT, import_template()).await,
        "add.html" => cached(&ADD, list_picker_template()).await,
        "stock.html" => cached(&STOCK, stock_template()).await,
        "views.html" => cached(&VIEWS, saved_views_template()).await,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match template {
        Ok(asset) => asset_response(asset, &headers, "text/html; charset=utf-8").await,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(crate) const ITEM_NAME_BLOCK: u32 = 128;

/// Like the static game detail endpoint, these blocks are public and keyed
/// by the data pack. Never return new game data at an old immutable URL.
pub(crate) async fn item_names(
    Path((version, block)): Path<(String, u32)>,
) -> axum::response::Response {
    if version != xiv_gen_db::pack_version("en") {
        return (StatusCode::CONFLICT, [(header::CACHE_CONTROL, "no-store")]).into_response();
    }
    let Some(first) = block
        .checked_mul(ITEM_NAME_BLOCK)
        .filter(|start| *start <= i32::MAX as u32)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let items = &xiv_gen_db::data().items;
    let names = (first..first + ITEM_NAME_BLOCK)
        .map(|id| {
            items
                .get(&xiv_gen::ItemId(id as i32))
                .map(|item| item.name.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    if names.iter().all(|s| s.is_empty()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        [(header::CACHE_CONTROL, "public, max-age=31536000, immutable")],
        axum::Json(names),
    )
        .into_response()
}

/// Serve `ultros/static/service-worker.js` from the **root path** `/service-worker.js`.
///
/// A service worker's scope is restricted to (a subdirectory of) the path it's
/// served from. Serving it from `/static/service-worker.js` would only let it
/// control `/static/*`, which is useless. By placing it at `/service-worker.js`
/// — and explicitly opting in via `Service-Worker-Allowed: /` — we get site-wide
/// scope. Content-Type must be a JS MIME or browsers reject the registration.
pub(crate) async fn service_worker_js() -> Result<Response<Body>, WebError> {
    let bytes = get_static_file("service-worker.js").ok_or(WebError::NotFound)?;
    // In release mode `bytes` is `&'static [u8]` (embedded); in debug it's `Vec<u8>`
    // loaded from disk. Normalize to an owned Vec for the response body.
    #[cfg(not(debug_assertions))]
    let bytes: Vec<u8> = bytes.to_vec();
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript"),
        )
        // Explicitly opt this SW into site-wide scope. Without this header the
        // browser would reject the registration when called from a non-root page.
        .header("Service-Worker-Allowed", HeaderValue::from_static("/"))
        // SW scripts should always come from the network so updates land quickly.
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))
        .body(Body::new(http_body_util::Full::from(bytes)))?)
}

#[derive(Deserialize)]
pub(crate) struct IconQuery {
    pub size: IconSize,
}

pub(crate) async fn fallback_item_icon() -> impl IntoResponse {
    let fallback_image = include_bytes!("../../static/fallback-image.png");
    (TypedHeader(ContentType::png()), fallback_image)
}

/// `/static/map/{id}.webp`: the packed image of one in-game map.
pub(crate) async fn get_map(Path(file): Path<String>) -> Result<Response<body::Body>, WebError> {
    let bytes = file
        .strip_suffix(".webp")
        .and_then(|stem| stem.parse::<i32>().ok())
        .and_then(get_map_image)
        .ok_or(WebError::NotFound)?;
    Ok(Response::builder()
        .header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=604800"),
        )
        .header(header::CONTENT_TYPE, "image/webp")
        .body(body::Body::new(http_body_util::Full::from(bytes)))?)
}

pub(crate) async fn get_item_icon(
    Path(item_id): Path<u32>,
    Query(query): Query<IconQuery>,
) -> Result<Response<body::Body>, WebError> {
    // When an item has no icon (or the requested size variant is missing),
    // serve the static fallback PNG with 200 instead of throwing a 500.
    // Browsers render the placeholder cleanly and no console errors fire.
    if let Some(bytes) = get_item_image(item_id as i32, query.size) {
        let mime_type = mime_guess::from_path("icon.webp").first_or_text_plain();
        Ok(Response::builder()
            .header(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=604800"),
            )
            .header(header::CONTENT_TYPE, mime_type.as_ref())
            .body(body::Body::new(http_body_util::Full::from(bytes)))?)
    } else {
        let fallback: &'static [u8] = include_bytes!("../../static/fallback-image.png");
        Ok(Response::builder()
            .header(
                header::CACHE_CONTROL,
                HeaderValue::from_static("max-age=3600"),
            )
            .header(header::CONTENT_TYPE, "image/png")
            .body(body::Body::new(http_body_util::Full::from(fallback)))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn workspace_codings_reuse_the_embedded_file_and_vary_by_encoding() {
        use axum::body::to_bytes;
        let asset = workspace_asset("workspace.js").unwrap();
        assert!(Arc::ptr_eq(asset, workspace_asset("workspace.js").unwrap()));
        assert!(workspace_asset("workspace-grid.css").is_some());
        for other in [
            "ads.txt",
            "workspace-missing.js",
            "workspace.js?v=stale",
            "dir/workspace.js",
        ] {
            assert!(workspace_asset(other).is_none());
        }

        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("br"));
        let res = asset_response(asset, &headers, "text/javascript").await;
        assert_eq!(res.headers()[header::CONTENT_TYPE], "text/javascript");
        assert_eq!(res.headers()[header::CONTENT_ENCODING], "br");
        assert_eq!(res.headers()[header::VARY], "accept-encoding");
        assert_eq!(
            res.headers()[header::CACHE_CONTROL],
            "public, max-age=86400"
        );
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let again = asset.select(&headers).await.unwrap().0;
        assert_eq!(bytes, again);
        assert_eq!(
            again.as_ptr(),
            asset.select(&headers).await.unwrap().0.as_ptr()
        );
        let mut raw = Vec::new();
        brotli::BrotliDecompress(&mut bytes.as_ref(), &mut raw).unwrap();
        assert_eq!(raw, asset.raw().as_ref());

        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        let svg = workspace_icons(Query(AssetVersion::default()), headers.clone()).await;
        assert_eq!(svg.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert!(!svg.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(
            svg.headers()[header::CACHE_CONTROL],
            "public, max-age=86400"
        );
        assert_eq!(
            to_bytes(svg.into_body(), usize::MAX).await.unwrap(),
            ultros_app::workspace::icons::sheet()
        );
        let versioned = workspace_icons(
            Query(AssetVersion {
                v: Some(env!("GIT_HASH").to_owned()),
            }),
            headers.clone(),
        )
        .await;
        assert_eq!(
            versioned.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("*;q=0"));
        let unavailable = workspace_icons(Query(AssetVersion::default()), headers).await;
        assert_eq!(unavailable.status(), StatusCode::NOT_ACCEPTABLE);
        assert_eq!(unavailable.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn picker_is_a_cacheable_local_signal_template_without_a_viewer() {
        let missing = workspace_control(Path("other.html".into()), HeaderMap::new()).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        for name in ["worlds.html", "add.html", "stock.html", "views.html"] {
            let response = workspace_control(Path(name.into()), HeaderMap::new()).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/html; charset=utf-8"
            );
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "public, max-age=86400"
            );
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let markup = std::str::from_utf8(&body).unwrap();
            let (dialog, _) = markup.split_once("</dialog>").unwrap();
            let (_, content) = dialog.split_once("<dialog ").unwrap();
            assert!(content.contains("::topcoat::signal("));
            assert!(!markup.contains("::topcoat::dep("));
            assert!(!markup.contains("::topcoat::connect"));
            assert!(!markup.contains("<script"));
        }
    }

    #[tokio::test]
    async fn ads_txt_serves_authorized_google_seller_record() {
        let response = ads_txt().await.into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(
            content_type.starts_with("text/plain"),
            "expected text/plain Content-Type, got {content_type:?}"
        );
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = std::str::from_utf8(&body).unwrap();
        assert!(
            text.contains("google.com, pub-8789160460804755, DIRECT, f08c47fec0942fa0"),
            "unexpected ads.txt body: {text:?}"
        );
    }

    #[test]
    fn embedded_static_dir_excludes_purged_assets_and_keeps_required_ones() {
        for dead in [
            "images/flower_1.png",
            "images/flower_2.png",
            "images/flower_3.png",
            "images/flower_4.png",
            "images/flower_1.webp",
            "images/flower_2.webp",
            "images/flower_3.webp",
            "images/flower_4.webp",
            "classjob-icons/src/FFXIVAppIcons.eot",
            "classjob-icons/src/FFXIVAppIcons.otf",
            "classjob-icons/src/FFXIVAppIcons.svg",
            "classjob-icons/src/converter.php",
            "classjob-icons/src/index.html",
            "classjob-icons/src/svg_rip.js",
            "classjob-icons/src/template.html",
            "classjob-icons/src/xivicon.html",
            "classjob-icons/src/xivicon.json",
        ] {
            assert!(
                STATIC_DIR.get_file(dead).is_none(),
                "dead static asset should not be embedded: {dead}"
            );
        }

        for required in [
            "images/gil.png",
            "images/gil.webp",
            "Jaldi-Regular.ttf",
            "Jaldi-Bold.ttf",
            "Pacifico-Regular.ttf",
            "classjob-icons/LICENSE",
            "classjob-icons/src/FFXIVAppIcons.woff",
            "classjob-icons/src/FFXIVAppIcons.ttf",
            "classjob-icons/src/xivicon.css",
        ] {
            assert!(
                STATIC_DIR.get_file(required).is_some(),
                "required static asset missing from embedded dir: {required}"
            );
        }
    }
}
