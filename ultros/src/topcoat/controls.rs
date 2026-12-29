//! Native Topcoat POST endpoints. They have no document renderer or page
//! reruns. Authentication and context are fresh for every invocation.
use super::{
    HeaderMap, Query, Rollout, SsrApi, Uri, UserData, WebState, grid, i18n, preferences, updates,
};
use crate::web::country_code_decoder::Region;
use crate::web::{error::ApiError, oauth::AuthDiscordUser};
use ::topcoat::{
    Result,
    context::{Cx, context, try_context},
    router::{Body, BodyLimit, Router, request},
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
use ultros_app::i18n::{Locale, td_string};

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

// Only these shards take a shopping plan, filters or a long query. Keep the
// small limit on the shared search, account and preference endpoints.
static QUOTES: LazyLock<Router> = LazyLock::new(|| {
    Router::builder()
        .with(BodyLimit::max(320 * 1024))
        .route(updates::pricing)
        .route(updates::book)
        .route(updates::shopping)
        .route(updates::sellers)
        .route(grid::live_table)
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

#[derive(serde::Serialize)]
struct CardOffer {
    price: i32,
    world: String,
}

#[derive(serde::Serialize)]
struct ItemCardPreview {
    id: i32,
    name: String,
    category: &'static str,
    ilvl: i32,
    equip_level: i32,
    can_be_hq: bool,
    vendor: Option<u32>,
    craftable: bool,
    description: String,
    nq: Option<CardOffer>,
    hq: Option<CardOffer>,
}

/// Fast pure-in-memory hover preview payload for desktop item tooltips.
pub(crate) async fn item_card_preview(
    State(state): State<WebState>,
    axum::extract::Path((world, id)): axum::extract::Path<(String, i32)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let locale = i18n::resolve_locale(&Query::parse(&uri), &headers, "");
    let data = i18n::data_for_locale(locale);
    let en_data = xiv_gen_db::data();
    let localized = data.items.get(&xiv_gen::ItemId(id));
    let fallback = en_data.items.get(&xiv_gen::ItemId(id));
    let Some(entry) = localized.or(fallback) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let name = localized
        .map(|item| item.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            fallback
                .map(|item| item.name.as_str())
                .filter(|name| !name.trim().is_empty())
        });
    let Some(name) = name else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let scope = state.world_helper.lookup_world_by_name(&world);
    let scope_name = scope
        .as_ref()
        .map(|s| s.get_name())
        .unwrap_or("North-America");
    let prices = crate::web::agent::prices_for_items(&state, scope_name, vec![id])
        .await
        .ok();
    let offer = |hq: bool| -> Option<CardOffer> {
        let map = prices.as_ref()?;
        let listing = map
            .map
            .get(&ultros_api_types::cheapest_listings::CheapestListingMapKey { item_id: id, hq })?;
        (listing.price > 0).then(|| CardOffer {
            price: listing.price,
            world: crate::web::agent::world_name_by_id(&state.world_helper, listing.world_id),
        })
    };
    let vendor = crate::web::agent::vendor_price_map()
        .get(&id)
        .and_then(|&v| u32::try_from(v).ok())
        .filter(|&v| v > 0);
    let craftable = crate::web::agent::recipes_by_output().contains_key(&xiv_gen::ItemId(id));
    let raw_desc_src = localized
        .map(|item| item.description.as_str())
        .filter(|d| !d.trim().is_empty())
        .or_else(|| {
            fallback
                .map(|item| item.description.as_str())
                .filter(|d| !d.trim().is_empty())
        })
        .unwrap_or("");
    let raw_desc = raw_desc_src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let description = if raw_desc.chars().count() > 160 {
        let mut cut: String = raw_desc.chars().take(157).collect();
        if let Some(space) = cut.rfind(' ') {
            cut.truncate(space);
        }
        cut.push('…');
        cut
    } else {
        raw_desc
    };
    let category = i18n::item_category_name_in(data, entry).unwrap_or_else(|| {
        if locale == Locale::en {
            "Item"
        } else {
            td_string!(locale, item)
        }
    });
    let payload = ItemCardPreview {
        id,
        name: name.to_owned(),
        category,
        ilvl: entry.level_item,
        equip_level: entry.level_equip,
        can_be_hq: entry.can_be_hq,
        vendor,
        craftable,
        description,
        nq: offer(false),
        hq: entry.can_be_hq.then(|| offer(true)).flatten(),
    };
    let mut res = axum::Json(payload).into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        "public, max-age=30, stale-while-revalidate=60"
            .parse()
            .unwrap(),
    );
    res.headers_mut()
        .insert(header::VARY, "Cookie, Accept-Language".parse().unwrap());
    res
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

pub(super) const STATIC_TOOLS: &[(&str, &str, &str, &str)] = &[
    (
        "Flip Finder",
        "/flip-finder",
        "Analyzer",
        "flip cross world arbitrage deal",
    ),
    (
        "Recipe Analyzer",
        "/recipe-analyzer",
        "Analyzer",
        "recipe craft profit margin",
    ),
    (
        "Vendor Resale",
        "/vendor-resale",
        "Analyzer",
        "npc vendor buy resale",
    ),
    (
        "Vendor Sell",
        "/vendor-sell",
        "Analyzer",
        "npc vendor sell discard",
    ),
    (
        "FC Crafting",
        "/fc-crafting-analyzer",
        "Analyzer",
        "free company workshop submarine airship",
    ),
    (
        "Leve Analyzer",
        "/leve-analyzer",
        "Analyzer",
        "levequest turn in",
    ),
    (
        "Market Trends",
        "/trends",
        "Analyzer",
        "market trends volume movers",
    ),
    (
        "Scrip Sources",
        "/scrip-sources",
        "Analyzer",
        "scrip collectable orange purple",
    ),
    (
        "Venture Analyzer",
        "/venture-analyzer",
        "Analyzer",
        "retainer venture exploration",
    ),
    (
        "Currency Exchange",
        "/currency-exchange",
        "Tool",
        "tomestone seal bicolor gemstone currency",
    ),
    (
        "Item Explorer",
        "/items",
        "Tool",
        "browse items filter search catalog",
    ),
    (
        "Shopping Lists",
        "/list",
        "Account",
        "shopping list cart planner",
    ),
    (
        "Retainers",
        "/retainers",
        "Account",
        "retainer listings undercuts",
    ),
    (
        "Price Alerts",
        "/alerts",
        "Account",
        "alert notification inbox",
    ),
    (
        "Viewing History",
        "/history",
        "Tool",
        "recent history viewed",
    ),
    (
        "Settings",
        "/settings",
        "Account",
        "settings world theme palette crafter levels",
    ),
    (
        "API Docs",
        "/api-docs",
        "Reference",
        "openapi api endpoint websocket",
    ),
    (
        "Help & Guides",
        "/help",
        "Guide",
        "help guide documentation faq",
    ),
];

fn localized_tool_title(
    locale: ultros_app::i18n::Locale,
    url: &str,
    en_title: &'static str,
) -> &'static str {
    use ultros_app::i18n::{Locale, td_string};
    if locale == Locale::en {
        return en_title;
    }
    match url {
        "/flip-finder" => td_string!(locale, flip_finder),
        "/recipe-analyzer" => td_string!(locale, recipe_analyzer),
        "/vendor-resale" => td_string!(locale, vendor_resale),
        "/vendor-sell" => td_string!(locale, vendor_sell),
        "/fc-crafting-analyzer" => td_string!(locale, fc_crafting),
        "/leve-analyzer" => td_string!(locale, leve_analyzer),
        "/trends" => td_string!(locale, market_trends),
        "/scrip-sources" => td_string!(locale, scrip_sources),
        "/venture-analyzer" => td_string!(locale, venture_analyzer),
        "/currency-exchange" => td_string!(locale, currency_exchange),
        "/items" => td_string!(locale, item_explorer),
        "/list" => td_string!(locale, lists),
        "/retainers" => td_string!(locale, retainers),
        "/alerts" => td_string!(locale, alerts),
        "/history" => td_string!(locale, search_history),
        "/settings" => td_string!(locale, settings),
        "/api-docs" => td_string!(locale, api_docs),
        "/help" => td_string!(locale, help_label),
        _ => en_title,
    }
}

fn localized_tool_kind(locale: ultros_app::i18n::Locale, en_kind: &'static str) -> &'static str {
    use ultros_app::i18n::{Locale, td_string};
    if locale == Locale::en {
        return en_kind;
    }
    match en_kind {
        "Analyzer" => td_string!(locale, side_nav_tools),
        "Tool" => td_string!(locale, search_type_tool),
        "Account" => td_string!(locale, search_category_personal),
        "Reference" => td_string!(locale, api_docs),
        "Guide" => td_string!(locale, help_label),
        _ => en_kind,
    }
}

fn tool_matches(
    term: &str,
    locale: ultros_app::i18n::Locale,
) -> Vec<ultros_api_types::search::SearchResult> {
    let needle = term.to_lowercase();
    let mut out = Vec::new();
    for &(en_title, url, en_kind, keywords) in STATIC_TOOLS {
        let title = localized_tool_title(locale, url, en_title);
        if title.to_lowercase().contains(&needle)
            || en_title.to_ascii_lowercase().contains(&needle)
            || keywords.contains(&needle)
        {
            out.push(ultros_api_types::search::SearchResult {
                title: title.to_owned(),
                url: url.to_owned(),
                result_type: "tool".to_owned(),
                icon_id: None,
                category: Some(localized_tool_kind(locale, en_kind).to_owned()),
                score: 0.0,
            });
            if out.len() >= 3 {
                break;
            }
        }
    }
    if out.len() < 3 {
        let guide_kind = localized_tool_kind(locale, "Guide");
        for topic in ultros_app::HELP_TOPICS {
            if topic.title.to_ascii_lowercase().contains(&needle) {
                out.push(ultros_api_types::search::SearchResult {
                    title: topic.title.to_owned(),
                    url: format!("/help/{}", topic.slug),
                    result_type: "guide".to_owned(),
                    icon_id: None,
                    category: Some(guide_kind.to_owned()),
                    score: 0.0,
                });
                if out.len() >= 3 {
                    break;
                }
            }
        }
    }
    out
}

/// Every page renders this shard once inside its toolbar, outside any router
/// request. The toolbar puts the page's own locale on the context for that.
fn suggestion_locale(cx: &Cx) -> Locale {
    let Some(parts) = request::try_parts(cx) else {
        return try_context::<Locale>(cx).copied().unwrap_or(Locale::en);
    };
    let headers = &parts.headers;
    let mut req_query = super::Query::parse(&parts.uri);
    if req_query.get("lang").is_empty()
        && let Some(referer) = headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.parse::<axum::http::Uri>().ok())
    {
        let ref_query = super::Query::parse(&referer);
        if !ref_query.get("lang").is_empty() {
            req_query = ref_query;
        }
    }
    let region = try_context::<String>(cx)
        .map(String::as_str)
        .unwrap_or("North-America");
    super::i18n::resolve_locale(&req_query, headers, region)
}

#[shard("/market-beta/suggestions")]
async fn suggestions(cx: &Cx, query: String) -> Result<impl View> {
    let locale = suggestion_locale(cx);
    let term = query.trim();
    let hits = if (2..=160).contains(&term.chars().count()) {
        let lang = ultros_app::social_card::game_language(locale);
        let mut results = context::<WebState>(cx)
            .search_service
            .search_in_locale_blocking(
                lang,
                term.to_owned(),
                crate::search_service::DEFAULT_SEARCH_LIMIT,
            )
            .await;
        let tools = tool_matches(term, locale);
        if !tools.is_empty() {
            // Put direct tool/guide matches ahead when query strongly matches a tool name,
            // or blend up to 2 tools alongside item matches so 8 total slots stay rich.
            let needle = term.to_lowercase();
            let exact_tool = tools
                .iter()
                .any(|t| t.title.to_lowercase().starts_with(&needle));
            if exact_tool {
                let mut merged = tools;
                merged.extend(results);
                results = merged;
            } else {
                let keep = results.len().min(6);
                results.truncate(keep);
                results.extend(tools);
            }
        }
        results
    } else {
        Vec::new()
    };
    Ok(view! { suggestion_options(query:query, hits:hits, locale:locale) })
}

#[component]
async fn suggestion_options(
    cx: &Cx,
    query: String,
    hits: Vec<ultros_api_types::search::SearchResult>,
    locale: ultros_app::i18n::Locale,
) -> Result<impl View> {
    let term = query.trim().to_owned();
    let visible: Vec<_> = hits
        .into_iter()
        .filter(|hit| local_result(&hit.url))
        .take(8)
        .collect();
    let empty = visible.is_empty() && term.chars().count() >= 2;
    let is_en = locale == ultros_app::i18n::Locale::en;
    Ok(view! {
        for (i, hit) in visible.into_iter().enumerate() {
            let link_mode = super::discovery::result_intent(&hit.result_type)
                .or_else(|| matches!(hit.result_type.as_str(), "tool" | "guide").then_some("intent"))
                .filter(|_| !matches!(hit.url.as_str(), "/list" | "/retainers" | "/alerts" | "/settings"));
            <a id=(format!("tc-hit-{i}")) role="option" tabindex="-1" aria-selected="false"
                data-query=(&term) href=(&hit.url) data-topcoat-link=(link_mode)>
                <span class="tc-hit-main">
                    if let Some(icon_id) = hit.icon_id.filter(|id| *id > 0) {
                        <img width="24" height="24" alt="" src=(super::icon(icon_id))>
                    }
                    <span>(hit.title)</span>
                </span>
                <small>(hit.category.unwrap_or(hit.result_type))</small>
            </a>
        }
        if empty {
            if is_en {
                <p class="tc-suggest-empty" data-query=(&term) role="status">"No quick matches for “"(&term)"”. Press Enter to search all items."</p>
            } else {
                <p class="tc-suggest-empty" data-query=(&term) role="status">(ultros_app::i18n::td_string!(locale, search_no_results))" — “"(&term)"”"</p>
            }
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
        let html = view! { suggestion_options(query:"iron".to_owned(),hits:hits,locale:ultros_app::i18n::Locale::en) }
            .single()
            .await
            .unwrap()
            .render(cx);
        assert_eq!(html.matches("/item/5057").count(), 8);
        assert!(!html.contains("outside"));
        assert!(html.contains("&lt;strong"));
        assert!(!html.contains("<strong>"));
    }

    #[tokio::test]
    async fn the_search_panel_renders_in_a_page_without_a_router_request() {
        assert_eq!(suggestion_locale(&Cx::new()), Locale::en);
        let cx = &Cx::new().with(Locale::ja);
        assert_eq!(suggestion_locale(cx), Locale::ja);
        let html = view! { search_panel() }.single().await.unwrap().render(cx);
        assert!(html.contains("suggest"), "{html}");
    }

    #[tokio::test]
    async fn tool_matches_and_empty_suggestions_localize_by_locale() {
        use ultros_app::i18n::{Locale, td_string};
        let ja_tools = tool_matches("フリップ", Locale::ja);
        assert!(
            ja_tools
                .iter()
                .any(|hit| hit.url == "/flip-finder"
                    && hit.title == td_string!(Locale::ja, flip_finder)),
            "expected localized Flip Finder match, got {:?}",
            ja_tools
                .iter()
                .map(|h| (&h.url, &h.title))
                .collect::<Vec<_>>()
        );

        let cx = &Cx::new();
        let ja_empty = view! {
            suggestion_options(query:"zzznomatch".to_owned(),hits:Vec::new(),locale:Locale::ja)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(
            ja_empty.contains(td_string!(Locale::ja, search_no_results)),
            "{ja_empty}"
        );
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
        for address in ["items", "//example.com/items", ""] {
            let json = serde_json::json!({"args":["a",address],"signals":{}});
            let table = post("/market-beta/table", &json.to_string(), None).await;
            assert!(
                table.contains(&format!("data-drawn=\"{address}\"></div>")),
                "{table}"
            );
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
