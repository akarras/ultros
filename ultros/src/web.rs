pub(crate) mod agent;
mod alerts_websocket;
pub(crate) mod api;
pub(crate) mod country_code_decoder;
#[cfg(feature = "test-auth")]
mod demo_account;
pub(crate) mod encoded_body;
pub(crate) mod error;
pub(crate) mod home_feed_cache;
pub(crate) mod item_card;
pub(crate) mod json_cache;
#[cfg(feature = "test-auth")]
mod list_market_fixture;
pub(crate) mod list_permission;
pub(crate) mod list_row;
pub(crate) mod oauth;
pub(crate) mod plugin;
pub(crate) mod price_series_cache;
pub(crate) mod refresh_jobs;
pub(crate) mod retainer_prices;
mod robots_host;
pub(crate) mod shutdown;
pub(crate) mod sitemap;
pub(crate) mod social_card;
pub(crate) mod state;
pub(crate) mod static_files;
pub(crate) mod stats_cache;
#[cfg(feature = "test-auth")]
pub(crate) mod test_fixtures;

use anyhow::Error;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::response::{IntoResponse, Redirect};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router, middleware};
use axum_extra::extract::PrivateCookieJar;
use axum_extra::headers::{CacheControl, HeaderMapExt};
use futures::future::{try_join_all, try_join3};
use hyper::header;
use itertools::Itertools;
use leptos::prelude::provide_context;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tower::ServiceBuilder;
use tower_http::classify::ServerErrorsFailureClass;
use tower_http::compression::predicate::{NotForContentType, SizeAbove};
use tower_http::compression::{CompressionLayer, Predicate};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;
use tracing::{Span, debug, warn};
use ultros_api_types::list::{
    CreateInvite, CreateList, List, ListActivity, ListActivityKind, ListInvite, ListItem,
    ListPermission, ListSharedGroup, ListSharedRole, ListSharedUser, ListWithPermission,
    ShareListGroup, ShareListRole, ShareListUser,
};
use ultros_api_types::price_series::{
    HqFilter, PriceBucket, PriceSeries, PriceSeriesEntry, SeriesGroup,
};
use ultros_api_types::retainer::RetainerListings;
use ultros_api_types::user::group::{
    AddGroupMember, CreateGroup, CreateGroupFromGuild, CreateGroupInvite, CreateGroupRole,
    DiscordGuildRole, DiscordManageableGuild, GroupInvite, GroupMemberSearchResult, GroupRole,
    GroupSyncResponse, ImportDiscordRole, RenameGroupRole, UserGroup, UserGroupDetail,
    UserGroupMember, UserGroupSummary,
};
use ultros_api_types::user::{AssignRetainerCharacter, OwnedRetainer, UserData};
use ultros_api_types::websocket::{ListEventData, ListingEventData};
use ultros_api_types::world::WorldData;
use ultros_api_types::{
    ActiveListing, CompactSale, CurrentlyShownItem, ExtendedSaleHistory, FfxivCharacter, Retainer,
    WorldItemLastUpdated,
};
use ultros_app::{LocalWorldData, api::EXPECTED_VIEWER_HEADER, shell_with_ads};
use ultros_charts::data::buckets::{
    bucket_seconds_for_span, narrow_bucket_for_actual_span, snap_bucket_seconds, widen_bucket,
};
use ultros_clickhouse::queries::PriceSeriesRow;
use ultros_db::common_type_conversions::GroupRoleReturn;
use ultros_db::sale_retention::NEWEST_SALES;
use ultros_db::world_data::world_cache::{AnyResult, AnySelector};
use ultros_db::{UltrosDb, world_data::world_cache::WorldCache};
use ultros_list_doc::{Quality, RowKey};
use universalis::{ItemId, ListingView, UniversalisClient, WorldId};

use crate::character_claim::CharacterClaimService;
use crate::lists::{ListSync, Origin, apply_list_item_edit};

use self::country_code_decoder::Region;
use self::error::{ApiError, WebError};
use self::oauth::{AuthDiscordUser, AuthUserCache};
use crate::event::{EventSenders, EventType};
use crate::leptos::create_leptos_app;
use crate::search_service::{DEFAULT_SEARCH_LIMIT, SearchService, language_from_code};
use crate::topcoat::rollout::Controller;
use crate::web::api::alerts::{
    clear_alert_events, create_alert, delete_alert, list_alert_events, list_alerts,
    mark_alert_events_read, resend_alert_event, unread_alert_event_count, update_alert,
};
use crate::web::api::endpoints::{
    create_endpoint, delete_endpoint, list_discord_writable_guilds, list_endpoints, test_endpoint,
    update_endpoint,
};
use crate::web::api::real_time_data::real_time_data;
use crate::web::api::{
    cheapest_per_world, get_best_deals, get_changelog, get_item_stats, get_listing_stats,
    get_market_heat, get_market_pulse, get_movers, get_sale_stats, get_trends, post_resale_quality,
    post_sparklines, recent_sales,
};
use crate::web::sitemap::{
    generic_pages_sitemap, item_sitemap, jobset_sitemap, npc_sitemap, recipe_sitemap, sitemap_index,
};
use crate::web::{
    alerts_websocket::connect_websocket,
    item_card::item_card,
    oauth::{begin_login, logout},
};
use crate::web_metrics::{start_web_metrics_server, track_metrics};

fn legacy_book_help_path(path: &str) -> &'static str {
    match path.trim_end_matches(".html").trim_end_matches('/') {
        "" | "/" | "/intro/intro" | "/intro/homeworld" => "/help/getting-started",
        "/search/search" | "/item_explorer" => "/help/getting-started",
        "/retainers/retainers"
        | "/retainers/managing"
        | "/retainers/viewing"
        | "/retainers/alerts"
        | "/characters/characters"
        | "/characters/add_character" => "/help/lists-alerts-retainers",
        "/lists/lists" | "/lists/import_makeplace" => "/help/lists-alerts-retainers",
        "/analyzer/analyzer" => "/help/flip-finder",
        "/analyzer/recipe" => "/help/recipe-analyzer",
        "/analyzer/leve" => "/help/leve-analyzer",
        "/currency/exchange" => "/help/scrip-sources",
        _ => "/help",
    }
}

/// Send a list event; log at warn level if delivery fails. Send errors
/// here are best-effort — they only matter for observability, so they
/// must never propagate into handler results.
fn send_list_event(
    senders: &EventSenders,
    event: crate::event::EventType<std::sync::Arc<ultros_api_types::websocket::ListEventData>>,
) {
    if let Err(e) = senders.lists.send(event) {
        warn!(error = %e, "failed to broadcast list event");
    }
}

#[allow(clippy::too_many_arguments)]
async fn record_list_activity(
    db: &UltrosDb,
    senders: &EventSenders,
    list_id: i32,
    user: &AuthDiscordUser,
    kind: ListActivityKind,
    list_item_id: Option<i32>,
    item_id: Option<i32>,
    payload: serde_json::Value,
    message: String,
) -> Result<ListActivity, ApiError> {
    // Require an existing `discord_user` row rather than upserting so a cached
    // session racing with account deletion can never recreate a deleted user.
    if db.get_discord_user(user.id).await?.is_none() {
        return Err(ApiError::NoAuthCookie);
    }
    let activity = db
        .record_list_activity(
            list_id,
            user.id as i64,
            user.name.clone(),
            kind,
            list_item_id,
            item_id,
            payload,
            message,
        )
        .await?;
    let activity_id = activity.id;
    let activity = ListActivity::from(activity);
    send_list_event(
        senders,
        EventType::added(ListEventData::Activity(activity.clone())),
    );
    db.notify_list_doc_changed(list_id, &[activity_id]).await;
    Ok(activity)
}

async fn restore_analyzer_view(
    req: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    if req.method() == axum::http::Method::GET
        && req.headers().contains_key(header::COOKIE)
        && let Some(target) = crate::topcoat::restore_view(
            req.uri(),
            req.headers(),
            req.extensions().get::<Controller>(),
        )
    {
        return analyzer_view_redirect(&target);
    }
    next.run(req).await
}

pub(crate) fn analyzer_view_redirect(target: &str) -> axum::response::Response {
    let mut response = Redirect::temporary(target).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
        .headers_mut()
        .insert(header::VARY, axum::http::HeaderValue::from_static("Cookie"));
    response
}

/// The transaction name error events are reported under.
///
/// GlitchTip decides which issue an event joins by hashing its title together
/// with its *culprit*, and an event with no `transaction` falls back to the raw
/// request URL for that culprit. `sentry-tower`'s `enable_transaction()` only
/// starts a performance transaction — it never sets the scope's transaction
/// name — so every error event carried a culprit like
/// `/api/v1/item_stats/Moogle/35424`, unique per item *and* per world. A
/// five-second ClickHouse outage on 2026-09-22 minted 50+ single-event issues
/// out of four distinct failures, which is exactly what stabilising the titles
/// in `report_title` was meant to prevent.
///
/// The matched route is the stable stand-in: `/api/v1/item_stats/{world}/{itemid}`
/// is the same string for every item, so the burst collapses back into one
/// issue per `query × kind`. The offending URL is still on the event, in the
/// request context.
fn sentry_transaction_name(method: &axum::http::Method, matched: Option<&str>) -> String {
    // Requests that never matched a route (the static-file/404 fallback) have
    // no stable name to use. Deliberately *not* falling back to the raw path:
    // that is the splintering this exists to avoid.
    format!("{method} {}", matched.unwrap_or("<fallback>"))
}

/// Names the Sentry scope's transaction after the matched route.
///
/// Must sit inside `NewSentryLayer` (so a per-request hub exists to configure)
/// and inside the router (so `MatchedPath` has been inserted). See
/// [`sentry_transaction_name`] for why this matters.
async fn name_sentry_transaction(
    req: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    let name = sentry_transaction_name(
        req.method(),
        req.extensions()
            .get::<axum::extract::MatchedPath>()
            .map(|m| m.as_str()),
    );
    sentry::configure_scope(|scope| scope.set_transaction(Some(&name)));
    next.run(req).await
}

async fn redirect_legacy_book_host(
    req: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    let is_book_host = req
        .headers()
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .map(|host| host.split(':').next().unwrap_or(host))
        .map(|host| host.eq_ignore_ascii_case("book.ultros.app"))
        .unwrap_or(false);

    if is_book_host {
        let target = legacy_book_help_path(req.uri().path());
        Redirect::permanent(&format!("https://ultros.app{target}")).into_response()
    } else {
        next.run(req).await
    }
}

async fn publish_retainer_change(
    db: &UltrosDb,
    senders: &EventSenders,
    owner: i64,
    retainer_id: i32,
) {
    let _ = senders
        .retainers
        .send(EventType::updated(ultros_api_types::user::OwnedRetainer {
            id: 0,
            retainer_id,
            discord_id: owner,
            character_id: None,
            weight: None,
        }));
    db.notify_retainer_changed(owner).await;
}

async fn add_retainer(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    current_user: AuthDiscordUser,
    Path(retainer_id): Path<i32>,
) -> Result<Redirect, ApiError> {
    let _register_retainer = db
        .register_retainer_for_existing_user(retainer_id, current_user.id)
        .await?
        .ok_or(ApiError::NoAuthCookie)?;
    publish_retainer_change(&db, &senders, current_user.id as i64, retainer_id).await;
    Ok(Redirect::to("/retainers/edit"))
}

async fn remove_owned_retainer(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    current_user: AuthDiscordUser,
    Path(retainer_id): Path<i32>,
) -> Result<Redirect, WebError> {
    let removed = db
        .remove_owned_retainer(current_user.id, retainer_id)
        .await?;
    publish_retainer_change(&db, &senders, current_user.id as i64, removed.retainer_id).await;
    Ok(Redirect::to("/retainers/edit"))
}

#[tracing::instrument(skip(db, world_cache))]
async fn world_item_listings(
    State(db): State<UltrosDb>,
    State(world_cache): State<Arc<WorldCache>>,
    Path((world, item_id)): Path<(String, i32)>,
) -> Result<axum::response::Response, WebError> {
    let currently_shown = read_item_market(&db, &world_cache, &world, item_id).await?;
    let mut response = axum::Json(currently_shown).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        api::public_cache_control(5, 30, api::PUBLIC_STALE_IF_ERROR_SECS),
    );
    Ok(response)
}

/// One uncached read shared by the HTTP endpoint and the server item view.
/// The renderer consumes the typed rows directly, without serializing every
/// listing, buyer and retainer into an intermediate response.
pub(crate) async fn read_item_market(
    db: &UltrosDb,
    world_cache: &WorldCache,
    world: &str,
    item_id: i32,
) -> Result<CurrentlyShownItem, WebError> {
    let selected_value = world_cache.lookup_value_by_name(world)?;
    let worlds = world_cache
        .get_all_worlds_in(&selected_value)
        .ok_or_else(|| Error::msg("Unable to get worlds"))?;
    let world_iter = worlds.iter().copied();
    let (listings, sales, last_updated) = try_join3(
        db.get_all_listings_in_worlds_with_retainers(&worlds, ItemId(item_id)),
        db.get_sale_history_from_multiple_worlds(world_iter, item_id, NEWEST_SALES),
        db.get_listing_last_updated_for_worlds(ItemId(item_id), &worlds),
    )
    .await
    // The span's `world`/`item_id` are not copied into the Sentry event (only
    // the event's own fields are), so name them here: without them a failure
    // that hits one item every time (a corrupt retainer/buyer `name` row that
    // fails UTF-8 decoding) cannot be traced back to the row.
    .inspect_err(|e| {
        // A saturated pool is load, not a bad row: the response is a 503 and
        // the same URL succeeds on retry, so it stays out of the tracker.
        if ultros_db::is_pool_timeout(e) {
            tracing::warn!(error = ?e, %world, item_id, "Error getting listings");
        } else {
            tracing::error!(error = ?e, %world, item_id, "Error getting listings");
        }
    })?;
    Ok(CurrentlyShownItem {
        listings: listings
            .into_iter()
            .flat_map(|(l, r)| r.map(|r| (l.into(), r.into())))
            .collect(),
        sales: sales.into_iter().map(|s| s.into()).collect(),
        last_updated: last_updated
            .into_iter()
            .map(|updated| WorldItemLastUpdated {
                world_id: updated.world_id,
                updated_at: updated.date_time,
            })
            .collect(),
    })
}

/// Compact extended sale history for charting. Returns up to `limit` rows (default
/// 1000, capped at 10000) of price/quantity/timestamp/world/hq — no buyer metadata.
/// Auto-loaded by the price chart on the client after hydration.
#[tracing::instrument(skip(db, world_cache))]
async fn extended_sale_history(
    State(db): State<UltrosDb>,
    State(world_cache): State<Arc<WorldCache>>,
    Path((world, item_id)): Path<(String, i32)>,
    axum::extract::Query(query): axum::extract::Query<ExtendedHistoryQuery>,
) -> Result<axum::Json<ExtendedSaleHistory>, WebError> {
    const DEFAULT_LIMIT: u64 = 1_000;
    const MAX_LIMIT: u64 = 10_000;
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    let selected_value = world_cache.lookup_value_by_name(&world)?;
    let worlds = world_cache
        .get_all_worlds_in(&selected_value)
        .ok_or_else(|| Error::msg("Unable to get worlds"))?;
    let sales = db
        .get_compact_sale_history(worlds.iter().copied(), item_id, limit)
        .await
        .inspect_err(|e| tracing::error!(error = ?e, "Error getting extended sales"))?;
    let response = ExtendedSaleHistory {
        sales: sales
            .into_iter()
            .map(|s| CompactSale {
                quantity: s.quantity,
                price_per_item: s.price_per_item,
                hq: s.hq,
                sold_date: s.sold_date,
                world_id: s.world_id,
            })
            .collect(),
    };
    Ok(axum::Json(response))
}

#[derive(serde::Deserialize, Debug, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ExtendedHistoryQuery {
    /// Maximum number of compact sales to return (default 1000, clamped to 1..=10000).
    limit: Option<u64>,
}

#[derive(serde::Deserialize, Debug, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct PriceSeriesQuery {
    /// Return bucket summaries only. Keep the selected interval stable across
    /// markets unless the number of buckets exceeds the response limit.
    #[serde(default)]
    pub(crate) buckets_only: bool,
    /// Compare with one other market of the same type. `group` must match
    /// that type, so both markets receive distinct, aligned time series.
    pub(crate) against: Option<String>,
    /// Start of time window (inclusive, Unix timestamp in seconds). Defaults to 12 years ago.
    pub(crate) from: Option<i64>,
    /// End of time window (exclusive, Unix timestamp in seconds). Defaults to now.
    pub(crate) to: Option<i64>,
    /// Desired bucket width in seconds (snapped onto the server ladder; auto-selected if omitted).
    pub(crate) bucket: Option<i64>,
    /// Aggregation series grouping: `world` (default), `datacenter`, or `region`.
    pub(crate) group: Option<String>,
    /// Quality filter: `any` (default), `hq`, or `nq`.
    pub(crate) hq: Option<String>,
}

#[derive(serde::Deserialize, Debug, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct PriceDensityQuery {
    /// Start of time window (inclusive, Unix timestamp in seconds). Defaults to 12 years ago.
    pub(crate) from: Option<i64>,
    /// End of time window (exclusive, Unix timestamp in seconds). Defaults to now.
    pub(crate) to: Option<i64>,
    /// Desired bucket width in seconds (snapped onto the server ladder; auto-selected if omitted).
    pub(crate) bucket: Option<i64>,
    /// Quality filter: `any` (default), `hq`, or `nq`.
    pub(crate) hq: Option<String>,
    /// Number of uniform price bins along the Y axis (default 32, clamped to 8..=96).
    pub(crate) price_bins: Option<u16>,
}

/// Above this many sales in the window we stop shipping raw rows and the
/// chart draws buckets only. Raw dots become a zoomed-in affordance rather
/// than a default — which is the entire point of this endpoint.
const RAW_SALE_LIMIT: u64 = 2_000;

/// Target ceiling on buckets across all series in one response. Exceeding it
/// widens the bucket a ladder step and retries rather than truncating —
/// truncation would silently drop the oldest data, which is the data the
/// caller asked for. This is enforced only while the widening ladder has
/// room: once `widen_bucket` can't widen any further (the widest step is
/// already in use), the loop ships the oversized response as-is instead of
/// truncating or erroring. Reaching that point needs a pathological request
/// — decades of range fanned out across many series — but when it happens,
/// a large response beats 400ing a legitimate request.
const MAX_BUCKETS: usize = 20_000;

/// Map every world in scope to its series key at `group`.
///
/// `WorldCache::get_all_worlds_in` yields bare world ids, so coarser groupings
/// resolve each one through the cache. Worlds that fail to resolve are dropped
/// rather than mapped to a sentinel — a sentinel would silently merge them into
/// one bogus series. This list must stay in sync with the `world_id IN (...)`
/// filter the query builds from it; see the invariant note on `group_expr` in
/// `ultros_clickhouse::queries`.
fn world_group_map(
    world_cache: &WorldCache,
    world_ids: &[i32],
    group: SeriesGroup,
) -> Vec<(i32, i32)> {
    if group == SeriesGroup::World {
        return world_ids.iter().map(|&id| (id, id)).collect();
    }
    world_ids
        .iter()
        .filter_map(|&world_id| {
            let result = world_cache
                .lookup_selector(&AnySelector::World(world_id))
                .ok()?;
            let world = result.as_world().ok()?;
            let key = match group {
                SeriesGroup::World => world.id,
                SeriesGroup::Datacenter => world.datacenter_id,
                SeriesGroup::Region => {
                    match world_cache
                        .lookup_selector(&AnySelector::Datacenter(world.datacenter_id))
                        .ok()?
                    {
                        AnyResult::Datacenter(dc) => dc.region_id,
                        // `lookup_selector(&AnySelector::Datacenter(_))` always
                        // returns `AnyResult::Datacenter` or an `Err` (handled
                        // by the `?` above); this arm is unreachable but kept
                        // exhaustive rather than matched with an `unwrap`.
                        _ => return None,
                    }
                }
            };
            Some((world_id, key))
        })
        .collect()
}

/// Groups consecutive rows sharing `series_id` into one [`PriceSeriesEntry`]
/// each.
///
/// This relies on `ultros_clickhouse::queries::price_series` returning rows
/// ordered by `(series_id, bucket)` — a single linear pass appending to the
/// last entry is only correct because rows for the same series are
/// guaranteed contiguous. It does **not** re-sort or group by a `HashMap`.
/// If the query's `ORDER BY` is ever changed, this function must change
/// with it (or be rewritten to group defensively), otherwise interleaved
/// rows for one series would silently split into multiple entries.
fn fold_price_series_rows(rows: &[PriceSeriesRow]) -> Vec<PriceSeriesEntry> {
    let mut entries: Vec<PriceSeriesEntry> = Vec::new();
    for row in rows {
        let bucket = PriceBucket {
            ts: row.bucket.naive_utc(),
            open: row.open as i32,
            high: row.high as i32,
            low: row.low as i32,
            close: row.close as i32,
            gil: row.gil as i64,
            units: row.units as i64,
            sales: row.sales as u32,
            p25: row.p25 as i32,
            p50: row.p50 as i32,
            p75: row.p75 as i32,
        };
        match entries.last_mut() {
            Some(entry) if entry.id == row.series_id => entry.buckets.push(bucket),
            _ => entries.push(PriceSeriesEntry {
                id: row.series_id,
                buckets: vec![bucket],
            }),
        }
    }
    entries
}

/// Resolve the bucket width to query at: an explicit, valid request wins
/// (snapped onto the ladder), otherwise the ladder picks one from the span.
/// Shared by the handler (which needs this *before* the widening loop, to
/// build a stable cache key) and [`build_price_series`] (which needs it as
/// the loop's starting point) so the two can't drift apart.
fn resolve_bucket_seconds(bucket: Option<i64>, span_secs: i64) -> i64 {
    match bucket {
        Some(requested) if requested > 0 => snap_bucket_seconds(requested),
        _ => bucket_seconds_for_span(span_secs),
    }
}

/// How long a cached response stays servable, and — for an open-ended window
/// — the grain [`open_window_cache_stamp`] quantizes its cache key onto.
/// Deriving both from one place means exactly one entry per item/scope is live
/// at a time: the key rolls over on the same schedule the entry expires on.
///
/// Capped at an hour so an open window is never served staler than that, and
/// floored at a minute so a hypothetical sub-minute bucket couldn't turn the
/// cache into a no-op. A closed window is immutable, so it just takes the cap.
fn cache_ttl_secs(closed: bool, bucket_seconds: i64) -> u64 {
    if closed {
        3_600
    } else {
        (bucket_seconds as u64).clamp(60, 3_600)
    }
}

/// Quantize an open-ended window's end onto a `grain`-second grid, for use in
/// the **cache key only** — never for the window actually queried.
///
/// An open-ended request ends at "now", so feeding that raw timestamp into the
/// cache key mints a fresh entry every second and the cache never hits.
/// Rounding it onto the same grid as the entry's TTL keeps one live entry per
/// item/scope, which is all the quantization was ever for.
///
/// This deliberately moves the *key* and not the queried window. Flooring the
/// window itself — which both handlers used to do, at `bucket_seconds`
/// granularity — drags the query's exclusive upper bound backwards, excluding
/// every sale after the boundary. An open-ended "full history" request
/// resolves to a 12-year span, the ladder duly picks its widest step (30
/// days), and so the newest 0–30 days of sales silently vanished from every
/// chart. Serving a slightly stale snapshot is the cache's job and is bounded
/// by the TTL; narrowing the window is data loss and is not.
fn open_window_cache_stamp(to_ts: i64, grain: i64) -> i64 {
    let grain = grain.max(1);
    to_ts - to_ts.rem_euclid(grain)
}

/// Defaults move with `now`, including the lower bound. Quantize only their
/// cache identities; explicit timestamps remain exact and queries keep the
/// original window, including the newest partial bucket.
fn chart_cache_window(
    from: i64,
    to: i64,
    default_from: bool,
    default_to: bool,
    grain: i64,
) -> (i64, i64) {
    (
        if default_from {
            open_window_cache_stamp(from, grain)
        } else {
            from
        },
        if default_to {
            open_window_cache_stamp(to, grain)
        } else {
            to
        },
    )
}

/// Uniform bin height covering `[lo, hi]` inclusive in `bins` steps, floored
/// at 1 gil so degenerate windows (every sale at one price) still bin sanely.
pub(crate) fn density_bin_width(lo: u32, hi: u32, bins: u16) -> f64 {
    ultros_store::archive::density_bin_width(lo, hi, bins)
}

/// Request shape for [`build_price_series`], bundled into one struct so the
/// function stays under clippy's argument-count lint — `ch`/`world_cache`
/// stay separate since they're handles, not request data.
pub(crate) struct PriceSeriesArgs<'a> {
    pub buckets_only: bool,
    pub against: Option<&'a str>,
    /// A world, datacenter, or region name; expanded to its constituent
    /// worlds via `world_cache`.
    pub world: &'a str,
    pub item_id: i32,
    pub from: chrono::DateTime<chrono::Utc>,
    pub to: chrono::DateTime<chrono::Utc>,
    pub group: SeriesGroup,
    pub hq: HqFilter,
    /// Mirrors the JSON endpoint's `bucket` query param: `Some(n)` with
    /// `n > 0` snaps `n` onto the ladder and starts the widening loop there;
    /// anything else (including `None`) lets [`bucket_seconds_for_span`]
    /// pick from `[from, to)`.
    pub bucket: Option<i64>,
}

/// Resolves a `PriceSeries` for `args.item_id` within `[args.from, args.to)`
/// at `args.group` granularity, filtered by `args.hq`, scoped to the worlds
/// `args.world` (a world, datacenter, or region name) expands to.
///
/// Shared by the `/api/v1/price_series` JSON endpoint and the item-card PNG
/// so the two can never disagree about what the chart shows: same world
/// resolution, same bucket-widening ladder, same raw-sale cutoff
/// ([`RAW_SALE_LIMIT`]), same response-domain calculation.
pub(crate) async fn build_price_series(
    analytics: &crate::analytics::AnalyticsBackend,
    world_cache: &WorldCache,
    args: PriceSeriesArgs<'_>,
) -> Result<PriceSeries, WebError> {
    let PriceSeriesArgs {
        buckets_only,
        against,
        world,
        item_id,
        from,
        to,
        group,
        hq,
        bucket,
    } = args;
    if from >= to {
        return Err(WebError::BadRequest);
    }

    let selected_value = world_cache.lookup_value_by_name(world)?;
    let mut worlds = world_cache
        .get_all_worlds_in(&selected_value)
        .ok_or_else(|| Error::msg("Unable to get worlds"))?;

    if let Some(name) = against {
        // A union of disjoint peers gives both series the same adaptive
        // interval in one query. Keep overlapping scopes out of this path:
        // the world -> group map cannot count a sale in two places.
        let other = world_cache.lookup_value_by_name(name)?;
        let level = |value: &AnyResult<'_>| match value {
            AnyResult::World(_) => SeriesGroup::World,
            AnyResult::Datacenter(_) => SeriesGroup::Datacenter,
            AnyResult::Region(_) => SeriesGroup::Region,
        };
        if selected_value == other || level(&selected_value) != group || level(&other) != group {
            return Err(WebError::BadRequest);
        }
        worlds.extend(
            world_cache
                .get_all_worlds_in(&other)
                .ok_or(WebError::BadRequest)?,
        );
    }

    let world_to_group = world_group_map(world_cache, &worlds, group);

    let span_secs = (to - from).num_seconds().max(1);
    let mut bucket_seconds = resolve_bucket_seconds(bucket, span_secs);

    // The starting width is derived from the *requested* span, which for an
    // open-ended "full history" request is years — while the data may only
    // cover months. At that mismatch the ladder picks 30-day buckets and the
    // whole history collapses into one or two points. So after the first
    // pass, re-derive the width from the span the rows actually cover and
    // re-query once if the ladder picks a narrower step (`may_narrow` keeps
    // this to a single extra query; the inner loop still widens whenever a
    // response would exceed MAX_BUCKETS).
    // Independently narrowing a comparison to the observed range on each
    // world would align medians for *different* periods at the same timestamp.
    let mut may_narrow = !buckets_only;
    let rows = loop {
        let rows = loop {
            let rows = analytics
                .price_series(
                    item_id,
                    &world_to_group,
                    group,
                    hq,
                    from,
                    to,
                    bucket_seconds,
                )
                .await
                .map_err(|e| {
                    tracing::warn!(error = ?e, item_id, "price_series analytics query failed");
                    crate::web::error::ClickHouseQueryError::new("price_series", e)
                })?;

            if rows.len() <= MAX_BUCKETS {
                break rows;
            }
            match widen_bucket(bucket_seconds) {
                Some(wider) => bucket_seconds = wider,
                // Already at the top of the ladder: ship what we have rather
                // than looping forever.
                None => break rows,
            }
        };

        if may_narrow {
            may_narrow = false;
            let first = rows.iter().map(|r| r.bucket).min();
            let last = rows.iter().map(|r| r.bucket).max();
            if let (Some(first), Some(last)) = (first, last) {
                // Bucket timestamps are starts, so the last bucket extends
                // one width past its own ts.
                let actual_span = (last - first).num_seconds() + bucket_seconds;
                if let Some(narrower) = narrow_bucket_for_actual_span(actual_span, bucket_seconds) {
                    bucket_seconds = narrower;
                    continue;
                }
            }
        }
        break rows;
    };

    let total_sales: u64 = rows.iter().map(|r| r.sales).sum();
    let series = fold_price_series_rows(&rows);

    let raw = if !buckets_only && total_sales > 0 && total_sales <= RAW_SALE_LIMIT {
        // Sourced from ClickHouse, not `UltrosDb::get_compact_sale_history`:
        // that Postgres query has no date bound (most recent `limit` sales
        // per world *as of now*), so filtering it to an arbitrary [from, to)
        // window client-side silently comes back empty whenever `to` isn't
        // near "now" — exactly what this endpoint's `from`/`to` query params
        // support. `raw_sales` uses the identical WHERE shape as the bucket
        // query above (same item/worlds/window/hq), so the dots can never
        // disagree with the buckets about what's in the window. This also
        // means `hq` now filters raw sales too, matching the buckets (it
        // previously didn't).
        let sales = analytics
            .raw_sales(item_id, &worlds, hq, from, to, RAW_SALE_LIMIT)
            .await
            .map_err(|e| {
                tracing::warn!(error = ?e, item_id, "price_series raw_sales analytics query failed");
                crate::web::error::ClickHouseQueryError::new("raw_sales", e)
            })?;
        Some(
            sales
                .into_iter()
                .map(|s| CompactSale {
                    quantity: s.quantity as i32,
                    price_per_item: s.price_per_item as i32,
                    hq: s.hq != 0,
                    sold_date: s.sold_date.naive_utc(),
                    world_id: s.world_id,
                })
                .collect(),
        )
    } else {
        None
    };

    // The response domain is the actual data span, not the requested one —
    // falls back to the requested bounds when there are no rows at all.
    let domain_from = series
        .iter()
        .flat_map(|e| e.buckets.iter())
        .map(|b| b.ts)
        .min()
        .unwrap_or_else(|| from.naive_utc());
    let domain_to = series
        .iter()
        .flat_map(|e| e.buckets.iter())
        .map(|b| b.ts)
        .max()
        .unwrap_or_else(|| to.naive_utc());

    Ok(PriceSeries {
        bucket_seconds,
        group,
        from: domain_from,
        to: domain_to,
        series,
        raw,
    })
}

/// `GET /api/v1/price_series/{world}/{itemid}` — server-bucketed price/volume
/// series backing the item page chart, replacing the browser-side bucketing
/// of up to 10,000 raw rows from `extended_sale_history`.
///
/// Named `price_series` like the query function it wraps
/// (`ultros_clickhouse::queries::price_series`); calls into that function are
/// fully qualified to disambiguate.
///
/// Caching and serialization live here; the actual series construction is
/// [`build_price_series`], shared with the item-card PNG handler.
pub(crate) async fn serve_price_series(
    world_cache: &Arc<WorldCache>,
    analytics: &crate::analytics::AnalyticsBackend,
    cache: &crate::web::price_series_cache::PriceSeriesCache,
    world: &str,
    item_id: i32,
    query: &PriceSeriesQuery,
) -> Result<axum::response::Response, error::SharedWebError> {
    let group = match query.group.as_deref() {
        Some("region") => SeriesGroup::Region,
        Some("datacenter") => SeriesGroup::Datacenter,
        _ => SeriesGroup::World,
    };
    let hq = match query.hq.as_deref() {
        Some("hq") => HqFilter::Hq,
        Some("nq") => HqFilter::Nq,
        _ => HqFilter::Any,
    };

    let now = chrono::Utc::now();
    let to = match query.to {
        Some(t) => chrono::DateTime::from_timestamp(t, 0)
            .ok_or_else(|| error::SharedWebError::from(WebError::BadRequest))?,
        None => now,
    };
    let from = match query.from {
        Some(t) => chrono::DateTime::from_timestamp(t, 0)
            .ok_or_else(|| error::SharedWebError::from(WebError::BadRequest))?,
        None => now - chrono::Duration::days(365 * 12),
    };
    if from >= to {
        return Err(WebError::BadRequest.into());
    }

    let span_secs = (to - from).num_seconds().max(1);
    let bucket_seconds = resolve_bucket_seconds(query.bucket, span_secs);

    // A closed window is immutable; an open one is a snapshot of "now" and
    // stays servable until its TTL expires.
    let ttl_secs = cache_ttl_secs(query.to.is_some(), bucket_seconds);
    let ttl = std::time::Duration::from_secs(ttl_secs);

    // `to` itself is left at `now`: only the cache key is quantized, so live
    // views still share an entry without the query window losing its newest
    // sales. See [`open_window_cache_stamp`] for why flooring `to` is a bug.
    let (cache_from, cache_to) = chart_cache_window(
        from.timestamp(),
        to.timestamp(),
        query.from.is_none(),
        query.to.is_none(),
        ttl_secs as i64,
    );

    // The cache key is built from the *pre-widening* `bucket_seconds` — the
    // value resolved above from the request, before `build_price_series`'s
    // internal loop potentially widens (or narrows) it in response to how
    // much data comes back.
    // Swapping the primary market changes the presentation, not the
    // underlying series. Share this cache entry in either direction.
    let (world_owned, against) = match query.against.as_deref() {
        Some(second) if second < world => (second.to_owned(), Some(world.to_owned())),
        other => (world.to_owned(), other.map(str::to_owned)),
    };
    let buckets_only = query.buckets_only;
    let cache_key = crate::web::price_series_cache::CacheKey {
        buckets_only,
        against: against.clone(),
        item_id,
        scope: world_owned.clone(),
        from: cache_from,
        to: cache_to,
        default_from: query.from.is_none(),
        default_to: query.to.is_none(),
        bucket: bucket_seconds,
        group: group.as_str(),
        hq: hq.as_str(),
        bins: 0,
    };
    let analytics = analytics.clone();
    let world_cache = world_cache.clone();
    let body = cache
        .get_or_load(cache_key, ttl, move || async move {
            let payload = build_price_series(
                &analytics,
                &world_cache,
                PriceSeriesArgs {
                    buckets_only,
                    against: against.as_deref(),
                    world: &world_owned,
                    item_id,
                    from,
                    to,
                    group,
                    hq,
                    bucket: Some(bucket_seconds),
                },
            )
            .await?;

            serde_json::to_string(&payload).map_err(|e| WebError::from(anyhow::Error::from(e)))
        })
        .await?;
    Ok(cached_json(body, ttl))
}

pub(crate) async fn price_series(
    State(market): State<Arc<dyn crate::market_client::MarketClient>>,
    Path((world, item_id)): Path<(String, i32)>,
    axum::extract::Query(query): axum::extract::Query<PriceSeriesQuery>,
) -> Result<axum::response::Response, error::SharedWebError> {
    market.price_series(&world, item_id, &query).await
}

/// Last-observed cheapest listing, sampled across every world in scope.
pub(crate) async fn serve_floor_history(
    world_cache: &Arc<WorldCache>,
    analytics: &crate::analytics::AnalyticsBackend,
    cache: &crate::web::price_series_cache::PriceSeriesCache,
    world: &str,
    item_id: i32,
    query: &PriceSeriesQuery,
) -> Result<axum::response::Response, WebError> {
    let now = chrono::Utc::now().timestamp();
    let to = query.to.unwrap_or(now).min(now);
    let from = query.from.unwrap_or(0);
    // ClickHouse DateTime uses unsigned 32-bit seconds.
    if from < 0 || from >= to || to > i64::from(u32::MAX) {
        return Err(WebError::BadRequest);
    }
    let hq = match query.hq.as_deref() {
        Some("hq") => HqFilter::Hq,
        Some("nq") => HqFilter::Nq,
        _ => HqFilter::Any,
    };
    let ttl = std::time::Duration::from_secs(60);
    let key = crate::web::price_series_cache::CacheKey {
        buckets_only: false,
        against: None,
        item_id,
        scope: world.to_string(),
        from,
        to: if query.to.is_some() {
            to
        } else {
            open_window_cache_stamp(to, 60)
        },
        default_from: false,
        default_to: query.to.is_none(),
        bucket: 0,
        group: "floor",
        hq: hq.as_str(),
        bins: 0,
    };
    if let Some(hit) = cache.get(&key) {
        return Ok(cached_json(hit, ttl));
    }
    let selected = world_cache.lookup_value_by_name(world)?;
    let worlds = world_cache
        .get_all_worlds_in(&selected)
        .ok_or_else(|| Error::msg("Unable to get worlds"))?;
    let payload = analytics
        .floor_history(item_id, &worlds, hq, from, to)
        .await
        .map_err(|e| crate::web::error::ClickHouseQueryError::new("floor_history", e))?;
    let body = serde_json::to_string(&payload).map_err(anyhow::Error::from)?;
    cache.insert(key, body.clone(), ttl);
    Ok(cached_json(body, ttl))
}

pub(crate) async fn floor_history(
    State(market): State<Arc<dyn crate::market_client::MarketClient>>,
    Path((world, item_id)): Path<(String, i32)>,
    axum::extract::Query(query): axum::extract::Query<PriceSeriesQuery>,
) -> Result<axum::response::Response, WebError> {
    market.floor_history(&world, item_id, &query).await
}

#[derive(serde::Deserialize, Debug, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct PressureQuery {
    /// Start of time window (Unix timestamp in seconds). Defaults to 0 (clamped to world floor anchor).
    pub(crate) from: Option<i64>,
    /// End of time window (Unix timestamp in seconds). Defaults to now.
    pub(crate) to: Option<i64>,
    /// Desired bucket width in seconds (snapped onto chart bucket ladder; default 3600).
    pub(crate) bucket: Option<i64>,
    /// Quality filter: `any` (default), `hq`, or `nq`.
    pub(crate) hq: Option<String>,
}

/// Most buckets one pressure response may carry.
const PRESSURE_MAX_BUCKETS: i64 = 2000;

/// Snap to the chart's bucket ladder, then widen until the window fits the
/// cap. The client asks for the price chart's bucket so bars line up; only a
/// window the chart itself would not draw at that width gets widened.
fn fit_pressure_bucket(from: i64, to: i64, requested: i64) -> i64 {
    let mut bucket = snap_bucket_seconds(requested.max(1));
    while (to - from) / bucket > PRESSURE_MAX_BUCKETS {
        match widen_bucket(bucket) {
            Some(wider) => bucket = wider,
            None => break,
        }
    }
    bucket
}

/// Undercut pressure for one item on one world. Undercuts only compete
/// within a world, so datacenter and region scopes are rejected.
pub(crate) async fn serve_undercut_pressure(
    world_cache: &Arc<WorldCache>,
    analytics: &crate::analytics::AnalyticsBackend,
    cache: &crate::web::price_series_cache::PriceSeriesCache,
    world: &str,
    item_id: i32,
    query: &PressureQuery,
) -> Result<axum::response::Response, WebError> {
    static QUERIES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let now = chrono::Utc::now().timestamp();
    let to = query.to.unwrap_or(now).min(now);
    let from = query.from.unwrap_or(0);
    if from < 0 || from >= to || to > i64::from(u32::MAX) {
        return Err(WebError::BadRequest);
    }
    let hq = match query.hq.as_deref() {
        Some("hq") => HqFilter::Hq,
        Some("nq") => HqFilter::Nq,
        _ => HqFilter::Any,
    };
    let selected = world_cache.lookup_value_by_name(world)?;
    let AnySelector::World(world_id) = AnySelector::from(&selected) else {
        return Err(WebError::BadRequest);
    };
    let requested_bucket = query.bucket.unwrap_or(3600);
    let ttl = std::time::Duration::from_secs(60);
    let key = crate::web::price_series_cache::CacheKey {
        buckets_only: false,
        against: None,
        item_id,
        scope: world.to_string(),
        from,
        to: if query.to.is_some() {
            to
        } else {
            open_window_cache_stamp(to, 60)
        },
        default_from: false,
        default_to: query.to.is_none(),
        bucket: requested_bucket,
        group: "pressure",
        hq: hq.as_str(),
        bins: 0,
    };
    if let Some(hit) = cache.get(&key) {
        return Ok(cached_json(hit, ttl));
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    let _permit = tokio::time::timeout_at(deadline, QUERIES.acquire())
        .await
        .map_err(|_| WebError::TemporarilyUnavailable)?
        .map_err(|_| WebError::TemporarilyUnavailable)?;
    let work = async {
        let anchor = analytics
            .floor_anchors(&[world_id])
            .await?
            .get(&world_id)
            .copied();
        let from = anchor.map_or(from, |a| from.max(a)).min(to - 1);
        let bucket_seconds = fit_pressure_bucket(from, to, requested_bucket);
        analytics
            .undercut_pressure(
                item_id,
                world_id,
                hq,
                ultros_clickhouse::undercut_pressure::PressureParams {
                    world_id,
                    from,
                    to,
                    bucket_seconds,
                    now,
                    anchor,
                },
            )
            .await
    };
    let payload = tokio::time::timeout_at(deadline, work)
        .await
        .map_err(|_| WebError::TemporarilyUnavailable)?
        .map_err(|e| crate::web::error::ClickHouseQueryError::new("undercut_pressure", e))?;
    let body = serde_json::to_string(&payload).map_err(anyhow::Error::from)?;
    cache.insert(key, body.clone(), ttl);
    Ok(cached_json(body, ttl))
}

pub(crate) async fn undercut_pressure(
    State(market): State<Arc<dyn crate::market_client::MarketClient>>,
    Path((world, item_id)): Path<(String, i32)>,
    axum::extract::Query(query): axum::extract::Query<PressureQuery>,
) -> Result<axum::response::Response, WebError> {
    market.undercut_pressure(&world, item_id, &query).await
}

/// Bounded multi-item extension of the chart history API, with exact floor
/// bounds and explicit unknown samples. Cache namespace includes cadence/quality.
pub(crate) async fn serve_floor_history_batch(
    world_cache: &Arc<WorldCache>,
    analytics: &crate::analytics::AnalyticsBackend,
    cache: &crate::web::price_series_cache::PriceSeriesCache,
    world: &str,
    request: &ultros_api_types::floor_history::FloorHistoryRequest,
) -> Result<axum::response::Response, WebError> {
    use ultros_api_types::floor_history::{FloorHistoryBatch, ItemFloorHistory};
    if !request.valid() || request.to > chrono::Utc::now().timestamp() {
        return Err(WebError::BadRequest);
    }
    let selected = world_cache.lookup_value_by_name(world)?;
    let worlds = world_cache
        .get_all_worlds_in(&selected)
        .ok_or(WebError::NotFound)?;
    let ttl = std::time::Duration::from_secs(60);
    let key = |item_id, hq| crate::web::price_series_cache::CacheKey {
        buckets_only: false,
        against: None,
        item_id,
        scope: world.to_string(),
        from: request.from,
        to: request.to,
        default_from: false,
        default_to: false,
        bucket: request.interval.seconds(),
        group: "floor_window",
        hq: if hq { "hq" } else { "nq" },
        bins: 0,
    };
    let mut hits = Vec::new();
    let mut complete = true;
    for item_id in request
        .item_ids
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
    {
        for hq in [false, true]
            .into_iter()
            .filter(|q| request.hq.is_none_or(|wanted| *q == wanted))
        {
            match cache
                .get(&key(item_id, hq))
                .and_then(|body| serde_json::from_slice::<ItemFloorHistory>(&body).ok())
            {
                Some(hit) => hits.push(hit),
                None => complete = false,
            }
        }
    }
    let payload = if complete {
        FloorHistoryBatch { series: hits }
    } else {
        static QUERIES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let _permit = QUERIES
            .try_acquire()
            .map_err(|_| WebError::TemporarilyUnavailable)?;
        let batch = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            analytics.floor_history_batch(&worlds, request),
        )
        .await
        .map_err(|_| WebError::TemporarilyUnavailable)?
        .map_err(|e| crate::web::error::ClickHouseQueryError::new("floor_history_batch", e))?;
        for series in &batch.series {
            cache.insert(
                key(series.item_id, series.hq),
                serde_json::to_string(series).map_err(anyhow::Error::from)?,
                ttl,
            );
        }
        batch
    };
    let mut response = cached_json(
        serde_json::to_string(&payload).map_err(anyhow::Error::from)?,
        ttl,
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(response)
}

pub(crate) async fn floor_history_batch(
    State(market): State<Arc<dyn crate::market_client::MarketClient>>,
    Path(world): Path<String>,
    axum::Json(request): axum::Json<ultros_api_types::floor_history::FloorHistoryRequest>,
) -> Result<axum::response::Response, WebError> {
    market.floor_history_batch(&world, &request).await
}

/// JSON response carrying a `Cache-Control` matching the in-process TTL, so
/// the browser and any CDN absorb repeats too.
fn cached_json(
    body: impl Into<axum::body::Bytes>,
    ttl: std::time::Duration,
) -> axum::response::Response {
    let body = body.into();
    let secs = ttl.as_secs();
    let swr = secs.saturating_mul(4).clamp(60, 1_800);
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (
                axum::http::header::CACHE_CONTROL,
                api::public_cache_control(secs, swr, api::PUBLIC_STALE_IF_ERROR_SECS),
            ),
        ],
        body,
    )
        .into_response()
}

/// JSON response backed by a pre-compressed [`encoded_body::EncodedBody`] slab,
/// negotiating `Accept-Encoding` (`zstd`/`br`/`gzip`/`identity`) and setting
/// `Vary: accept-encoding` alongside age-adjusted public CDN `Cache-Control`
/// computed *after* encoding finishes so cold-encode latency never extends
/// downstream freshness or SWR past the origin cache deadline.
pub(crate) async fn cached_encoded_json(
    loaded: &json_cache::SwrValue,
    headers: &axum::http::HeaderMap,
    ttl: std::time::Duration,
) -> axum::response::Response {
    let secs = ttl.as_secs();
    let swr = std::time::Duration::from_secs(secs.saturating_mul(4).clamp(60, 1_800));
    let stored_at = loaded.stored_at;
    let fresh_until = loaded.fresh_until;
    let stale_until = loaded.stale_until;
    loaded
        .body
        .into_json_response_with_cache_control(
            headers,
            move || {
                api::public_cache_control_for_deadlines(
                    ttl,
                    swr,
                    api::PUBLIC_STALE_IF_ERROR_SECS,
                    stored_at,
                    fresh_until,
                    stale_until,
                    std::time::Instant::now(),
                )
            },
            &[],
        )
        .await
}

/// JSON response for degraded `200 OK` fallbacks (e.g. ClickHouse soft-fail)
/// that must never be stored in a browser or CDN cache.
#[cfg(test)]
fn uncached_json(body: impl Into<axum::body::Bytes>) -> axum::response::Response {
    let body = body.into();
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (
                axum::http::header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            ),
        ],
        body,
    )
        .into_response()
}

#[derive(serde::Deserialize, Debug, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct GameHistoryQuery {
    /// Optional release track filter: `global`, `china`, or `korea`. Omit for all tracks.
    track: Option<String>,
}

/// `GET /api/v1/game-history` — the patch/expansion release calendar
/// backing the chart's milestone bands. The WASM chart reads the seed table
/// directly from `ultros_api_types::game_history` (no round trip); this
/// endpoint exists for external consumers and as the future seam where a
/// Postgres-backed table could override the seed. A few KB, changes ~4
/// times a year, hence the day-long `Cache-Control`.
async fn game_history(
    axum::extract::Query(query): axum::extract::Query<GameHistoryQuery>,
) -> Result<axum::response::Response, WebError> {
    use ultros_api_types::game_history::{GAME_PATCHES, PatchTrack};
    let track = match query.track.as_deref() {
        Some("global") => Some(PatchTrack::Global),
        Some("china") => Some(PatchTrack::China),
        Some("korea") => Some(PatchTrack::Korea),
        Some(_) => return Err(WebError::BadRequest),
        None => None,
    };
    let patches: Vec<_> = GAME_PATCHES
        .iter()
        .filter(|p| track.is_none_or(|t| p.track == t))
        .collect();
    let body = serde_json::to_string(&patches).map_err(anyhow::Error::from)?;
    Ok(cached_json(body, std::time::Duration::from_secs(86_400)))
}

/// `GET /api/v1/price_density/{world}/{itemid}` — sale counts on a
/// time × price grid for the chart's density mode. Same window/HQ semantics,
/// bucket ladder, cache, and `Cache-Control` plumbing as [`price_series`];
/// the payload is bounded by `buckets × price_bins` regardless of volume.
///
/// Named `price_density` like the query function it wraps; calls into
/// `ultros_clickhouse::queries` are fully qualified to disambiguate.
pub(crate) async fn serve_price_density(
    world_cache: &Arc<WorldCache>,
    analytics: &crate::analytics::AnalyticsBackend,
    cache: &crate::web::price_series_cache::PriceSeriesCache,
    world: &str,
    item_id: i32,
    query: &PriceDensityQuery,
) -> Result<axum::response::Response, error::SharedWebError> {
    let hq = match query.hq.as_deref() {
        Some("hq") => HqFilter::Hq,
        Some("nq") => HqFilter::Nq,
        _ => HqFilter::Any,
    };
    let bins = query.price_bins.unwrap_or(32).clamp(8, 96);

    let now = chrono::Utc::now();
    let to = match query.to {
        Some(t) => chrono::DateTime::from_timestamp(t, 0)
            .ok_or_else(|| error::SharedWebError::from(WebError::BadRequest))?,
        None => now,
    };
    let from = match query.from {
        Some(t) => chrono::DateTime::from_timestamp(t, 0)
            .ok_or_else(|| error::SharedWebError::from(WebError::BadRequest))?,
        None => now - chrono::Duration::days(365 * 12),
    };
    if from >= to {
        return Err(WebError::BadRequest.into());
    }

    let span_secs = (to - from).num_seconds().max(1);
    let mut bucket_seconds = resolve_bucket_seconds(query.bucket, span_secs);
    while span_secs / bucket_seconds > MAX_BUCKETS as i64 {
        match widen_bucket(bucket_seconds) {
            Some(wider) => bucket_seconds = wider,
            None => break,
        }
    }

    let ttl_secs = cache_ttl_secs(query.to.is_some(), bucket_seconds);
    let ttl = std::time::Duration::from_secs(ttl_secs);
    let (cache_from, cache_to) = chart_cache_window(
        from.timestamp(),
        to.timestamp(),
        query.from.is_none(),
        query.to.is_none(),
        ttl_secs as i64,
    );

    let world_owned = world.to_string();
    let cache_key = crate::web::price_series_cache::CacheKey {
        buckets_only: false,
        against: None,
        item_id,
        scope: world_owned.clone(),
        from: cache_from,
        to: cache_to,
        default_from: query.from.is_none(),
        default_to: query.to.is_none(),
        bucket: bucket_seconds,
        group: "density",
        hq: hq.as_str(),
        bins,
    };
    let world_cache = world_cache.clone();
    let analytics = analytics.clone();
    let body = cache
        .get_or_load(cache_key, ttl, move || async move {
            let selected_value = world_cache.lookup_value_by_name(&world_owned)?;
            let worlds = world_cache
                .get_all_worlds_in(&selected_value)
                .ok_or_else(|| Error::msg("Unable to get worlds"))?;

            let result = analytics
                .price_density_combined(item_id, &worlds, hq, from, to, bucket_seconds, bins)
                .await
                .map_err(|e| {
                    tracing::warn!(error = ?e, item_id, "price_density analytics query failed");
                    crate::web::error::ClickHouseQueryError::new("price_density", e)
                })?;

            let payload = match result {
                None => ultros_api_types::price_density::PriceDensity {
                    bucket_seconds,
                    from: from.naive_utc(),
                    to: to.naive_utc(),
                    price_lo: 0,
                    bin_width: 1.0,
                    price_bins: bins,
                    cells: Vec::new(),
                },
                Some((lo, bin_width, rows)) => ultros_api_types::price_density::PriceDensity {
                    bucket_seconds,
                    from: from.naive_utc(),
                    to: to.naive_utc(),
                    price_lo: lo as i32,
                    bin_width,
                    price_bins: bins,
                    cells: rows
                        .into_iter()
                        .map(|r| ultros_api_types::price_density::DensityCell {
                            ts: r.bucket.naive_utc(),
                            bin: r.price_bin,
                            n: u32::try_from(r.n).unwrap_or(u32::MAX),
                        })
                        .collect(),
                },
            };

            serde_json::to_string(&payload).map_err(|e| WebError::from(anyhow::Error::from(e)))
        })
        .await?;
    Ok(cached_json(body, ttl))
}

pub(crate) async fn price_density(
    State(market): State<Arc<dyn crate::market_client::MarketClient>>,
    Path((world, item_id)): Path<(String, i32)>,
    axum::extract::Query(query): axum::extract::Query<PriceDensityQuery>,
) -> Result<axum::response::Response, error::SharedWebError> {
    market.price_density(&world, item_id, &query).await
}

/// How loudly `TraceLayer`'s `on_failure` should report a failed response.
///
/// `Error` is what the `sentry_tracing` layer turns into a GlitchTip issue, so
/// this decides what lands in the backlog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureReportLevel {
    Debug,
    Warn,
    Error,
}

/// `on_failure` fires *in addition to* whatever produced the response, so a
/// 5xx that came from a [`WebError`]/[`ApiError`] has already been reported —
/// with its error type, its typed title, and its breadcrumbs
/// ([`error::report_title`]). This layer only sees a bare status code and a
/// latency, so re-reporting it at `error!` buys nothing and costs double:
/// every incident lands in the backlog twice, once as an actionable issue and
/// once as a content-free `"response failed"`.
///
/// The 2026-08-23 ClickHouse outage is the worked example — each failing item
/// card produced a `"Returning web error"` *and* a `"response failed"` under
/// the same trace id, and because the reporter groups by request URL, one
/// outage splintered into dozens of count-1 issues of both kinds.
///
/// So:
/// - **503** stays at `debug` — the analyzer's warm-up window is a transient
///   startup state, not a bug (issues 5033/5034).
/// - Any other **status code** drops to `warn`: still in the logs, no longer a
///   duplicate issue.
/// - A [`ServerErrorsFailureClass::Error`] stays at `error`. That class is a
///   transport- or body-level failure with no response behind it, so *nothing
///   else reports it* — this layer is the only witness.
fn failure_report_level(class: &ServerErrorsFailureClass) -> FailureReportLevel {
    match class {
        ServerErrorsFailureClass::StatusCode(status)
            if *status == hyper::StatusCode::SERVICE_UNAVAILABLE =>
        {
            FailureReportLevel::Debug
        }
        ServerErrorsFailureClass::StatusCode(_) => FailureReportLevel::Warn,
        ServerErrorsFailureClass::Error(_) => FailureReportLevel::Error,
    }
}

#[cfg(test)]
mod failure_report_level_tests {
    use super::*;

    /// Warm-up 503s never reach the backlog.
    #[test]
    fn service_unavailable_stays_quiet() {
        assert_eq!(
            failure_report_level(&ServerErrorsFailureClass::StatusCode(
                hyper::StatusCode::SERVICE_UNAVAILABLE
            )),
            FailureReportLevel::Debug
        );
    }

    /// Regression test for the duplicate reporting the 2026-08-23 ClickHouse
    /// outage exposed: the 500 is already reported by `WebError`, so this
    /// layer must not report it a second time.
    #[test]
    fn internal_server_error_is_not_reported_twice() {
        assert_eq!(
            failure_report_level(&ServerErrorsFailureClass::StatusCode(
                hyper::StatusCode::INTERNAL_SERVER_ERROR
            )),
            FailureReportLevel::Warn,
            "the error type already reported this one with a typed title"
        );
    }

    /// A transport/body failure has no response behind it, so no error type
    /// reported it — this layer is the only place it can surface.
    #[test]
    fn transport_failures_are_still_reported() {
        assert_eq!(
            failure_report_level(&ServerErrorsFailureClass::Error(
                "connection reset".to_string()
            )),
            FailureReportLevel::Error
        );
    }
}

#[cfg(test)]
mod price_series_tests {
    use super::*;

    #[test]
    fn default_chart_bounds_share_a_key_while_explicit_bounds_stay_exact() {
        let grain = 3600;
        let lookback = 365 * 12 * 86_400;
        let first = chart_cache_window(NOW - lookback, NOW, true, true, grain);
        let next = chart_cache_window(NOW + 1 - lookback, NOW + 1, true, true, grain);
        assert_eq!(first, next, "both moving defaults must be canonicalized");
        let explicit = chart_cache_window(NOW - lookback + 7, NOW + 9, false, false, grain);
        assert_eq!(explicit, (NOW - lookback + 7, NOW + 9));
        assert_eq!(
            chart_cache_window(7, NOW + 1, false, true, grain),
            (7, first.1)
        );
        assert_eq!(
            chart_cache_window(NOW + 1 - lookback, 9, true, false, grain),
            (first.0, 9)
        );
    }

    #[test]
    fn density_bin_width_covers_the_inclusive_range() {
        // [100, 400] over 4 bins -> width 75.25 (301 distinct prices).
        assert_eq!(density_bin_width(100, 400, 4), 301.0 / 4.0);
        // Degenerate flat price: floor at 1.0 so floor((p-lo)/w) stays 0.
        assert_eq!(density_bin_width(100, 100, 32), 1.0);
    }

    /// 2026-08-01T12:00:00Z — an arbitrary but fixed "now" so these tests
    /// don't depend on when they run.
    const NOW: i64 = 1_785_585_600;

    /// The whole point of quantizing: requests seconds apart must land on one
    /// cache entry rather than minting a key each.
    #[test]
    fn cache_stamp_is_stable_across_the_grain() {
        let grain = cache_ttl_secs(false, 30 * 86_400) as i64;
        let base = open_window_cache_stamp(NOW, grain);
        for offset in [0, 1, 59, 600, grain - 1] {
            assert_eq!(
                open_window_cache_stamp(NOW + offset, grain),
                base,
                "+{offset}s should still hit the same cache entry"
            );
        }
        assert_ne!(
            open_window_cache_stamp(NOW + grain, grain),
            base,
            "the key must roll over once the entry expires"
        );
    }

    /// Regression, and the reason this function exists at all.
    ///
    /// An open-ended "full history" request (the item page's default — no
    /// `from`, no `to`) resolves `from` to 12 years back, which puts the
    /// bucket ladder at its widest step. Both handlers used to floor the
    /// *queried* window's exclusive upper bound onto that step, so every sale
    /// in the current bucket — up to a month of the newest data — was
    /// excluded from the response. Pin that the quantization applied now is
    /// bounded by the TTL instead of the bucket width, at every ladder step.
    #[test]
    fn cache_stamp_never_discards_more_than_the_ttl() {
        let span_secs = 365 * 12 * 86_400;
        assert_eq!(
            resolve_bucket_seconds(None, span_secs),
            30 * 86_400,
            "full history sits on the widest rung — the old floor's grain"
        );

        // What the old code did to the window itself, at that rung.
        let floored = NOW - NOW.rem_euclid(30 * 86_400);
        assert!(
            NOW - floored > 26 * 86_400,
            "the old floor dropped {} days of the newest sales",
            (NOW - floored) / 86_400
        );

        // What the fix does: bounded by the TTL, whatever the bucket width.
        for step in ultros_charts::data::buckets::BUCKET_LADDER {
            let grain = cache_ttl_secs(false, step) as i64;
            let stamp = open_window_cache_stamp(NOW, grain);
            assert!(
                grain <= 3_600 && NOW - stamp < 3_600,
                "at a {step}s bucket the stamp discarded {}s",
                NOW - stamp
            );
        }
    }

    /// A grain of zero (or negative) must not panic on `rem_euclid`.
    #[test]
    fn cache_stamp_tolerates_a_degenerate_grain() {
        assert_eq!(open_window_cache_stamp(NOW, 0), NOW);
        assert_eq!(open_window_cache_stamp(NOW, -5), NOW);
    }

    // `world_group_map` at `SeriesGroup::World` is intentionally not tested
    // here: it short-circuits before touching `world_cache` (see the
    // `if group == SeriesGroup::World` early return), so an identity-pairs
    // test wouldn't exercise the cache at all — but the only way to build a
    // real `&WorldCache` is `WorldCache::new(&UltrosDb)`, which is async and
    // needs a live database connection. Contorting the handler to accept a
    // trait object or a fake cache just to cover a function that ignores its
    // argument isn't worth it; the fold logic below is where the real risk
    // (silent data corruption) lives, so it gets the coverage instead.

    fn row(series_id: i32, bucket_offset_secs: i64) -> PriceSeriesRow {
        PriceSeriesRow {
            series_id,
            bucket: chrono::DateTime::from_timestamp(bucket_offset_secs, 0).unwrap(),
            open: 100,
            high: 110,
            low: 90,
            close: 105,
            gil: 1_000,
            units: 10,
            sales: 1,
            p25: 95,
            p50: 100,
            p75: 105,
        }
    }

    /// A single series with many buckets folds into one entry carrying every
    /// bucket, in the order the rows arrived.
    #[test]
    fn fold_groups_many_buckets_of_one_series_into_one_entry() {
        let rows: Vec<PriceSeriesRow> = (0..50).map(|i| row(7, i * 3_600)).collect();
        let entries = fold_price_series_rows(&rows);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 7);
        assert_eq!(entries[0].buckets.len(), 50);
        // Order is preserved, not re-sorted.
        for (i, bucket) in entries[0].buckets.iter().enumerate() {
            let expected = chrono::DateTime::from_timestamp(i as i64 * 3_600, 0)
                .unwrap()
                .naive_utc();
            assert_eq!(bucket.ts, expected);
        }
    }

    /// Two series, each internally contiguous (the shape the query's
    /// `ORDER BY (series_id, bucket)` actually produces), fold into exactly
    /// two entries with the right buckets in each.
    #[test]
    fn fold_splits_contiguous_series_into_separate_entries() {
        let rows = vec![
            row(1, 0),
            row(1, 3_600),
            row(1, 7_200),
            row(2, 0),
            row(2, 3_600),
        ];
        let entries = fold_price_series_rows(&rows);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, 1);
        assert_eq!(entries[0].buckets.len(), 3);
        assert_eq!(entries[1].id, 2);
        assert_eq!(entries[1].buckets.len(), 2);
    }

    /// Documents the fold's reliance on the query's `ORDER BY (series_id,
    /// bucket)`: it does a single linear pass and only merges a row into the
    /// *last* entry when the series id matches, so out-of-order (interleaved)
    /// rows for the same series split into multiple entries instead of
    /// merging. This is intentional — see the doc comment on
    /// `fold_price_series_rows` — but is pinned here so a future change to
    /// either the query's ORDER BY or this fold doesn't silently start
    /// producing merged results (or silently start relying on merging).
    #[test]
    fn fold_does_not_merge_interleaved_rows_of_the_same_series() {
        let rows = vec![row(1, 0), row(2, 0), row(1, 3_600)];
        let entries = fold_price_series_rows(&rows);
        assert_eq!(entries.len(), 3, "interleaved rows are not re-grouped");
        assert_eq!(entries[0].id, 1);
        assert_eq!(entries[1].id, 2);
        assert_eq!(entries[2].id, 1);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_refresh_world_item_listings(
    db: &UltrosDb,
    senders: &EventSenders,
    world_cache: &WorldCache,
    universalis: &UniversalisClient,
    refreshes: &refresh_jobs::RefreshJobs,
    listing_events: &ultros_clickhouse::writer::Writer<ultros_clickhouse::rows::ListingEventRow>,
    world: &str,
    item_id: i32,
) -> Result<crate::market_client::RefreshOutcome, WebError> {
    #[cfg(feature = "test-auth")]
    if crate::test_market_isolation::enabled() {
        return Ok(crate::market_client::RefreshOutcome::MarketIsolationBlocked);
    }
    let lookup = world_cache.lookup_value_by_name(world)?;
    let refresh_key = (AnySelector::from(&lookup), item_id);
    let all_worlds = world_cache
        .get_all_worlds_in(&lookup)
        .ok_or_else(|| anyhow::Error::msg("Unable to get worlds"))?;
    let world_clone = world.to_string();
    let db = db.clone();
    let senders = senders.clone();
    let universalis = universalis.clone();
    let listing_events = listing_events.clone();
    refreshes
        .run(refresh_key, move || async move {
            let boards: Vec<_> = all_worlds
                .iter()
                .map(|world| (WorldId(*world), ItemId(item_id)))
                .collect();
            let versions = db.capture_listing_boards(&boards).await?;
            let current_data = universalis
                .marketboard_current_data(&world_clone, &[item_id])
                .await?;
            // we can potentially get listings from multiple worlds from this call so we should group listings by world
            let listings = match current_data {
                universalis::MarketView::SingleView(v) => v.listings,
                universalis::MarketView::MultiView(_) => {
                    return Result::<_, anyhow::Error>::Err(anyhow::Error::msg(
                        "multiple listings returned?",
                    ));
                }
            };

            // now ensure we insert all worlds into the map to account for empty worlds
            let listings_by_world: HashMap<u16, Vec<ListingView>> =
                all_worlds.into_iter().map(|w| (w as u16, vec![])).collect();
            let first_key = if listings_by_world.len() == 1 {
                listings_by_world.keys().next().copied()
            } else {
                None
            };
            let listings_by_world = listings
                .into_iter()
                .flat_map(|l| {
                    if let Some(key) = first_key {
                        Some((key, l))
                    } else {
                        l.world_id.map(|w| (w, l))
                    }
                })
                .fold(listings_by_world, |mut m, (w, l)| {
                    m.entry(w).or_default().push(l);
                    m
                });
            debug!("manually refreshed worlds: {listings_by_world:?}");
            for (world_id, listings) in listings_by_world {
                let version = versions
                    .get(&(WorldId(world_id as i32), ItemId(item_id)))
                    .copied()
                    .ok_or_else(|| {
                        anyhow::anyhow!("snapshot returned a world outside the requested scope")
                    })?;
                let ultros_db::listings::ListingWrite {
                    added,
                    removed,
                    changes,
                } = db
                    .update_listings_from(
                        listings,
                        ItemId(item_id),
                        WorldId(world_id as i32),
                        version,
                        ultros_api_types::market_event::ListingSource::Manual,
                    )
                    .await?;
                crate::record_listing_changes(
                    &listing_events,
                    &changes,
                    ultros_clickhouse::rows::ListingEventSource::Manual,
                );
                senders
                    .listings
                    .send(EventType::Add(Arc::new(ListingEventData {
                        item_id,
                        world_id: world_id.into(),
                        listings: added,
                    })))?;
                senders
                    .listings
                    .send(EventType::Remove(Arc::new(ListingEventData {
                        item_id,
                        world_id: world_id.into(),
                        listings: removed,
                    })))?;
            }
            Ok(())
        })
        .await?;
    Ok(crate::market_client::RefreshOutcome::Refreshed)
}

async fn refresh_world_item_listings(
    State(market): State<Arc<dyn crate::market_client::MarketClient>>,
    Path((world, item_id)): Path<(String, i32)>,
) -> Result<axum::response::Response, WebError> {
    #[cfg(feature = "test-auth")]
    if crate::test_market_isolation::enabled() {
        return Ok((
            axum::http::StatusCode::CONFLICT,
            crate::test_market_isolation::BLOCKED,
        )
            .into_response());
    }
    match market.refresh_listings(&world, item_id).await? {
        crate::market_client::RefreshOutcome::Refreshed => {
            Ok(Redirect::to(&item_page_path(&world, item_id)).into_response())
        }
        crate::market_client::RefreshOutcome::MarketIsolationBlocked => Ok((
            axum::http::StatusCode::CONFLICT,
            "market fixture isolation enabled",
        )
            .into_response()),
    }
}

pub(crate) use self::state::WebState;
use self::static_files::{
    ads_txt, fallback_item_icon, favicon, get_item_icon, get_map, robots, service_worker_js,
    static_path,
};

pub(crate) async fn invite() -> Redirect {
    let client_id = std::env::var("DISCORD_CLIENT_ID").expect("Unable to get DISCORD_CLIENT_ID");
    Redirect::to(&format!(
        "https://discord.com/oauth2/authorize?client_id={client_id}&scope=bot&permissions=2147483648"
    ))
}

pub(crate) async fn world_data(State(world_cache): State<Arc<WorldCache>>) -> impl IntoResponse {
    static ONCE: OnceLock<WorldData> = OnceLock::new();
    let world_data = ONCE.get_or_init(move || WorldData::from(world_cache.as_ref()));
    let mut response = Json(world_data).into_response();
    response
        .headers_mut()
        .typed_insert(CacheControl::new().with_max_age(Duration::from_secs(60 * 60 * 24)));
    response
}

pub(crate) async fn current_user(user: AuthDiscordUser) -> Json<UserData> {
    Json(UserData {
        id: user.id,
        username: user.name,
        avatar: user.avatar_url,
    })
}

pub(crate) async fn retainer_listings(
    State(db): State<UltrosDb>,
    Path(id): Path<i32>,
) -> Result<Json<RetainerListings>, ApiError> {
    let (retainer, listings) = db.get_retainer_listings(id).await?;
    let listings = RetainerListings {
        retainer: retainer.into(),
        listings: listings.into_iter().map(ActiveListing::from).collect(),
    };
    Ok(Json(listings))
}

pub(crate) async fn user_retainers(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    let retainers = db
        .get_all_owned_retainers_and_character(user.id)
        .await?
        .into_iter()
        .map(|(character, retainers)| {
            (
                character.map(FfxivCharacter::from),
                retainers
                    .into_iter()
                    .map(|(owned, retainer)| (owned.into(), retainer.into()))
                    .collect(),
            )
        })
        .collect();
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(ultros_api_types::user::UserRetainersV1 { retainers }),
    ))
}

pub(crate) async fn user_retainers_v2(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(db.website_retainers(user.id as i64).await?),
    ))
}

async fn user_game_retainers(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, plugin::PluginApiError> {
    let characters = db.registered_game_characters(user.id as i64).await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(characters),
    ))
}

#[derive(Deserialize)]
struct UserGilDashboardQuery {
    #[serde(default)]
    viewer: Option<i64>,
    #[serde(default)]
    range: Option<String>,
    #[serde(default)]
    character_id: Option<i64>,
    #[serde(default)]
    include_transfers: Option<bool>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn map_gil_error(error: ultros_db::plugin::PluginError) -> ApiError {
    use ultros_db::plugin::PluginError;
    match error {
        PluginError::Unauthorized | PluginError::Forbidden | PluginError::Denied => {
            ApiError::Forbidden("Not authorized to manage this gil history")
        }
        PluginError::Invalid(_) | PluginError::Conflict(_) => {
            ApiError::BadRequest("Invalid gil request")
        }
        _ => ApiError::ServiceUnavailable("Gil history service unavailable"),
    }
}

async fn user_gil_available(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    let visible = db
        .has_gil_history(user.id as i64)
        .await
        .map_err(map_gil_error)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(visible),
    ))
}

async fn user_gil_overview(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    let overview = db
        .user_gil_overview(user.id as i64)
        .await
        .map_err(map_gil_error)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(overview),
    ))
}

async fn user_gil_dashboard(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Query(query): Query<UserGilDashboardQuery>,
) -> Result<impl IntoResponse, ApiError> {
    // A filter change in a stale tab must not put the new account's data
    // under the previous account's consent controls.
    ExpectedViewer {
        viewer: query.viewer,
    }
    .check(user.id as i64)?;
    let range = query
        .range
        .as_deref()
        .and_then(ultros_api_types::gil::GilTimeframe::parse_str)
        .unwrap_or_default();
    let dashboard = db
        .user_gil_dashboard(
            user.id as i64,
            range,
            query.character_id.filter(|id| *id > 0),
            query.include_transfers.unwrap_or(false),
            query.limit.unwrap_or(100),
            query.offset.unwrap_or(0),
        )
        .await
        .map_err(map_gil_error)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(dashboard),
    ))
}

async fn user_gil_consent(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i64>,
    Query(viewer): Query<ExpectedViewer>,
    Json(update): Json<ultros_api_types::gil::GilConsentUpdate>,
) -> Result<impl IntoResponse, ApiError> {
    viewer.check(user.id as i64)?;
    if id <= 0 {
        return Err(ApiError::BadRequest("Invalid character id"));
    }
    let overview = db
        .set_user_gil_consent(user.id as i64, id, &update)
        .await
        .map_err(map_gil_error)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(overview),
    ))
}

async fn user_gil_delete_all(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Query(viewer): Query<ExpectedViewer>,
) -> Result<impl IntoResponse, ApiError> {
    viewer.check(user.id as i64)?;
    let overview = db
        .delete_all_user_gil_history(user.id as i64)
        .await
        .map_err(map_gil_error)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(overview),
    ))
}

#[cfg(test)]
mod gil_viewer_tests {
    use super::*;

    #[test]
    fn gil_requests_reject_an_account_switch_and_accept_legacy_clients() {
        let alice = 9_007_199_254_740_993_i64;
        let bob = alice - 1;
        for (path, guarded) in [
            (
                "/api/v1/user/gil/dashboard?range=30d&viewer=9007199254740993",
                true,
            ),
            (
                "/api/v1/user/gil/characters/42/consent?viewer=9007199254740993",
                true,
            ),
            ("/api/v1/user/gil?viewer=9007199254740993", true),
            ("/api/v1/user/gil/dashboard?range=30d", false),
            ("/api/v1/user/gil/characters/42/consent", false),
            ("/api/v1/user/gil", false),
        ] {
            let uri = path.parse::<axum::http::Uri>().unwrap();
            let expected = if uri.path().ends_with("/dashboard") {
                let Query(query) = Query::<UserGilDashboardQuery>::try_from_uri(&uri).unwrap();
                ExpectedViewer {
                    viewer: query.viewer,
                }
            } else {
                Query::<ExpectedViewer>::try_from_uri(&uri).unwrap().0
            };
            assert!(expected.check(alice).is_ok());
            assert_eq!(expected.check(bob).is_err(), guarded, "{path}");
        }
    }
}

pub(crate) async fn user_retainer_listings(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    let db = &db;
    let groups = db.get_all_owned_retainers_and_character(user.id).await?;
    let retainers = try_join_all(groups.into_iter().map(|(character, retainers)| async move {
        let retainers = try_join_all(retainers.into_iter().map(|(_, retainer)| async move {
            let (_, listings) = db.get_retainer_listings(retainer.id).await?;
            Ok::<_, anyhow::Error>((
                Retainer::from(retainer),
                listings.into_iter().map(ActiveListing::from).collect(),
            ))
        }))
        .await?;
        Ok::<_, anyhow::Error>((character.map(FfxivCharacter::from), retainers))
    }))
    .await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(ultros_api_types::user::UserRetainerListingsV1 { retainers }),
    ))
}

pub(crate) async fn user_retainer_listings_v2(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<impl IntoResponse, ApiError> {
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(db.website_retainer_listings(user.id as i64).await?),
    ))
}

pub(crate) async fn retainer_search(
    State(db): State<UltrosDb>,
    Path(retainer_name): Path<String>,
) -> Result<Json<Vec<Retainer>>, ApiError> {
    let retainers = db.search_retainers(&retainer_name).await?;
    Ok(Json(retainers))
}

pub(crate) async fn claim_retainer(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
) -> Result<(), ApiError> {
    db.register_retainer_for_existing_user(id, user.id)
        .await?
        .ok_or(ApiError::NoAuthCookie)?;
    publish_retainer_change(&db, &senders, user.id as i64, id).await;
    Ok(())
}

pub(crate) async fn unclaim_retainer(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
) -> Result<(), ApiError> {
    let removed = db.remove_owned_retainer(user.id, id).await?;
    publish_retainer_change(&db, &senders, user.id as i64, removed.retainer_id).await;
    Ok(())
}

pub(crate) async fn get_lists(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Query(viewer): Query<ExpectedViewer>,
) -> Result<Json<Vec<ListWithPermission>>, ApiError> {
    viewer.check(user.id as i64)?;
    read_lists(&db, user.id as i64).await.map(Json)
}

pub(crate) async fn read_lists(
    db: &UltrosDb,
    viewer: i64,
) -> Result<Vec<ListWithPermission>, ApiError> {
    db.get_lists_with_permissions(viewer)
        .await?
        .into_iter()
        .map(|(list, owner_name, permission)| {
            Ok::<_, ApiError>(ListWithPermission {
                list: List::try_from(list)?,
                permission,
                owner_name,
            })
        })
        .collect()
}

pub(crate) async fn get_list(
    State(db): State<UltrosDb>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    Query(viewer): Query<ExpectedViewer>,
) -> Result<Json<(ListWithPermission, Vec<ListItem>)>, ApiError> {
    viewer.check(user.id as i64)?;
    read_list(&db, user.id as i64, id).await.map(Json)
}

/// Resolve ownership, current permission and rows in one authorized snapshot.
/// Only pass a viewer from the session, never one supplied by a client.
pub(crate) async fn read_list(
    db: &UltrosDb,
    viewer: i64,
    id: i32,
) -> Result<(ListWithPermission, Vec<ListItem>), ApiError> {
    list_view(db.get_authorized_list(id, viewer).await?)
}

pub(crate) fn list_view(
    authorized: ultros_db::lists::AuthorizedList,
) -> Result<(ListWithPermission, Vec<ListItem>), ApiError> {
    let list_items = authorized.items.into_iter().map(ListItem::from).collect();
    let list = ListWithPermission {
        list: List::try_from(authorized.list)?,
        permission: authorized.permission,
        owner_name: Some(authorized.owner_name),
    };
    Ok((list, list_items))
}

#[derive(Default, Deserialize)]
pub(crate) struct ExpectedViewer {
    viewer: Option<i64>,
}

impl ExpectedViewer {
    fn check(&self, user_id: i64) -> Result<(), ApiError> {
        if self.viewer.is_some_and(|expected| expected != user_id) {
            return Err(ApiError::BadRequest(
                "signed-in account changed; reload to continue",
            ));
        }
        Ok(())
    }
}

pub(crate) async fn get_list_with_listings(
    State(db): State<UltrosDb>,
    State(world_cache): State<Arc<WorldCache>>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    Query(viewer): Query<ExpectedViewer>,
) -> Result<Json<(ListWithPermission, Vec<(ListItem, Vec<ActiveListing>)>)>, ApiError> {
    viewer.check(user.id as i64)?;
    let ((list, owner_name), list_items) = futures::future::try_join(
        db.get_list(id, user.id as i64),
        db.get_list_items(id, user.id as i64),
    )
    .await?;
    let permission = db.get_permission(id, user.id as i64).await?;
    // tbd: probably don't need to send clients all listings, but for now keep it this way.
    let selector = AnySelector::try_from(&list)?;
    let world = world_cache.lookup_selector(&selector)?;
    let world_ids = world_cache
        .get_all_worlds_in(&world)
        .ok_or(anyhow::anyhow!("Bad world id"))?;
    let item_ids: Vec<_> = list_items.iter().map(|i| i.item_id).collect();
    let listings = db
        .get_listings_for_items_in_worlds(&world_ids, &item_ids)
        .await?;
    let mut listings_map: HashMap<i32, Vec<ActiveListing>> = HashMap::new();
    for listing in listings {
        listings_map
            .entry(listing.item_id)
            .or_default()
            .push(listing.into());
    }

    let list_items = list_items
        .into_iter()
        .map(|list| {
            let listings = listings_map.get(&list.item_id).cloned().unwrap_or_default();
            (ListItem::from(list), listings)
        })
        .collect();

    Ok(Json((
        ListWithPermission {
            list: List::try_from(list)?,
            permission,
            owner_name: Some(owner_name),
        },
        list_items,
    )))
}

#[derive(Deserialize)]
pub(crate) struct ListActivityQuery {
    limit: Option<u64>,
    before: Option<i64>,
}

pub(crate) async fn get_list_activity(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Query(query): Query<ListActivityQuery>,
) -> Result<Json<Vec<ListActivity>>, ApiError> {
    let activity = db
        .get_list_activity(id, user.id as i64, query.limit.unwrap_or(50), query.before)
        .await?;
    Ok(Json(activity.into_iter().map(ListActivity::from).collect()))
}

pub(crate) async fn delete_list(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    perm: crate::web::list_permission::RequireListPermission<
        { crate::web::list_permission::OWNER },
    >,
) -> Result<Json<()>, ApiError> {
    remove_owned_list(&db, &senders, perm.list_id, perm.user_id, |_, _| true).await?;
    Ok(Json(()))
}

pub(crate) async fn remove_owned_list(
    db: &UltrosDb,
    senders: &EventSenders,
    id: i32,
    user: i64,
    current: impl FnOnce(&ultros_db::entity::list::Model, Option<&[u8]>) -> bool,
) -> Result<bool, ApiError> {
    let Some(list) = db.delete_list_if(id, user, current).await? else {
        return Ok(false);
    };
    send_list_event(
        senders,
        EventType::removed(ListEventData::List(List::try_from(list)?)),
    );
    let _ = senders.list_docs.send(EventType::Update(Arc::new(
        crate::event::ListDocEvent::remote_wake(id),
    )));
    db.notify_list_deleted(id).await;
    Ok(true)
}

pub(crate) async fn create_list(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Query(viewer): Query<ExpectedViewer>,
    Json(list): Json<CreateList>,
) -> Result<Json<()>, ApiError> {
    viewer.check(user.id as i64)?;
    let list = db
        .create_list_for_existing_user(user.id, list.name, Some(list.wdr_filter.into()))
        .await?
        .ok_or(ApiError::NoAuthCookie)?;
    send_list_event(
        &senders,
        EventType::added(ListEventData::List(List::try_from(list.clone())?)),
    );
    record_list_activity(
        &db,
        &senders,
        list.id,
        &user,
        ListActivityKind::ListCreated,
        None,
        None,
        serde_json::json!({ "name": list.name.clone() }),
        format!("{} created list {}", user.name, list.name),
    )
    .await?;
    Ok(Json(()))
}

pub(crate) async fn adopt_guest_list(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Json(request): Json<ultros_api_types::list::AdoptGuestList>,
) -> Result<Json<ultros_api_types::list::AdoptGuestListResponse>, ApiError> {
    if request.items.iter().any(|row| {
        !xiv_gen_db::data()
            .items
            .contains_key(&xiv_gen::ItemId(row.item_id))
    }) {
        return Err(ApiError::BadRequest("guest list contains an unknown item"));
    }
    let owner = db
        .get_discord_user(user.id)
        .await?
        .ok_or(ApiError::NoAuthCookie)?;
    let outcome = db.adopt_guest_list_with_outcome(owner.id, request).await?;
    if let Some((list, items, activity)) = outcome.created {
        // A new list has no document subscribers yet. Publish the same creation,
        // projection and activity events as ordinary list mutations, only once.
        send_list_event(
            &senders,
            EventType::added(ListEventData::List(List::try_from(list)?)),
        );
        for item in items {
            send_list_event(
                &senders,
                EventType::added(ListEventData::ListItem(item.into())),
            );
        }
        send_list_event(
            &senders,
            EventType::added(ListEventData::Activity(activity.into())),
        );
    }
    Ok(Json(outcome.response))
}

pub(crate) async fn make_list_online(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    State(list_sync): State<ListSync>,
    user: AuthDiscordUser,
    Json(request): Json<ultros_api_types::list::MakeListOnline>,
) -> Result<Json<ultros_api_types::list::AdoptGuestListResponse>, ApiError> {
    if request.snapshot.len() > 512 * 1024 {
        return Err(ApiError::BadRequest("list document exceeds the size limit"));
    }
    let doc = ultros_list_doc::ListDocument::from_snapshot(&request.snapshot)
        .map_err(|_| ApiError::BadRequest("unsupported or damaged list document"))?;
    let data = xiv_gen_db::data();
    if doc
        .rows()
        .iter()
        .any(|row| !data.items.contains_key(&xiv_gen::ItemId(row.key.item_id)))
    {
        return Err(ApiError::BadRequest("list contains an unknown item"));
    }
    if doc.targets().iter().any(|target| {
        !data
            .recipes
            .contains_key(&xiv_gen::RecipeId(target.key.recipe_id))
    }) {
        return Err(ApiError::BadRequest("list contains an unknown recipe"));
    }
    if doc.craft_choices().iter().any(|choice| {
        !data.items.contains_key(&xiv_gen::ItemId(choice.item_id))
            || choice
                .recipe_id
                .is_some_and(|rid| !data.recipes.contains_key(&xiv_gen::RecipeId(rid)))
    }) {
        return Err(ApiError::BadRequest(
            "list contains an unknown item or recipe",
        ));
    }
    let owner = db
        .get_discord_user(user.id)
        .await?
        .ok_or(ApiError::NoAuthCookie)?;
    let outcome = db.make_list_online(owner.id, &request).await?;
    if let Some((list, items, activity)) = outcome.created {
        send_list_event(
            &senders,
            EventType::added(ListEventData::List(List::try_from(list)?)),
        );
        for item in items {
            send_list_event(
                &senders,
                EventType::added(ListEventData::ListItem(item.into())),
            );
        }
        send_list_event(
            &senders,
            EventType::added(ListEventData::Activity(activity.into())),
        );
    }
    // One canonical write path publishes projection, activity and realtime events.
    // A lost response can safely repeat this merge: CRDT operations are idempotent.
    list_sync
        .apply_update(
            outcome.response.list_id,
            &user.actor(Origin::Rest),
            &request.snapshot,
        )
        .await?;
    Ok(Json(outcome.response))
}

pub(crate) async fn edit_list(
    State(list_sync): State<ListSync>,
    user: AuthDiscordUser,
    Json(list): Json<List>,
) -> Result<Json<()>, ApiError> {
    let actor = user.actor(Origin::Rest);
    let name = list.name.clone();
    let scope = list.wdr_filter;
    list_sync
        .edit_as_server(list.id, &actor, move |doc| {
            doc.rename(&name)?;
            doc.set_scope(scope)
        })
        .await?;
    Ok(Json(()))
}

pub(crate) async fn post_item_to_list(
    State(list_sync): State<ListSync>,
    user: AuthDiscordUser,
    perm: crate::web::list_permission::RequireListPermission<
        { crate::web::list_permission::WRITE },
    >,
    Query(viewer): Query<ExpectedViewer>,
    Json(item): Json<ListItem>,
) -> Result<Json<()>, ApiError> {
    viewer.check(user.id as i64)?;
    let actor = user.actor(Origin::Rest);
    let key = RowKey::new(item.item_id, item.hq);
    let need = item.quantity.unwrap_or(1) as i64;
    let acquired = item.acquired.unwrap_or(0) as i64;
    let target = item.target_price;
    list_sync
        .edit_as_server(perm.list_id, &actor, move |doc| {
            doc.add_row(key, need, target)?;
            if acquired != 0 {
                doc.add_acquired(&key, acquired)?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(()))
}

pub(crate) async fn post_items_to_list(
    State(list_sync): State<ListSync>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    Query(viewer): Query<ExpectedViewer>,
    Json(items): Json<Vec<ListItem>>,
) -> Result<Json<()>, ApiError> {
    viewer.check(user.id as i64)?;
    let actor = user.actor(Origin::Rest);
    list_sync
        .edit_as_server(id, &actor, move |doc| {
            for item in items {
                let key = RowKey::new(item.item_id, item.hq);
                doc.add_row(key, item.quantity.unwrap_or(1) as i64, item.target_price)?;
                let acquired = item.acquired.unwrap_or(0) as i64;
                if acquired != 0 {
                    doc.add_acquired(&key, acquired)?;
                }
            }
            Ok(())
        })
        .await?;
    Ok(Json(()))
}

pub(crate) async fn post_targets_to_list(
    State(list_sync): State<ListSync>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    Json(request): Json<ultros_api_types::list::AddCraftTargetsRequest>,
) -> Result<Json<()>, ApiError> {
    if request.targets.is_empty() || request.targets.len() > ultros_list_doc::document::MAX_TARGETS
    {
        return Err(ApiError::BadRequest("invalid craft target count"));
    }
    let data = xiv_gen_db::data();
    for target in &request.targets {
        if !(1..=9999).contains(&target.count)
            || !data
                .recipes
                .contains_key(&xiv_gen::RecipeId(target.recipe_id))
        {
            return Err(ApiError::BadRequest("invalid craft target recipe or count"));
        }
    }
    for choice in &request.craft_choices {
        if choice.on_hand < 0
            || !data.items.contains_key(&xiv_gen::ItemId(choice.item_id))
            || choice
                .recipe_id
                .is_some_and(|rid| !data.recipes.contains_key(&xiv_gen::RecipeId(rid)))
        {
            return Err(ApiError::BadRequest("invalid craft choice item or recipe"));
        }
    }
    let actor = user.actor(Origin::Rest);
    list_sync
        .edit_as_server(id, &actor, move |doc| {
            for target in &request.targets {
                doc.add_target(
                    ultros_list_doc::TargetKey::new(target.recipe_id),
                    i64::from(target.count),
                )?;
            }
            for choice in &request.craft_choices {
                let mode = if choice.buy {
                    ultros_list_doc::CraftMode::Buy
                } else {
                    ultros_list_doc::CraftMode::Craft
                };
                doc.set_craft_choice(choice.item_id, mode, choice.recipe_id)?;
                if choice.on_hand > 0 {
                    doc.set_intermediate_on_hand(choice.item_id, choice.on_hand)?;
                }
            }
            if request.exclude_crystals.is_some() || request.include_vendors.is_some() {
                let mut opts = doc.craft_options();
                if let Some(exc) = request.exclude_crystals {
                    opts.exclude_crystals = exc;
                }
                if let Some(inc) = request.include_vendors {
                    opts.include_vendors = inc;
                }
                doc.set_craft_options(opts)?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(()))
}

#[derive(Deserialize)]
pub(crate) struct ListEditQuery {
    viewer: Option<i64>,
    expected_acquired: Option<i32>,
    expected_row: Option<String>,
    /// Offline counts cannot move between a shopping list and a project.
    #[serde(default)]
    shopping_only: bool,
    #[serde(default)]
    project_only: bool,
}

pub(crate) async fn edit_list_item(
    State(db): State<UltrosDb>,
    State(list_sync): State<ListSync>,
    user: AuthDiscordUser,
    Query(query): Query<ListEditQuery>,
    Json(mut item): Json<ListItem>,
) -> Result<Json<()>, ApiError> {
    ExpectedViewer {
        viewer: query.viewer,
    }
    .check(user.id as i64)?;
    if (query.shopping_only || query.project_only)
        && (query.expected_acquired.is_none()
            || query.viewer.is_none()
            || (query.project_only && query.shopping_only))
    {
        return Err(ApiError::BadRequest(
            "a progress update needs the original account and count",
        ));
    }
    let (before, project_version) = if query.project_only {
        // The projected quantity includes derived demand, which can change
        // without changing this document row at all. Read the quantity and
        // version together, then recheck that version inside the edit.
        let (before, version) = db
            .project_purchase_row(user.id as i64, item.list_id, item.id)
            .await?;
        (before, Some(version))
    } else {
        (db.get_list_item(item.id, user.id as i64).await?, None)
    };
    let actor = user.actor(Origin::Rest);
    let list_id = before.list_id;
    let original = query
        .expected_row
        .as_ref()
        .map(|_| ListItem::from(before.clone()));
    if let Some(previous) = &original
        && (query.viewer.is_none()
            || query.expected_acquired.is_some()
            || query.expected_row.as_ref() != Some(&list_row::version(previous))
            || !list_row::valid_edit(previous, &item))
    {
        return Err(ApiError::BadRequest("list changed or invalid fields"));
    }
    if let Some(expected) = query.expected_acquired {
        // A quick progress edit must never overwrite quantity, quality, or a
        // price alert from a newer revision of a shared shopping list.
        if before.list_id != item.list_id
            || before.item_id != item.item_id
            || before.hq != item.hq
            || before.quantity.unwrap_or(1) != item.quantity.unwrap_or(1)
            || before.acquired.unwrap_or(0) != expected
            // A full stack can exceed demand. Quantity still identifies
            // the original order, independent of the owned count.
            || item.acquired.is_none_or(|qty| qty < 0)
        {
            return Err(ApiError::BadRequest(
                "list changed; reload before saving progress",
            ));
        }
        item.quantity = before.quantity;
        item.target_price = before.target_price;
    }
    let (changed, _) = list_sync
        .edit_as_server(list_id, &actor, move |doc| {
            if let Some(previous) = &original
                && !list_row::unchanged(doc, previous, item.hq)
            {
                return Ok(false);
            }
            if let Some(expected) = query.expected_acquired {
                let key = RowKey::new(before.item_id, before.hq);
                let row = doc.row(&key);
                let shopping = doc.targets().is_empty();
                if query.shopping_only && !shopping
                    || project_version.as_ref().is_some_and(|version| {
                        shopping
                            || !ultros_list_doc::document::versions_equal(&doc.version(), version)
                    })
                    || row.as_ref().map_or(0, |r| r.acquired) != i64::from(expected)
                    || (shopping
                        && row.is_none_or(|r| r.need != i64::from(before.quantity.unwrap_or(1))))
                {
                    return Ok(false);
                }
            }
            apply_list_item_edit(doc, &before, &item)?;
            Ok(true)
        })
        .await?;
    if !changed {
        return Err(ApiError::BadRequest(
            "list changed; reload before saving progress",
        ));
    }
    Ok(Json(()))
}

pub(crate) async fn delete_list_item(
    State(db): State<UltrosDb>,
    State(list_sync): State<ListSync>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    Query(query): Query<ListEditQuery>,
) -> Result<Json<()>, ApiError> {
    ExpectedViewer {
        viewer: query.viewer,
    }
    .check(user.id as i64)?;
    let item = db.get_list_item(id, user.id as i64).await?;
    let item = ListItem::from(item);
    if let Some(version) = &query.expected_row
        && (query.viewer.is_none() || version != &list_row::version(&item))
    {
        return Err(ApiError::BadRequest("list changed; reload before removing"));
    }
    let actor = user.actor(Origin::Rest);
    let key = RowKey::new(item.item_id, item.hq);
    let (removed, _) = list_sync
        .edit_as_server(item.list_id, &actor, move |doc| {
            if query.expected_row.is_some() && !list_row::unchanged(doc, &item, item.hq) {
                return Ok(false);
            }
            doc.remove_row(&key)?;
            Ok(true)
        })
        .await?;
    if !removed {
        return Err(ApiError::BadRequest("list changed; reload before removing"));
    }
    Ok(Json(()))
}

#[derive(Deserialize)]
pub(crate) struct BulkHqUpdate {
    pub(crate) ids: Vec<i32>,
    pub(crate) hq: Option<bool>,
}

/// True for the `ListError` variants that mean "this id doesn't resolve to a
/// list item any more" (deleted since the client last saw it), as opposed to
/// a real permission problem.
fn is_stale_list_item(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<ultros_db::lists::ListError>(),
        Some(ultros_db::lists::ListError::NotFound | ultros_db::lists::ListError::BadRequest(_))
    )
}

/// Resolves a batch of list-item ids to their `RowKey`s, grouped by list.
///
/// ultros-db has no reader that resolves many item ids at once (and this
/// fixwave is scoped to not add one), so this still costs one
/// `get_list_item` call per id — that call is also the only way to learn
/// which list an id belongs to, which the per-list permission check right
/// after this needs. What it removes is the *redundant* per-id permission
/// check `get_list_item` would otherwise leave as the only gate: permission
/// is now checked once per distinct list (see `require_write_permission`)
/// instead of once per id.
///
/// When `tolerate_stale` is set, an id that no longer resolves to a list item
/// is silently skipped (mirrors the legacy `set_list_items_hq`, which is what
/// `bulk_edit_list_items_hq` restores here); otherwise the first unresolvable
/// id fails the whole request, matching `delete_multiple_list_items`'s
/// existing (and intentionally unchanged) behavior.
async fn resolve_bulk_row_keys(
    db: &UltrosDb,
    user_id: i64,
    ids: &[i32],
    tolerate_stale: bool,
) -> Result<HashMap<i32, Vec<RowKey>>, ApiError> {
    let mut by_list: HashMap<i32, Vec<RowKey>> = HashMap::new();
    for &id in ids {
        match db.get_list_item(id, user_id).await {
            Ok(item) => by_list
                .entry(item.list_id)
                .or_default()
                .push(RowKey::new(item.item_id, item.hq)),
            Err(e) if tolerate_stale && is_stale_list_item(&e) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(by_list)
}

/// Checks Write permission on every list before any edit lands, so a bulk
/// request spanning several lists either applies to all of them or none.
async fn require_write_permission_on_all(
    db: &UltrosDb,
    user_id: i64,
    list_ids: impl Iterator<Item = i32>,
) -> Result<(), ApiError> {
    for list_id in list_ids {
        let permission = db.get_permission(list_id, user_id).await?;
        if permission < ListPermission::Write {
            return Err(ApiError::Forbidden(
                "Insufficient permissions to update list items",
            ));
        }
    }
    Ok(())
}

pub(crate) async fn bulk_edit_list_items_hq(
    State(db): State<UltrosDb>,
    State(list_sync): State<ListSync>,
    user: AuthDiscordUser,
    Json(data): Json<BulkHqUpdate>,
) -> Result<Json<()>, ApiError> {
    let actor = user.actor(Origin::Rest);
    let quality = Quality::from(data.hq);
    let by_list = resolve_bulk_row_keys(&db, user.id as i64, &data.ids, true).await?;
    require_write_permission_on_all(&db, user.id as i64, by_list.keys().copied()).await?;
    for (list_id, keys) in by_list {
        list_sync
            .edit_as_server(list_id, &actor, move |doc| {
                for key in keys {
                    if key.quality != quality {
                        doc.set_quality(&key, quality)?;
                    }
                }
                Ok(())
            })
            .await?;
    }
    Ok(Json(()))
}

pub(crate) async fn delete_multiple_list_items(
    State(db): State<UltrosDb>,
    State(list_sync): State<ListSync>,
    user: AuthDiscordUser,
    Json(ids): Json<Vec<i32>>,
) -> Result<Json<()>, ApiError> {
    let actor = user.actor(Origin::Rest);
    let by_list = resolve_bulk_row_keys(&db, user.id as i64, &ids, false).await?;
    require_write_permission_on_all(&db, user.id as i64, by_list.keys().copied()).await?;
    for (list_id, keys) in by_list {
        list_sync
            .edit_as_server(list_id, &actor, move |doc| {
                for key in keys {
                    doc.remove_row(&key)?;
                }
                Ok(())
            })
            .await?;
    }
    Ok(Json(()))
}

/// Does a bulk lookup of item listings. Will not preserve order.
pub(crate) async fn bulk_item_listings(
    State(db): State<UltrosDb>,
    State(world_cache): State<Arc<WorldCache>>,
    Path((world, item_ids)): Path<(String, String)>,
) -> Result<Json<HashMap<i32, Vec<(ActiveListing, Option<Retainer>)>>>, ApiError> {
    let world_lookup = world_cache.lookup_value_by_name(&world)?;
    // borrow our worlds list & db now so it can be shared into the lookup futures
    let worlds = &world_cache
        .get_all_worlds_in(&world_lookup)
        .ok_or(anyhow::anyhow!("Invalid world"))?;
    // get item ids
    let item_ids: HashSet<i32> = item_ids.split(',').map(|id| id.parse()).try_collect()?;
    let item_vec: Vec<i32> = item_ids.iter().cloned().collect();
    // now perform lookups for all the listings for each world/item pair
    let mut listings_map = db.get_listings_for_items(worlds, &item_vec).await?;

    // now convert the database models to API types.
    let listings = item_ids
        .into_iter()
        .map(|id| {
            let l = listings_map.remove(&id).unwrap_or_default();
            (
                id,
                l.into_iter()
                    .map(|(listing, retainer)| {
                        (ActiveListing::from(listing), retainer.map(Retainer::from))
                    })
                    .collect(),
            )
        })
        .collect();
    Ok(Json(listings))
}

// #[debug_handler(state = WebState)]
async fn user_characters(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<Json<Vec<FfxivCharacter>>, ApiError> {
    let characters = db
        .get_all_characters_for_discord_user(user.id as i64)
        .await?;
    // we can now strip the owned final fantasy character tag and convert to the API version
    Ok(Json(
        characters
            .into_iter()
            .flat_map(|(_, character)| character.map(|c| c.into()))
            .collect::<Vec<_>>(),
    ))
}

async fn character_search(
    _user: AuthDiscordUser, // user required just to prevent this endpoint from being abused.
    Path(name): Path<String>,
    State(cache): State<Arc<WorldCache>>,
) -> Result<Json<Vec<FfxivCharacter>>, ApiError> {
    search_lodestone_characters(&name, &cache).await.map(Json)
}

/// Shared by authenticated profile searches in both renderers.
pub(crate) async fn search_lodestone_characters(
    name: &str,
    cache: &WorldCache,
) -> Result<Vec<FfxivCharacter>, ApiError> {
    let builder = lodestone::search::SearchBuilder::new().character(name);
    // if let Some(world) = query.world {
    //     let world = cache.lookup_selector(&AnySelector::World(world))?;
    //     let world_name = world.get_name();
    //     builder = builder.server(Server::from_str(world_name)?);
    // }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    let search_results = builder.send_async(&client).await?;

    let characters = search_results
        .into_iter()
        .flat_map(|r| {
            // world comes back as World [Datacenter], so strip the datacenter and parse the world
            let (world, _) = r.world.split_once(' ')?;
            let world = cache.lookup_value_by_name(world).ok()?;
            let (first_name, last_name) = r.name.split_once(' ')?;
            Some(FfxivCharacter {
                id: r.user_id as i32,
                first_name: first_name.to_string(),
                last_name: last_name.to_string(),
                world_id: world.as_world().ok()?.id,
            })
        })
        .collect::<Vec<_>>();
    Ok(characters)
}

/// Claims a character for the logged-in user.
///
/// There's no verification step: the Discord login already says who the user
/// is, and a claim only groups their retainers. Several users may hold the same
/// character.
async fn claim_character(
    user: AuthDiscordUser,
    Path(character_id): Path<u32>,
    State(claim): State<CharacterClaimService>,
) -> Result<Json<FfxivCharacter>, ApiError> {
    let character = claim.claim_character(character_id, user.id as i64).await?;
    Ok(Json(character.into()))
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SearchQuery {
    /// Search text matching item names, NPCs, currencies, and Ultros tools.
    q: String,
    /// Optional game-data locale (`en`, `ja`, `de`, `fr`, `cn`, `ko`, `tc`). Defaults to `en`.
    #[serde(default)]
    lang: Option<String>,
}

async fn search(
    State(service): State<SearchService>,
    Query(query): Query<SearchQuery>,
) -> impl IntoResponse {
    let lang = query
        .lang
        .as_deref()
        .and_then(language_from_code)
        .unwrap_or(xiv_gen::Language::En);
    let results = service
        .search_in_locale_blocking(lang, query.q, DEFAULT_SEARCH_LIMIT)
        .await;
    (
        [(header::VARY, HeaderValue::from_static("Accept-Encoding"))],
        Json(results),
    )
}

// #[debug_handler(state = WebState)]
async fn unclaim_character(
    user: AuthDiscordUser,
    Path(character_id): Path<i32>,
    State(db): State<UltrosDb>,
) -> Result<Json<()>, ApiError> {
    db.delete_owned_character(user.id as i64, character_id)
        .await?;
    Ok(Json(()))
}

// --- Group management ---

/// Every group the user belongs to, each with the member and role counts its
/// card shows. The counts ride along so the groups grid is one request rather
/// than a `get_group_detail` per card.
pub(crate) async fn get_groups(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
) -> Result<Json<Vec<UserGroupSummary>>, ApiError> {
    let groups = db.get_group_summaries_for_user(user.id as i64).await?;
    Ok(Json(
        groups.into_iter().map(UserGroupSummary::from).collect(),
    ))
}

pub(crate) async fn create_group(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Json(group): Json<CreateGroup>,
) -> Result<Json<UserGroup>, ApiError> {
    let group = db.create_group(group.name, user.id as i64).await?;
    Ok(Json(UserGroup::from(group)))
}

/// Discord servers the user could turn into a group, annotated with whether a
/// group already exists for each.
pub(crate) async fn get_group_discord_guilds(
    State(db): State<UltrosDb>,
    State(cache): State<AuthUserCache>,
    State(bot_admin): State<Arc<dyn crate::bot_admin_client::BotAdminClient>>,
    user: AuthDiscordUser,
    cookies: PrivateCookieJar,
) -> Result<Json<Vec<DiscordManageableGuild>>, ApiError> {
    if cookies
        .get(crate::web::oauth::DISCORD_AUTH_COOKIE)
        .is_none()
    {
        return Err(ApiError::NoAuthCookie);
    }
    let bot_guild_ids = bot_admin.bot_guild_ids().await?;
    let candidates = crate::web::api::discord_lookup::discover_oauth_candidate_guild_ids(
        &bot_guild_ids,
        &cookies,
        &cache,
    )
    .await?;
    if matches!(candidates.as_deref(), Some([])) {
        return Ok(Json(Vec::new()));
    }
    let guilds = bot_admin
        .manageable_guilds(user.id as i64, candidates)
        .await?;

    let guild_ids: Vec<i64> = guilds.iter().map(|g| g.id).collect();
    let existing = db.group_ids_for_guilds(&guild_ids).await?;

    Ok(Json(
        guilds
            .into_iter()
            .map(|guild| DiscordManageableGuild {
                id: guild.id,
                name: guild.name,
                icon_url: guild.icon_url,
                existing_group_id: existing.get(&guild.id).copied(),
            })
            .collect(),
    ))
}

pub(crate) async fn create_group_from_guild(
    State(db): State<UltrosDb>,
    State(bot_admin): State<Arc<dyn crate::bot_admin_client::BotAdminClient>>,
    user: AuthDiscordUser,
    Json(CreateGroupFromGuild { guild_id }): Json<CreateGroupFromGuild>,
) -> Result<Json<UserGroup>, ApiError> {
    // Re-check against Discord rather than trusting the picker: the guild id
    // arrives from the client, and the user's roles may have changed since the
    // list was rendered. This also proves the bot is in the guild, and hands
    // back the name and icon so a group can't claim to be a server it isn't.
    let guild = bot_admin
        .require_manageable_guild(guild_id, user.id as i64)
        .await?;

    let group = db
        .create_group_from_guild(guild.name, user.id as i64, guild_id, guild.icon_url)
        .await?;
    Ok(Json(UserGroup::from(group)))
}

pub(crate) async fn delete_group(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<()>, ApiError> {
    db.delete_group(id, user.id as i64).await?;
    Ok(Json(()))
}

pub(crate) async fn get_group_members(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<Vec<UserGroupMember>>, ApiError> {
    let members = db.get_group_members(id, user.id as i64).await?;
    Ok(Json(
        members.into_iter().map(UserGroupMember::from).collect(),
    ))
}

pub(crate) async fn add_group_member(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, member_id)): Path<(i32, i64)>,
    // `Option<Json<T>>` only produces `None` when the request has no JSON
    // content type at all (axum 0.8's `OptionalFromRequest`); a request that
    // *does* carry `Content-Type: application/json` still gets deserialized,
    // and the existing frontend call sends that content type with body
    // `null` (`serde_json` of `()`), which fails to deserialize into
    // `AddGroupMember` directly. Wrapping the payload in an extra `Option`
    // lets `null` and `{}` both deserialize to `None` while leaving "no body
    // at all" handled by the outer `Option`.
    body: Option<Json<Option<AddGroupMember>>>,
) -> Result<Json<()>, ApiError> {
    let display_name = body.and_then(|Json(b)| b).and_then(|b| b.display_name);
    db.add_group_member(group_id, user.id as i64, member_id, display_name)
        .await?;
    Ok(Json(()))
}

/// Pins the `Option<Json<Option<AddGroupMember>>>` extractor behaviour that
/// `add_group_member` relies on: axum 0.8's `Option<Json<T>>` only yields
/// `None` when the request has no JSON content type at all, so a `null` or
/// `{}` body sent *with* `Content-Type: application/json` (as the frontend
/// does) must still deserialize successfully into the inner `Option`.
#[cfg(test)]
mod add_group_member_body_tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    use super::*;

    async fn stub_handler(body: Option<Json<Option<AddGroupMember>>>) -> String {
        match body.and_then(|Json(b)| b).and_then(|b| b.display_name) {
            Some(name) => format!("some:{name}"),
            None => "none".to_string(),
        }
    }

    fn router() -> Router {
        Router::new().route("/", post(stub_handler))
    }

    async fn body_text(response: axum::response::Response) -> String {
        String::from_utf8(
            axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn no_body_and_no_content_type_is_none() {
        let response = router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_text(response).await, "none");
    }

    #[tokio::test]
    async fn json_null_body_is_none() {
        let response = router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("null"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_text(response).await, "none");
    }

    #[tokio::test]
    async fn empty_json_object_body_is_none() {
        let response = router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_text(response).await, "none");
    }

    #[tokio::test]
    async fn display_name_body_is_some() {
        let response = router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"display_name":"Bob"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_text(response).await, "some:Bob");
    }
}

pub(crate) async fn remove_group_member(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, member_id)): Path<(i32, i64)>,
) -> Result<Json<()>, ApiError> {
    db.remove_group_member(group_id, user.id as i64, member_id)
        .await?;
    Ok(Json(()))
}

// --- Group roles ---

/// Owner-only access to a group's *live* Discord guild id: proves the caller
/// owns the group and that it is still linked (a frozen group has no guild to
/// ask).
async fn owned_guild_id(db: &UltrosDb, group_id: i32, user_id: i64) -> Result<i64, ApiError> {
    let group = db.get_owned_group(group_id, user_id).await?;
    group
        .guild_id
        .filter(|_| group.frozen_reason.is_none())
        .ok_or(ApiError::BadRequest(
            "That group is not linked to a Discord server",
        ))
}

/// Re-read one role together with its member count.
///
/// The DB's mutating role calls hand back the bare row, which has no count on
/// it; returning a `member_count` of zero would blank the number in the UI
/// after a rename, so the count is fetched rather than invented.
async fn role_with_member_count(
    db: &UltrosDb,
    group_id: i32,
    user_id: i64,
    role_id: i32,
) -> Result<GroupRole, ApiError> {
    db.get_group_roles(group_id, user_id)
        .await?
        .into_iter()
        .map(GroupRole::from)
        .find(|role| role.id == role_id)
        .ok_or_else(|| anyhow::Error::from(ultros_db::group_roles::GroupError::RoleNotFound).into())
}

/// Everything the group detail page needs in one round trip. Members only.
pub(crate) async fn get_group_detail(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<UserGroupDetail>, ApiError> {
    let (group, roles, member_count) = db.get_group_detail(id, user.id as i64).await?;
    Ok(Json(UserGroupDetail {
        group: UserGroup::from(group),
        roles: roles.into_iter().map(GroupRole::from).collect(),
        member_count,
    }))
}

/// The linked guild's roles, for the import picker. Already-imported roles
/// carry `existing_role_id` so the picker shows them as taken instead of
/// letting the owner walk into a 400.
pub(crate) async fn get_group_discord_roles(
    State(db): State<UltrosDb>,
    State(bot_admin): State<Arc<dyn crate::bot_admin_client::BotAdminClient>>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<Vec<DiscordGuildRole>>, ApiError> {
    let guild_id = owned_guild_id(&db, id, user.id as i64).await?;
    let imported: HashMap<i64, i32> = db
        .get_group_roles(id, user.id as i64)
        .await?
        .into_iter()
        .map(GroupRole::from)
        .filter_map(|role| role.discord_role_id.map(|discord| (discord, role.id)))
        .collect();
    let roles = bot_admin.importable_guild_roles(guild_id).await?;
    Ok(Json(
        roles
            .into_iter()
            .map(|role| DiscordGuildRole {
                id: role.id,
                name: role.name,
                position: role.position,
                color: role.color,
                existing_role_id: imported.get(&role.id).copied(),
            })
            .collect(),
    ))
}

pub(crate) async fn create_group_role(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(CreateGroupRole { name }): Json<CreateGroupRole>,
) -> Result<Json<GroupRole>, ApiError> {
    let role = db.create_group_role(id, user.id as i64, name).await?;
    // A role created a statement ago has no members, so this count is exact
    // rather than a placeholder.
    Ok(Json(GroupRole::from(GroupRoleReturn(role, 0))))
}

/// Import a Discord role into the group. Membership arrives from
/// reconciliation: this returns as soon as the role row exists, with
/// `last_synced_at` still null for the page to poll on, and kicks off a
/// reconcile for the guild in the background. Waiting for that here would put
/// a whole-guild member walk on a request path, which for `@everyone` on a
/// large server is not a request anybody would sit through.
pub(crate) async fn import_group_discord_role(
    State(db): State<UltrosDb>,
    State(bot_admin): State<Arc<dyn crate::bot_admin_client::BotAdminClient>>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(ImportDiscordRole { discord_role_id }): Json<ImportDiscordRole>,
) -> Result<Json<GroupRole>, ApiError> {
    let guild_id = owned_guild_id(&db, id, user.id as i64).await?;
    // Re-read from Discord rather than trusting the picker's payload: the name
    // and position are Discord's to supply, and going through the same
    // importable filter is what refuses a managed or bot role here too.
    let imported_role = bot_admin
        .importable_guild_roles(guild_id)
        .await?
        .into_iter()
        .find(|role| role.id == discord_role_id)
        .ok_or(ApiError::BadRequest(
            "That role no longer exists in the Discord server, or cannot be imported",
        ))?;
    let role = db
        .import_discord_role(
            id,
            user.id as i64,
            discord_role_id,
            imported_role.name,
            imported_role.position,
        )
        .await?;
    // The role exists but has nobody in it until a reconcile runs, which
    // without this would be up to six hours of the feature looking broken.
    // Recorded against the bot's global rate limiter too, so pressing "Sync
    // now" on the page that just imported does not walk the same guild a
    // second time. If this follow-up trigger hits a transient RPC error after
    // the DB write already committed, log and return the imported role — the
    // periodic scheduler (or a manual sync) will reconcile it.
    if let Err(err) = bot_admin
        .trigger_group_sync(
            id,
            user.id as i64,
            crate::bot_admin_client::GroupSyncTrigger::PostRoleImport,
        )
        .await
    {
        tracing::warn!(
            group_id = id,
            guild_id,
            ?err,
            "discord role imported, but triggering immediate group reconcile failed"
        );
    }
    Ok(Json(GroupRole::from(GroupRoleReturn(role, 0))))
}

/// Reconcile this group's Discord membership now.
///
/// `Ran` means "started": the walk happens off the request path, and the page
/// polls `last_synced_at` to see it finish. Rate limited per guild on the bot
/// process, because the work is a full member listing and the trigger is a
/// button.
pub(crate) async fn sync_group(
    State(db): State<UltrosDb>,
    State(bot_admin): State<Arc<dyn crate::bot_admin_client::BotAdminClient>>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<GroupSyncResponse>, ApiError> {
    // Proves ownership and that the group is still linked to a live guild.
    let _guild_id = owned_guild_id(&db, id, user.id as i64).await?;
    let last_synced_at = db
        .get_group_roles(id, user.id as i64)
        .await?
        .into_iter()
        .filter_map(|GroupRoleReturn(role, _)| role.last_synced_at)
        .max();
    let status = bot_admin
        .trigger_group_sync(
            id,
            user.id as i64,
            crate::bot_admin_client::GroupSyncTrigger::Manual,
        )
        .await?;
    Ok(Json(GroupSyncResponse {
        status,
        last_synced_at,
    }))
}

pub(crate) async fn rename_group_role(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, role_id)): Path<(i32, i32)>,
    Json(RenameGroupRole { name }): Json<RenameGroupRole>,
) -> Result<Json<GroupRole>, ApiError> {
    db.rename_group_role(group_id, user.id as i64, role_id, name)
        .await?;
    Ok(Json(
        role_with_member_count(&db, group_id, user.id as i64, role_id).await?,
    ))
}

/// Delete a role. Group members are untouched — only the role goes.
pub(crate) async fn delete_group_role(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, role_id)): Path<(i32, i32)>,
) -> Result<Json<()>, ApiError> {
    db.delete_group_role(group_id, user.id as i64, role_id)
        .await?;
    Ok(Json(()))
}

pub(crate) async fn get_group_role_members(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, role_id)): Path<(i32, i32)>,
) -> Result<Json<Vec<UserGroupMember>>, ApiError> {
    let members = db
        .get_group_role_members(group_id, user.id as i64, role_id)
        .await?;
    Ok(Json(
        members.into_iter().map(UserGroupMember::from).collect(),
    ))
}

/// Manual roles only. A synced role's membership belongs to Discord, so this
/// answers 400 rather than making a change reconciliation would undo.
pub(crate) async fn add_group_role_member(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, role_id, member_id)): Path<(i32, i32, i64)>,
    body: Option<Json<Option<AddGroupMember>>>,
) -> Result<Json<()>, ApiError> {
    let display_name = body
        .and_then(|Json(body)| body)
        .and_then(|body| body.display_name);
    db.add_group_role_member_with_name(group_id, user.id as i64, role_id, member_id, display_name)
        .await?;
    Ok(Json(()))
}

pub(crate) async fn remove_group_role_member(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path((group_id, role_id, member_id)): Path<(i32, i32, i64)>,
) -> Result<Json<()>, ApiError> {
    db.remove_group_role_member(group_id, user.id as i64, role_id, member_id)
        .await?;
    Ok(Json(()))
}

#[derive(Deserialize)]
pub(crate) struct MemberSearchQuery {
    /// Defaulted rather than required: the picker fires on every keystroke and
    /// an empty box is an empty result, not a 400.
    #[serde(default)]
    q: String,
}

/// Owner's search-as-you-type picker. A guild-linked group searches Discord
/// (prefix match on username and nickname); a manual or frozen group searches
/// the people who have logged into Ultros.
pub(crate) async fn search_group_member_candidates(
    State(db): State<UltrosDb>,
    State(bot_admin): State<Arc<dyn crate::bot_admin_client::BotAdminClient>>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Query(MemberSearchQuery { q }): Query<MemberSearchQuery>,
) -> Result<Json<Vec<GroupMemberSearchResult>>, ApiError> {
    let group = db.get_owned_group(id, user.id as i64).await?;
    let query = q.trim();
    if query.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let Some(guild_id) = group.guild_id.filter(|_| group.frozen_reason.is_none()) else {
        // Everyone this path can offer is by definition already on Ultros —
        // they are rows in `discord_user`.
        return Ok(Json(
            db.search_group_member_candidates(id, user.id as i64, query)
                .await?
                .into_iter()
                .map(|candidate| GroupMemberSearchResult {
                    user_id: candidate.id,
                    display_name: candidate.username,
                    avatar_url: None,
                    on_ultros: true,
                })
                .collect(),
        ));
    };
    let members = bot_admin
        .search_guild_members(guild_id, query, ultros_db::group_roles::MEMBER_SEARCH_LIMIT)
        .await?;
    let ids: Vec<i64> = members.iter().map(|m| m.user_id).collect();
    let on_ultros = db.discord_users_present(&ids).await?;
    Ok(Json(
        members
            .into_iter()
            .map(|member| {
                let user_id = member.user_id;
                GroupMemberSearchResult {
                    user_id,
                    display_name: member.display_name,
                    avatar_url: Some(member.avatar_url),
                    on_ultros: on_ultros.contains(&user_id),
                }
            })
            .collect(),
    ))
}

/// Router-level tests for the group-role and role-share endpoints: what the
/// path table resolves to, and what each handler's extractors accept.
///
/// The handlers here are stubs carrying the *same* extractor signatures as the
/// real ones, because the real ones need a `UltrosDb` and this repo has no
/// database in test. Authorization itself lives in `ultros-db` and is covered
/// by the live-DB tests there; what these pin is the layer above it — that a
/// request even reaches the right handler with the right ids parsed out.
#[cfg(test)]
mod group_role_route_tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;
    use ultros_api_types::user::GroupSyncStatus;

    use super::*;

    async fn create_stub(
        Path(id): Path<i32>,
        Json(CreateGroupRole { name }): Json<CreateGroupRole>,
    ) -> String {
        format!("create:{id}:{name}")
    }

    async fn import_stub(
        Path(id): Path<i32>,
        Json(ImportDiscordRole { discord_role_id }): Json<ImportDiscordRole>,
    ) -> String {
        format!("import:{id}:{discord_role_id}")
    }

    async fn rename_stub(
        Path((group_id, role_id)): Path<(i32, i32)>,
        Json(RenameGroupRole { name }): Json<RenameGroupRole>,
    ) -> String {
        format!("rename:{group_id}:{role_id}:{name}")
    }

    async fn delete_role_stub(Path((group_id, role_id)): Path<(i32, i32)>) -> String {
        format!("delete:{group_id}:{role_id}")
    }

    async fn role_members_stub(Path((group_id, role_id)): Path<(i32, i32)>) -> String {
        format!("members:{group_id}:{role_id}")
    }

    async fn add_role_member_stub(
        Path((group_id, role_id, member_id)): Path<(i32, i32, i64)>,
        body: Option<Json<Option<AddGroupMember>>>,
    ) -> String {
        let name = body
            .and_then(|Json(body)| body)
            .and_then(|body| body.display_name);
        format!(
            "add:{group_id}:{role_id}:{member_id}{}",
            name.map(|name| format!(":{name}")).unwrap_or_default()
        )
    }

    async fn remove_role_member_stub(
        Path((group_id, role_id, member_id)): Path<(i32, i32, i64)>,
    ) -> String {
        format!("remove:{group_id}:{role_id}:{member_id}")
    }

    async fn member_search_stub(
        Path(id): Path<i32>,
        Query(MemberSearchQuery { q }): Query<MemberSearchQuery>,
    ) -> String {
        format!("search:{id}:[{q}]")
    }

    async fn sync_stub(Path(id): Path<i32>) -> Json<GroupSyncResponse> {
        Json(GroupSyncResponse {
            status: if id == 7 {
                GroupSyncStatus::Ran
            } else {
                GroupSyncStatus::RecentlySynced
            },
            last_synced_at: None,
        })
    }

    async fn share_role_stub(Path(id): Path<i32>, Json(share): Json<ShareListRole>) -> String {
        format!("share:{id}:{}:{}", share.role_id, share.permission as i16)
    }

    async fn unshare_role_stub(Path((id, role_id)): Path<(i32, i32)>) -> String {
        format!("unshare:{id}:{role_id}")
    }

    /// The path strings mirror `api_router` exactly; if one moves there it has
    /// to move here, which is the point.
    fn router() -> Router {
        Router::new()
            .route("/api/v1/group/{id}/roles", post(create_stub))
            .route("/api/v1/group/{id}/roles/import", post(import_stub))
            .route(
                "/api/v1/group/{group_id}/roles/{role_id}",
                patch(rename_stub).delete(delete_role_stub),
            )
            .route(
                "/api/v1/group/{group_id}/roles/{role_id}/members",
                get(role_members_stub),
            )
            .route(
                "/api/v1/group/{group_id}/roles/{role_id}/members/{member_id}",
                post(add_role_member_stub).delete(remove_role_member_stub),
            )
            .route("/api/v1/group/{id}/member-search", get(member_search_stub))
            .route("/api/v1/group/{id}/sync", post(sync_stub))
            .route("/api/v1/list/{id}/share/role", post(share_role_stub))
            .route(
                "/api/v1/list/{id}/share/role/{role_id}",
                delete(unshare_role_stub),
            )
    }

    async fn call(method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
        let builder = Request::builder().method(method).uri(uri);
        let request = match body {
            Some(json) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = router().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    /// `roles/import` sits beside `roles/{role_id}`, where `{role_id}` is an
    /// `i32`. A router that preferred the parameter would answer 400 on every
    /// import instead of importing anything.
    #[tokio::test]
    async fn import_wins_over_the_role_id_parameter() {
        let (status, body) = call(
            "POST",
            "/api/v1/group/7/roles/import",
            Some(r#"{"discord_role_id":1234567890123456789}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "import:7:1234567890123456789");
    }

    /// Discord snowflakes exceed `i32`, so the role id has to survive as an
    /// `i64` all the way through the body.
    #[tokio::test]
    async fn creating_a_role_takes_a_name_body() {
        let (status, body) = call(
            "POST",
            "/api/v1/group/7/roles",
            Some(r#"{"name":"Officers"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "create:7:Officers");
    }

    #[tokio::test]
    async fn patch_renames_and_delete_removes_the_same_path() {
        let (status, body) = call(
            "PATCH",
            "/api/v1/group/7/roles/12",
            Some(r#"{"name":"Raiders"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "rename:7:12:Raiders");

        let (status, body) = call("DELETE", "/api/v1/group/7/roles/12", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "delete:7:12");
    }

    /// A role has no `POST` handler at the collection path, and answering 405
    /// rather than 404 is what tells a client it used the wrong verb.
    #[tokio::test]
    async fn a_role_path_without_that_method_is_method_not_allowed() {
        let (status, _) = call("GET", "/api/v1/group/7/roles", None).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn role_member_paths_carry_group_role_and_a_snowflake_member() {
        let (status, body) = call(
            "POST",
            "/api/v1/group/7/roles/12/members/1234567890123456789",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "add:7:12:1234567890123456789");

        let (status, body) = call(
            "POST",
            "/api/v1/group/7/roles/12/members/1234567890123456789",
            Some(r#"{"display_name":"New Discord member"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "add:7:12:1234567890123456789:New Discord member");

        let (status, body) = call(
            "DELETE",
            "/api/v1/group/7/roles/12/members/1234567890123456789",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "remove:7:12:1234567890123456789");

        let (status, body) = call("GET", "/api/v1/group/7/roles/12/members", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "members:7:12");
    }

    /// The picker fires on every keystroke, including the one that empties the
    /// box, so a missing `q` must be an empty search and not a 400.
    #[tokio::test]
    async fn member_search_tolerates_a_missing_query() {
        let (status, body) = call("GET", "/api/v1/group/7/member-search", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "search:7:[]");

        let (status, body) = call("GET", "/api/v1/group/7/member-search?q=bo%20b", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "search:7:[bo b]");
    }

    /// `sync` is a static segment on the same prefix as `{id}/invites` and
    /// `{id}/roles`, and its response is the shape the page polls on.
    #[tokio::test]
    async fn sync_answers_on_the_group_prefix_with_a_status_and_a_timestamp() {
        let (status, body) = call("POST", "/api/v1/group/7/sync", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"Ran","last_synced_at":null}"#);

        let (status, body) = call("POST", "/api/v1/group/8/sync", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"RecentlySynced","last_synced_at":null}"#);

        // It is a POST: a GET must not silently do nothing and look fine.
        let (status, _) = call("GET", "/api/v1/group/7/sync", None).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn role_shares_take_a_role_id_and_permission() {
        let (status, body) = call(
            "POST",
            "/api/v1/list/3/share/role",
            Some(r#"{"role_id":12,"permission":"Write"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "share:3:12:2");

        let (status, body) = call("DELETE", "/api/v1/list/3/share/role/12", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "unshare:3:12");
    }

    /// The activity feed is prose a person reads, so a role appears by name.
    /// It used to render as "Bob shared this list with role 12", which names
    /// a database id at someone who has never seen one.
    #[test]
    fn the_activity_feed_names_a_role_rather_than_numbering_it() {
        assert_eq!(super::role_label(Some("Officers"), 12), "Officers");
        assert_eq!(
            format!(
                "Bob removed role {} from this list",
                super::role_label(Some("Officers"), 12)
            ),
            "Bob removed role Officers from this list"
        );
        // A role deleted out from under a dangling share has no name left to
        // print; the id is the fallback, not the default.
        assert_eq!(super::role_label(None, 12), "#12");
    }

    /// The real table, not the stub: `Router::route` panics on a conflicting
    /// path or a duplicated method, so simply building it is the assertion.
    #[test]
    fn the_real_api_router_registers_every_group_role_path() {
        let _ = api_router();
    }
}

pub(crate) async fn get_group_invites(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<Vec<GroupInvite>>, ApiError> {
    let invites = db.get_group_invites(id, user.id as i64).await?;
    Ok(Json(invites.into_iter().map(GroupInvite::from).collect()))
}

pub(crate) async fn create_group_invite(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(CreateGroupInvite { max_uses }): Json<CreateGroupInvite>,
) -> Result<Json<GroupInvite>, ApiError> {
    let invite = db.create_group_invite(id, user.id as i64, max_uses).await?;
    Ok(Json(GroupInvite::from(invite)))
}

/// Redeem an invite and return the group joined, so the client can navigate
/// straight to it. Redeeming an invite you've already used is a success.
pub(crate) async fn use_group_invite(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<String>,
) -> Result<Json<i32>, ApiError> {
    let group_id = db.use_group_invite(id, user.id as i64).await?;
    Ok(Json(group_id))
}

pub(crate) async fn delete_group_invite(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<String>,
) -> Result<Json<()>, ApiError> {
    db.delete_group_invite(id, user.id as i64).await?;
    Ok(Json(()))
}

// --- List sharing ---

pub(crate) async fn get_list_shares(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<
    Json<(
        Vec<ListSharedUser>,
        Vec<ListSharedGroup>,
        Vec<ListSharedRole>,
    )>,
    ApiError,
> {
    let (users, groups, roles) = try_join3(
        db.get_list_shared_users(id, user.id as i64),
        db.get_list_shared_groups(id, user.id as i64),
        db.get_list_shared_roles(id, user.id as i64),
    )
    .await?;
    Ok(Json((
        users.into_iter().map(ListSharedUser::from).collect(),
        groups.into_iter().map(ListSharedGroup::from).collect(),
        roles.into_iter().map(ListSharedRole::from).collect(),
    )))
}

// Sharing changes who can see the list — broadcast a list-update event so
// affected clients (the recipient and the owner) refetch their list set.
async fn broadcast_list_update(
    db: &UltrosDb,
    senders: &EventSenders,
    list_id: i32,
    user: i64,
) -> Result<(), ApiError> {
    let (list, _) = db.get_list(list_id, user).await?;
    send_list_event(
        senders,
        EventType::updated(ListEventData::List(List::try_from(list)?)),
    );
    Ok(())
}

pub(crate) async fn share_list_with_user(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(share): Json<ShareListUser>,
) -> Result<Json<()>, ApiError> {
    db.share_list_with_user(id, user.id as i64, share.user_id, share.permission)
        .await?;
    record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::SharedUser,
        None,
        None,
        serde_json::json!({
            "user_id": share.user_id,
            "permission": share.permission as i16,
        }),
        format!("{} shared this list with user {}", user.name, share.user_id),
    )
    .await?;
    broadcast_list_update(&db, &senders, id, user.id as i64).await?;
    Ok(Json(()))
}

pub(crate) async fn share_list_with_group(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(share): Json<ShareListGroup>,
) -> Result<Json<()>, ApiError> {
    db.share_list_with_group(id, user.id as i64, share.group_id, share.permission)
        .await?;
    record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::SharedGroup,
        None,
        None,
        serde_json::json!({
            "group_id": share.group_id,
            "permission": share.permission as i16,
        }),
        format!(
            "{} shared this list with group {}",
            user.name, share.group_id
        ),
    )
    .await?;
    broadcast_list_update(&db, &senders, id, user.id as i64).await?;
    Ok(Json(()))
}

/// How a role is named in an activity-feed line.
///
/// The feed is read by people, so it uses the role's name. The id is still the
/// identifier in the structured payload; it only appears in the prose when the
/// role row is gone (deleted role, dangling share), where the alternative is
/// naming nothing at all.
fn role_label(name: Option<&str>, role_id: i32) -> String {
    match name {
        Some(name) => name.to_string(),
        None => format!("#{role_id}"),
    }
}

/// Share a list with one role of a group the caller owns.
///
/// The activity feed records this as `SharedGroup`: the feed's kinds are a
/// frozen wire enum and a role share is the same event to a narrower audience,
/// so the role id rides in the structured payload while the human-readable
/// message names the role.
pub(crate) async fn share_list_with_role(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(share): Json<ShareListRole>,
) -> Result<Json<()>, ApiError> {
    let role_name = db
        .share_list_with_role(id, user.id as i64, share.role_id, share.permission)
        .await?;
    record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::SharedGroup,
        None,
        None,
        serde_json::json!({
            "role_id": share.role_id,
            "permission": share.permission as i16,
        }),
        format!("{} shared this list with role {}", user.name, role_name),
    )
    .await?;
    broadcast_list_update(&db, &senders, id, user.id as i64).await?;
    Ok(Json(()))
}

pub(crate) async fn unshare_list_from_role(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path((id, role_id)): Path<(i32, i32)>,
) -> Result<Json<()>, ApiError> {
    let role_name = db
        .unshare_list_from_role(id, user.id as i64, role_id)
        .await?;
    record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::UnsharedGroup,
        None,
        None,
        serde_json::json!({ "role_id": role_id }),
        format!(
            "{} removed role {} from this list",
            user.name,
            role_label(role_name.as_deref(), role_id)
        ),
    )
    .await?;
    broadcast_list_update(&db, &senders, id, user.id as i64).await?;
    Ok(Json(()))
}

pub(crate) async fn unshare_list_from_user(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path((id, user_id)): Path<(i32, i64)>,
) -> Result<Json<()>, ApiError> {
    db.unshare_list_from_user(id, user.id as i64, user_id)
        .await?;
    let _ = record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::UnsharedUser,
        None,
        None,
        serde_json::json!({ "user_id": user_id }),
        format!("{} removed user {} from this list", user.name, user_id),
    )
    .await;
    // Best-effort: only broadcast if the caller still has read permission
    // (e.g. the owner unsharing someone else). If a member removed themselves
    // they can no longer fetch the list, so skip the broadcast in that case.
    let _ = broadcast_list_update(&db, &senders, id, user.id as i64).await;
    Ok(Json(()))
}

pub(crate) async fn unshare_list_from_group(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path((id, group_id)): Path<(i32, i32)>,
) -> Result<Json<()>, ApiError> {
    db.unshare_list_from_group(id, user.id as i64, group_id)
        .await?;
    record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::UnsharedGroup,
        None,
        None,
        serde_json::json!({ "group_id": group_id }),
        format!("{} removed group {} from this list", user.name, group_id),
    )
    .await?;
    broadcast_list_update(&db, &senders, id, user.id as i64).await?;
    Ok(Json(()))
}

// --- Invites ---

pub(crate) async fn get_list_invites(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
) -> Result<Json<Vec<ListInvite>>, ApiError> {
    let invites = db.get_list_invites(id, user.id as i64).await?;
    Ok(Json(invites.into_iter().map(ListInvite::from).collect()))
}

pub(crate) async fn create_invite(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    Json(invite): Json<CreateInvite>,
) -> Result<Json<ListInvite>, ApiError> {
    let invite = db
        .create_invite(id, user.id as i64, invite.permission, invite.max_uses)
        .await?;
    record_list_activity(
        &db,
        &senders,
        id,
        &user,
        ListActivityKind::InviteCreated,
        None,
        None,
        serde_json::json!({
            "invite_id": invite.id.clone(),
            "permission": invite.permission,
            "max_uses": invite.max_uses,
        }),
        format!("{} created an invite", user.name),
    )
    .await?;
    Ok(Json(ListInvite::from(invite)))
}

pub(crate) async fn use_invite(
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    user: AuthDiscordUser,
    Path(id): Path<String>,
) -> Result<Json<i32>, ApiError> {
    let shared = db.use_invite(id, user.id as i64).await?;
    record_list_activity(
        &db,
        &senders,
        shared.list_id,
        &user,
        ListActivityKind::InviteUsed,
        None,
        None,
        serde_json::json!({
            "permission": shared.permission,
        }),
        format!("{} joined this list with an invite", user.name),
    )
    .await?;
    // The user just gained access — surface the list to their UI.
    broadcast_list_update(&db, &senders, shared.list_id, user.id as i64).await?;
    Ok(Json(shared.list_id))
}

pub(crate) async fn delete_invite(
    State(db): State<UltrosDb>,
    user: AuthDiscordUser,
    Path(id): Path<String>,
) -> Result<Json<()>, ApiError> {
    db.delete_invite(id, user.id as i64).await?;
    Ok(Json(()))
}

async fn reorder_retainer(
    user: AuthDiscordUser,
    State(db): State<UltrosDb>,
    Json(data): Json<Vec<OwnedRetainer>>,
) -> Result<Json<()>, ApiError> {
    let order = data.iter().map(|r| (r.id, r.weight)).collect::<Vec<_>>();
    db.set_retainer_order(user.id as i64, &order).await?;
    Ok(Json(()))
}

async fn assign_retainer_character(
    user: AuthDiscordUser,
    State(db): State<UltrosDb>,
    Path(owned_retainer_id): Path<i32>,
    Json(data): Json<AssignRetainerCharacter>,
) -> Result<Json<()>, ApiError> {
    if let Some(character_id) = data.character_id {
        let owns_character = db.user_owns_character(user.id as i64, character_id).await?;
        if !owns_character {
            return Err(ApiError::Forbidden(
                "Cannot assign a character owned by another user",
            ));
        }
    }

    db.assign_retainer_character(user.id as i64, owned_retainer_id, data.character_id)
        .await?;

    Ok(Json(()))
}

fn check_delete_viewer(headers: &axum::http::HeaderMap, user_id: u64) -> Result<(), ApiError> {
    let mut values = headers.get_all(EXPECTED_VIEWER_HEADER).iter();
    // Older API clients omit this precondition. When supplied, require one
    // exact decimal ID, including for snowflakes above JS's integer range.
    if let Some(viewer) = values.next()
        && (values.next().is_some() || viewer.as_bytes() != user_id.to_string().as_bytes())
    {
        return Err(ApiError::BadRequest(
            "signed-in account changed; reload to continue",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod delete_viewer_tests {
    use super::*;
    use axum::http::HeaderMap;

    #[test]
    fn deletion_accepts_a_matching_viewer_and_legacy_requests_without_a_guard() {
        let mut headers = HeaderMap::new();
        let owner = 9_007_199_254_740_993_u64;
        assert!(check_delete_viewer(&headers, owner).is_ok());
        headers.insert(EXPECTED_VIEWER_HEADER, owner.into());
        assert!(check_delete_viewer(&headers, owner).is_ok());
        // Switching to an adjacent ID must fail even when JS numbers would round both to it.
        let error = check_delete_viewer(&headers, owner - 1).unwrap_err();
        assert_eq!(
            error.into_response().status(),
            axum::http::StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn deletion_rejects_ambiguous_or_malformed_viewer_headers() {
        let mut headers = HeaderMap::new();
        for value in [
            "",
            "+42",
            "042",
            "42,42",
            "not-a-number",
            "18446744073709551616",
        ] {
            headers.insert(EXPECTED_VIEWER_HEADER, HeaderValue::from_static(value));
            assert!(check_delete_viewer(&headers, 42).is_err());
        }
        headers.insert(EXPECTED_VIEWER_HEADER, HeaderValue::from_static("42"));
        headers.append(EXPECTED_VIEWER_HEADER, HeaderValue::from_static("42"));
        assert!(check_delete_viewer(&headers, 42).is_err());
    }
}

pub(crate) async fn delete_user(
    user: AuthDiscordUser,
    State(cache): State<AuthUserCache>,
    State(config): State<oauth::DiscordAuthConfig>,
    State(db): State<UltrosDb>,
    State(senders): State<EventSenders>,
    cookie_jar: PrivateCookieJar,
    headers: axum::http::HeaderMap,
) -> Result<(PrivateCookieJar, Json<()>), ApiError> {
    let id = user.id;
    check_delete_viewer(&headers, id)?;
    let current_token = cookie_jar
        .get(oauth::DISCORD_AUTH_COOKIE)
        .map(|cookie| cookie.value().to_string());
    let token_hash = current_token
        .as_deref()
        .map(ultros_db::auth_revocation::hash_auth_token);
    db.delete_discord_user_and_revoke(id as i64, token_hash.as_ref())
        .await?;
    cache.remove_user(id).await;
    let _ = senders
        .auth_revocations
        .send(crate::event::AuthRevocationSignal::User(id));
    if let Some(hash) = token_hash.as_ref() {
        cache.remove_token_hash(hash).await;
        let _ = senders
            .auth_revocations
            .send(crate::event::AuthRevocationSignal::TokenHash(*hash));
    }
    if let Some(token_value) = current_token {
        oauth::revoke_discord_token_best_effort(&config, token_value).await;
        if let Some(hash) = token_hash.as_ref() {
            cache.remove_token_hash(hash).await;
        }
    }
    let cookie_jar = cookie_jar
        .remove(oauth::discord_auth_removal_cookie())
        .remove(oauth::discord_auth_iat_removal_cookie());
    Ok((cookie_jar, Json(())))
}

/// The pack locale a `/static/{data,startup}/{version}/{lang}` URL names.
///
/// Anything else is a file that doesn't exist, not a server fault: scanners
/// probe these prefixes for `.env` and the like, and a 500 would page us.
fn pack_language(lang_code: &str) -> Result<xiv_gen::Language, WebError> {
    Ok(match lang_code {
        "en" => xiv_gen::Language::En,
        "ja" => xiv_gen::Language::Ja,
        "de" => xiv_gen::Language::De,
        "fr" => xiv_gen::Language::Fr,
        "cn" => xiv_gen::Language::Cn,
        "ko" => xiv_gen::Language::Ko,
        "tc" => xiv_gen::Language::Tc,
        _ => return Err(WebError::NotFound),
    })
}

/// Serves the game-data pack the client decodes with `xiv_gen_db::try_init`.
///
/// `version` is the pack's content hash (`xiv_gen_db::pack_version`), so a
/// URL that names the current pack is immutable and cached for a year, at the
/// edge and in the browser. A URL naming any other version (a tab still
/// running an older build after a game-data bump) gets the current bytes too,
/// since that is all this binary has, but marked `no-store` so neither cache
/// files the wrong pack under that key.
async fn get_xiv_data_bytes(
    Path((version, lang)): Path<(String, String)>,
) -> Result<axum::response::Response, WebError> {
    let lang_code = lang.strip_suffix(".rkyv").unwrap_or(&lang);
    let lang = pack_language(lang_code)?;
    let cache_control = if version == xiv_gen_db::pack_version(lang_code) {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    let mut response = xiv_gen_db::embedded_bytes(lang).into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    Ok(response)
}

async fn get_xiv_startup_bytes(
    Path((version, lang)): Path<(String, String)>,
) -> Result<axum::response::Response, WebError> {
    let lang_code = lang.strip_suffix(".rkyv").unwrap_or(&lang);
    let lang = pack_language(lang_code)?;
    let cache_control = if version == xiv_gen_db::startup_version(lang_code) {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    let mut response = xiv_gen_db::startup_bytes(lang).into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    Ok(response)
}

/// Small public details, keyed by the full source pack so description-only
/// updates also invalidate their URLs. Never cache a response under a stale key.
async fn get_xiv_detail(
    Path((version, lang, kind, id)): Path<(String, String, String, i32)>,
) -> axum::response::Response {
    let language = match lang.as_str() {
        "en" => xiv_gen::Language::En,
        "ja" => xiv_gen::Language::Ja,
        "de" => xiv_gen::Language::De,
        "fr" => xiv_gen::Language::Fr,
        "cn" => xiv_gen::Language::Cn,
        "ko" => xiv_gen::Language::Ko,
        "tc" => xiv_gen::Language::Tc,
        _ => {
            return (
                axum::http::StatusCode::NOT_FOUND,
                [(axum::http::header::CACHE_CONTROL, "no-store")],
            )
                .into_response();
        }
    };
    if version != xiv_gen_db::pack_version(&lang) {
        return (
            axum::http::StatusCode::CONFLICT,
            [(axum::http::header::CACHE_CONTROL, "no-store")],
        )
            .into_response();
    }
    let data = xiv_gen_db::data_for(language);
    let mut response = match kind.as_str() {
        "description" => Json(
            data.items
                .get(&xiv_gen::ItemId(id))
                .map(|row| &row.description),
        )
        .into_response(),
        "npc" => Json(data.e_npc_residents.get(&xiv_gen::ENpcResidentId(id))).into_response(),
        _ => {
            return (
                axum::http::StatusCode::NOT_FOUND,
                [(axum::http::header::CACHE_CONTROL, "no-store")],
            )
                .into_response();
        }
    };
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    response
}

/// Returns a region- attempts to guess it from the CF Region header
async fn detect_region(region: Option<Region>) -> impl IntoResponse {
    if region.is_none() {
        warn!("Unable to detect region");
    }
    let mut response = region.unwrap_or(Region::NorthAmerica).into_response();
    response.headers_mut().typed_insert(
        CacheControl::new()
            .with_private()
            .with_max_age(Duration::from_secs(604800)),
    );
    response
}

/// Percent-encodes a decoded name for use as one path segment of a redirect.
///
/// `Path` hands handlers the decoded name, and `Redirect` answers 500 when its
/// target is not a valid header value, as any Chinese or Korean world name is.
fn encode_path_segment(name: &str) -> String {
    url::form_urlencoded::byte_serialize(name.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// The item page for a decoded world, datacenter or region name.
fn item_page_path(world: &str, item_id: i32) -> String {
    format!("/item/{}/{item_id}", encode_path_segment(world))
}

async fn listings_redirect(
    Path((world, id)): Path<(String, i32)>,
    uri: axum::http::Uri,
) -> Redirect {
    // The legacy listing URL can contain unrelated parameters. Only a
    // recognized locale belongs on the replacement item page.
    let lang = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .filter(|(key, _)| key == "lang")
        .last()
        .and_then(|(_, value)| ultros_app::social_card::parse_locale(&value));
    Redirect::permanent(&crate::topcoat::shell::nav_href(
        item_page_path(&world, id),
        lang,
    ))
}

fn redirect_with_query(path: &str, uri: &axum::http::Uri) -> Redirect {
    match uri.query() {
        Some(query) if !query.is_empty() => Redirect::permanent(&format!("{path}?{query}")),
        _ => Redirect::permanent(path),
    }
}

async fn analyzer_redirect(uri: axum::http::Uri) -> Redirect {
    redirect_with_query("/flip-finder", &uri)
}

async fn analyzer_world_redirect(Path(world): Path<String>, uri: axum::http::Uri) -> Redirect {
    let encoded = encode_path_segment(&world);
    redirect_with_query(&format!("/flip-finder/{encoded}"), &uri)
}

/// Returns the test-only auth routes when the `test-auth` feature is enabled;
/// an empty router otherwise. Compile-time gated so prod binaries are clean.
#[cfg(feature = "test-auth")]
fn test_auth_routes() -> Router<WebState> {
    Router::new()
        .route("/test/login", get(self::oauth::test_auth::test_login))
        // Group states that only Discord can otherwise produce, so the E2E
        // harness can drive `/groups/:id` in all three of them.
        .merge(self::test_fixtures::routes())
}

#[cfg(not(feature = "test-auth"))]
fn test_auth_routes() -> Router<WebState> {
    Router::new()
}

/// Shared API routes for public HTTP and in-process SSR dispatch.
/// Application middleware belongs here; connection/page middleware stays outside.
fn api_router() -> Router<WebState> {
    Router::new()
        .route("/api/v1/search", get(search))
        .route("/api/v1/changelog", get(get_changelog))
        .route("/api/v1/realtime/events", get(real_time_data))
        .route("/api/v1/cheapest/{world}", get(cheapest_per_world))
        .route("/api/v1/trends/{world}", get(get_trends))
        .route("/api/v1/best_deals/{world}", get(get_best_deals))
        .route("/api/v1/market_pulse/{world}", get(get_market_pulse))
        .route("/api/v1/item_stats/{world}/{itemid}", get(get_item_stats))
        .route("/api/v1/movers/{world}", get(get_movers))
        .route("/api/v1/sparklines/{world}", post(post_sparklines))
        .route("/api/v1/resale_quality/{world}", post(post_resale_quality))
        .route("/api/v1/market_heat/{world}", get(get_market_heat))
        .route("/api/v1/recentSales/{world}", get(recent_sales))
        .route("/api/v1/sale_stats/{world}", get(get_sale_stats))
        .route("/api/v1/listing_stats/{world}", get(get_listing_stats))
        .route("/api/v1/alerts/events", get(list_alert_events))
        .route(
            "/api/v1/alerts/events/{id}/resend",
            post(resend_alert_event),
        )
        .route("/api/v1/alerts/events/read", post(mark_alert_events_read))
        .route("/api/v1/alerts/events/clear", post(clear_alert_events))
        .route(
            "/api/v1/alerts/events/unread_count",
            get(unread_alert_event_count),
        )
        .route("/api/v1/alerts", get(list_alerts).post(create_alert))
        .route(
            "/api/v1/alerts/{id}",
            axum::routing::patch(update_alert).delete(delete_alert),
        )
        .route(
            "/api/v1/endpoints",
            get(list_endpoints).post(create_endpoint),
        )
        .route(
            "/api/v1/endpoints/discord-guilds",
            get(list_discord_writable_guilds),
        )
        .route(
            "/api/v1/endpoints/{id}",
            axum::routing::patch(update_endpoint).delete(delete_endpoint),
        )
        .route("/api/v1/endpoints/{id}/test", post(test_endpoint))
        .route(
            "/api/v1/push/vapid-public-key",
            get(crate::web::api::push::get_vapid_public_key),
        )
        .route(
            "/api/v1/push/subscribe",
            post(crate::web::api::push::create_push_subscription),
        )
        .route(
            "/api/v1/listings/{world}/{itemid}",
            get(world_item_listings),
        )
        .route(
            "/api/v1/extended_history/{world}/{itemid}",
            get(extended_sale_history),
        )
        .route("/api/v1/price_series/{world}/{itemid}", get(price_series))
        .route("/api/v1/floor_history/{world}/{itemid}", get(floor_history))
        .route(
            "/api/v1/undercut_pressure/{world}/{itemid}",
            get(undercut_pressure),
        )
        .route(
            "/api/v1/floor_history/{world}",
            post(floor_history_batch).layer(axum::extract::DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/v1/price_density/{world}/{itemid}", get(price_density))
        .route(
            "/api/v1/archives/sales",
            get(api::get_sales_archive_manifest),
        )
        .route(
            "/api/v1/archives/sales/{filename}",
            get(api::get_sales_archive_file),
        )
        .route("/api/v1/game-history", get(game_history))
        .route(
            "/api/v1/bulkListings/{world}/{itemids}",
            get(bulk_item_listings),
        )
        .route("/api/v1/list", get(get_lists))
        .route("/api/v1/list/create", post(create_list))
        .route("/api/v1/list/adopt", post(adopt_guest_list))
        .route("/api/v1/list/online", post(make_list_online))
        .route("/api/v1/list/edit", post(edit_list))
        .route("/api/v1/list/item/edit", post(edit_list_item))
        .route("/api/v1/list/{id}", get(get_list))
        .route("/api/v1/list/{id}/activity", get(get_list_activity))
        .route("/api/v1/list/{id}/listings", get(get_list_with_listings))
        .route("/api/v1/list/{id}/add/item", post(post_item_to_list))
        .route("/api/v1/list/{id}/add/items", post(post_items_to_list))
        .route("/api/v1/list/{id}/add/targets", post(post_targets_to_list))
        .route("/api/v1/list/{id}/delete", delete(delete_list))
        .route("/api/v1/list/item/{id}/delete", delete(delete_list_item))
        .route("/api/v1/list/item/delete", post(delete_multiple_list_items))
        .route("/api/v1/list/item/hq", post(bulk_edit_list_items_hq))
        .route("/api/v1/group", get(get_groups))
        .route("/api/v1/group/create", post(create_group))
        .route(
            "/api/v1/group/discord-guilds",
            get(get_group_discord_guilds),
        )
        .route(
            "/api/v1/group/create-from-guild",
            post(create_group_from_guild),
        )
        .route(
            "/api/v1/group/{id}",
            get(get_group_detail).delete(delete_group),
        )
        .route("/api/v1/group/{id}/members", get(get_group_members))
        .route(
            "/api/v1/group/{id}/member-search",
            get(search_group_member_candidates),
        )
        .route(
            "/api/v1/group/{id}/discord-roles",
            get(get_group_discord_roles),
        )
        // `roles/import` is static and `roles/{role_id}` takes an i32, so
        // matchit resolves the static segment first — the same shape as
        // `/api/v1/list/create` sitting beside `/api/v1/list/{id}`.
        .route("/api/v1/group/{id}/roles", post(create_group_role))
        .route(
            "/api/v1/group/{id}/roles/import",
            post(import_group_discord_role),
        )
        .route(
            "/api/v1/group/{group_id}/roles/{role_id}",
            patch(rename_group_role).delete(delete_group_role),
        )
        .route(
            "/api/v1/group/{group_id}/roles/{role_id}/members",
            get(get_group_role_members),
        )
        .route(
            "/api/v1/group/{group_id}/roles/{role_id}/members/{member_id}",
            post(add_group_role_member).delete(remove_group_role_member),
        )
        .route(
            "/api/v1/group/{group_id}/member/add/{member_id}",
            post(add_group_member),
        )
        .route(
            "/api/v1/group/{group_id}/member/remove/{member_id}",
            delete(remove_group_member),
        )
        .route("/api/v1/group/{id}/sync", post(sync_group))
        .route("/api/v1/group/{id}/invites", get(get_group_invites))
        .route(
            "/api/v1/group/{id}/invite/create",
            post(create_group_invite),
        )
        // Kept off the `/api/v1/group/{id}/...` prefix: the invite id is a
        // string where that prefix takes an i32, and a sibling path can't hold
        // both without the router treating one as a malformed group id.
        .route("/api/v1/group-invite/{id}/use", post(use_group_invite))
        .route("/api/v1/group-invite/{id}", delete(delete_group_invite))
        .route("/api/v1/list/{id}/shares", get(get_list_shares))
        .route("/api/v1/list/{id}/share/user", post(share_list_with_user))
        .route("/api/v1/list/{id}/share/group", post(share_list_with_group))
        .route("/api/v1/list/{id}/share/role", post(share_list_with_role))
        .route(
            "/api/v1/list/{id}/share/user/{user_id}",
            delete(unshare_list_from_user),
        )
        .route(
            "/api/v1/list/{id}/share/group/{group_id}",
            delete(unshare_list_from_group),
        )
        .route(
            "/api/v1/list/{id}/share/role/{role_id}",
            delete(unshare_list_from_role),
        )
        .route("/api/v1/list/{id}/invites", get(get_list_invites))
        .route("/api/v1/list/{id}/invite/create", post(create_invite))
        .route("/api/v1/invite/{id}/use", post(use_invite))
        .route("/api/v1/invite/{id}", delete(delete_invite))
        .route("/api/v1/world_data", get(world_data))
        .route("/api/v1/current_user", get(current_user))
        .route("/api/v1/user/retainer", get(user_retainers))
        .route("/api/v2/user/retainer", get(user_retainers_v2))
        .route(
            "/api/v2/user/retainer/undercuts",
            get(retainer_prices::undercuts),
        )
        .route(
            "/api/v2/user/retainer/listings",
            get(user_retainer_listings_v2),
        )
        .route("/api/v1/user/retainer/in-game", get(user_game_retainers))
        .route("/api/v1/user/gil/overview", get(user_gil_overview))
        .route("/api/v1/user/gil/available", get(user_gil_available))
        .route("/api/v1/user/gil/dashboard", get(user_gil_dashboard))
        .route(
            "/api/v1/user/gil/characters/{id}/consent",
            post(user_gil_consent),
        )
        .route("/api/v1/user/gil", delete(user_gil_delete_all))
        .route("/api/v1/retainer/reorder", post(reorder_retainer))
        .route(
            "/api/v1/retainer/{id}/character",
            post(assign_retainer_character),
        )
        .route(
            "/api/v1/user/retainer/listings",
            get(user_retainer_listings),
        )
        .route("/api/v1/retainer/search/{query}", get(retainer_search))
        .route("/api/v1/retainer/claim/{id}", get(claim_retainer))
        .route("/api/v1/retainer/unclaim/{id}", get(unclaim_retainer))
        .route("/api/v1/retainer/listings/{id}", get(retainer_listings))
        .route("/api/v1/characters/search/{name}", get(character_search))
        .route("/api/v1/characters/claim/{id}", get(claim_character))
        .route("/api/v1/characters/unclaim/{id}", get(unclaim_character))
        .route("/api/v1/characters", get(user_characters))
        .route("/api/v1/detectregion", get(detect_region))
        .route("/api/v1/current_user", delete(delete_user))
}

/// Stamps every response with the commit this binary was built from so a
/// stale wasm bundle can notice the server moved on. Outermost layer, so it
/// covers SSR HTML, the JSON API, static files, `/pkg/`, and error responses.
/// The client side lives in `ultros_app::global_state::app_update`.
fn app_commit_header_layer() -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::overriding(
        axum::http::HeaderName::from_static(ultros_api_types::app_version::APP_COMMIT_HEADER),
        HeaderValue::from_static(env!("GIT_HASH")),
    )
}

async fn web_healthz(State(roles): State<crate::roles::Roles>) -> impl IntoResponse {
    let mut response = Json(serde_json::json!({
        "status": "ok",
        "roles": roles.active_names(),
    }))
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(crate) async fn start_web(
    state: WebState,
    prometheus_handle: metrics_exporter_prometheus::PrometheusHandle,
) {
    // build our application with a route
    let worlds = state.world_helper.clone();
    let token = state.token.clone();
    let controller = Controller::configure(&state);
    // Share one public agent rate limiter across `/mcp` and
    // `Accept: text/markdown` / `?format=md` content-negotiated routes.
    let agent_limiter = agent::rate_limit::AgentRateLimiter::default_public();
    let api = api_router().merge(
        plugin::router(&state.key, state.db.clone(), state.token.clone())
            .expect("valid plugin configuration"),
    );
    let ssr_api = ultros_app::ssr_api::SsrApi::new(
        api.clone()
            .route("/openapi.json", get(agent::openapi::get_openapi_json))
            .with_state(state.clone()),
    );
    let app = api
        .route("/healthz", get(web_healthz))
        .route(
            "/market-beta/preferences",
            axum::routing::post(crate::topcoat::save_preferences),
        )
        .route(
            "/market-beta/alerts",
            axum::routing::post(crate::topcoat::edit_alerts),
        )
        .route(
            "/market-beta/alerts/{viewer}/push",
            axum::routing::post(crate::topcoat::subscribe_push),
        )
        .route(
            "/market-beta/access",
            axum::routing::post(crate::topcoat::edit_access),
        )
        .route(
            "/market-beta/profile",
            axum::routing::post(crate::topcoat::save_profile),
        )
        .route(
            "/market-beta/retainers",
            axum::routing::post(crate::topcoat::edit_retainers),
        )
        .route(
            "/market-beta/list/matches",
            axum::routing::post(crate::topcoat::import_matches)
                .layer(axum::extract::DefaultBodyLimit::max(65536)),
        )
        .route(
            "/market-beta/list/versions",
            axum::routing::post(crate::topcoat::live_list::versions)
                .layer(axum::extract::DefaultBodyLimit::max(1024)),
        )
        .route(
            "/market-beta/list/{id}/manage",
            axum::routing::post(crate::topcoat::manage_list)
                .layer(axum::extract::DefaultBodyLimit::max(2048)),
        )
        .route(
            "/market-beta/list/{id}/project",
            axum::routing::post(crate::topcoat::edit_project)
                .layer(axum::extract::DefaultBodyLimit::max(8192)),
        )
        .route(
            "/market-beta/recipe/{id}/adjust",
            axum::routing::post(crate::topcoat::plan_adjust),
        )
        .route(
            "/market-beta/gear/{job}/{level}/save",
            axum::routing::post(crate::topcoat::save_set),
        )
        .route(
            "/market-beta/recipe/{id}/save",
            axum::routing::post(crate::topcoat::plan_save),
        )
        .route(
            "/market-beta/inventory/{kind}",
            axum::routing::post(crate::topcoat::inventory_quote)
                .layer::<_, std::convert::Infallible>(axum::Extension(ssr_api.clone()))
                .layer(axum::extract::DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/market-beta/device-recipes",
            axum::routing::post(crate::topcoat::device_recipes)
                .layer(axum::extract::DefaultBodyLimit::max(8192)),
        )
        .route(
            "/market-beta/device-stacks",
            axum::routing::post(crate::topcoat::device_stacks)
                .layer(axum::extract::DefaultBodyLimit::max(8192)),
        )
        .route(
            "/market-beta/device-items",
            axum::routing::post(crate::topcoat::device_items),
        )
        .route(
            "/market-beta/retainers/{tab}/report",
            get(crate::topcoat::retainer_report),
        )
        .route(
            "/market-beta/{tool}/export.csv",
            get(crate::topcoat::download),
        )
        .route(
            "/market-beta/flip-finder/visible",
            axum::routing::post(crate::topcoat::visible_flips)
                .layer::<_, std::convert::Infallible>(axum::Extension(ssr_api.clone()))
                .layer(axum::extract::DefaultBodyLimit::max(8192)),
        )
        .route(
            "/market-beta/{tool}/board",
            get(crate::topcoat::whole_board),
        )
        .route(
            "/market-beta/item-card/{world}/{id}",
            get(crate::topcoat::item_card_preview),
        )
        .route("/alerts/websocket", get(connect_websocket))
        .route(
            "/item/refresh/{worldid}/{itemid}",
            get(refresh_world_item_listings),
        )
        .route("/retainers/add/{id}", get(add_retainer))
        .route("/retainers/remove/{id}", get(remove_owned_retainer))
        .route("/static/{*path}", get(static_path))
        .route(
            "/static/workspace-icons.svg",
            get(static_files::workspace_icons),
        )
        .route(
            "/static/workspace-controls/{name}",
            get(static_files::workspace_control),
        )
        .route(
            "/static/workspace-i18n/{file}",
            get(static_files::workspace_i18n),
        )
        .route(
            "/static/item-names/{version}/{lang}/{block}",
            get(static_files::item_names),
        )
        .route(
            "/static/search-index/{version}/en.json",
            get(crate::topcoat::serve_search_index),
        )
        .route("/static/itemicon/fallback", get(fallback_item_icon))
        .route("/static/itemicon/{path}", get(get_item_icon))
        .route("/static/map/{file}", get(get_map))
        .route("/static/data/{version}/{lang}", get(get_xiv_data_bytes))
        .route(
            "/static/startup/{version}/{lang}",
            get(get_xiv_startup_bytes),
        )
        .route(
            "/static/game-detail/{version}/{lang}/{kind}/{id}",
            get(get_xiv_detail),
        )
        .route("/redirect", get(self::oauth::redirect))
        .route("/login", get(begin_login))
        .route("/logout", get(logout))
        .route("/invitebot", get(invite))
        .route("/favicon.ico", get(favicon))
        .route("/robots.txt", get(robots))
        .route("/ads.txt", get(ads_txt))
        .route("/service-worker.js", get(service_worker_js))
        .route("/itemcard/{world}/{id}", get(item_card))
        .route(
            "/social/v2/{locale}/{kind}/{key}",
            get(social_card::social_card),
        )
        .route("/sitemap/items.xml", get(item_sitemap))
        .route("/sitemap/recipes.xml", get(recipe_sitemap))
        .route("/sitemap/jobsets.xml", get(jobset_sitemap))
        .route("/sitemap/npcs.xml", get(npc_sitemap))
        .route("/sitemap.xml", get(sitemap_index))
        .route("/sitemap/pages.xml", get(generic_pages_sitemap))
        .route("/listings/{world}/{item}", get(listings_redirect))
        .route("/analyzer", get(analyzer_redirect))
        .route("/analyzer/{world}", get(analyzer_world_redirect))
        .merge(agent::discovery_router())
        .merge(agent::agent_router(agent_limiter.clone()))
        .merge(test_auth_routes())
        .merge(
            create_leptos_app(state.world_helper.clone(), ssr_api.clone())
                .await
                .unwrap(),
        )
        // Detached like the leptos route handlers: the 404 page renders the
        // whole app, and a scanner that gives up on an unknown path would
        // otherwise cancel the render and tear the owner down under it
        // (GlitchTip #7382, #7383) — see `ssr_drain`.
        // Topcoat-selected GET/HEAD 404s render directly through Topcoat
        // without booting Leptos once `site_root` misses a static file.
        .fallback({
            let fallback_ssr_api = ssr_api.clone();
            let leptos_fallback = crate::ssr_drain::detach_fallback(
                leptos_axum::file_and_error_handler_with_context::<WebState, _>(
                    move || {
                        provide_context(LocalWorldData(Ok(worlds.clone())));
                        provide_context(ssr_api.clone());
                    },
                    // The file/404 fallback doesn't have per-request bootstrap data; an
                    // empty script tag is harmless and the client falls back to HTTP.
                    |options| shell_with_ads(options, String::new(), false, false),
                ),
            );
            move |uri: axum::http::Uri,
                  State(state): State<WebState>,
                  req: axum::http::Request<axum::body::Body>| {
                let leptos_fallback = leptos_fallback.clone();
                let ssr_api = fallback_ssr_api.clone();
                async move {
                    if matches!(
                        req.method(),
                        &axum::http::Method::GET | &axum::http::Method::HEAD
                    ) && crate::topcoat::Rollout::configured().selected(req.headers())
                    {
                        let static_hit = match axum::http::Request::builder()
                            .method(axum::http::Method::HEAD)
                            .uri(uri.clone())
                            .body(axum::body::Body::empty())
                        {
                            Ok(probe) => tower::ServiceExt::oneshot(
                                tower_http::services::ServeDir::new(
                                    &*state.leptos_options.site_root,
                                ),
                                probe,
                            )
                            .await
                            .is_ok_and(|res| res.status() != axum::http::StatusCode::NOT_FOUND),
                            Err(_) => false,
                        };
                        if !static_hit {
                            use axum::extract::FromRequestParts;
                            let (mut parts, body) = req.into_parts();
                            let region = Option::<Region>::from_request_parts(&mut parts, &state)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or(Region::NorthAmerica)
                                .to_string();
                            let user = AuthDiscordUser::from_request_parts(&mut parts, &state)
                                .await
                                .ok()
                                .map(|u| UserData {
                                    id: u.id,
                                    username: u.name,
                                    avatar: u.avatar_url,
                                });
                            let doc = crate::leptos::Document::for_topcoat_status(
                                state.clone(),
                                ssr_api,
                                user,
                                region,
                                Some(ultros_app::workspace::MarketBeta(true)),
                            );
                            if let Some(mut res) =
                                crate::topcoat::not_found_response(&doc, &uri, &parts.headers).await
                            {
                                if parts.method == axum::http::Method::HEAD {
                                    *res.body_mut() = axum::body::Body::empty();
                                }
                                return res;
                            }
                            return leptos_fallback(
                                uri,
                                State(state),
                                axum::http::Request::from_parts(parts, body),
                            )
                            .await;
                        }
                    }
                    leptos_fallback(uri, State(state), req).await
                }
            }
        })
        .with_state(state.clone())
        .route_layer(middleware::from_fn(track_metrics))
        .layer(middleware::from_fn(redirect_legacy_book_host))
        .layer(middleware::from_fn(restore_analyzer_view));
    let app = Controller::attach(controller.clone(), app)
        // Mounted outer to `restore_analyzer_view` so saved-view cookie redirects never
        // intercept explicit `Accept: text/markdown` or `?format=md` requests.
        .layer(middleware::from_fn_with_state(
            (state, agent_limiter),
            agent::markdown::markdown_negotiation,
        ))
        // tower-http's default `on_failure` logs every 5xx via `tracing::error!`,
        // which the `sentry_tracing` layer turns into a GlitchTip issue.
        // See `failure_report_level` for which failures still warrant one.
        .layer(TraceLayer::new_for_http().on_failure(
            |class: ServerErrorsFailureClass, latency: Duration, _: &Span| {
                match failure_report_level(&class) {
                    FailureReportLevel::Debug => tracing::debug!(
                        classification = %class,
                        ?latency,
                        "response failed (likely warm-up)",
                    ),
                    FailureReportLevel::Warn => tracing::warn!(
                        classification = %class,
                        ?latency,
                        "response failed",
                    ),
                    FailureReportLevel::Error => tracing::error!(
                        classification = %class,
                        ?latency,
                        "response failed",
                    ),
                }
            },
        ))
        // Declared before the sentry layers below, so it is *inner* to them:
        // the per-request hub is already bound by the time it configures the
        // scope. See `sentry_transaction_name` for why the transaction has to
        // be named at all.
        .layer(middleware::from_fn(name_sentry_transaction))
        // Sentry/Glitchtip: bind a fresh Hub per request and decorate captured
        // events with HTTP context (method, URL, status). NewSentryLayer must
        // come before SentryHttpLayer; ServiceBuilder applies in declared
        // order so this is correct.
        .layer(
            ServiceBuilder::new()
                .layer(sentry_tower::NewSentryLayer::new_from_top())
                .layer(sentry_tower::SentryHttpLayer::new().enable_transaction()),
        )
        .layer(
            CompressionLayer::new().compress_when(
                SizeAbove::new(256)
                    // don't compress images
                    .and(NotForContentType::IMAGES)
                    // The game-data pack (`get_xiv_data_bytes`) is the only
                    // octet-stream and is already a brotli container: on prod
                    // this layer spent CPU re-compressing 4.5 MB of it per
                    // origin request for a 0.03% gain. Serve it as-is.
                    .and(NotForContentType::const_new("application/octet-stream")),
            ),
        )
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        ))
        // `same-origin` would strip the Referer from every cross-origin
        // request, AdSense and Sentry included. `strict-origin-when-cross-origin`
        // is the modern browser default: full URL same-origin, bare origin
        // cross-origin, nothing on an HTTPS->HTTP downgrade. Stating it
        // explicitly pins the behaviour for older clients without changing
        // what third parties already receive.
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        // The standards-track spelling of the `X-Frame-Options: DENY` above,
        // not additional protection — every browser we serve honours one or
        // the other. It is here so scanners stop flagging its absence.
        //
        // The plugin approval pages set a stricter CSP before this fallback.
        // Ordinary app pages use the policy below.
        // Adding a directive here is not free — the app loads Google
        // Analytics, AdSense and Sentry from other origins, so a `script-src`
        // or `connect-src` added to this string silently kills all three.
        // Ship any new directive in report-only first.
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        // beta./www. reach this same container; keep them out of indexes.
        .layer(axum::middleware::from_fn(
            robots_host::noindex_non_canonical_host,
        ))
        .layer(app_commit_header_layer());

    // run our app with hyper
    // `axum::Server` is a re-export of `hyper::Server`
    let port = std::env::var("PORT")
        .map(|p| p.parse::<u16>().ok())
        .ok()
        .flatten()
        .unwrap_or(8080);
    let bind_ip = std::env::var("HOSTNAME")
        .ok()
        .and_then(|origin| plugin::loopback_debug_address(&origin))
        .unwrap_or(std::net::Ipv4Addr::UNSPECIFIED.into());
    let metrics_token = token.clone();
    let maintenance = Controller::maintain(controller.clone(), token.clone());
    futures::future::join3(
        async move {
            let addr = SocketAddr::from((bind_ip, port));
            tracing::info!("listening on {}", addr);
            let listener = TcpListener::bind(addr).await.unwrap();
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                token.cancelled().await;
            })
            .await
            .unwrap();
        },
        start_web_metrics_server(
            prometheus_handle,
            metrics_token,
            Controller::private_routes(controller.clone()),
            bind_ip,
        ),
        maintenance,
    )
    .await;
    if let Some(controller) = controller {
        // Catch any completions after cancellation while the listeners drained.
        controller.flush().await;
    }
}

#[cfg(test)]
mod sentry_transaction_tests {
    use super::name_sentry_transaction;
    use axum::{Router, body::Body, http::Request, middleware, routing::get};
    use tower::ServiceExt;

    async fn failing_handler() -> &'static str {
        sentry::capture_message(
            "ClickHouse item_stats query failed (unavailable)",
            sentry::Level::Error,
        );
        "ok"
    }

    fn router() -> Router {
        Router::new()
            .route("/api/v1/item_stats/{world}/{itemid}", get(failing_handler))
            // Inner to the hub layer, mirroring how `start_web` wires them.
            .layer(middleware::from_fn(name_sentry_transaction))
            .layer(sentry_tower::NewSentryLayer::new_from_top())
    }

    /// Driven synchronously on purpose: `with_captured_events` binds its hub to
    /// the *current thread*, so the request has to run on that same thread for
    /// `NewSentryLayer` to inherit the test client. Nothing here touches IO.
    fn transaction_for(uri: &str) -> Option<String> {
        let events = sentry::test::with_captured_events(|| {
            futures::executor::block_on(async {
                router()
                    .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
            });
        });
        events.into_iter().next().and_then(|e| e.transaction)
    }

    /// The regression: two requests to the same route must land on the same
    /// issue. Before this middleware existed the event carried no transaction
    /// at all, so GlitchTip fell back to the raw URL as the culprit and minted
    /// a fresh issue per item id — 50+ of them from one ClickHouse blip.
    #[test]
    fn same_route_different_params_share_one_transaction() {
        let moogle = transaction_for("/api/v1/item_stats/Moogle/35424");
        let gilgamesh = transaction_for("/api/v1/item_stats/Gilgamesh/12");

        assert_eq!(
            moogle.as_deref(),
            Some("GET /api/v1/item_stats/{world}/{itemid}")
        );
        assert_eq!(moogle, gilgamesh);
    }

    #[test]
    fn unmatched_requests_do_not_splinter_on_the_raw_path() {
        let name = super::sentry_transaction_name(&axum::http::Method::GET, None);
        assert_eq!(name, "GET <fallback>");
    }
}

#[cfg(test)]
mod app_commit_header_tests {
    use super::app_commit_header_layer;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        routing::get,
    };
    use tower::ServiceExt;
    use ultros_api_types::app_version::APP_COMMIT_HEADER;

    fn router() -> Router {
        Router::new()
            .route("/ok", get(|| async { "ok" }))
            .layer(app_commit_header_layer())
    }

    async fn header_for(uri: &str) -> (StatusCode, Option<String>) {
        let response = router()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let header = response
            .headers()
            .get(APP_COMMIT_HEADER)
            .map(|v| v.to_str().unwrap().to_string());
        (response.status(), header)
    }

    #[tokio::test]
    async fn stamps_success_responses() {
        let (status, header) = header_for("/ok").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(header.as_deref(), Some(env!("GIT_HASH")));
    }

    #[tokio::test]
    async fn stamps_not_found_responses() {
        let (status, header) = header_for("/missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(header.as_deref(), Some(env!("GIT_HASH")));
    }
}

#[cfg(test)]
mod game_detail_tests {
    use super::*;
    use axum::body::to_bytes;

    /// Vulnerability scanners walk every route prefix looking for dotfiles
    /// (`/static/startup/backend/.env`). An unknown locale is a missing file,
    /// so it must be a 404 — a 500 is logged at `error!` and lands in
    /// GlitchTip as "Returning web error".
    #[tokio::test]
    async fn unknown_pack_locale_is_not_found() {
        let startup = get_xiv_startup_bytes(Path(("backend".into(), ".env".into())))
            .await
            .unwrap_err()
            .into_response();
        assert_eq!(startup.status(), axum::http::StatusCode::NOT_FOUND);
        let data = get_xiv_data_bytes(Path(("backend".into(), ".env".into())))
            .await
            .unwrap_err()
            .into_response();
        assert_eq!(data.status(), axum::http::StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn startup_and_details_are_versioned_and_locale_specific() {
        for lang in ["en", "ja", "de", "fr", "cn", "ko", "tc"] {
            let response = get_xiv_startup_bytes(Path((
                xiv_gen_db::startup_version(lang).into(),
                format!("{lang}.rkyv"),
            )))
            .await
            .unwrap();
            assert_eq!(
                response.headers()["cache-control"],
                "public, max-age=31536000, immutable"
            );
            let bytes = to_bytes(response.into_body(), 10_000_000).await.unwrap();
            let startup = xiv_gen_db::decompress_data(&bytes).unwrap();
            assert!(startup.items.values().all(|row| row.description.is_empty()));
            let response = get_xiv_detail(Path((
                xiv_gen_db::pack_version(lang).into(),
                lang.into(),
                "description".into(),
                5333,
            )))
            .await;
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            assert_eq!(
                response.headers()["cache-control"],
                "public, max-age=31536000, immutable"
            );
            let text: Option<String> =
                serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap())
                    .unwrap();
            assert!(text.is_some_and(|text| !text.is_empty()));
        }
        let stale = get_xiv_detail(Path(("stale".into(), "en".into(), "npc".into(), 1))).await;
        assert_eq!(stale.status(), axum::http::StatusCode::CONFLICT);
        assert_eq!(stale.headers()["cache-control"], "no-store");
        let unknown = get_xiv_detail(Path((
            xiv_gen_db::pack_version("en").into(),
            "en".into(),
            "npc".into(),
            -1,
        )))
        .await;
        assert_eq!(
            to_bytes(unknown.into_body(), 1000).await.unwrap().as_ref(),
            b"null"
        );
    }

    #[tokio::test]
    async fn omitted_npc_is_available_from_detail_endpoint() {
        let full = xiv_gen_db::data_for(xiv_gen::Language::En);
        let startup =
            xiv_gen_db::decompress_data(xiv_gen_db::startup_bytes(xiv_gen::Language::En)).unwrap();
        let (id, npc) = full
            .e_npc_residents
            .iter()
            .find(|(id, npc)| !startup.e_npc_residents.contains_key(id) && !npc.singular.is_empty())
            .unwrap();
        let response = get_xiv_detail(Path((
            xiv_gen_db::pack_version("en").into(),
            "en".into(),
            "npc".into(),
            id.0,
        )))
        .await;
        let fetched: Option<xiv_gen::ENpcResident> =
            serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap())
                .unwrap();
        assert_eq!(fetched.unwrap().singular, npc.singular);
    }
}

#[cfg(test)]
mod pressure_route_tests {
    use super::fit_pressure_bucket;

    #[test]
    fn fit_pressure_bucket_snaps_to_the_ladder() {
        assert_eq!(fit_pressure_bucket(0, 86_400, 3600), 3600);
        assert_eq!(
            fit_pressure_bucket(0, 86_400, 5000),
            super::snap_bucket_seconds(5000)
        );
    }

    #[test]
    fn fit_pressure_bucket_widens_past_cap() {
        let year = 365 * 86_400;
        let bucket = fit_pressure_bucket(0, year, 3600);
        assert!(year / bucket <= 2000, "{bucket}");
        // 1 h → 8760 buckets (too many); 6 h → 1460 fits.
        assert_eq!(bucket, 6 * 3600);
    }
}

#[cfg(test)]
mod cache_header_tests {
    use super::{cached_json, uncached_json};
    use crate::web::error::WebError;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode, header},
        routing::get,
    };
    use std::time::Duration;
    use tower::ServiceExt;

    #[tokio::test]
    async fn router_emits_public_cdn_headers_for_healthy_and_no_store_for_degraded_or_errors() {
        let app = Router::new()
            .route(
                "/healthy",
                get(|| async { cached_json("{}", Duration::from_secs(30)) }),
            )
            .route("/degraded", get(|| async { uncached_json("{}") }))
            .route(
                "/missing",
                get(|| async { Err::<&'static str, WebError>(WebError::NotFound) }),
            );

        let healthy = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/healthy")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(healthy.status(), StatusCode::OK);
        let healthy_cc = healthy.headers()[header::CACHE_CONTROL].to_str().unwrap();
        assert_eq!(
            healthy_cc,
            "public, max-age=30, stale-while-revalidate=120, stale-if-error=600"
        );
        assert!(!healthy_cc.contains("s-maxage"));

        let degraded = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/degraded")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(degraded.status(), StatusCode::OK);
        assert_eq!(degraded.headers()[header::CACHE_CONTROL], "no-store");

        let missing = app
            .oneshot(
                Request::builder()
                    .uri("/missing")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(missing.headers()[header::CACHE_CONTROL], "no-store");
    }
}

#[cfg(test)]
mod search_route_tests {
    use super::*;

    #[tokio::test]
    async fn api_search_supports_optional_lang_and_sets_vary_header() {
        let service = SearchService::new().expect("search index builds");
        let en_resp = search(
            State(service.clone()),
            Query(SearchQuery {
                q: "Iron Ingot".to_owned(),
                lang: None,
            }),
        )
        .await
        .into_response();
        assert_eq!(en_resp.status(), axum::http::StatusCode::OK);
        assert_eq!(en_resp.headers()[header::VARY], "Accept-Encoding");
        let en_body = axum::body::to_bytes(en_resp.into_body(), 1_000_000)
            .await
            .unwrap();
        let en_hits: Vec<ultros_api_types::search::SearchResult> =
            serde_json::from_slice(&en_body).unwrap();
        assert!(
            en_hits
                .iter()
                .any(|r| r.result_type == "item" && r.url == "/item/5057")
        );

        let ja_name = xiv_gen_db::data_for(xiv_gen::Language::Ja).items[&xiv_gen::ItemId(5057)]
            .name
            .clone();
        let ja_resp = search(
            State(service.clone()),
            Query(SearchQuery {
                q: ja_name,
                lang: Some("ja".to_owned()),
            }),
        )
        .await
        .into_response();
        assert_eq!(ja_resp.status(), axum::http::StatusCode::OK);
        assert_eq!(ja_resp.headers()[header::VARY], "Accept-Encoding");
        let ja_body = axum::body::to_bytes(ja_resp.into_body(), 1_000_000)
            .await
            .unwrap();
        let ja_hits: Vec<ultros_api_types::search::SearchResult> =
            serde_json::from_slice(&ja_body).unwrap();
        assert!(
            ja_hits
                .iter()
                .any(|r| r.result_type == "item" && r.url == "/item/5057")
        );

        let fallback_resp = search(
            State(service),
            Query(SearchQuery {
                q: "Iron Ingot".to_owned(),
                lang: Some("unknown".to_owned()),
            }),
        )
        .await
        .into_response();
        assert_eq!(fallback_resp.status(), axum::http::StatusCode::OK);
        let fallback_body = axum::body::to_bytes(fallback_resp.into_body(), 1_000_000)
            .await
            .unwrap();
        let fallback_hits: Vec<ultros_api_types::search::SearchResult> =
            serde_json::from_slice(&fallback_body).unwrap();
        assert!(
            fallback_hits
                .iter()
                .any(|r| r.result_type == "item" && r.url == "/item/5057")
        );
    }
}

#[cfg(test)]
mod analyzer_redirect_tests {
    use super::{analyzer_redirect, analyzer_world_redirect};
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode, header},
        routing::get,
    };
    use tower::ServiceExt;

    fn router() -> Router {
        Router::new()
            .route("/analyzer", get(analyzer_redirect))
            .route("/analyzer/{world}", get(analyzer_world_redirect))
    }

    async fn redirect_location(uri: &str) -> (StatusCode, String) {
        let response = router()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        (response.status(), location)
    }

    #[tokio::test]
    async fn analyzer_redirects_permanently_and_preserves_query_and_world() {
        assert_eq!(
            redirect_location("/analyzer").await,
            (StatusCode::PERMANENT_REDIRECT, "/flip-finder".to_owned())
        );
        assert_eq!(
            redirect_location("/analyzer?lang=ja&profit=1000").await,
            (
                StatusCode::PERMANENT_REDIRECT,
                "/flip-finder?lang=ja&profit=1000".to_owned()
            )
        );
        assert_eq!(
            redirect_location("/analyzer/Gilgamesh?lang=ja").await,
            (
                StatusCode::PERMANENT_REDIRECT,
                "/flip-finder/Gilgamesh?lang=ja".to_owned()
            )
        );
        assert_eq!(
            redirect_location("/analyzer/%E7%BA%A2%E7%8E%89%E6%B5%B7?lang=cn").await,
            (
                StatusCode::PERMANENT_REDIRECT,
                "/flip-finder/%E7%BA%A2%E7%8E%89%E6%B5%B7?lang=cn".to_owned()
            )
        );
    }
}

#[cfg(test)]
#[path = "web/retainer_compat_tests.rs"]
mod retainer_compat_tests;

#[cfg(test)]
mod item_page_redirect_tests {
    use super::{item_page_path, listings_redirect};
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode, header},
        response::{IntoResponse, Redirect},
        routing::get,
    };
    use tower::ServiceExt;

    async fn listings_location(uri: &str) -> (StatusCode, String) {
        let response = Router::new()
            .route("/listings/{world}/{item}", get(listings_redirect))
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        (response.status(), location)
    }

    #[tokio::test]
    async fn old_listings_links_redirect_for_every_world_name() {
        for (from, to) in [
            ("/listings/Siren/5057", "/item/Siren/5057"),
            (
                "/listings/Siren/5057?lang=ja&secret=1",
                "/item/Siren/5057?lang=ja",
            ),
            (
                "/listings/Siren/5057?lang=ja%26secret%3D1",
                "/item/Siren/5057",
            ),
            ("/listings/North-America/5057", "/item/North-America/5057"),
            (
                "/listings/%E5%BB%B6%E5%A4%8F/26152",
                "/item/%E5%BB%B6%E5%A4%8F/26152",
            ),
            // A decoded separator must stay inside the world segment.
            ("/listings/a%2Fb%3Fc%20d/5057", "/item/a%2Fb%3Fc%20d/5057"),
        ] {
            assert_eq!(
                listings_location(from).await,
                (StatusCode::PERMANENT_REDIRECT, to.to_owned()),
                "{from}"
            );
        }
    }

    /// The listing refresh route redirects through the same path.
    #[test]
    fn item_page_path_is_a_valid_redirect_target() {
        for world in ["Siren", "延夏", "한국", "陸行鳥"] {
            assert_eq!(
                Redirect::to(&item_page_path(world, 5057))
                    .into_response()
                    .status(),
                StatusCode::SEE_OTHER,
                "{world}"
            );
        }
    }
}
