//! Topcoat owns beta page matching and runtime POSTs. Axum still owns
//! authentication, mutations and the decision to enter or leave the beta.
use super::*;
use crate::leptos::Document;
use ::topcoat::{
    Result,
    context::{Cx, context, try_context},
    router::{
        Body, BodyLimit, Path, RouteFn, Router, StatusCode, TrailingSlash, path_param, request,
        response::{AsyncIntoResponse, IntoResponse, Response},
        route,
    },
    runtime::{RUNTIME_HEADER, RuntimeLayer},
    view::{Unescaped, ViewExt, view},
};
use axum::http::{Request, request::Parts};
use std::sync::LazyLock;

/// Read-only destinations, which can also be opened speculatively. Links to
/// them load on hover, focus or touch.
struct Browse;

/// Pages that open in place but never speculatively, because they show an
/// account's own data or take edits. Their responses are never stored, and the
/// browser runtime carries no page state into or out of them. Invitation,
/// local-editor and consent pages have neither mark and always get a new
/// document.
struct Private;

static ROUTER: LazyLock<Router> = LazyLock::new(|| {
    let mut router = Router::builder()
        .trailing_slash(TrailingSlash::Serve)
        .with(BodyLimit::max(64 * 1024))
        .layer(RuntimeLayer::new())
        .route(front)
        .route(items)
        .route(category_items)
        .route(gear)
        .route(gear_set)
        .route(item)
        .route(world_item)
        .route(currencies)
        .route(currency)
        .route(guides)
        .route(guide)
        .route(about)
        .route(bot)
        .route(changelog)
        .route(privacy)
        .route(cookie_policy)
        .route(recipe)
        .route(vendor)
        .route(history)
        .route(welcome)
        .route(settings)
        .route(api_docs)
        .route(alerts_page)
        .route(profile_page)
        .route(gil_page)
        .route(retainer_edit)
        .route(retainer_detail)
        .route(list_directory)
        .route(list_detail)
        .route(device)
        .route(groups)
        .route(group)
        .route(group_invite)
        .route(list_invite);
    for (tool, _) in analysis::TOOLS {
        let path = Path::new(&format!("/{tool}")).to_owned();
        router = router
            .route(
                RouteFn::new(Method::GET, path.clone(), |cx, _| {
                    Box::pin(analyzer(cx, None))
                })
                .with(tool)
                .with(Browse),
            )
            .route(
                RouteFn::new(Method::GET, path.join(Path::new("/{world}")), |cx, _| {
                    Box::pin(analyzer(cx, Some(world(cx))))
                })
                .with(tool)
                .with(Browse),
            );
    }
    for path in ["/retainers", "/retainers/listings", "/retainers/undercuts"] {
        router = router
            .route(RouteFn::new(Method::GET, path, |cx, _| Box::pin(dashboard(cx))).with(Private));
    }
    for path in ["/plugin", "/plugin/{*any}"] {
        router = router.route(RouteFn::new(Method::GET, path, |cx, _| {
            Box::pin(consent(cx))
        }));
    }
    // Existing Leptos pages, static articles and legacy URLs still get
    // their usual shell, including any route-specific error or redirect.
    router
        .route(RouteFn::new(Method::GET, "/{*rest}", |cx, _| {
            Box::pin(Content(None).async_into_response(cx))
        }))
        .build()
});

fn marked_paths<T: Send + Sync + 'static>() -> impl Iterator<Item = &'static str> {
    ROUTER
        .routes()
        .filter(|route| route.context().contains::<T>())
        .map(|route| {
            let path = route.path().as_str();
            if path.is_empty() { "/" } else { path }
        })
}

pub(super) fn browse_paths() -> impl Iterator<Item = &'static str> {
    marked_paths::<Browse>()
}

/// Every page that accepts a runtime POST and so can be opened in place.
pub(crate) fn runtime_paths() -> impl Iterator<Item = &'static str> {
    browse_paths().chain(marked_paths::<Private>())
}

/// The registered patterns, for the browser runtime to recognize links to.
pub(super) static BROWSE_PATHS: LazyLock<String> = LazyLock::new(|| join(browse_paths()));
pub(super) static PRIVATE_PATHS: LazyLock<String> =
    LazyLock::new(|| join(marked_paths::<Private>()));

fn join(paths: impl Iterator<Item = &'static str>) -> String {
    paths.collect::<Vec<_>>().join(" ")
}

pub(crate) fn runtime_request(parts: &Parts) -> bool {
    parts.method == Method::POST
        && parts
            .headers
            .get(&RUNTIME_HEADER)
            .is_some_and(|v| v == "true")
        && parts
            .headers
            .get(header::ACCEPT)
            .is_some_and(|value| value == "application/x-ndjson")
        && preferences::save::from_site(&parts.headers).is_some()
}

/// A non-frame response asks Topcoat to follow the ordinary anchor. This
/// is an expected outcome after opting out or opening a Classic view.
pub(crate) fn reload() -> axum::response::Response {
    axum::response::IntoResponse::into_response((
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, "private, no-store")],
    ))
}

pub(crate) async fn dispatch(
    doc: Document,
    mut req: Request<axum::body::Body>,
) -> axum::response::Response {
    let query = Query::parse(req.uri());
    if query.get("full") == "1" {
        let frame = Site::new(&doc, req.uri(), req.headers()).frame(None).await;
        return respond(&doc, req, frame).await;
    }
    // No connected page renders. A socket must never retain a request's
    // authenticated context or dispatch a second path under that identity.
    req.headers_mut().remove(header::SEC_WEBSOCKET_PROTOCOL);
    if req.method() == Method::HEAD {
        *req.method_mut() = Method::GET;
    }
    let rerun = req.method() == Method::POST;
    let mut response = ROUTER
        .handle_with(req.map(Body::new), (doc, query))
        .await
        .map(axum::body::Body::new);
    if rerun {
        response
            .headers_mut()
            .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
        response
            .headers_mut()
            .append(header::VARY, "Cookie, Accept-Language".parse().unwrap());
        if !response.status().is_success() {
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
        }
    }
    response
}

fn site(cx: &Cx) -> Site<'_> {
    Site::with_query(
        context::<Document>(cx),
        request::uri(cx),
        request::headers(cx),
        context::<Query>(cx).clone(),
    )
}

async fn respond(
    doc: &Document,
    req: Request<axum::body::Body>,
    frame: Option<Frame>,
) -> axum::response::Response {
    if live_list::requested(req.uri().path(), req.headers()) {
        return live_list::fragment(frame).await;
    }
    if live_market::requested(req.uri().path(), req.headers()) {
        return live_market::fragment(frame).await;
    }
    if req.method() == Method::POST {
        return reload();
    }
    doc.shell(req, frame).await
}

pub(super) struct Content(Option<Page>);

impl AsyncIntoResponse for Content {
    async fn async_into_response(self, cx: &Cx) -> Result<Response> {
        let doc = context::<Document>(cx);
        let browse = try_context::<Browse>(cx).is_some();
        // Topcoat's prefetch cache honors no-store. A Browse page may live
        // briefly in this tab, so a hovered link opens at once. That includes
        // a signed-in shell: another account's document has a different
        // script URL, which makes Topcoat load the page instead.
        let cache = if browse {
            "private, max-age=10"
        } else {
            "private, no-store"
        };
        let mut frame = site(cx).frame(self.0).await;
        if let Some(frame) = &mut frame
            && frame.page.is_some()
            && (browse || try_context::<Private>(cx).is_some())
        {
            static SECTIONS: LazyLock<Vec<&str>> = LazyLock::new(|| {
                browse_paths()
                    .filter_map(|path| path.split('/').nth(1))
                    .collect()
            });
            frame.browse_sections = &SECTIONS;
        }
        let rerun = request::original_method(cx) == Method::POST;
        if rerun && frame.as_ref().is_none_or(|f| f.browse_sections.is_empty()) {
            return Ok(reload().map(Body::new));
        }
        if rerun && frame.as_ref().is_some_and(|f| f.page.is_some()) {
            let frame = frame.unwrap();
            // Render the complete Topcoat shell directly into one buffer for
            // Topcoat runtime navigation, skipping Body streaming and UTF-8 re-decode.
            let html = Unescaped::new_unchecked(
                shell::complete(doc, request::uri(cx), request::headers(cx), frame).await,
            );
            let mut response = view! { (html) }.single().await?.into_response(cx)?;
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, cache.parse().unwrap());
            return Ok(response);
        }
        let req = Request::from_parts(request::parts(cx).clone(), axum::body::Body::empty());
        let response = respond(doc, req, frame).await;
        if !rerun || !response.status().is_success() {
            return Ok(response.map(Body::new));
        }

        // Direct loads stream the shared shell. For static-document reruns,
        // give Topcoat the completed SSR document as a single view.
        let bytes = axum::body::to_bytes(response.into_body(), 8 << 20).await?;
        let html = Unescaped::new_unchecked(String::from_utf8(bytes.into())?);
        let mut response = view! { (html) }.single().await?.into_response(cx)?;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, cache.parse().unwrap());
        Ok(response)
    }
}

path_param!(id);
path_param!(world);
path_param!(category);
path_param!(jobset);
path_param!(ilvl);
path_param!(pub(super) topic);
path_param!(invite_id);
path_param!(device_id);

#[route(GET "/", with(Browse))]
async fn front(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if s.query.supports(&["world", "direction", "panel"]) {
            home::home(&s, &s.zone).await
        } else {
            None
        },
    ))
}

#[route(GET "/items", with(Browse))]
async fn items(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if !s.query.get("search").trim().is_empty()
            && s.query.supports(&["search", "page", "world", "v"])
        {
            discovery::search(&s, &s.zone).await
        } else {
            explorer::browse(&s, None, &s.zone).await
        },
    ))
}

#[route(GET "/items/category/{category}", with(Browse))]
async fn category_items(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        explorer::browse(&s, Some(category(cx)), &s.zone).await,
    ))
}

#[route(GET "/items/jobset/{jobset}", with(Browse))]
async fn gear(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    // The job grid validates explorer bookmarks plus the gear-only parameters.
    Ok(Content(
        catalog::gear(&s, s.user, jobset(cx), None, &s.zone).await,
    ))
}

#[route(GET "/items/jobset/{jobset}/set/{ilvl}", with(Private))]
async fn gear_set(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if s.query.supports(&["market", "world", "save", "status"]) {
            catalog::gear(&s, s.user, jobset(cx), Some(ilvl(cx)), &s.zone).await
        } else {
            None
        },
    ))
}

#[route(GET "/item/{id}", with(Browse))]
async fn item(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(market::item(&s, &s.zone, id(cx)).await))
}

#[route(GET "/item/{world}/{id}", with(Browse))]
async fn world_item(cx: &Cx) -> Result<Content> {
    Ok(Content(market::item(&site(cx), world(cx), id(cx)).await))
}

#[route(GET "/currency-exchange", with(Browse))]
async fn currencies(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["currency", "world", "v"]) {
        exchange::landing(&s).await
    } else {
        None
    }))
}

#[route(GET "/currency-exchange/{id}", with(Browse))]
async fn currency(cx: &Cx) -> Result<Content> {
    Ok(Content(exchange::render(&site(cx), id(cx)).await))
}

#[route(GET "/help", with(Browse))]
pub(super) async fn guides(cx: &Cx) -> Result<Content> {
    Ok(Content(discovery::guide(cx, &site(cx), None).await))
}

#[route(GET "/help/{topic}", with(Browse))]
pub(super) async fn guide(cx: &Cx) -> Result<Content> {
    Ok(Content(
        discovery::guide(cx, &site(cx), Some(topic(cx))).await,
    ))
}

#[route(GET "/about", with(Browse))]
async fn about(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        pages::about(&s).await
    } else {
        None
    }))
}

#[route(GET "/bot", with(Browse))]
async fn bot(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        pages::bot(&s).await
    } else {
        None
    }))
}

#[route(GET "/changelog", with(Browse))]
async fn changelog(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        pages::changelog(&s).await
    } else {
        None
    }))
}

#[route(GET "/privacy", with(Browse))]
async fn privacy(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        pages::privacy(&s).await
    } else {
        None
    }))
}

#[route(GET "/cookie-policy", with(Browse))]
async fn cookie_policy(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        pages::cookie_policy(&s).await
    } else {
        None
    }))
}

#[route(GET "/recipe/{id}", with(Private))]
async fn recipe(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if crafting::is_estimate(&s.query) {
        crafting::recipe(&s, id(cx), &s.zone).await
    } else {
        planning::render(&s, id(cx), s.user, &s.zone).await
    }))
}

#[route(GET "/npc/{id}", with(Browse))]
async fn vendor(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        crafting::vendor(&s, id(cx)).await
    } else {
        None
    }))
}

async fn analyzer(cx: &Cx, selected: Option<&str>) -> Result<Response> {
    let s = site(cx);
    Content(analysis::render(&s, context::<&'static str>(cx), selected, &s.zone).await)
        .async_into_response(cx)
        .await
}

#[route(GET "/history", with(Browse))]
async fn history(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["page"]) {
        discovery::history(&s).await
    } else {
        None
    }))
}

#[route(GET "/welcome", with(Private))]
async fn welcome(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&[]) {
        preferences::render(&s, true, &s.zone).await
    } else {
        None
    }))
}

#[route(GET "/settings", with(Private))]
async fn settings(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["saved"]) {
        preferences::render(&s, false, &s.zone).await
    } else {
        None
    }))
}

#[route(GET "/api-docs", with(Browse))]
async fn api_docs(cx: &Cx) -> Result<Content> {
    Ok(Content(reference::render(&site(cx)).await))
}

#[route(GET "/alerts", with(Private))]
async fn alerts_page(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(alerts::render(&s, s.user, &s.zone).await))
}

#[route(GET "/profile", with(Private))]
async fn profile_page(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["find", "status"]) {
        profile::render(&s, s.user).await
    } else {
        None
    }))
}

#[route(GET "/profile/gil", with(Private))]
async fn gil_page(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(wallet::dashboard(&s, s.user).await))
}

async fn dashboard(cx: &Cx) -> Result<Response> {
    let s = site(cx);
    Content(if retainers::dashboard::supports(&s.query) {
        retainers::dashboard::dashboard(
            &s,
            s.user,
            s.path.trim_end_matches('/').ends_with("/undercuts"),
        )
        .await
    } else {
        None
    })
    .async_into_response(cx)
    .await
}

#[route(GET "/retainers/edit", with(Private))]
async fn retainer_edit(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["q", "world", "status"]) {
        retainers::editor::render(&s, s.user).await
    } else {
        None
    }))
}

#[route(GET "/retainers/listings/{id}", with(Private))]
async fn retainer_detail(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["page"]) {
        retainers::detail(&s, s.user, id(cx)).await
    } else {
        None
    }))
}

#[route(GET "/list", with(Private))]
async fn list_directory(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if s.query.supports(&["page", "find", "manage", "status"]) {
            lists::directory::index(&s, s.user).await
        } else {
            None
        },
    ))
}

#[route(GET "/list/{id}", with(Private))]
async fn list_detail(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    let q = &s.query;
    Ok(Content(
        if q.get("share") == "1" && q.supports(&["share", "group", "status"]) {
            community::share(&s, s.user, id(cx)).await
        } else if let Some(user) = s.user
            && q.supports(&[
                "page",
                "q",
                "remaining",
                "find",
                "travel",
                "excluded-worlds",
                "excluded-datacenters",
                "review",
                "mode",
                "buy",
                "status",
                "filter",
                "before",
                "sort",
                "hide-acquired",
            ])
        {
            lists::detail(&s, user, id(cx)).await
        } else {
            None
        },
    ))
}

#[route(GET "/list/device/{device_id}")]
async fn device(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if s.query.supports(&["make_online"]) && matches!(s.query.get("make_online"), "" | "1") {
            lists::device::render(&s, device_id(cx)).await
        } else {
            None
        },
    ))
}

#[route(GET "/groups", with(Private))]
async fn groups(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if s.query.supports(&["page", "filter", "discord", "status"]) {
            community::index(&s, s.user).await
        } else {
            None
        },
    ))
}

#[route(GET "/groups/{id}", with(Private))]
async fn group(cx: &Cx) -> Result<Content> {
    let s = site(cx);
    Ok(Content(
        if s.query
            .supports(&["page", "filter", "tab", "role", "find", "discord", "status"])
        {
            community::group(&s, s.user, id(cx)).await
        } else {
            None
        },
    ))
}

#[route(GET "/group/invite/{invite_id}")]
async fn group_invite(cx: &Cx) -> Result<Content> {
    invite(cx, false).await
}

#[route(GET "/list/invite/{invite_id}")]
async fn list_invite(cx: &Cx) -> Result<Content> {
    invite(cx, true).await
}

async fn invite(cx: &Cx, list: bool) -> Result<Content> {
    let s = site(cx);
    Ok(Content(if s.query.supports(&["status"]) {
        community::invite(&s, s.user, invite_id(cx), list).await
    } else {
        None
    }))
}

async fn consent(cx: &Cx) -> Result<Response> {
    let s = site(cx);
    Content(plugin::render(&s, s.user).await)
        .async_into_response(cx)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JS inventory test checks the Leptos declarations. Check the other
    /// end of that same inventory against the router we actually dispatch to,
    /// including the routes that deliberately never accept runtime posts.
    #[test]
    fn registered_pages_match_the_site_inventory() {
        use std::collections::BTreeSet;

        let mut expected = BTreeSet::new();
        for path in include_str!("../../../docs/architecture/topcoat-routes.md")
            .lines()
            .filter_map(|line| line.strip_prefix("| Topcoat | "))
            .filter_map(|row| row.split(" | ").next())
            .flat_map(|paths| paths.split(", "))
            .map(|path| path.trim_matches('`'))
        {
            // Consent owns both concrete paths via the isolated catch-all.
            if matches!(path, "/plugin/verify" | "/plugin/devices") {
                continue;
            }
            if let Some(base) = path.strip_suffix("/:world?") {
                expected.insert(base.to_owned());
            }
            let normalized = path
                .trim_end_matches('?')
                .split('/')
                .map(|part| {
                    if let Some(key) = part.strip_prefix(':') {
                        format!("{{{key}}}")
                    } else if part.starts_with('*') {
                        format!("{{{part}}}")
                    } else {
                        part.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("/");
            assert!(expected.insert(normalized), "duplicate route {path}");
        }
        let actual = ROUTER
            .routes()
            .map(|route| route.path().as_str())
            .filter(|path| *path != "/{*rest}")
            .map(|path| {
                if path.is_empty() {
                    "/".to_owned()
                } else {
                    path.to_owned()
                }
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn only_registered_routes_accept_runtime_posts() {
        let paths: std::collections::HashSet<_> = runtime_paths().collect();
        assert_eq!(paths.len(), runtime_paths().count());
        for path in [
            "/",
            "/items",
            "/item/{world}/{id}",
            "/help/{topic}",
            "/currency-exchange/{id}",
            "/about",
            "/bot",
            "/changelog",
            "/privacy",
            "/cookie-policy",
        ] {
            assert!(paths.contains(path), "{path}");
        }
        for (tool, _) in analysis::TOOLS {
            assert!(paths.contains(format!("/{tool}/{{world}}").as_str()));
        }
        let browse: std::collections::HashSet<_> = browse_paths().collect();
        for path in [
            "/settings",
            "/groups/{id}",
            "/alerts",
            "/list/{id}",
            "/retainers/undercuts",
            "/recipe/{id}",
        ] {
            assert!(paths.contains(path), "{path}");
            assert!(!browse.contains(path), "{path} must not load on hover");
        }
        for path in [
            "/plugin",
            "/list/device/{device_id}",
            "/list/invite/{invite_id}",
            "/group/invite/{invite_id}",
            "/{*rest}",
        ] {
            assert!(!paths.contains(path), "{path}");
        }
        // The shell writes these into an attribute, separated by spaces.
        for path in runtime_paths() {
            assert!(!path.contains([' ', '"', '&', '<']), "{path}");
        }
    }

    #[test]
    fn ordinary_forms_and_sibling_origins_cannot_trigger_renders() {
        let (mut parts, _) = Request::post("/help")
            .header("sec-fetch-site", "same-origin")
            .header(header::ACCEPT, "application/x-ndjson")
            .body(())
            .unwrap()
            .into_parts();
        assert!(!runtime_request(&parts));
        parts
            .headers
            .insert(&RUNTIME_HEADER, "true".parse().unwrap());
        assert!(runtime_request(&parts));
        parts
            .headers
            .insert("sec-fetch-site", "same-site".parse().unwrap());
        assert!(!runtime_request(&parts));
    }

    #[route(GET "/probe")]
    async fn probe(cx: &Cx) -> Result<::topcoat::view::ViewHandle> {
        use ::topcoat::router::href;
        view! { <a (intent(cx, href!(guide, topic: "flip-finder")))>"Guide"</a> }
            .single()
            .await
    }

    #[tokio::test]
    async fn guide_links_use_the_registered_path_and_intent_policy() {
        let router = Router::builder()
            .layer(RuntimeLayer::new())
            .route(guide)
            .route(probe)
            .build();
        let req = Request::post("/probe")
            .header("sec-fetch-site", "same-origin")
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, "http://localhost")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/x-ndjson")
            .header(&RUNTIME_HEADER, "true")
            .body(Body::from(r#"{"signals":{}}"#))
            .unwrap();
        let res = router.handle(req).await;
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(axum::body::Body::new(res.into_body()), 1024)
            .await
            .unwrap();
        let frame: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(frame["t"], "snapshot");
        let html = frame["html"].as_str().unwrap();
        assert!(html.contains(r#"href="/help/flip-finder""#), "{html}");
        assert!(html.contains(r#"data-topcoat-link="intent""#), "{html}");
    }
}
