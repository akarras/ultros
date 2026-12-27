#![feature(trivial_bounds)]
#![recursion_limit = "256"]
mod analytics;
mod bot_admin_client;
mod fd_limit;
pub mod leptos;
mod market_client;
mod market_server;
mod native_health;
mod native_market;
mod native_sales;
mod pkg_archive;
#[cfg(feature = "profiling")]
pub mod profiling;
mod roles;
mod sale_trim;
mod ssr_drain;
mod topcoat;
pub(crate) mod utils;
mod wakeup_bridge;
mod web;
mod web_metrics;
mod worker_lease;

// The server's services live in their own crates so each one builds and tests
// without the Leptos SSR app. Aliased here so the web and Discord layers keep
// addressing them as `crate::alerts::…`, `crate::event::…` and so on.
pub(crate) use ultros_alerts as alerts;
pub(crate) use ultros_analyzer::analyzer_service;
pub(crate) use ultros_character::{character_claim, lodestone_profile};
pub(crate) use ultros_group_sync as group_sync;
use ultros_ingest::{ingest_health, item_update_service};
pub(crate) use ultros_lists as lists;
pub(crate) use ultros_search as search_service;
pub(crate) use ultros_server_core::event;
#[cfg(feature = "test-auth")]
use ultros_server_core::test_market_isolation;

use crate::item_update_service::UpdateService;
#[cfg(feature = "profiling")]
use crate::profiling::start_profiling_server;
use crate::search_service::SearchService;
use crate::web::WebState;
use ::leptos::config::get_configuration;
use analyzer_service::AnalyzerService;
use anyhow::Result;
use axum_extra::extract::cookie::Key;
use character_claim::CharacterClaimService;
use dotenvy::dotenv;
use event::{EventProducer, EventType, create_event_busses};
use std::collections::HashSet;
use std::sync::Arc;
#[cfg(all(not(target_env = "msvc"), feature = "jemalloc"))]
use tikv_jemallocator::Jemalloc;
use tokio_util::sync::CancellationToken;
use tracing::{Level, error, info, warn};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::{LevelFilter, filter_fn};
use tracing_subscriber::layer::{Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use ultros_api_types::websocket::{ListingEventData, SaleEventData};
use ultros_api_types::world::WorldData;
use ultros_api_types::world_helper::WorldHelper;
use ultros_db::UltrosDb;
use ultros_db::world_data::world_cache::WorldCache;
use ultros_discord::{DiscordServices, start_discord};
use ultros_ingest::record_listing_changes;
use ultros_server_core::env_flag::env_flag_enabled;
use universalis::websocket::event_types::{EventChannel, SubscribeMode, WSMessage};
use universalis::{DataCentersView, UniversalisClient, WebsocketClient, WorldId, WorldsView};
use web::oauth::{AuthUserCache, DiscordAuthConfig, OAuthScope};
#[cfg(all(not(target_env = "msvc"), feature = "jemalloc"))]
#[global_allocator]
static GLOBAL: Jemalloc = Jemalloc;
#[cfg(all(not(target_env = "msvc"), feature = "jemalloc", feature = "profiling"))]
#[allow(non_upper_case_globals)]
#[unsafe(export_name = "malloc_conf")]
pub static malloc_conf: &[u8] = b"prof:true,prof_active:true,lg_prof_sample:19,background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0\0";
#[cfg(all(
    not(target_env = "msvc"),
    feature = "jemalloc",
    not(feature = "profiling")
))]
#[allow(non_upper_case_globals)]
#[unsafe(export_name = "malloc_conf")]
pub static malloc_conf: &[u8] = b"background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0\0";

/// User-Agent sent on every Universalis request (REST + websocket), per their
/// guidance that scripted consumers identify themselves with version + contact.
pub(crate) const UNIVERSALIS_USER_AGENT: &str = concat!(
    "ultros/",
    env!("CARGO_PKG_VERSION"),
    " (+https://ultros.app)"
);

#[derive(Debug, serde::Deserialize, Clone)]
struct WebConfig {
    hostname: String,
    discord_client_id: String,
    discord_client_secret: String,
    key: String,
}

#[derive(Debug, serde::Deserialize, Clone)]
struct BotConfig {
    discord_token: String,
}

/// Deterministic recipe lookup backed by embedded game sheets so `ultros-db`
/// can project Schema v2 crafting lists without depending on `xiv-gen-db`.
#[derive(Debug)]
struct XivRecipeCatalog;

impl XivRecipeCatalog {
    fn convert(recipe: &xiv_gen::Recipe) -> ultros_calc::recipe_planner::Recipe {
        ultros_calc::recipe_planner::Recipe {
            id: recipe.key_id.0,
            output: recipe.item_result,
            yield_amount: i64::from(recipe.amount_result.max(1)),
            ingredients: ultros_crafting::cost::IngredientsIter::new(recipe)
                .filter(|(id, amt)| id.0 > 0 && *amt > 0)
                .map(|(id, amt)| (id.0, i64::from(amt)))
                .collect(),
        }
    }

    fn default_recipe_ids() -> &'static std::collections::HashMap<i32, i32> {
        static DEFAULTS: std::sync::OnceLock<std::collections::HashMap<i32, i32>> =
            std::sync::OnceLock::new();
        DEFAULTS.get_or_init(|| {
            let mut map = std::collections::HashMap::<i32, i32>::new();
            for (&recipe_id, recipe) in &xiv_gen_db::data().recipes {
                if recipe.item_result <= 0 {
                    continue;
                }
                map.entry(recipe.item_result)
                    .and_modify(|existing| {
                        if recipe_id.0 < *existing {
                            *existing = recipe_id.0;
                        }
                    })
                    .or_insert(recipe_id.0);
            }
            map
        })
    }
}

impl ultros_db::list_doc::RecipeCatalog for XivRecipeCatalog {
    fn recipe(&self, recipe_id: i32) -> Option<ultros_calc::recipe_planner::Recipe> {
        xiv_gen_db::data()
            .recipes
            .get(&xiv_gen::RecipeId(recipe_id))
            .map(Self::convert)
    }

    fn default_recipe_for_item(&self, item_id: i32) -> Option<ultros_calc::recipe_planner::Recipe> {
        let recipe_id = Self::default_recipe_ids().get(&item_id).copied()?;
        self.recipe(recipe_id)
    }

    fn is_crystal(&self, item_id: i32) -> bool {
        xiv_gen_db::data()
            .items
            .get(&xiv_gen::ItemId(item_id))
            .is_some_and(|item| {
                item.item_search_category == ultros_crafting::cost::CRYSTAL_SEARCH_CATEGORY
            })
    }
}

/// Stable Postgres advisory-lock id for the ClickHouse rollup scheduler.
/// Session locks are released automatically when a process or connection
/// dies, so another replica takes over without two replicas scanning raw
/// sales at the same time.
const ROLLUP_SCHEDULER_LOCK_KEY: i64 = 0x55_4c_54_52_4f_53;

fn spawn_rollup_scheduler(
    ch: ultros_clickhouse::ClickHouseClient,
    db: UltrosDb,
    with_listing_alive: bool,
    token: CancellationToken,
    sale_outbox: ultros_clickhouse::sale_outbox::SaleOutboxDrainer,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // The sale outbox drainer owns migration retries. Rollups must wait
        // for schema readiness too, without running a competing migration on
        // startup.
        tokio::select! {
            _ = token.cancelled() => return,
            ready = sale_outbox.wait_ready() => {
                if !ready {
                    return;
                }
            }
        }
        loop {
            let pool = db.get_connection().get_postgres_connection_pool();
            let mut connection = tokio::select! {
                _ = token.cancelled() => return,
                result = pool.acquire() => match result {
                    Ok(connection) => connection,
                    Err(error) => {
                        warn!(?error, "could not acquire connection for rollup scheduler lease");
                        tokio::select! {
                            _ = token.cancelled() => return,
                            _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
                        }
                        continue;
                    }
                }
            };

            let acquired =
                sea_orm::sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)")
                    .bind(ROLLUP_SCHEDULER_LOCK_KEY)
                    .fetch_one(&mut *connection)
                    .await;
            match acquired {
                Ok(true) => {
                    info!("acquired ClickHouse rollup scheduler lease");
                    metrics::gauge!("ultros_rollup_scheduler_leader").set(1.0);
                    let scheduler_token = token.child_token();
                    // One-time listing_events seed, under the same lease so
                    // only one replica ever streams the board.
                    let listing_seed_handle =
                        tokio::spawn(ultros_clickhouse::listing_seed::run_until_seeded(
                            ch.clone(),
                            db.clone(),
                            scheduler_token.clone(),
                        ));
                    let scheduler = ultros_clickhouse::rollups::run_scheduler(
                        ch.clone(),
                        with_listing_alive,
                        scheduler_token.clone(),
                    );
                    tokio::pin!(scheduler);
                    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(15));
                    // The lock-acquisition query already proved the connection
                    // alive; do not immediately issue a redundant heartbeat.
                    heartbeat.tick().await;

                    let retry = loop {
                        tokio::select! {
                            _ = token.cancelled() => {
                                scheduler_token.cancel();
                                scheduler.await;
                                break false;
                            }
                            _ = &mut scheduler => {
                                // `run_scheduler` only returns after its token
                                // is cancelled. If it ever exits independently,
                                // release the lease and start a clean election.
                                scheduler_token.cancel();
                                break true;
                            }
                            _ = heartbeat.tick() => {
                                let alive = tokio::time::timeout(
                                    std::time::Duration::from_secs(5),
                                    sea_orm::sqlx::query_scalar::<_, i32>("SELECT 1")
                                        .fetch_one(&mut *connection),
                                )
                                .await;
                                match alive {
                                    Ok(Ok(_)) => continue,
                                    Ok(Err(error)) => warn!(
                                        ?error,
                                        "lost ClickHouse rollup scheduler lease connection"
                                    ),
                                    Err(_) => warn!(
                                        "timed out checking ClickHouse rollup scheduler lease"
                                    ),
                                }
                                scheduler_token.cancel();
                                scheduler.await;
                                break true;
                            }
                        }
                    };
                    // Wait for `run_until_seeded` to finish before releasing
                    // either the rollup lease or the enclosing worker lease.
                    if let Err(error) = listing_seed_handle.await {
                        warn!(?error, "listing seed task failed during shutdown");
                    }
                    metrics::gauge!("ultros_rollup_scheduler_leader").set(0.0);
                    let _ = sea_orm::sqlx::query_scalar::<_, bool>("SELECT pg_advisory_unlock($1)")
                        .bind(ROLLUP_SCHEDULER_LOCK_KEY)
                        .fetch_one(&mut *connection)
                        .await;
                    if !retry {
                        return;
                    }
                }
                Ok(false) => {
                    metrics::gauge!("ultros_rollup_scheduler_leader").set(0.0);
                }
                Err(error) => {
                    warn!(
                        ?error,
                        "could not acquire ClickHouse rollup scheduler lease"
                    );
                }
            }

            drop(connection);
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
            }
        }
    })
}

async fn run_socket_listener(
    db: UltrosDb,
    listings_tx: EventProducer<ListingEventData>,
    sales_tx: EventProducer<SaleEventData>,
    listing_events: ultros_clickhouse::writer::Writer<ultros_clickhouse::rows::ListingEventRow>,
    sale_receipts: ultros_clickhouse::writer::Writer<ultros_clickhouse::rows::SaleReceiptRow>,
    token: CancellationToken,
) {
    let mut socket = WebsocketClient::connect(UNIVERSALIS_USER_AGENT).await;
    socket
        .update_subscription(SubscribeMode::Subscribe, EventChannel::ListingsAdd, None)
        .await;
    socket
        .update_subscription(SubscribeMode::Subscribe, EventChannel::ListingsRemove, None)
        .await;
    socket
        .update_subscription(SubscribeMode::Subscribe, EventChannel::SalesAdd, None)
        .await;
    const OBSERVE: &str = "ULTROS_OBSERVE_ITEM_UPDATES";
    let observer = if env_flag_enabled(OBSERVE, std::env::var(OBSERVE).ok().as_deref()) {
        socket
            .update_subscription(SubscribeMode::Subscribe, EventChannel::ItemUpdate, None)
            .await;
        Some(Arc::new(
            ultros_ingest::item_observer::ItemObserver::default(),
        ))
    } else {
        None
    };
    let max_in_flight = websocket_max_in_flight();
    info!(
        max_in_flight = max_in_flight.get(),
        observe_item_updates = observer.is_some(),
        "starting bounded websocket ingest"
    );
    let ingest = ultros_ingest::bounded::run_ordered_filtered(
        socket.get_receiver(),
        max_in_flight,
        token,
        |msg| ultros_ingest::item_observer::admit(observer.as_ref(), msg),
        |(msg, guard)| {
            let db = db.clone();
            let listings_tx = listings_tx.clone();
            let sales_tx = sales_tx.clone();
            let listing_events = listing_events.clone();
            let sale_receipts = sale_receipts.clone();
            // Capture receipt before the spawned task waits on Postgres. Backfill
            // insertion times cannot reconstruct this matching evidence later.
            let received_at = chrono::Utc::now();
            let world_id = WorldId::from(&msg);
            metrics::counter!("ultros_websocket_rx", "WorldId" => world_id.0.to_string())
                .increment(1);
            async move {
                let _guard = guard;
                let db = &db;
                match msg {
                    WSMessage::ListingsAdd {
                        item,
                        world,
                        listings,
                        // `listings/add` is a DELTA — only the listings that newly
                        // appeared, median one per event — so it must be applied
                        // insert-only. It used to go through `update_listings`, which
                        // deletes every row absent from its input and so truncated the
                        // world's board down to the delta on every event. Removals
                        // arrive on `listings/remove` below.
                    } => match db.add_listings(listings.clone(), item, world).await {
                        Ok(write) => {
                            record_listing_changes(
                                &listing_events,
                                &write.changes,
                                ultros_clickhouse::rows::ListingEventSource::Websocket,
                            );
                            let added = Arc::new(ListingEventData {
                                item_id: item.0,
                                world_id: world.0,
                                listings: write.added,
                            });
                            match listings_tx.send(EventType::Add(added)) {
                                Ok(o) => info!(remaining_slack = o, "added listings"),
                                Err(e) => error!(error = ?e, "Error adding listings"),
                            };
                        }
                        Err(e) => error!(error = ?e, listings = ?listings, "Listing add failed"),
                    },
                    WSMessage::ListingsRemove {
                        item,
                        world,
                        listings,
                    } => match db.remove_listings(listings.clone(), item, world).await {
                        Ok(write) => {
                            record_listing_changes(
                                &listing_events,
                                &write.changes,
                                ultros_clickhouse::rows::ListingEventSource::Websocket,
                            );
                            info!(listings = ?write.removed, ?item, ?world, "Removed listings");
                            if let Err(e) = listings_tx.send(EventType::removed(ListingEventData {
                                item_id: item.0,
                                world_id: world.0,
                                listings: write.removed,
                            })) {
                                error!(error = ?e, "Error sending remove listings");
                            }
                        }
                        Err(e) => {
                            error!(error = ?e, ?listings, ?item, ?world, "Error removing listings. Listings set")
                        }
                    },
                    WSMessage::SalesAdd { item, world, sales } => {
                        match db
                            .update_sales_with_receipt(
                                sales.clone(),
                                item,
                                world,
                                Some(received_at),
                            )
                            .await
                        {
                            Ok(added_sales) => {
                                for (sale, _) in &added_sales {
                                    sale_receipts.send(
                                        ultros_clickhouse::rows::SaleReceiptRow::from_sale(
                                            sale,
                                            received_at,
                                        ),
                                    );
                                }
                                info!(?added_sales, ?item, ?world, "Stored sale data");
                                match sales_tx
                                    .send(EventType::added(SaleEventData { sales: added_sales }))
                                {
                                    Ok(o) => info!(slack_remaining = o, "Sent sale"),
                                    Err(e) => error!(error = ?e, "Error sending sale update"),
                                }
                            }
                            Err(e) => {
                                error!(error = ?e, ?sales, ?item, ?world, "Error inserting sale.")
                            }
                        }
                    }
                    WSMessage::SalesRemove { item, world, sales } => {
                        info!(?item, ?world, ?sales, "sales removed");
                    }
                    WSMessage::ItemUpdate(_) => unreachable!("summaries handled at admission"),
                }
            }
        },
    );
    // Dropping the read-only worker cancels any pending comparison once
    // admitted writes have drained. No detached observer survives shutdown.
    if let Some(observer) = &observer {
        tokio::select! {
            () = ingest => {}
            () = observer.run(&db) => unreachable!("observation loop never returns"),
        }
    } else {
        ingest.await;
    }
    info!("socket listener drained");
}

fn websocket_max_in_flight() -> std::num::NonZeroUsize {
    const DEFAULT: usize = 25;
    match std::env::var("ULTROS_WEBSOCKET_MAX_IN_FLIGHT") {
        Ok(value) => match value.parse::<std::num::NonZeroUsize>() {
            Ok(limit) => limit,
            Err(error) => {
                warn!(?error, "invalid ULTROS_WEBSOCKET_MAX_IN_FLIGHT; using 25");
                std::num::NonZeroUsize::new(DEFAULT).unwrap()
            }
        },
        Err(_) => std::num::NonZeroUsize::new(DEFAULT).unwrap(),
    }
}

/// Refresh startup metadata without making an existing replica's readiness
/// depend indefinitely on an upstream request. None preserves persisted worlds.
async fn startup_world_data(
    worlds: impl std::future::Future<Output = Result<WorldsView, universalis::Error>>,
    datacenters: impl std::future::Future<Output = Result<DataCentersView, universalis::Error>>,
) -> Option<(WorldsView, DataCentersView)> {
    match tokio::time::timeout(
        std::time::Duration::from_secs(15),
        futures::future::join(worlds, datacenters),
    )
    .await
    {
        Ok((Ok(mut worlds), Ok(datacenters))) => {
            // Universalis can list worlds (e.g. Cloudtest) without a home
            // datacenter. Only prime worlds we can insert with a valid FK.
            // The insert-only refresh leaves any persisted mappings intact.
            worlds.0.retain(|world| {
                let mapped = datacenters.0.iter().any(|dc| dc.worlds.contains(&world.id));
                if !mapped {
                    warn!(
                        world_id = world.id.0,
                        "deferring world without a datacenter"
                    );
                }
                mapped
            });
            Some((worlds, datacenters))
        }
        Ok((worlds, datacenters)) => {
            warn!(
                ?worlds,
                ?datacenters,
                "world metadata refresh failed; using persisted worlds"
            );
            None
        }
        Err(_) => {
            warn!("world metadata refresh timed out; using persisted worlds");
            None
        }
    }
}

/// Load `WorldCache` from Postgres for a stateless `web`-only replica without
/// calling Universalis on startup. If a cold deploy races `ultros-market`
/// priming worlds, retry briefly before failing.
async fn load_persisted_world_cache(
    db: &UltrosDb,
    token: &CancellationToken,
) -> Result<Arc<WorldCache>> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let cache = Arc::new(WorldCache::new(db).await);
        if cache.get_all_worlds().next().is_some() {
            return Ok(cache);
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!(
                "No worlds available in Postgres after waiting 30s; ensure ultros-market has primed world metadata"
            );
        }
        warn!("No worlds in Postgres yet; waiting for ultros-market to prime world metadata");
        tokio::select! {
            _ = token.cancelled() => anyhow::bail!("shutdown requested while waiting for world metadata"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }
}

async fn init_db(db: &UltrosDb, world_data: Option<(WorldsView, DataCentersView)>) -> Result<()> {
    info!("db starting");

    db.insert_default_retainer_cities().await.unwrap();
    info!("DB connected & ffxiv world data primed");
    {
        if let Some((worlds, datacenters)) = world_data {
            db.update_datacenters(&datacenters, &worlds).await?;
        }
    }
    Ok(())
}

/// Name of the env var that turns the Universalis websocket ingest off.
const DISABLE_WEBSOCKET_ENV: &str = "ULTROS_DISABLE_UNIVERSALIS_WEBSOCKET";

/// Whether this process should skip subscribing to the Universalis websocket.
///
/// QA/staging deploys generally point at a database shared with other testers,
/// where nobody is exercising live market data. The websocket fans every
/// inbound event into a bounded write worker (see [`run_socket_listener`]),
/// so turning it off drops the write churn several
/// replicas otherwise pile onto that one database.
///
/// This is not a fix for connection-pool exhaustion, and must not be sold as
/// one: the pool is sized by `POSTGRES_MAX_CONNECTIONS` in `ultros-db`, and a
/// replica with the ingest off still opens connections up to that ceiling
/// serving ordinary page traffic. Size the pool for the number of replicas
/// sharing the database; this flag only makes them quieter.
///
/// Production leaves this unset and ingests as before.
fn universalis_websocket_disabled() -> bool {
    env_flag_enabled(
        DISABLE_WEBSOCKET_ENV,
        std::env::var(DISABLE_WEBSOCKET_ENV).ok().as_deref(),
    )
}

/// Resolve the environment name Sentry will actually stamp on every event.
///
/// This must mirror `sentry::init`'s own defaulting, because that is what
/// decides the `environment` tag we see in Glitchtip. `apply_defaults`
/// (sentry-0.49 `defaults.rs:88`) fills an unset `ClientOptions::environment`
/// from `SENTRY_ENVIRONMENT`, and failing that from the build profile:
/// `"development"` for a debug build, `"production"` for a release build.
///
/// So an unset `GLITCHTIP_ENVIRONMENT` does **not** mean "unknown". A local
/// `cargo run` with the DSN in `.env` is already reporting as `development` —
/// it just never told us, which is exactly how the guard below was bypassed.
fn resolve_environment(
    glitchtip_environment: Option<&str>,
    sentry_environment: Option<&str>,
    debug_build: bool,
) -> String {
    glitchtip_environment
        .or(sentry_environment)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if debug_build {
                "development"
            } else {
                "production"
            }
            .to_owned()
        })
}

/// Whether Glitchtip/Sentry error reporting should be suppressed for this
/// process, given the *resolved* environment from [`resolve_environment`].
///
/// We deliberately *never* ship events from a `development` environment to the
/// shared production Glitchtip: a local dev box that has `GLITCHTIP_DSN` set
/// would otherwise pollute prod with cold-start noise (see the init site in
/// `main`). This is an allow-list-shaped check — only the exact `development`
/// value is suppressed, so `production` and any other value still report,
/// which fails safe if the environment is ever misconfigured on the real
/// deployment.
///
/// Takes `&str` rather than `Option<&str>` on purpose: resolving first is what
/// keeps this decision and Sentry's `environment` tag from disagreeing.
fn error_reporting_disabled(environment: &str) -> bool {
    environment == "development"
}

/// Format a panic's `#[track_caller]` source location as `file:line:column`.
///
/// Mirrors the wasm-side reporter in `ultros-client/src/lib.rs`, so a server
/// panic and a client panic read identically in Glitchtip.
fn panic_location_string(info: &std::panic::PanicHookInfo<'_>) -> Option<String> {
    info.location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
}

/// Attach the panicking source location to every Sentry panic event.
///
/// `sentry-panic` 0.49 builds its event purely from the panic *payload* and a
/// runtime backtrace — it never reads `PanicHookInfo::location()`
/// (`sentry_panic::PanicIntegration::event_from_panic_info`). Our release
/// binary ships without symbols, so every frame Glitchtip receives is an
/// `<unknown>` at a bare instruction address, and the addresses are ASLR'd,
/// so they differ between events for the *same* panic. The result is what the
/// server backlog actually looks like today: `culprit: <unknown>`, no tags,
/// and a single un-actionable issue per panic *message* — 34k events under
/// "called `Option::unwrap()` on a `None` value" (Glitchtip #6876) with no way
/// to tell which of the ~hundreds of `unwrap()`s in the tree produced them.
///
/// `location()` needs no symbols at all: `file:line:column` is baked in at
/// compile time by `#[track_caller]` and is already sitting on the
/// `PanicHookInfo` we are handed. Wrapping the hook that `sentry::init`
/// installed (rather than adding a second `PanicIntegration`, which the
/// upstream docs say is unsupported — extractors are ignored when the
/// integration is registered twice) records it on:
///
/// * tag `panic.location` — searchable/filterable in Glitchtip, and
/// * context `rust_panic.location` — the exact shape the wasm reporter uses.
///
/// It also fingerprints by location, so panics split into one issue per
/// panic *site* instead of per message. This is the same trick the client-side
/// reporter uses ("a stable per-location fingerprint, so it collapses to one
/// issue per panic site" — `ultros-app/src/error_filter.js`). Expect existing
/// server panic issues to go quiet and be replaced by per-site ones on deploy.
///
/// Must be called *after* `sentry::init`, since that is what installs the hook
/// being wrapped.
fn attach_panic_location_to_sentry() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let Some(location) = panic_location_string(info) else {
            previous(info);
            return;
        };
        sentry::with_scope(
            |scope| {
                scope.set_tag("panic.location", &location);
                scope.set_context(
                    "rust_panic",
                    sentry::protocol::Context::Other(
                        std::iter::once(("location".to_string(), location.clone().into()))
                            .collect(),
                    ),
                );
                scope.set_fingerprint(Some(["panic", location.as_str()].as_slice()));
            },
            || previous(info),
        );
    }));
}

/// Fast CLI healthcheck mode (`ultros --healthcheck [http://127.0.0.1:8080/healthz]`)
/// so minimal runtime images (`debian:bookworm-slim`, no `curl`) can probe
/// `/healthz` directly from Docker Compose `healthcheck:`.
async fn run_healthcheck(url: &str) -> Result<()> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(2))
        .timeout(std::time::Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let resp = client.get(url).send().await?;
    anyhow::ensure!(
        resp.status().is_success(),
        "healthcheck {url} returned {}",
        resp.status()
    );
    Ok(())
}

// Bolt: Switched to multi-threaded runtime for better performance on multi-core systems
#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next()
        && arg == "--healthcheck"
    {
        let default_port = std::env::var("PORT")
            .ok()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8080);
        let url = args
            .next()
            .unwrap_or_else(|| format!("http://127.0.0.1:{default_port}/healthz"));
        return run_healthcheck(&url).await;
    }

    // Load environment variables from `.env` file, if present
    dotenv().ok();

    // Install a process-level rustls CryptoProvider. Multiple transitive deps
    // (serenity/poise, reqwest 0.12/0.13, sqlx, tokio-rustls, sentry) unify on
    // rustls 0.23 with BOTH `aws-lc-rs` and `ring` features active, so
    // `ClientConfig::builder()` panics on first TLS connect ("Could not
    // automatically determine the process-level CryptoProvider"). Install
    // once at startup before any TLS handshake. Ignore the result because a
    // double-install only fails if some upstream beat us to it, which is fine.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // Glitchtip / Sentry error reporting. No-op when GLITCHTIP_DSN is unset, so
    // local dev runs without it. The guard must be held for the duration of
    // main() so the background transport can flush on shutdown.
    //
    // We also skip init entirely when GLITCHTIP_ENVIRONMENT=development, even if
    // GLITCHTIP_DSN is set. A local dev box that has the DSN configured (e.g.
    // copied from the prod .env) would otherwise flood the *shared production*
    // Glitchtip with cold-start noise: sqlx "Connection pool timed out" errors
    // surfaced through the sentry-tracing layer below, which showed up in prod
    // as GlitchTip #2214/#2215/#2216/#2217 (hundreds of events from `Bahamut`).
    // The comment above already documents the intent — "local dev runs without
    // it" — so enforce it by environment, not just by whether a DSN happens to
    // be present.
    //
    // GLITCHTIP_TRACES_SAMPLE_RATE controls performance/transaction sampling:
    // 0.0 disables (default — matches prior behavior), 1.0 sends every request.
    // Glitchtip 4.x and Sentry both accept transaction envelopes.
    //
    // Resolve the environment the same way Sentry would *before* gating on it:
    // gating on the raw `GLITCHTIP_ENVIRONMENT` alone let an unset value
    // through, and Sentry then stamped those very events `development` itself
    // (Glitchtip #6868/#6869 and the whole `ClickHouse … (unavailable)`
    // cluster — ~22k events from `Bahamut`, a debug build with the prod DSN).
    let environment = resolve_environment(
        std::env::var("GLITCHTIP_ENVIRONMENT").ok().as_deref(),
        std::env::var("SENTRY_ENVIRONMENT").ok().as_deref(),
        cfg!(debug_assertions),
    );
    let _sentry_guard = std::env::var("GLITCHTIP_DSN")
        .ok()
        .filter(|_| !error_reporting_disabled(&environment))
        .map(|dsn| {
            // Clamped rather than passed through: 0.48 took this as a plain
            // struct field and tolerated anything, but 0.49's setter *panics*
            // outside [0.0, 1.0]. Since this is operator-supplied, the natural
            // typo for a "sample rate" — `=50`, meaning 50% — would otherwise
            // take the server down at boot, before the DB is even reachable.
            // `is_finite` first because "NaN"/"inf" parse successfully as f32
            // and would panic just the same.
            let traces_sample_rate = std::env::var("GLITCHTIP_TRACES_SAMPLE_RATE")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|rate| rate.is_finite())
                .map(|rate| rate.clamp(0.0, 1.0))
                .unwrap_or(0.0);
            // sentry 0.49 made `ClientOptions` `#[non_exhaustive]` and dropped
            // `traces_sample_rate` as a public field in favor of a builder
            // setter, so we can no longer use struct-literal + `..Default`.
            // The remaining fields are still public and assignable directly.
            let mut options = sentry::ClientOptions::new().traces_sample_rate(traces_sample_rate);
            options.release = sentry::release_name!();
            options.environment = Some(environment.clone().into());
            options.attach_stacktrace = true;
            options.send_default_pii = false;
            sentry::init((dsn, options))
        });

    // Wrap the panic hook `sentry::init` just installed so panic events carry
    // their source location. Only meaningful when reporting is on, and the
    // wrap must happen after init — see `attach_panic_location_to_sentry`.
    if _sentry_guard.is_some() {
        attach_panic_location_to_sentry();
    }

    // Create the db before we proceed
    let filter: EnvFilter =
        EnvFilter::try_from_default_env().unwrap_or("warn,ultros=info,ultros-app=info".into());
    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_file(true)
                .with_line_number(true)
                .pretty(),
        )
        // sentry-tracing 0.49.5 deprecated the combined `layer()`; these three
        // layers reproduce its defaults exactly (the `logs` feature is off, so
        // there is no `LogLayer`): INFO-and-above spans become Sentry spans,
        // WARN/INFO events become breadcrumbs, and ERROR events become
        // GlitchTip issues. BreadcrumbLayer is installed before ErrorLayer as
        // the migration docs direct.
        .with(sentry_tracing::SpanLayer::new().with_filter(LevelFilter::INFO))
        .with(
            sentry_tracing::BreadcrumbLayer::new().with_filter(filter_fn(|metadata| {
                matches!(*metadata.level(), Level::WARN | Level::INFO)
            })),
        )
        .with(sentry_tracing::ErrorLayer::new().with_filter(LevelFilter::ERROR))
        .init();
    // Before anything opens a socket. Docker hands the container the daemon's
    // default RLIMIT_NOFILE soft limit of 1024, which a crawl burst exhausts —
    // `accept()` then returns EMFILE (GlitchTip #7188) and the renderer's
    // loopback fetches fail alongside it. See `fd_limit`.
    fd_limit::raise_open_file_limit();
    // Install the Prometheus recorder before any service spawns. `metrics::`
    // macros are no-ops against the default NoopRecorder, so anything emitted
    // before installation vanishes — and the analyzer records its
    // snapshot-age / snapshot-rejection samples during startup, well before
    // `start_web` (which only *serves* the handle on /metrics) ever runs.
    let prometheus_handle = web_metrics::setup_metrics_recorder();
    let roles = roles::Roles::from_env()?;
    let analytics_settings = analytics::Settings::from_env(roles)?;
    info!(
        ?analytics_settings,
        "analytics routing and delivery settings"
    );
    let remote_market_url = roles.validate(std::env::var(roles::MARKET_URL_ENV).ok().as_deref())?;
    let market_token = roles.validate_internal_token(roles::market_token_from_env().as_deref())?;
    // Validate role-specific env config upfront so misconfigured containers
    // fail fast before opening pools or sockets.
    let web_config = if roles.web {
        Some(envy::from_env::<WebConfig>()?)
    } else {
        None
    };
    let bot_config = if roles.bot {
        Some(envy::from_env::<BotConfig>()?)
    } else {
        None
    };

    info!(roles = ?roles.active_names(), "Ultros starting!");
    let token = CancellationToken::new();
    // Keep one persistent OS signal listener active from before standby lease
    // acquisition through startup and serving so a SIGTERM arriving during
    // initialization is never swallowed between listener swaps.
    let shutdown_requested = CancellationToken::new();
    {
        let signal_token = shutdown_requested.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            signal_token.cancel();
        });
    }

    // Fence stateful split workers (`ingest` / `bot` without `web`, or explicit
    // `ULTROS_EXCLUSIVE_WORKER_LEASE=true`) behind a single-owner Postgres
    // session advisory lease BEFORE binding listeners, connecting pools, or
    // opening Universalis / Discord sockets so overlapping replacements stay
    // cleanly in standby until the outgoing worker finishes draining.
    let require_worker_lease = ((roles.ingest || roles.bot) && !roles.web)
        || (roles.ingest && roles.market && analytics_settings.native_ingest)
        || env_flag_enabled(
            worker_lease::EXCLUSIVE_WORKER_LEASE_ENV,
            std::env::var(worker_lease::EXCLUSIVE_WORKER_LEASE_ENV)
                .ok()
                .as_deref(),
        );
    let worker_lease = if require_worker_lease {
        let database_url = std::env::var("DATABASE_URL").map_err(|_| {
            anyhow::anyhow!(
                "DATABASE_URL must be set to acquire exclusive worker lease for roles {:?}",
                roles.active_names()
            )
        })?;
        let acquired = worker_lease::WorkerLease::acquire(
            &database_url,
            shutdown_requested.clone(),
            token.clone(),
        )
        .await?;
        let Some(lease) = acquired else {
            info!("shutdown signal received while waiting for exclusive worker lease");
            return Ok(());
        };
        Some(lease)
    } else {
        None
    };

    #[cfg(feature = "profiling")]
    tokio::spawn(async move { start_profiling_server().await });

    info!("Connecting DB");
    let db = UltrosDb::connect().await?;
    let db = db.with_recipe_catalog(Arc::new(XivRecipeCatalog));
    let (senders, receivers) = create_event_busses();
    let list_sync = lists::ListSync::new(db.clone(), senders.clone());
    if roles.ingest || roles.market {
        analytics_settings.check_delivery(&db).await?;
    }
    let ch_client = ultros_clickhouse::ClickHouseClient::from_env();

    let universalis_client =
        (roles.ingest || roles.market).then(|| UniversalisClient::new(UNIVERSALIS_USER_AGENT));

    // ClickHouse writers & schedulers belong to `ingest` (and `listing_events`
    // / `floor_changes` also serve `market` for analyzer floor tracking and
    // manual market refreshes).
    let listing_snapshot_worker = (roles.ingest && analytics_settings.ch_rollups).then(|| {
        tokio::spawn(ultros_clickhouse::listing_snapshots::run(
            ch_client.clone(),
            token.clone(),
        ))
    });
    let sale_outbox = (roles.ingest && analytics_settings.ch_writers).then(|| {
        ultros_clickhouse::sale_outbox::SaleOutboxDrainer::spawn_recovering(
            ch_client.clone(),
            db.clone(),
            CancellationToken::new(),
        )
    });
    let listing_events_writer = (roles.ingest || roles.market).then(|| {
        if !analytics_settings.ch_writers { return ultros_clickhouse::writer::Writer::disabled(); }
        ultros_clickhouse::writer::Writer::<ultros_clickhouse::rows::ListingEventRow>::spawn_recovering(
            ch_client.clone(),
            CancellationToken::new(),
        )
    });
    let floor_writer = ((roles.ingest || roles.market) && analytics_settings.ch_writers).then(|| {
        ultros_clickhouse::writer::Writer::<ultros_clickhouse::rows::FloorChangeRow>::spawn_recovering(
            ch_client.clone(),
            CancellationToken::new(),
        )
    });
    let sale_receipts = roles.ingest.then(|| {
        if !analytics_settings.ch_writers { return ultros_clickhouse::writer::Writer::disabled(); }
        ultros_clickhouse::writer::Writer::<ultros_clickhouse::rows::SaleReceiptRow>::spawn_recovering(
            ch_client.clone(),
            CancellationToken::new(),
        )
    });

    let world_cache = if roles.ingest || roles.market {
        info!("Fetching datacenters/worlds from universalis");
        let startup_client = universalis_client
            .as_ref()
            .expect("universalis client initialized for ingest/market")
            .clone();
        // Populate worlds before constructing the immutable world cache. Otherwise a
        // first boot can run reconciliation against an empty cache indefinitely.
        let world_data = startup_world_data(
            startup_client.get_worlds(),
            startup_client.get_data_centers(),
        )
        .await;
        info!("Initializing database with worlds/datacenters");
        init_db(&db, world_data)
            .await
            .expect("Unable to populate worlds datacenters- is universalis down?");
        let world_cache = Arc::new(WorldCache::new(&db).await);
        anyhow::ensure!(
            world_cache.get_all_worlds().next().is_some(),
            "No worlds available after initialization; cannot start market reconciliation"
        );
        world_cache
    } else {
        info!("Loading persisted worlds/datacenters from Postgres (stateless web role)");
        load_persisted_world_cache(&db, &token).await?
    };
    let world_helper = Arc::new(WorldHelper::new(WorldData::from(world_cache.as_ref())));
    let analytics = if roles.ingest && roles.market {
        analytics::AnalyticsBackend::from_env(ch_client.clone(), &world_helper, analytics_settings)?
    } else {
        analytics::AnalyticsBackend::stateless_web(ch_client.clone())
    };
    let native_store_workers = if roles.ingest && roles.market {
        // Outside the supervised workers. It must neither stop them nor delay
        // a shutdown.
        tokio::spawn(native_health::run(
            db.clone(),
            analytics.store_dir(),
            token.clone(),
        ));
        analytics
            .spawn_native_workers(
                db.clone(),
                analytics_settings.sale_history_days,
                token.clone(),
            )
            .await?
    } else {
        None
    };

    let socket_token = token.child_token();
    let socket_worker = if roles.ingest {
        let websocket_disabled = universalis_websocket_disabled();
        #[cfg(feature = "test-auth")]
        let websocket_disabled = {
            let isolated = test_market_isolation::enabled();
            if isolated {
                warn!(
                    "test-auth market fixture isolation enabled: upstream market writers are disabled"
                );
            }
            websocket_disabled || isolated
        };
        let init = db.clone();
        let listings_sender = senders.listings.clone();
        let history_sender = senders.history.clone();
        let socket_listing_events = listing_events_writer
            .as_ref()
            .expect("listing_events writer initialized for ingest")
            .clone();
        let socket_sale_receipts = sale_receipts
            .as_ref()
            .expect("sale_receipts writer initialized for ingest")
            .clone();
        let listener_token = socket_token.clone();
        Some(tokio::spawn(async move {
            if websocket_disabled {
                // World/datacenter data above is still primed — the app needs it to
                // serve anything at all — we just never open the market feed.
                warn!("skipping Universalis websocket ingest: disabled by configuration");
                return;
            }
            info!("starting websocket");
            run_socket_listener(
                init,
                listings_sender,
                history_sender,
                socket_listing_events,
                socket_sale_receipts,
                listener_token,
            )
            .await;
        }))
    } else {
        None
    };

    let rollup_scheduler_handle = if roles.ingest && analytics_settings.ch_rollups {
        // A Postgres advisory lock elects one worker to refresh rollups.
        Some(spawn_rollup_scheduler(
            ch_client.clone(),
            db.clone(),
            analytics_settings.ch_listing_alive(),
            token.clone(),
            sale_outbox
                .as_ref()
                .expect("sale_outbox initialized for ingest")
                .clone(),
        ))
    } else {
        None
    };

    let (analyzer_service, analyzer_shutdown) = if roles.market {
        let (service, shutdown) = AnalyzerService::start_analyzer(
            db.clone(),
            receivers.clone(),
            world_cache.clone(),
            analytics.floor_sinks(&db, floor_writer.as_ref()),
            Arc::new(analytics.clone()),
            token.clone(),
        )
        .await;
        (Some(service), Some(shutdown))
    } else {
        (None, None)
    };

    let update_service = if roles.ingest {
        let service = Arc::new(UpdateService {
            db: db.clone(),
            world_cache: world_cache.clone(),
            universalis: universalis_client
                .as_ref()
                .expect("universalis client initialized for ingest")
                .clone(),
            listings: senders.listings.clone(),
            sales: senders.history.clone(),
            listing_events: listing_events_writer
                .as_ref()
                .expect("listing_events writer initialized for ingest")
                .clone(),
            full_sweep_cooldowns: Default::default(),
            uncovered_worlds: Default::default(),
            sweep_lock: Default::default(),
            shutdown: token.clone(),
        });
        UpdateService::start_service(service.clone(), token.clone());
        // Full-board coverage is independent of the 200-item recency window and
        // fresh sales markers. Resume first, then cover any startup gap.
        ultros_discord::spawn_market_reconciliation(service.clone(), token.clone());
        // Exports `ultros_world_ingest_staleness_seconds`. Every silent ingest
        // failure looks like a healthy process serving frozen numbers, so this gauge
        // is the only thing that makes one visible from outside.
        ingest_health::spawn_staleness_gauge(db.clone(), world_cache.clone(), token.clone());
        Some(service)
    } else {
        None
    };

    // Web Push (VAPID) bootstrap: env vars are optional — push is feature-gated
    // at runtime. Keys must be generated offline (see docs/push.md); rotating
    // them invalidates every active browser subscription, so we explicitly never
    // generate them at startup.
    match (
        std::env::var("VAPID_PUBLIC_KEY")
            .ok()
            .filter(|s| !s.is_empty()),
        std::env::var("VAPID_PRIVATE_KEY")
            .ok()
            .filter(|s| !s.is_empty()),
        std::env::var("VAPID_CONTACT_EMAIL")
            .ok()
            .filter(|s| !s.is_empty()),
    ) {
        (Some(public_key_b64url), Some(private_key_pem), Some(contact_email)) => {
            crate::alerts::delivery::set_web_push_config(crate::alerts::delivery::WebPushConfig {
                public_key_b64url,
                private_key_pem,
                contact_email,
            });
            info!("Web Push enabled");
        }
        _ => {
            warn!(
                "Web Push disabled (set VAPID_PUBLIC_KEY, VAPID_PRIVATE_KEY, VAPID_CONTACT_EMAIL to enable)"
            );
        }
    }

    let user_cache = AuthUserCache::new();
    // Subscribe to Postgres LISTEN/NOTIFY wake-up channels BEFORE AlertManager
    // or WebState perform initial reads, so changes committed during startup
    // cannot slip into a gap between initial state and live notifications.
    let wakeup_bridge_handle = if (roles.web || roles.bot)
        && let Ok(database_url) = std::env::var("DATABASE_URL")
    {
        let bridge = wakeup_bridge::PgWakeupBridge::connect(
            database_url,
            db.clone(),
            user_cache.clone(),
            senders.clone(),
            token.clone(),
        )
        .await;
        Some(bridge.spawn())
    } else {
        None
    };

    let (alert_manager_handle, discord_handle) = if roles.bot {
        // Discord group membership. Gateway events keep it fresh minute to minute;
        // this is the periodic pass that repairs whatever the gateway missed while
        // the process was down or a shard was reconnecting.
        group_sync::spawn_reconcile_scheduler(db.clone(), token.clone());
        crate::alerts::outbox::start(db.clone(), senders.notifications.clone(), token.clone());
        let alert_handle = tokio::spawn(crate::alerts::alert_manager::AlertManager::start_manager(
            db.clone(),
            (
                receivers.retainers.resubscribe(),
                receivers.listings.resubscribe(),
            ),
            (
                receivers.alerts.resubscribe(),
                receivers.retainer_undercut.resubscribe(),
            ),
            (
                receivers.lists.resubscribe(),
                receivers.history.resubscribe(),
            ),
            crate::alerts::alert_manager::AlertManagerServices {
                token: token.clone(),
                world_cache: world_cache.clone(),
                world_helper: world_helper.clone(),
                notifications: senders.notifications.clone(),
                analytics: Arc::new(analytics.clone()),
                wakeup_resync: receivers.wakeup_resync.resubscribe(),
            },
        ));
        let BotConfig { discord_token } = bot_config.expect("bot config validated");
        let analytics_for_discord = analytics.clone();
        let discord = tokio::spawn(start_discord(
            DiscordServices {
                db: db.clone(),
                list_sync: list_sync.clone(),
                event_senders: senders.clone(),
                analyzer_service: analyzer_service
                    .as_ref()
                    .expect("analyzer initialized for bot")
                    .clone(),
                world_cache: world_cache.clone(),
                world_helper: world_helper.clone(),
                update_service: update_service
                    .as_ref()
                    .expect("update_service initialized for bot")
                    .clone(),
                price_history_renderer: Arc::new(move |cache, worlds, item, world| {
                    let analytics = analytics_for_discord.clone();
                    Box::pin(async move {
                        web::item_card::generate_price_history_chart(
                            &analytics, cache, worlds, item, world,
                        )
                        .await
                        .map_err(|error| Box::new(error) as ultros_discord::Error)
                    })
                }),
            },
            discord_token,
            token.clone(),
        ));
        (Some(alert_handle), Some(discord))
    } else {
        (None, None)
    };

    let bot_admin_client: Arc<dyn bot_admin_client::BotAdminClient> = if roles.bot {
        Arc::new(bot_admin_client::InProcessBotAdminClient::new(
            db.clone(),
            token.clone(),
        ))
    } else if let Some(market_url) = remote_market_url.clone() {
        info!(%market_url, "configuring HTTP/2 BotAdminClient");
        Arc::new(bot_admin_client::HttpBotAdminClient::new(
            market_url,
            market_token.as_deref(),
        )?)
    } else {
        Arc::new(bot_admin_client::InProcessBotAdminClient::new(
            db.clone(),
            token.clone(),
        ))
    };

    let price_series_cache = crate::web::price_series_cache::chart_cache();
    let (market_client, market_event_relay): (
        Option<Arc<dyn market_client::MarketClient>>,
        Option<tokio::task::JoinHandle<()>>,
    ) = if roles.market {
        (
            Some(Arc::new(market_client::InProcessMarketClient::new(
                market_client::MarketServices {
                    db: db.clone(),
                    analyzer_service: analyzer_service.expect("analyzer initialized for market"),
                    world_cache: world_cache.clone(),
                    world_helper: world_helper.clone(),
                    analytics: analytics.clone(),
                    universalis: universalis_client
                        .expect("universalis client initialized for market"),
                    listing_events: listing_events_writer
                        .as_ref()
                        .expect("listing_events writer initialized for market")
                        .clone(),
                    event_senders: senders.clone(),
                    price_series_cache: price_series_cache.clone(),
                    home_feed_cache: crate::web::home_feed_cache::new_home_feed_cache(),
                    sale_stats_cache: Default::default(),
                    listing_stats_cache: Default::default(),
                    cheapest_cache: crate::web::api::new_cheapest_cache(),
                    refresh_jobs: Default::default(),
                },
            ))),
            None,
        )
    } else if let Some(market_url) = remote_market_url {
        info!(%market_url, "configuring HTTP/2 MarketClient and live market event relay");
        let http_client =
            market_client::HttpMarketClient::new(market_url, market_token.as_deref())?;
        let relay = http_client.spawn_event_relay(senders.clone(), token.clone());
        (Some(Arc::new(http_client)), Some(relay))
    } else {
        (None, None)
    };

    let mut http_task = if roles.web {
        let WebConfig {
            hostname,
            discord_client_id,
            discord_client_secret,
            key,
        } = web_config.expect("web config validated");
        let character_claim = CharacterClaimService {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap(),
            db: db.clone(),
            world_cache: world_cache.clone(),
        };
        let search_service = SearchService::new()?;
        let conf = get_configuration(Some("Cargo.toml")).unwrap();
        let mut leptos_options = conf.leptos_options;
        let git_hash = env!("GIT_HASH");
        leptos_options.site_pkg_dir = Arc::from(["pkg/", git_hash].concat());
        let web_state = WebState {
            db,
            key: Key::from(key.as_bytes()),
            character_claim,
            oauth_config: DiscordAuthConfig::new(
                discord_client_id,
                discord_client_secret,
                format!("{}/redirect", hostname.trim_end_matches('/')),
                HashSet::from_iter([OAuthScope::Identify, OAuthScope::Guilds]),
            ),
            user_cache,
            event_receivers: receivers,
            event_senders: senders,
            world_cache,
            world_helper,
            market_client: market_client.expect("market_client initialized for web"),
            bot_admin: bot_admin_client,
            roles,
            leptos_options,
            search_service,
            token: token.clone(),
            list_sync,
        };
        tokio::spawn(web::start_web(web_state, prometheus_handle))
    } else if roles.runs_market_only_http() {
        tokio::spawn(market_server::start_market_server(
            market_client.expect("market_client initialized for market"),
            bot_admin_client,
            receivers,
            roles,
            market_token,
            prometheus_handle,
            token.clone(),
        ))
    } else {
        tokio::spawn(web_metrics::start_metrics_server(
            prometheus_handle,
            token.clone(),
        ))
    };

    let http_finished = tokio::select! {
        _ = shutdown_requested.cancelled() => {
            info!("shutdown signal received");
            false
        }
        _ = token.cancelled() => {
            info!("internal shutdown triggered (e.g. worker lease lost)");
            false
        }
        result = &mut http_task => {
            if let Err(e) = result {
                error!("HTTP server task failed: {e:?}");
            }
            true
        }
    };
    socket_token.cancel();
    let stages = ShutdownStages::default();
    let shutdown = async {
        // Accepted websocket writes must finish while the analyzer and mirror
        // consumers are still running, including receipt-only analytics that
        // cannot be reconstructed from Postgres after restart.
        if let Some(worker) = socket_worker
            && let Err(error) = stages.run("websocket_ingest", worker).await
        {
            error!(?error, "Websocket ingest shutdown failed");
        }
        token.cancel();
        let drain_analytics = async {
            if let Some(shutdown) = analyzer_shutdown
                && let Err(e) = stages.run("analyzer", shutdown).await
            {
                error!("Analyzer shutdown failed: {e:?}");
            }
            // Independent tables, independent tasks. Draining them in sequence
            // spent two drain budgets back to back against the one 30 second
            // budget below (GlitchTip #7310).
            let drain_receipts = async {
                if let Some(writer) = sale_receipts {
                    stages
                        .run("clickhouse_sale_receipts", writer.shutdown())
                        .await;
                }
            };
            let drain_floor = async {
                if let Some(writer) = floor_writer {
                    stages.run("clickhouse_floor", writer.shutdown()).await;
                }
            };
            tokio::join!(drain_receipts, drain_floor);
        };
        let drain_http = async {
            if !http_finished && let Err(e) = stages.run("web", http_task).await {
                error!("HTTP server shutdown failed: {e:?}");
            }
        };
        let drain_bot_and_schedulers = async {
            let drain_discord = async {
                if let Some(handle) = discord_handle
                    && let Err(error) = stages.run("discord", handle).await
                {
                    error!(?error, "Discord shutdown failed");
                }
            };
            let drain_alerts = async {
                if let Some(handle) = alert_manager_handle
                    && let Err(error) = stages.run("alert_manager", handle).await
                {
                    error!(?error, "Alert manager shutdown failed");
                }
            };
            let drain_rollups = async {
                if let Some(handle) = rollup_scheduler_handle
                    && let Err(error) = stages.run("rollup_scheduler", handle).await
                {
                    error!(?error, "Rollup scheduler shutdown failed");
                }
            };
            tokio::join!(drain_discord, drain_alerts, drain_rollups);
        };
        let drain_snapshots = async {
            if let Some(worker) = listing_snapshot_worker
                && let Err(error) = stages.run("listing_snapshots", worker).await
            {
                error!(?error, "Listing snapshot worker shutdown failed");
            }
            if let Some(handle) = wakeup_bridge_handle
                && let Err(error) = stages.run("pg_wakeup_bridge", handle).await
            {
                error!(?error, "Postgres wakeup bridge shutdown failed");
            }
            if let Some(relay) = market_event_relay
                && let Err(error) = stages.run("market_event_relay", relay).await
            {
                error!(?error, "Market event relay shutdown failed");
            }
        };
        tokio::join!(
            drain_analytics,
            drain_http,
            drain_bot_and_schedulers,
            drain_snapshots
        );
        // Every listing_events and sale producer (socket task, update service,
        // web) has been cancelled or drained by now. Run the durable
        // sale_outbox shutdown concurrently with listing_events (and under its
        // own 8s ceiling) so Postgres latency can never starve the non-durable
        // listing_events flush.
        let drain_listing_events = async {
            if let Some(writer) = listing_events_writer {
                stages
                    .run("clickhouse_listing_events", writer.shutdown())
                    .await;
            }
        };
        let drain_sale_outbox = async {
            if let Some(outbox) = sale_outbox {
                stages
                    .run("clickhouse_sale_outbox", outbox.shutdown())
                    .await;
            }
        };
        let drain_native_store = async {
            if let Some(handle) = native_store_workers
                && let Err(error) = stages.run("ultros_store_workers", handle).await
            {
                error!(?error, "ultros-store workers shutdown failed");
            }
        };
        tokio::join!(drain_listing_events, drain_sale_outbox, drain_native_store);
    };
    let shutdown_clean = tokio::time::timeout(std::time::Duration::from_secs(30), shutdown)
        .await
        .is_ok();
    if !shutdown_clean {
        token.cancel();
        // `pending` names the stalled stages so the report says where to look;
        // the message stays fixed so GlitchTip keeps grouping it under #7310.
        let pending = stages.pending();
        error!(
            ?pending,
            "Graceful shutdown exceeded 30 seconds; unfinished work may require recovery"
        );
    }
    // Release the exclusive worker lease only when every stateful task has
    // exited cleanly. If graceful shutdown timed out with tasks still active,
    // returning through Tokio runtime teardown would drop the heartbeat task
    // and close the lease socket while stalled tasks could still run; flush
    // telemetry and terminate the process directly so the OS closes the lease
    // session atomically at process exit.
    if let Some(lease) = worker_lease {
        if shutdown_clean {
            lease.release().await;
        } else {
            warn!(
                "terminating process directly after shutdown timeout so the exclusive worker lease cannot release while stalled tasks are still running"
            );
            drop(_sentry_guard);
            std::mem::forget(lease);
            std::process::exit(1);
        }
    }
    info!("Exiting");
    Ok(())
}

/// Records which shutdown stages are still running, so a shutdown that blows
/// its budget can say which part stalled instead of only that something did.
#[derive(Default)]
struct ShutdownStages(std::sync::Mutex<Vec<&'static str>>);

impl ShutdownStages {
    async fn run<F: std::future::Future>(&self, name: &'static str, stage: F) -> F::Output {
        self.0.lock().unwrap().push(name);
        let output = stage.await;
        self.0.lock().unwrap().retain(|running| *running != name);
        output
    }

    fn pending(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().clone()
    }
}

/// Docker and service managers use SIGTERM rather than the interactive Ctrl-C
/// signal. Both must run the same snapshot/flush shutdown path.
async fn shutdown_signal() {
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("Unable to install SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        result = tokio::signal::ctrl_c() => {
            if let Err(e) = result {
                error!("Unable to listen for Ctrl-C: {e:?}");
            }
        }
        _ = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test(start_paused = true)]
    async fn shutdown_timeout_names_the_stalled_stages() {
        let stages = super::ShutdownStages::default();
        let shutdown = async {
            tokio::join!(
                stages.run("clickhouse_sales", async {}),
                stages.run("web", std::future::pending::<()>()),
                stages.run(
                    "analyzer",
                    tokio::time::sleep(std::time::Duration::from_secs(5))
                ),
            );
        };
        let timed_out = tokio::time::timeout(std::time::Duration::from_secs(30), shutdown)
            .await
            .is_err();
        assert!(timed_out);
        assert_eq!(stages.pending(), vec!["web"]);
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_world_refresh_releases_startup_to_use_persisted_data() {
        let started = tokio::time::Instant::now();
        let data = super::startup_world_data(std::future::pending(), async {
            Ok(universalis::DataCentersView(vec![]))
        })
        .await;
        assert!(
            data.is_none(),
            "a partial refresh must not replace persisted data"
        );
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(15));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_datacenter_refresh_also_has_a_startup_deadline() {
        let started = tokio::time::Instant::now();
        let data = super::startup_world_data(
            async { Ok(universalis::WorldsView(vec![])) },
            std::future::pending(),
        )
        .await;
        assert!(data.is_none());
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(15));
    }

    #[tokio::test(start_paused = true)]
    async fn successful_world_refresh_is_available_before_the_deadline() {
        let started = tokio::time::Instant::now();
        let data =
            super::startup_world_data(async { Ok(universalis::WorldsView(vec![])) }, async {
                Ok(universalis::DataCentersView(vec![]))
            })
            .await;
        assert!(data.is_some());
        assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    }

    #[tokio::test]
    async fn startup_defers_only_worlds_missing_a_datacenter() {
        use universalis::{
            DataCenterName, DataCenterView, DataCentersView, RegionName, WorldId, WorldName,
            WorldView, WorldsView,
        };
        let worlds = WorldsView(vec![
            WorldView {
                id: WorldId(3000),
                name: WorldName("Cloudtest01".into()),
            },
            WorldView {
                id: WorldId(90),
                name: WorldName("Aegis".into()),
            },
        ]);
        let datacenters = DataCentersView(vec![DataCenterView {
            name: DataCenterName("Elemental".into()),
            region: RegionName("Japan".into()),
            worlds: vec![WorldId(90)],
        }]);
        let (worlds, datacenters) =
            super::startup_world_data(async { Ok(worlds) }, async { Ok(datacenters) })
                .await
                .unwrap();
        assert_eq!(worlds.0.len(), 1);
        assert_eq!(worlds.0[0].id, WorldId(90));
        assert_eq!(datacenters.0[0].worlds, vec![WorldId(90)]);
    }

    #[tokio::test]
    async fn failed_world_refresh_preserves_persisted_data() {
        let data = super::startup_world_data(async { Err(universalis::Error::NoItems) }, async {
            Ok(universalis::DataCentersView(vec![]))
        })
        .await;
        assert!(data.is_none());
    }

    #[test]
    fn automatic_reconciliation_disable_flag_matches_websocket_safety() {
        let name = "ULTROS_DISABLE_AUTOMATIC_RECONCILIATION";
        for value in ["true", " TRUE ", "1", "yes", "on", "please"] {
            assert!(super::env_flag_enabled(name, Some(value)), "{value:?}");
        }
        for value in [
            None,
            Some(""),
            Some(" "),
            Some("false"),
            Some("0"),
            Some("off"),
        ] {
            assert!(!super::env_flag_enabled(name, value), "{value:?}");
        }
    }

    use super::{
        DISABLE_WEBSOCKET_ENV, env_flag_enabled, error_reporting_disabled, resolve_environment,
    };

    #[test]
    fn an_unset_or_empty_flag_leaves_the_ingest_on() {
        // Production sets nothing, and must be unaffected by this knob.
        assert!(!env_flag_enabled(DISABLE_WEBSOCKET_ENV, None));
        assert!(!env_flag_enabled(DISABLE_WEBSOCKET_ENV, Some("")));
        assert!(!env_flag_enabled(DISABLE_WEBSOCKET_ENV, Some("   ")));
    }

    #[test]
    fn truthy_spellings_disable_the_ingest() {
        for value in ["1", "true", "TRUE", "True", "yes", "on", " true "] {
            assert!(
                env_flag_enabled(DISABLE_WEBSOCKET_ENV, Some(value)),
                "{value:?} should read as enabled"
            );
        }
    }

    #[test]
    fn falsy_spellings_leave_the_ingest_on() {
        for value in ["0", "false", "FALSE", "no", "off"] {
            assert!(
                !env_flag_enabled(DISABLE_WEBSOCKET_ENV, Some(value)),
                "{value:?} should read as disabled"
            );
        }
    }

    #[test]
    fn an_unrecognised_value_still_disables_the_ingest() {
        // Setting the variable at all is an explicit act; failing open would
        // let a typo'd QA deploy keep writing to the shared database.
        assert!(env_flag_enabled(DISABLE_WEBSOCKET_ENV, Some("please")));
    }

    #[test]
    fn development_environment_suppresses_reporting() {
        // A dev box (GLITCHTIP_ENVIRONMENT=development) must never reach the
        // shared production Glitchtip, even with GLITCHTIP_DSN set. Regression
        // guard for the #2214-#2217 cold-start pool-timeout flood.
        assert!(error_reporting_disabled("development"));
    }

    #[test]
    fn production_and_other_environments_still_report() {
        // Fail safe: anything that isn't exactly "development" reports, so a
        // misconfigured environment on the real deploy never silently drops
        // production errors.
        assert!(!error_reporting_disabled("production"));
        assert!(!error_reporting_disabled("staging"));
    }

    #[test]
    fn an_explicit_glitchtip_environment_always_wins() {
        assert_eq!(
            resolve_environment(Some("production"), Some("staging"), true),
            "production"
        );
        assert_eq!(
            resolve_environment(Some("development"), None, false),
            "development"
        );
    }

    #[test]
    fn sentry_environment_is_the_next_fallback() {
        // `sentry::init` honors SENTRY_ENVIRONMENT when its option is unset, so
        // we have to read it too or we would gate on a different value than the
        // one that ends up tagged on the event.
        assert_eq!(resolve_environment(None, Some("staging"), true), "staging");
    }

    #[test]
    fn an_unset_environment_on_a_debug_build_is_development() {
        // THE BUG: `GLITCHTIP_ENVIRONMENT` unset used to read as "not
        // development" and report, but sentry-0.49's `apply_defaults`
        // (`defaults.rs:88`) stamps a debug build `development` regardless.
        // A local `cargo run` with the prod DSN in `.env` therefore flooded
        // production Glitchtip with `Bahamut` events that were *labelled*
        // development — ~22k of them across #6868/#6869 and the ClickHouse
        // "(unavailable)" cluster.
        assert_eq!(resolve_environment(None, None, true), "development");
        assert!(error_reporting_disabled(&resolve_environment(
            None, None, true
        )));
    }

    #[test]
    fn an_unset_environment_on_a_release_build_still_reports() {
        // The prod container is a release build. Suppressing an unset
        // environment outright would have silenced real production errors, so
        // the profile — not merely the presence of the variable — is what
        // decides.
        assert_eq!(resolve_environment(None, None, false), "production");
        assert!(!error_reporting_disabled(&resolve_environment(
            None, None, false
        )));
    }

    /// `panic_location_string` is what makes a server panic attributable at
    /// all: the release binary is unsymbolicated, so `file:line:column` from
    /// `#[track_caller]` is the only source information Glitchtip ever gets.
    /// The panic hook is a `Box<dyn Fn>` we cannot call directly from a test,
    /// so exercise the formatter through a real panic.
    #[test]
    fn panic_location_is_file_line_column() {
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Option<String>>> = Arc::default();
        let sink = captured.clone();
        let test_thread = std::thread::current().id();

        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // The hook is process-wide; parallel tests may also catch panics.
            if std::thread::current().id() == test_thread {
                *sink.lock().unwrap() = super::panic_location_string(info);
            }
        }));
        let _ = std::panic::catch_unwind(|| panic!("boom"));
        std::panic::set_hook(previous);

        let location = captured
            .lock()
            .unwrap()
            .clone()
            .expect("panics carry a location");
        // `main.rs:<line>:<col>` — the shape the wasm reporter already sends as
        // `contexts.rust_panic.location`.
        let (file, line_col) = location
            .rsplit_once(':')
            .and_then(|(rest, col)| {
                rest.rsplit_once(':')
                    .map(|(file, line)| (file, (line, col)))
            })
            .expect("location is file:line:column");
        assert!(file.ends_with("main.rs"), "unexpected file in {location}");
        assert!(
            line_col.0.parse::<u32>().is_ok(),
            "unexpected line in {location}"
        );
        assert!(
            line_col.1.parse::<u32>().is_ok(),
            "unexpected column in {location}"
        );
    }
}
