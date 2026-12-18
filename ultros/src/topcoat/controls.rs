//! Native Topcoat POST endpoints. They have no document renderer or page
//! reruns. Authentication and context are fresh for every invocation.
use super::{Rollout, SsrApi, UserData, WebState, preferences, updates};
use crate::web::country_code_decoder::Region;
use crate::web::{error::ApiError, oauth::AuthDiscordUser};
use ::topcoat::{
    Result,
    context::{Cx, context},
    router::{Body, BodyLimit, Router},
    runtime::{Event, procedure, shard, signal},
    view::{HoistView, View, component, view},
};
use axum::{
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use std::sync::LazyLock;
use ultros_api_types::user::GroupRole;

static CONTROLS: LazyLock<Router> = LazyLock::new(|| {
    Router::builder()
        .with(BodyLimit::max(4096))
        .route(suggestions)
        .route(account_links)
        .route(preferences::market_defaults)
        .route(synced)
        .route(updates::badge)
        .route(super::alerts::local::transfer)
        .route(updates::median)
        .route(updates::sales)
        .build()
});

// Only these shards take a shopping plan or a long query. Keep the
// small limit on the shared search, account and preference endpoints.
static QUOTES: LazyLock<Router> = LazyLock::new(|| {
    Router::builder()
        .with(BodyLimit::max(320 * 1024))
        .route(updates::pricing)
        .route(updates::book)
        .route(updates::shopping)
        .route(updates::sellers)
        .build()
});

static TRIPS: LazyLock<Router> = LazyLock::new(|| {
    Router::builder()
        // Listing IDs are decimal strings with an extra level of JSON escaping.
        .with(BodyLimit::max(768 * 1024))
        .route(updates::itinerary)
        .build()
});

fn routers() -> [&'static Router; 3] {
    [&CONTROLS, &QUOTES, &TRIPS]
}

pub(crate) fn paths() -> impl Iterator<Item = &'static str> {
    routers()
        .into_iter()
        .flat_map(|router| router.routes())
        .map(|route| route.path().as_str())
}

pub(crate) async fn dispatch(
    State(state): State<WebState>,
    user: std::result::Result<AuthDiscordUser, ApiError>,
    axum::Extension(api): axum::Extension<SsrApi>,
    region: Option<Region>,
    req: Request,
) -> Response {
    if preferences::save::from_site(req.headers()).is_none()
        || !Rollout::configured().selected(req.headers())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let auth = user.ok();
    let user = auth.clone().map(|u| UserData {
        id: u.id,
        username: u.name,
        avatar: u.avatar_url,
    });
    let viewer = user.as_ref().map(|u| u.id);
    let region = region.unwrap_or(Region::NorthAmerica).to_string();
    let Some(router) = routers().into_iter().find(|router| {
        router
            .routes()
            .any(|r| r.path().as_str() == req.uri().path())
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut response = router
        .handle_with(req.map(Body::new), (state, viewer, api, user, region, auth))
        .await
        .map(axum::body::Body::new);
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
}

#[component]
pub(super) async fn search_panel(cx: &Cx) -> Result<impl View> {
    let query = signal(cx, String::new);
    Ok(HoistView::new(view! {
        <div @suggest=$(|e: Event| query.set(e.data))>
            suggestions(query: $(query.get()))
        </div>
    }))
}

fn local_result(url: &str) -> bool {
    url.starts_with('/') && !url.starts_with("//") && !url.contains(['\\', '\n', '\r', '\t'])
}

#[shard("/market-beta/suggestions")]
async fn suggestions(cx: &Cx, query: String) -> Result<impl View> {
    let term = query.trim();
    let hits = if (2..=160).contains(&term.chars().count()) {
        context::<WebState>(cx).search_service.search(term)
    } else {
        Vec::new()
    };
    Ok(view! { suggestion_options(query:query, hits:hits) })
}

#[component]
async fn suggestion_options(
    cx: &Cx,
    query: String,
    hits: Vec<ultros_api_types::search::SearchResult>,
) -> Result<impl View> {
    Ok(view! {
        for (i, hit) in hits.into_iter().filter(|hit|local_result(&hit.url)).take(8).enumerate() {
            <a id=(format!("tc-hit-{i}")) role="option" tabindex="-1" aria-selected="false"
                data-query=(query.trim()) href=(&hit.url) data-topcoat-link=(super::discovery::result_intent(&hit.result_type))>
                <span>(hit.title)</span><small>(hit.category.unwrap_or(hit.result_type))</small>
            </a>
        }
    })
}

#[procedure("/market-beta/group-synced")]
async fn synced(cx: &Cx, expected: String, id: i32, since: String) -> Result<bool> {
    let Some(viewer) = *context::<Option<u64>>(cx) else {
        return Ok(false);
    };
    let Ok(since) = since.parse::<i64>() else {
        return Ok(false);
    };
    if id <= 0 || viewer.to_string() != expected {
        return Ok(false);
    }
    // get_group_roles checks membership even when called outside the page.
    let roles = context::<WebState>(cx)
        .db
        .get_group_roles(id, viewer as i64)
        .await;
    Ok(roles.is_ok_and(|rows| {
        rows.into_iter()
            .map(GroupRole::from)
            .filter_map(|role| role.last_synced_at)
            .any(|time| time.timestamp_micros() > since)
    }))
}

#[component]
pub(super) async fn sync_notice(
    cx: &Cx,
    viewer: String,
    id: i32,
    since: String,
    href: String,
    status: &str,
) -> Result<impl View> {
    let done = signal(cx, || false);
    let expired = signal(cx, || false);
    Ok(HoistView::new(view! {
        <p class="tc-notice" role="status" id="tc-sync" :data-done=$(if done.get() { "true" } else { "false" })
            @poll=$(async |_e| {
                if synced(viewer, id, since).await { done.set(true); }
            })
            @expire=$(|_e| expired.set(true))>
            <span :hidden=$(done.get())>$(if expired.get() { "No new sync time yet. Refresh this page later to check." } else { status })</span>
            <span :hidden=$(!done.get())>"Discord sync complete. "<a href=(href)>"Refresh roles"</a></span>
        </p>
    }))
}

// Local list names and IDs stay in IndexedDB. Only the numeric account
// selection is relevant to this shard. The viewer is a precondition, never
// an authorization credential.
#[component]
pub(super) async fn account_panel(cx: &Cx, viewer: String) -> Result<impl View> {
    let selection = signal(cx, String::new);
    Ok(HoistView::new(view! {
        <div @opened=$(|e: Event| selection.set(e.data))>
            account_links(viewer:viewer,active:$(selection.get()))
        </div>
    }))
}

fn account_id(raw: &str) -> Option<i32> {
    raw.parse::<i32>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == raw)
}

async fn progress(state: &WebState, user: i64, list: i32) -> Option<String> {
    let rows = state.db.get_list_items(list, user).await.ok()?;
    let (mut done, mut total) = (0i64, 0i64);
    for row in rows {
        let amount = row.quantity.unwrap_or(1).max(1);
        total += i64::from(amount);
        done += i64::from(row.acquired.unwrap_or(0).clamp(0, amount));
    }
    Some(format!(
        "{} / {} units acquired online",
        super::gil(done),
        super::gil(total)
    ))
}

#[shard("/market-beta/account-lists")]
async fn account_links(cx: &Cx, viewer: String, active: String) -> Result<impl View> {
    let mut entries = Vec::new();
    let mut summary = None;
    let mut failed = false;
    let selected = account_id(&active);
    // Empty is the inert template. Zero opens the drawer without selecting a list.
    if !active.is_empty() {
        let authenticated = *context::<Option<u64>>(cx);
        if let Some(user) = authenticated
            .filter(|id| id.to_string() == viewer && (active == "0" || selected.is_some()))
        {
            let state = context::<WebState>(cx);
            let user = user as i64;
            if let Ok(mut rows) = state.db.list_directory(user).await {
                rows.sort_by_key(|r| Some(r.list.id) != selected);
                if let Some(id) =
                    selected.filter(|id| rows.first().is_some_and(|r| r.list.id == *id))
                {
                    summary = progress(state, user, id).await;
                }
                entries = rows
                    .into_iter()
                    .map(|r| (r.list.id, r.list.name, r.list.owner == user))
                    .collect();
            } else {
                failed = true;
            }
        } else {
            failed = true;
        }
    }
    Ok(view! {
        if active.is_empty() {
            <p role="status">"Loading account lists…"</p>
        } else if failed {
            <p role="status">"Account lists unavailable. Open Manage lists to retry."</p>
        } else if entries.is_empty() {
            <span hidden="hidden"></span>
        } else {
            for (id,name,owner) in entries {
                <a href=(format!("/list/{id}"))>(name)<small>if Some(id)==selected {"Active · "}(if owner {"Account"} else {"Shared"})</small></a>
                if Some(id)==selected {
                    if let Some(text)=&summary { <p>(text)</p> }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::topcoat::{router::to_bytes, view::ViewExt};
    use ultros_api_types::search::SearchResult;

    #[tokio::test]
    async fn search_renders_bounded_local_options_as_text() {
        let cx = &Cx::new();
        let hits = ["https://outside", "//outside", "/\\outside", "/\n/outside"]
            .into_iter()
            .chain(std::iter::repeat_n("/item/5057", 10))
            .map(|url| SearchResult {
                title: "Iron <strong>Ingot</strong>".into(),
                url: url.into(),
                category: None,
                result_type: "Item".into(),
                icon_id: None,
                score: 1.0,
            })
            .collect::<Vec<_>>();
        let html = view! { suggestion_options(query:"iron".to_owned(),hits:hits) }
            .single()
            .await
            .unwrap()
            .render(cx);
        assert_eq!(html.matches("/item/5057").count(), 8);
        assert!(!html.contains("outside"));
        assert!(html.contains("&lt;strong"));
        assert!(!html.contains("<strong>"));
    }

    async fn post(path: &str, json: &str, user: Option<u64>) -> String {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-topcoat-identity", "A".repeat(22))
            .body(Body::from(json.to_owned()))
            .unwrap();
        // No WebState is supplied. These requests must finish without touching the database.
        let auth = user.map(|id| AuthDiscordUser {
            id,
            name: String::new(),
            avatar_url: String::new(),
        });
        let profile = auth.clone().map(|u| UserData {
            id: u.id,
            username: u.name,
            avatar: u.avatar_url,
        });
        let router = routers()
            .into_iter()
            .find(|router| router.routes().any(|r| r.path().as_str() == path))
            .unwrap();
        let response = router.handle_with(request, (user, profile, auth)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn controls_reject_changed_viewers_and_invalid_arguments_before_reads() {
        for user in [None, Some(456)] {
            assert_eq!(
                post("/market-beta/notification-count", r#"["123"]"#, user).await,
                r#"["changed",false]"#
            );
            assert_eq!(
                post("/market-beta/alerts/transfer", r#"["123","{}"]"#, user).await,
                r#""""#
            );
            for (path, address, options) in [
                (
                    "list/snapshot",
                    "/list/1",
                    r#"{"viewer":"123","counts":true}"#,
                ),
                (
                    "list/itinerary",
                    "/list/1",
                    r#"{"viewer":"123","version":"stamp","skip":[]}"#,
                ),
                (
                    "retainers/report",
                    "/market-beta/retainers/listings/report",
                    "123",
                ),
            ] {
                let body = serde_json::json!({"args":[address,options],"signals":{}});
                let result = post(&format!("/market-beta/{path}"), &body.to_string(), user).await;
                assert!(
                    result.contains("data-snapshot=\"denied\""),
                    "{path}: {result}"
                );
            }
            let links = post(
                "/market-beta/account-lists",
                r#"{"args":["123","1"],"signals":{}}"#,
                user,
            )
            .await;
            assert!(links.contains("Account lists unavailable"));
            assert!(!links.contains("href="));
        }
        for raw in ["-1", "/list/1", "device:abc", "001", "4294967296"] {
            assert!(account_id(raw).is_none());
        }
        for term in ["a".to_owned(), "z".repeat(161)] {
            let json = serde_json::json!({"args":[term],"signals":{}});
            assert!(
                !post("/market-beta/suggestions", &json.to_string(), None)
                    .await
                    .contains("href=")
            );
        }
    }
}
