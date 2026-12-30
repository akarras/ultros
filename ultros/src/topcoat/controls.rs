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
    // Some translated titles (e.g. German "Flip-Finder") also match the
    // English catalog. Let the client recognize them before normalizing.
    let locale = suggestion_locale(cx);
    let tool_names = (locale != Locale::en).then(|| {
        STATIC_TOOLS
            .iter()
            .map(|&(title, url, _, _)| tool_nav_title(locale, url, title))
            .filter(|title| title.is_ascii())
            .collect::<Vec<_>>()
            .join("\n")
            .to_ascii_lowercase()
    });
    Ok(HoistView::new(view! {
        <div data-tool-names=(tool_names) @suggest=$(|e: Event| query.set(e.data))>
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
        "free company workshop submarine airship fc crafting analyzer",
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
        "shopping list cart planner my lists",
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

fn tool_nav_title(
    locale: ultros_app::i18n::Locale,
    url: &str,
    en_title: &'static str,
) -> &'static str {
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
) -> (Vec<ultros_api_types::search::SearchResult>, bool) {
    let needle = term.to_lowercase();
    let mut exact = Vec::new();
    let mut prefix = Vec::new();
    let mut related = Vec::new();
    for &(en_title, url, en_kind, keywords) in STATIC_TOOLS {
        let title = if locale == Locale::en {
            en_title
        } else {
            tool_nav_title(locale, url, en_title)
        };
        let local = title.to_lowercase();
        let english = en_title.to_ascii_lowercase();
        let alias = tool_nav_title(Locale::en, url, en_title).eq_ignore_ascii_case(term)
            || matches!(
                (url, needle.as_str()),
                ("/list", "my lists") | ("/fc-crafting-analyzer", "fc crafting analyzer")
            );
        let bucket = if alias || local == needle || english == needle {
            &mut exact
        } else if local.starts_with(&needle) || english.starts_with(&needle) {
            &mut prefix
        } else if local.contains(&needle) || english.contains(&needle) || keywords.contains(&needle)
        {
            &mut related
        } else {
            continue;
        };
        bucket.push(ultros_api_types::search::SearchResult {
            title: title.to_owned(),
            url: url.to_owned(),
            result_type: "tool".to_owned(),
            icon_id: None,
            category: Some(localized_tool_kind(locale, en_kind).to_owned()),
            score: 0.0,
        });
    }
    let guide_kind = localized_tool_kind(locale, "Guide");
    for topic in ultros_app::HELP_TOPICS {
        let mut title = topic.title.to_ascii_lowercase();
        let exact_match = title == needle || needle.strip_suffix(" help") == Some(title.as_str());
        // Classic indexes these three guides as "<tool> Help", including partial matches.
        if matches!(
            topic.slug,
            "flip-finder" | "recipe-analyzer" | "venture-analyzer"
        ) {
            title.push_str(" help");
        }
        let bucket = if exact_match {
            &mut exact
        } else if title.starts_with(&needle) {
            &mut prefix
        } else if title.contains(&needle) {
            &mut related
        } else {
            continue;
        };
        bucket.push(ultros_api_types::search::SearchResult {
            title: topic.title.to_owned(),
            url: format!("/help/{}", topic.slug),
            result_type: "guide".to_owned(),
            icon_id: None,
            category: Some(guide_kind.to_owned()),
            score: 0.0,
        });
    }
    // Rank before truncating. German "Hilfe" also occurs in "Gehilfen".
    let lead = !exact.is_empty() || !prefix.is_empty();
    let hits = exact
        .into_iter()
        .chain(prefix)
        .chain(related)
        .take(3)
        .collect();
    (hits, lead)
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
        let (tools, lead) = tool_matches(term, locale);
        if !tools.is_empty() {
            // Put direct tool/guide matches ahead when query strongly matches a tool name,
            // or blend up to 2 tools alongside item matches so 8 total slots stay rich.
            if lead {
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
            let tool_title = if hit.result_type == "tool" {
                STATIC_TOOLS.iter().find_map(|&(title, url, _, _)| (hit.url == url).then_some(title))
            } else { None };
            <a id=(format!("tc-hit-{i}")) role="option" tabindex="-1" aria-selected="false"
                data-query=(&term) href=(&hit.url) data-tool-title=(tool_title) data-topcoat-link=(link_mode)>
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
    let Some(target) = super::community::SyncTarget::parse_poll(&since) else {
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
            .any(|role| target.completed_by(&role))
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
            <span :hidden=$(!done.get())>"Discord sync complete."</span>
            " "<a href=(href)>"Refresh roles"</a>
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
        let cx = &Cx::new().with(Locale::de);
        let html = view! { search_panel() }.single().await.unwrap().render(cx);
        assert!(
            html.contains("data-tool-names=") && html.contains("flip-finder"),
            "{html}"
        );
    }

    #[test]
    fn classic_titles_find_the_same_destination_while_the_catalog_is_cold() {
        for locale in i18n::ALL_LOCALES {
            for &(english, url, _, _) in STATIC_TOOLS {
                for term in [
                    english,
                    tool_nav_title(locale, url, english),
                    tool_nav_title(Locale::en, url, english),
                ] {
                    let (hits, lead) = tool_matches(term, locale);
                    assert!(lead, "{term} must precede item matches");
                    assert_eq!(hits.first().map(|h| h.url.as_str()), Some(url), "{term}");
                }
            }
        }
        for (term, url) in [
            ("My Lists", "/list"),
            ("Alerts", "/alerts"),
            ("History", "/history"),
            ("Help", "/help"),
            ("FC Crafting Analyzer", "/fc-crafting-analyzer"),
            ("Flip Finder Help", "/help/flip-finder"),
            ("Recipe Analyzer Help", "/help/recipe-analyzer"),
            ("Venture Analyzer Help", "/help/venture-analyzer"),
        ] {
            for locale in i18n::ALL_LOCALES {
                let (hits, lead) = tool_matches(term, locale);
                assert!(lead, "{term} must precede item matches");
                assert_eq!(hits.first().map(|h| h.url.as_str()), Some(url), "{term}");
            }
        }
    }

    #[test]
    fn partial_classic_help_titles_match_guides_while_the_catalog_is_cold() {
        for (term, prefix, paths) in [
            ("Flip Finder H", true, vec!["/help/flip-finder"]),
            ("Finder Help", false, vec!["/help/flip-finder"]),
            (
                "Analyzer Help",
                false,
                vec!["/help/recipe-analyzer", "/help/venture-analyzer"],
            ),
        ] {
            let (hits, lead) = tool_matches(term, Locale::en);
            assert_eq!(lead, prefix, "{term}");
            let urls: Vec<_> = hits.iter().map(|hit| hit.url.as_str()).collect();
            assert_eq!(urls, paths, "{term}");
        }
    }

    #[tokio::test]
    async fn translated_tools_retain_their_english_title_for_keyboard_activation() {
        let cx = &Cx::new();
        let (hits, _) = tool_matches("Vendor Resale", Locale::ja);
        let html = view! {
            suggestion_options(query:"Vendor Resale".to_owned(),hits:hits,locale:Locale::ja)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(
            html.contains(r#"data-tool-title="Vendor Resale""#),
            "{html}"
        );
        assert!(html.contains(r#"href="/vendor-resale""#), "{html}");
        assert!(html.contains("NPC転売"), "{html}");
    }

    #[tokio::test]
    async fn tool_matches_and_empty_suggestions_localize_by_locale() {
        use ultros_app::i18n::{Locale, td_string};
        let (ja_tools, _) = tool_matches("フリップ", Locale::ja);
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
    async fn group_sync_checks_the_viewer_and_target_before_loading_roles() {
        let path = "/market-beta/group-synced";
        // Topcoat procedures send typed integers. A bare JSON number is
        // rejected by the decoder before the viewer or target is checked.
        let args = |id: i32, since: &str| {
            serde_json::json!(["123", {"t":"i32","bits":32,"v":id.to_string()}, since]).to_string()
        };
        for user in [None, Some(456)] {
            assert_eq!(post(path, &args(7, "import.6"), user).await, "false");
        }
        for invalid in [args(7, "import.0"), args(0, "sync.0")] {
            assert_eq!(post(path, &invalid, Some(123)).await, "false");
        }
    }

    #[tokio::test]
    async fn controls_reject_changed_viewers_and_invalid_arguments_before_reads() {
        // A malformed rule can be skipped while the same account remains signed in.
        assert_eq!(
            post("/market-beta/alerts/transfer", r#"["123","{}"]"#, Some(123)).await,
            r#""""#
        );
        for user in [None, Some(456)] {
            assert_eq!(
                post("/market-beta/notification-count", r#"["123"]"#, user).await,
                r#"["changed",false]"#
            );
            assert_eq!(
                post("/market-beta/alerts/transfer", r#"["123","{}"]"#, user).await,
                r#""changed""#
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
