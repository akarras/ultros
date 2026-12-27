//! Unified analytics backend routing queries across `ClickHouse`, pure-Rust
//! `ultros-store` (`Native`), or dual-read `Shadow` parity mode.
//!
//! Configured via environment variables:
//! - `ULTROS_ANALYTICS_BACKEND`: `clickhouse` (default), `native`, or `shadow`.
//! - `ULTROS_STORE_DIR`: root directory for `ultros-store` WAL, Parquet daily &
//!   yearly archives, and `mmap` serving tables. Required for native delivery.

mod bridge;
mod config;
#[cfg(all(test, feature = "native-rehearsal"))]
mod rehearsal;
use config::Readers;
pub(crate) use config::Settings;
mod observations;
mod shadow;
mod windows;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures::TryStreamExt;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use ultros_api_types::{
    HqFilter,
    floor_history::{FloorHistory, FloorHistoryBatch, FloorHistoryRequest},
    listing_stats::ListingWindowStats,
    price_series::SeriesGroup,
    undercut_pressure::UndercutPressure,
    world_helper::WorldHelper,
};
use ultros_clickhouse::{
    ClickHouseClient, ClickHouseError,
    floor_history::{FloorAnchors, WindowChange},
    queries::{
        ActiveListingCount, BulkConfidenceRow, BulkListingAliveRow, BulkSaleStatsRow,
        CategoryHeatRow, DeepScan, FlipQuality, LISTING_ALIVE_MAX_STALENESS_SECS, MarketPulse,
        MoverDirection, MoverRow, MoverScope, PriceDensityRow, PriceSeriesRow, RawSaleRow,
        SparklineRow,
    },
    undercut_pressure::PressureParams,
};
use ultros_db::UltrosDb;
use ultros_store::{
    ListingObservation, SaleFiles, StoreConfig, UltrosStore,
    live_rings::{MoverDirection as NativeMoverDirection, MoverScope as NativeMoverScope},
    records::PackedItemKey,
};

#[cfg(test)]
use ultros_store::records::{CompactDigest8, ListingAliveRecord, SaleRecord};

/// Virtual scope ID offsets used when pre-materializing Datacenter and Region
/// slices inside `ultros-store` `sale_stats` tables. The high bit distinguishes
/// exact scopes from old digest-based slices until the first refresh.
pub(crate) const SCOPE_DC_OFFSET: u16 = 0x8000 | 10_000;
pub(crate) const SCOPE_REGION_OFFSET: u16 = 0x8000 | 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnalyticsMode {
    ClickHouse,
    Native,
    Shadow,
}

impl AnalyticsMode {
    fn from_env_value(value: Option<&str>) -> anyhow::Result<Self> {
        Ok(
            match value
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "native" | "store" | "ultros-store" => Self::Native,
                "shadow" | "dual" => Self::Shadow,
                "" | "clickhouse" | "ch" => Self::ClickHouse,
                other => anyhow::bail!("unknown analytics backend {other}"),
            },
        )
    }
}

// ClickHouse round(Float64) uses round-to-nearest, ties to even.
fn rounded_price(total: u64, units: u64) -> i32 {
    (total as f64 / units.max(1) as f64).round_ties_even() as i32
}

type ScopeIndex = HashMap<Vec<u16>, u16>;
type MaterializedScopes = Vec<(u16, Vec<u16>)>;

#[derive(Clone)]
pub(crate) struct AnalyticsBackend {
    #[cfg(all(test, feature = "native-rehearsal"))]
    as_of: Option<i64>,
    readers: Readers,
    shadow: shadow::Sampler,
    native_windows: Arc<ultros_clickhouse::listing_snapshots::Queue>,
    ch: ClickHouseClient,
    store: Option<Arc<UltrosStore>>,
    item_categories: Arc<HashMap<i32, u8>>,
    vendor_prices: Arc<HashMap<i32, u32>>,
    /// Maps sorted constituent `world_id` lists (for Datacenters and Regions)
    /// to pre-materialized virtual scope IDs inside `sale_stats`.
    scope_index: Arc<ScopeIndex>,
    materialized_scopes: Arc<MaterializedScopes>,
}

/// Limit full chart and history scans independently of Tokio's blocking
/// pool. An HTTP timeout does not interrupt synchronous Parquet decoding.
/// Keep the permit in the closure until its buffers are actually released.
async fn disk_read<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ClickHouseError> + Send + 'static,
) -> Result<T, ClickHouseError> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    admitted_read(&SLOTS, f).await
}

async fn admitted_read<T: Send + 'static>(
    slots: &'static tokio::sync::Semaphore,
    f: impl FnOnce() -> Result<T, ClickHouseError> + Send + 'static,
) -> Result<T, ClickHouseError> {
    let started = Instant::now();
    let permit = slots.acquire().await.map_err(observations::unavailable)?;
    metrics::histogram!("ultros_native_read_queue_seconds").record(started.elapsed().as_secs_f64());
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .map_err(observations::unavailable)?
}

impl AnalyticsBackend {
    fn now(&self) -> i64 {
        #[cfg(all(test, feature = "native-rehearsal"))]
        if let Some(at) = self.as_of {
            return at;
        }
        Utc::now().timestamp()
    }

    /// Construct from environment (`ULTROS_ANALYTICS_BACKEND`, `ULTROS_STORE_DIR`).
    pub(crate) fn from_env(
        ch: ClickHouseClient,
        world_helper: &WorldHelper,
        settings: Settings,
    ) -> anyhow::Result<Self> {
        let store_dir_var = std::env::var("ULTROS_STORE_DIR").ok();
        let store = match settings.native_ingest {
            false => None,
            true => {
                // PostgreSQL binds itself to the first store it sees. A default
                // inside a container would be gone after the next deploy.
                let dir = store_dir_var
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "native delivery needs ULTROS_STORE_DIR on a persistent volume"
                        )
                    })?;
                let opened = UltrosStore::open(StoreConfig::new(&dir))?;
                info!(
                    readers = ?settings.readers,
                    store_dir = %dir.display(),
                    "ultros-store initialized"
                );
                Some(opened)
            }
        };
        let (scope_index, materialized_scopes) = build_scope_maps(world_helper);
        let (item_categories, vendor_prices) = if store.is_some() {
            build_xiv_lookup_maps()
        } else {
            (HashMap::new(), HashMap::new())
        };
        Ok(Self {
            #[cfg(all(test, feature = "native-rehearsal"))]
            as_of: None,
            readers: settings.readers,
            shadow: shadow::Sampler::new(settings.shadow_per_mille),
            native_windows: Arc::default(),
            ch,
            store,
            item_categories: Arc::new(item_categories),
            vendor_prices: Arc::new(vendor_prices),
            scope_index: Arc::new(scope_index),
            materialized_scopes: Arc::new(materialized_scopes),
        })
    }

    /// Construct a lightweight ClickHouse-only handle for stateless `web` roles
    /// (which route all analytics queries over `HttpMarketClient` and never open
    /// local `ultros-store` files).
    pub(crate) fn stateless_web(ch: ClickHouseClient) -> Self {
        Self {
            #[cfg(all(test, feature = "native-rehearsal"))]
            as_of: None,
            readers: Readers::all(AnalyticsMode::ClickHouse),
            shadow: shadow::Sampler::new(0),
            native_windows: Arc::default(),
            ch,
            store: None,
            item_categories: Arc::new(HashMap::new()),
            vendor_prices: Arc::new(HashMap::new()),
            scope_index: Arc::new(HashMap::new()),
            materialized_scopes: Arc::new(Vec::new()),
        }
    }

    /// Construct a ClickHouse-only backend (convenient for existing unit tests).
    #[cfg(test)]
    pub(crate) fn clickhouse_only(ch: ClickHouseClient) -> Self {
        Self::stateless_web(ch)
    }

    fn require_sales(&self, from: i64) -> Result<Arc<UltrosStore>, ClickHouseError> {
        let store = self.require_store()?;
        if !store.sales_ready(from, self.now()) {
            return Err(observations::unavailable(
                "sales history is not reconciled or delivery is stale",
            ));
        }
        Ok(store)
    }

    fn require_window(&self, days: u16) -> Result<Arc<UltrosStore>, ClickHouseError> {
        let now = self.now();
        let ttl = ultros_clickhouse::listing_snapshots::cadence(days)
            .ok_or_else(|| observations::unavailable("invalid sale window"))?
            as i64;
        let store = self.require_store()?;
        let ready = store
            .window_as_of(days)
            .map_err(Self::map_store_err)?
            .is_some_and(|at| {
                (now - 3 * ttl..=now + 5).contains(&at)
                    && store.sales_ready(at - i64::from(days) * 86_400, now)
            });
        if !ready {
            return Err(observations::unavailable(
                "native sale rollup is incomplete or stale",
            ));
        }
        Ok(store)
    }

    /// Where this process keeps the native store, if it has one.
    pub(crate) fn store_dir(&self) -> Option<PathBuf> {
        Some(self.store.as_ref()?.root_dir().to_owned())
    }

    fn require_store(&self) -> Result<Arc<UltrosStore>, ClickHouseError> {
        self.store
            .clone()
            .ok_or_else(|| ClickHouseError::Backfill("ultros-store is not initialized".into()))
    }

    fn map_store_err(err: ultros_store::StoreError) -> ClickHouseError {
        ClickHouseError::Backfill(err.to_string())
    }

    fn to_u16_worlds(world_ids: &[i32]) -> Vec<u16> {
        world_ids
            .iter()
            .filter_map(|&w| u16::try_from(w).ok())
            .collect()
    }

    fn hq_opt(hq: HqFilter) -> Option<bool> {
        match hq {
            HqFilter::Any => None,
            HqFilter::Hq => Some(true),
            HqFilter::Nq => Some(false),
        }
    }

    // -------------------------------------------------------------------------
    // Core Query Surface
    // -------------------------------------------------------------------------

    pub(crate) async fn deep_scan_batch(
        &self,
        window_days: u16,
        requests: &[(i32, u8, i32)],
    ) -> Result<Vec<DeepScan>, ClickHouseError> {
        match self.readers.rollups {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::deep_scan_batch(&self.ch, window_days, requests).await
            }
            AnalyticsMode::Native => self.native_deep_scan_batch(window_days, requests),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::deep_scan_batch(&self.ch, window_days, requests)
                        .await;
                record_shadow_latency("clickhouse", "deep_scan_batch", t0.elapsed());
                if let Some(sample) = self.shadow.sample("deep_scan_batch", &primary) {
                    let backend = self.clone();
                    let requests = requests.to_owned();
                    sample.blocking(move || backend.native_deep_scan_batch(window_days, &requests));
                }
                primary
            }
        }
    }

    fn native_deep_scan_batch(
        &self,
        window_days: u16,
        requests: &[(i32, u8, i32)],
    ) -> Result<Vec<DeepScan>, ClickHouseError> {
        let store = self.require_window(window_days)?;
        let mapped: Vec<(i32, u8, u16)> = requests
            .iter()
            .filter_map(|&(item_id, hq, world_id)| {
                u16::try_from(world_id).ok().map(|w| (item_id, hq, w))
            })
            .collect();
        let mut rows = store
            .deep_scan_batch(window_days, &mapped)
            .map_err(Self::map_store_err)?;
        // The public confidence badge always uses the 30-day sample,
        // independently of the requested price window.
        if window_days != 30 {
            self.require_window(30)?;
            let quality: HashMap<_, _> = store
                .deep_scan_batch(30, &mapped)
                .map_err(Self::map_store_err)?
                .into_iter()
                .map(|r| ((r.item_key, r.world_id), r))
                .collect();
            for row in &mut rows {
                let q = quality
                    .get(&(row.item_key, row.world_id))
                    .copied()
                    .unwrap_or_default();
                row.quality_score = q.quality_score;
                row.confidence_band = q.confidence_band;
                row.launder_suspicion_pct = q.launder_suspicion_pct;
            }
        }
        Ok(rows
            .into_iter()
            .map(|r| DeepScan {
                item_id: r.item_key.item_id(),
                hq: r.item_key.hq_u8(),
                world_id: i32::from(r.world_id),
                window_days,
                vwap: r.vwap,
                p50: r.p50,
                p10: r.p10,
                p25: r.p25,
                p75: r.p75,
                p90: r.p90,
                median_abs_deviation: r.median_abs_deviation,
                sample_size: r.sample_size,
                cleaned_sample_size: r.cleaned_sample_size,
                excluded_count: r.excluded_count,
                unit_volume: r.unit_volume,
                gil_volume: r.gil_volume,
                unique_buyers: r.unique_buyers,
                quality_score: r.quality_score,
                confidence_band_raw: confidence_code_to_str(r.confidence_band).to_string(),
                launder_suspicion_pct: r.launder_suspicion_pct,
            })
            .collect())
    }

    pub(crate) async fn bulk_sale_stats(
        &self,
        world_ids: &[i32],
        window_days: u16,
    ) -> Result<Vec<BulkSaleStatsRow>, ClickHouseError> {
        match self.readers.rollups {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::bulk_sale_stats(&self.ch, world_ids, window_days).await
            }
            AnalyticsMode::Native => self.native_bulk_sale_stats(world_ids, window_days),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::bulk_sale_stats(&self.ch, world_ids, window_days)
                        .await;
                record_shadow_latency("clickhouse", "bulk_sale_stats", t0.elapsed());
                if let Some(sample) = self.shadow.sample("bulk_sale_stats", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample
                        .blocking(move || backend.native_bulk_sale_stats(&world_ids, window_days));
                }
                primary
            }
        }
    }

    fn native_bulk_sale_stats(
        &self,
        world_ids: &[i32],
        window_days: u16,
    ) -> Result<Vec<BulkSaleStatsRow>, ClickHouseError> {
        let store = self.require_window(window_days)?;
        if world_ids.is_empty() {
            return Ok(Vec::new());
        }
        let worlds = observations::scope(world_ids)?;
        // Only a single published slice has the original price ranks. An
        // empty slice signals the normal temporary-unavailable path in the API.
        let id = match worlds.as_slice() {
            [world] => *world,
            _ => *self
                .scope_index
                .get(&worlds)
                .ok_or_else(|| observations::unavailable("unknown sale stats scope"))?,
        };
        let rows = store
            .bulk_sale_stats(&[id], window_days)
            .map_err(Self::map_store_err)?;
        Ok(rows
            .into_iter()
            .map(|r| BulkSaleStatsRow {
                item_id: r.item_key.item_id(),
                hq: r.item_key.hq_u8(),
                min_price: r.min_price.min(i32::MAX as u32) as i32,
                median_price: r.median_price.min(i32::MAX as u32) as i32,
                avg_price: rounded_price(r.price_sum, u64::from(r.sale_count)),
                num_sold: i64::from(r.sale_count),
                last_sold_unix: i64::from(r.last_sold_unix),
                units_sold: r.units_sold,
                vwap: rounded_price(r.gil_volume, r.units_sold),
                gil_volume: r.gil_volume,
            })
            .collect())
    }

    pub(crate) async fn flip_quality(
        &self,
        world_id: i32,
    ) -> Result<Vec<FlipQuality>, ClickHouseError> {
        match self.readers.rollups {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::flip_quality(&self.ch, world_id).await
            }
            AnalyticsMode::Native => {
                let backend = self.clone();
                disk_read(move || backend.native_flip_quality(world_id)).await
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::flip_quality(&self.ch, world_id).await;
                record_shadow_latency("clickhouse", "flip_quality", t0.elapsed());
                if let Some(sample) = self.shadow.sample("flip_quality", &primary) {
                    let backend = self.clone();
                    sample.blocking(move || backend.native_flip_quality(world_id));
                }
                primary
            }
        }
    }

    fn native_flip_quality(&self, world_id: i32) -> Result<Vec<FlipQuality>, ClickHouseError> {
        let store = self.require_window(30)?;
        let Ok(world) = u16::try_from(world_id) else {
            return Ok(Vec::new());
        };
        // The 30-day rollup publishes a world-sorted quality row for each
        // item stat. Use that index instead of scanning every world's stats.
        let keys = store
            .bulk_confidence(world)
            .into_iter()
            .map(|row| (row.item_key.item_id(), row.item_key.hq_u8(), world))
            .collect::<Vec<_>>();
        Ok(store
            .deep_scan_batch(30, &keys)
            .map_err(Self::map_store_err)?
            .into_iter()
            .map(|row| FlipQuality {
                item_id: row.item_key.item_id(),
                hq: row.item_key.hq_u8(),
                vwap: row.vwap,
                sample_size: row.sample_size,
                confidence_band_raw: confidence_code_to_str(row.confidence_band).to_string(),
                suspicion: row.launder_suspicion_pct,
            })
            .collect())
    }

    pub(crate) async fn bulk_confidence(
        &self,
        world_id: i32,
    ) -> Result<Vec<BulkConfidenceRow>, ClickHouseError> {
        match self.readers.rollups {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::bulk_confidence(&self.ch, world_id).await
            }
            AnalyticsMode::Native => self.native_bulk_confidence(world_id),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::bulk_confidence(&self.ch, world_id).await;
                record_shadow_latency("clickhouse", "bulk_confidence", t0.elapsed());
                if let Some(sample) = self.shadow.sample("bulk_confidence", &primary) {
                    let backend = self.clone();

                    sample.blocking(move || backend.native_bulk_confidence(world_id));
                }
                primary
            }
        }
    }

    fn native_bulk_confidence(
        &self,
        world_id: i32,
    ) -> Result<Vec<BulkConfidenceRow>, ClickHouseError> {
        let store = self.require_window(30)?;
        let Ok(w) = u16::try_from(world_id) else {
            return Ok(Vec::new());
        };
        Ok(store
            .bulk_confidence(w)
            .into_iter()
            .map(|r| BulkConfidenceRow {
                item_id: r.item_key.item_id(),
                hq: r.item_key.hq_u8(),
                confidence_band_raw: confidence_code_to_str(r.confidence_band).to_string(),
            })
            .collect())
    }

    pub(crate) async fn active_listing_count(
        &self,
        world_ids: &[i32],
    ) -> Result<ActiveListingCount, ClickHouseError> {
        match self.readers.board {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::active_listing_count(&self.ch, world_ids).await
            }
            AnalyticsMode::Native => self.native_active_listing_count(world_ids),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::active_listing_count(&self.ch, world_ids).await;
                record_shadow_latency("clickhouse", "active_listing_count", t0.elapsed());
                if let Some(sample) = self.shadow.sample("active_listing_count", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample.blocking(move || backend.native_active_listing_count(&world_ids));
                }
                primary
            }
        }
    }

    /// Whether the native board is recent. It is always complete: a refresh
    /// covers every listing in PostgreSQL or is not published.
    fn native_board_ready(&self) -> bool {
        let now = self.now();
        self.store
            .as_ref()
            .and_then(|store| store.listing_alive_computed_at())
            .is_some_and(|at| (now - LISTING_ALIVE_MAX_STALENESS_SECS..=now + 5).contains(&at))
    }

    fn native_active_listing_count(
        &self,
        world_ids: &[i32],
    ) -> Result<ActiveListingCount, ClickHouseError> {
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let count = store.active_listing_count(&worlds);
        if self.native_board_ready() {
            Ok(ActiveListingCount::Ready(count))
        } else {
            Ok(ActiveListingCount::NotReady { count })
        }
    }

    pub(crate) async fn bulk_listing_alive(
        &self,
        world_ids: &[i32],
    ) -> Result<Vec<BulkListingAliveRow>, ClickHouseError> {
        match self.readers.board {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::bulk_listing_alive(&self.ch, world_ids).await
            }
            AnalyticsMode::Native => self.native_bulk_listing_alive(world_ids),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::bulk_listing_alive(&self.ch, world_ids).await;
                record_shadow_latency("clickhouse", "bulk_listing_alive", t0.elapsed());
                if let Some(sample) = self.shadow.sample("bulk_listing_alive", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample.blocking(move || backend.native_bulk_listing_alive(&world_ids));
                }
                primary
            }
        }
    }

    fn native_bulk_listing_alive(
        &self,
        world_ids: &[i32],
    ) -> Result<Vec<BulkListingAliveRow>, ClickHouseError> {
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = self.now();
        let refreshed = store.listing_alive_computed_at();
        let elapsed = now.saturating_sub(refreshed.unwrap_or(now)).max(0) as u32;
        if !self.native_board_ready() {
            return Err(observations::unavailable(
                "native board refresh is missing or stale",
            ));
        }
        Ok(store
            .bulk_listing_alive(&worlds)
            .into_iter()
            .map(|r| BulkListingAliveRow {
                item_id: r.item_id,
                hq: r.hq,
                alive_count: r.alive_count,
                alive_units: r.alive_units,
                distinct_retainers: r.distinct_retainers,
                oldest_reviewed_unix: i64::from(r.oldest_reviewed_at),
                median_age_secs: r.median_age_secs.saturating_add(elapsed),
                floor_alive: r.floor_alive,
            })
            .collect())
    }

    pub(crate) async fn listing_snapshot_and_stock(
        &self,
        world_ids: &[i32],
        days: u16,
        now: i64,
    ) -> Result<
        (
            i64,
            BTreeMap<(i32, bool), ListingWindowStats>,
            HashMap<(i32, bool), Option<u64>>,
        ),
        ClickHouseError,
    > {
        if self.readers.listings == AnalyticsMode::Native {
            return self.native_listing_snapshot(world_ids, days, now).await;
        }
        let start = Instant::now();
        let (to, history) =
            ultros_clickhouse::listing_snapshots::read(&self.ch, world_ids, days, now).await?;
        let board_ready =
            (self.readers.board == AnalyticsMode::Native).then(|| self.native_board_ready());
        let stock =
            ultros_clickhouse::listing_history::stock(&self.ch, world_ids, days, now, board_ready)
                .await?;
        let primary = Ok((to, history, stock));
        if self.readers.listings == AnalyticsMode::Shadow {
            record_shadow_latency("clickhouse", "listing_snapshot", start.elapsed());
            if let Some(sample) = self.shadow.sample("listing_snapshot", &primary) {
                let worlds = world_ids.to_owned();
                let backend = self.clone();
                sample
                    .run(async move { backend.native_listing_snapshot(&worlds, days, now).await });
            }
        }
        primary
    }

    pub(crate) async fn market_pulse(
        &self,
        scope_id: i32,
        world_ids: &[i32],
    ) -> Result<MarketPulse, ClickHouseError> {
        match self.readers.live {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::market_pulse(&self.ch, scope_id, world_ids).await
            }
            AnalyticsMode::Native => self.native_market_pulse(scope_id, world_ids),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::market_pulse(&self.ch, scope_id, world_ids).await;
                record_shadow_latency("clickhouse", "market_pulse", t0.elapsed());
                if let Some(sample) = self.shadow.sample("market_pulse", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample.blocking(move || backend.native_market_pulse(scope_id, &world_ids));
                }
                primary
            }
        }
    }

    fn native_market_pulse(
        &self,
        scope_id: i32,
        world_ids: &[i32],
    ) -> Result<MarketPulse, ClickHouseError> {
        let store = self.require_sales(self.now() - 50 * 3600)?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = self.now().clamp(0, i64::from(u32::MAX)) as u32;
        let s = store.market_pulse(&worlds, now);
        Ok(MarketPulse {
            world_id: scope_id,
            sales_today: s.sales_today,
            sales_yesterday: s.sales_yesterday,
            gil_volume_today: s.gil_volume_today,
            gil_volume_yesterday: s.gil_volume_yesterday,
            unit_volume_today: s.unit_volume_today,
            unit_volume_yesterday: s.unit_volume_yesterday,
        })
    }

    pub(crate) async fn top_movers(
        &self,
        scope_id: i32,
        world_ids: &[i32],
        scope: MoverScope,
        direction: MoverDirection,
        limit: u32,
    ) -> Result<Vec<MoverRow>, ClickHouseError> {
        match self.readers.live {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::top_movers(
                    &self.ch, scope_id, world_ids, scope, direction, limit,
                )
                .await
            }
            AnalyticsMode::Native => {
                self.native_top_movers(scope_id, world_ids, scope, direction, limit)
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::top_movers(
                    &self.ch, scope_id, world_ids, scope, direction, limit,
                )
                .await;
                record_shadow_latency("clickhouse", "top_movers", t0.elapsed());
                if let Some(sample) = self.shadow.sample("top_movers", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample.blocking(move || {
                        backend.native_top_movers(scope_id, &world_ids, scope, direction, limit)
                    });
                }
                primary
            }
        }
    }

    fn native_top_movers(
        &self,
        scope_id: i32,
        world_ids: &[i32],
        scope: MoverScope,
        direction: MoverDirection,
        limit: u32,
    ) -> Result<Vec<MoverRow>, ClickHouseError> {
        let store = self.require_sales(self.now() - 50 * 3600)?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = self.now().clamp(0, i64::from(u32::MAX)) as u32;
        let native_scope = match scope {
            MoverScope::World => NativeMoverScope::World,
            MoverScope::Group => NativeMoverScope::Group,
        };
        let native_dir = match direction {
            MoverDirection::Rising => NativeMoverDirection::Rising,
            MoverDirection::Falling => NativeMoverDirection::Falling,
            MoverDirection::Volume => NativeMoverDirection::Volume,
            MoverDirection::Gil => NativeMoverDirection::Gil,
        };
        Ok(store
            .top_movers(
                scope_id,
                &worlds,
                native_scope,
                native_dir,
                limit as usize,
                now,
            )
            .into_iter()
            .map(|r| MoverRow {
                item_id: r.item_id,
                hq: r.hq,
                world_id: r.world_id,
                price_now: r.price_now,
                pct_change_24h: r.pct_change_24h,
                volume_24h: r.volume_24h,
                gil_volume_24h: r.gil_volume_24h,
            })
            .collect())
    }

    pub(crate) async fn category_heat(
        &self,
        world_id: i32,
    ) -> Result<Vec<CategoryHeatRow>, ClickHouseError> {
        match self.readers.live {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::category_heat(&self.ch, world_id).await
            }
            AnalyticsMode::Native => self.native_category_heat(world_id),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::category_heat(&self.ch, world_id).await;
                record_shadow_latency("clickhouse", "category_heat", t0.elapsed());
                if let Some(sample) = self.shadow.sample("category_heat", &primary) {
                    let backend = self.clone();

                    sample.blocking(move || backend.native_category_heat(world_id));
                }
                primary
            }
        }
    }

    fn native_category_heat(&self, world_id: i32) -> Result<Vec<CategoryHeatRow>, ClickHouseError> {
        let store = self.require_sales(self.now() - 50 * 3600)?;
        let Ok(w) = u16::try_from(world_id) else {
            return Ok(Vec::new());
        };
        let now = self.now().clamp(0, i64::from(u32::MAX)) as u32;
        Ok(store
            .category_heat(w, &self.item_categories, now)
            .into_iter()
            .map(|r| CategoryHeatRow {
                category_id: r.category_id,
                item_count: r.item_count,
                avg_pct_change_24h: r.avg_pct_change_24h,
                gil_volume_24h: r.gil_volume_24h,
            })
            .collect())
    }

    pub(crate) async fn sparklines_batch(
        &self,
        requests: &[(i32, u8, i32)],
        hours: u16,
    ) -> Result<Vec<SparklineRow>, ClickHouseError> {
        match self.readers.live {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::sparklines_batch(&self.ch, requests, hours).await
            }
            AnalyticsMode::Native => self.native_sparklines_batch(requests, hours),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::sparklines_batch(&self.ch, requests, hours).await;
                record_shadow_latency("clickhouse", "sparklines_batch", t0.elapsed());
                if let Some(sample) = self.shadow.sample("sparklines_batch", &primary) {
                    let backend = self.clone();
                    let requests = requests.to_owned();
                    sample.blocking(move || backend.native_sparklines_batch(&requests, hours));
                }
                primary
            }
        }
    }

    fn native_sparklines_batch(
        &self,
        requests: &[(i32, u8, i32)],
        hours: u16,
    ) -> Result<Vec<SparklineRow>, ClickHouseError> {
        let store = self.require_sales(self.now() - i64::from(hours) * 3600)?;
        let mapped: Vec<(i32, u8, u16)> = requests
            .iter()
            .filter_map(|&(item_id, hq, w)| u16::try_from(w).ok().map(|w| (item_id, hq, w)))
            .collect();
        let now = self.now().clamp(0, i64::from(u32::MAX)) as u32;
        Ok(store
            .sparklines_batch(&mapped, hours, now)
            .into_iter()
            .map(|r| SparklineRow {
                item_id: r.item_id,
                hq: r.hq,
                world_id: r.world_id,
                points: r.points,
                first_price: r.first_price,
                last_price: r.last_price,
            })
            .collect())
    }

    pub(crate) async fn sparklines_folded(
        &self,
        scope_id: i32,
        world_ids: &[i32],
        items: &[(i32, u8)],
        hours: u16,
    ) -> Result<Vec<SparklineRow>, ClickHouseError> {
        match self.readers.live {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::sparklines_folded(
                    &self.ch, scope_id, world_ids, items, hours,
                )
                .await
            }
            AnalyticsMode::Native => {
                self.native_sparklines_folded(scope_id, world_ids, items, hours)
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::sparklines_folded(
                    &self.ch, scope_id, world_ids, items, hours,
                )
                .await;
                record_shadow_latency("clickhouse", "sparklines_folded", t0.elapsed());
                if let Some(sample) = self.shadow.sample("sparklines_folded", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    let items = items.to_owned();
                    sample.blocking(move || {
                        backend.native_sparklines_folded(scope_id, &world_ids, &items, hours)
                    });
                }
                primary
            }
        }
    }

    fn native_sparklines_folded(
        &self,
        scope_id: i32,
        world_ids: &[i32],
        items: &[(i32, u8)],
        hours: u16,
    ) -> Result<Vec<SparklineRow>, ClickHouseError> {
        let store = self.require_sales(self.now() - i64::from(hours) * 3600)?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = self.now().clamp(0, i64::from(u32::MAX)) as u32;
        Ok(store
            .sparklines_folded(scope_id, &worlds, items, hours, now)
            .into_iter()
            .map(|r| SparklineRow {
                item_id: r.item_id,
                hq: r.hq,
                world_id: r.world_id,
                points: r.points,
                first_price: r.first_price,
                last_price: r.last_price,
            })
            .collect())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn price_series(
        &self,
        item_id: i32,
        world_to_group: &[(i32, i32)],
        group: SeriesGroup,
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        bucket_seconds: i64,
    ) -> Result<Vec<PriceSeriesRow>, ClickHouseError> {
        match self.readers.charts {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::price_series(
                    &self.ch,
                    item_id,
                    world_to_group,
                    group,
                    hq,
                    from,
                    to,
                    bucket_seconds,
                )
                .await
            }
            AnalyticsMode::Native => {
                self.native_price_series(item_id, world_to_group, hq, from, to, bucket_seconds)
                    .await
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::price_series(
                    &self.ch,
                    item_id,
                    world_to_group,
                    group,
                    hq,
                    from,
                    to,
                    bucket_seconds,
                )
                .await;
                record_shadow_latency("clickhouse", "price_series", t0.elapsed());
                if let Some(sample) = self.shadow.sample("price_series", &primary) {
                    let backend = self.clone();
                    let world_to_group = world_to_group.to_owned();
                    sample.run(async move {
                        backend
                            .native_price_series(
                                item_id,
                                &world_to_group,
                                hq,
                                from,
                                to,
                                bucket_seconds,
                            )
                            .await
                    });
                }
                primary
            }
        }
    }

    async fn native_price_series(
        &self,
        item_id: i32,
        world_to_group: &[(i32, i32)],
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        bucket_seconds: i64,
    ) -> Result<Vec<PriceSeriesRow>, ClickHouseError> {
        let store = self.require_sales(from.timestamp())?;
        let w2g: Vec<(u16, i32)> = world_to_group
            .iter()
            .filter_map(|&(w, g)| u16::try_from(w).ok().map(|w16| (w16, g)))
            .collect();
        let hq_opt = Self::hq_opt(hq);
        let from_u32 = from.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let bucket_u32 = bucket_seconds.clamp(1, i64::from(u32::MAX)) as u32;
        disk_read(move || {
            // Without a published daily table even long ranges need the raw files.
            let buckets = store
                .price_series(
                    item_id,
                    &w2g,
                    hq_opt,
                    from_u32,
                    to_u32,
                    bucket_u32,
                    SaleFiles::Live,
                )
                .map_err(Self::map_store_err)?;
            Ok(buckets
                .into_iter()
                .filter_map(|b| {
                    DateTime::from_timestamp(b.bucket_unix, 0).map(|bucket| PriceSeriesRow {
                        series_id: b.series_id,
                        bucket,
                        open: b.open,
                        high: b.high,
                        low: b.low,
                        close: b.close,
                        gil: b.gil,
                        units: b.units,
                        sales: b.sales,
                        p25: b.p25,
                        p50: b.p50,
                        p75: b.p75,
                    })
                })
                .collect())
        })
        .await
    }

    pub(crate) async fn raw_sales(
        &self,
        item_id: i32,
        world_ids: &[i32],
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<RawSaleRow>, ClickHouseError> {
        match self.readers.charts {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::raw_sales(
                    &self.ch, item_id, world_ids, hq, from, to, limit,
                )
                .await
            }
            AnalyticsMode::Native => {
                self.native_raw_sales(item_id, world_ids, hq, from, to, limit)
                    .await
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::raw_sales(
                    &self.ch, item_id, world_ids, hq, from, to, limit,
                )
                .await;
                record_shadow_latency("clickhouse", "raw_sales", t0.elapsed());
                if let Some(sample) = self.shadow.sample("raw_sales", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample.run(async move {
                        backend
                            .native_raw_sales(item_id, &world_ids, hq, from, to, limit)
                            .await
                    });
                }
                primary
            }
        }
    }

    async fn native_raw_sales(
        &self,
        item_id: i32,
        world_ids: &[i32],
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<RawSaleRow>, ClickHouseError> {
        let store = self.require_sales(from.timestamp())?;
        let worlds = Self::to_u16_worlds(world_ids);
        let hq_opt = Self::hq_opt(hq);
        let from_u32 = from.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let limit_usize = usize::try_from(limit).unwrap_or(usize::MAX);
        disk_read(move || {
            let rows = store
                .raw_sales(
                    SaleFiles::Live,
                    item_id,
                    hq_opt,
                    &worlds,
                    from_u32,
                    to_u32,
                    limit_usize,
                )
                .map_err(Self::map_store_err)?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    DateTime::from_timestamp(i64::from(r.sold_date), 0).map(|sold_date| {
                        RawSaleRow {
                            quantity: r.quantity,
                            price_per_item: r.price_per_item,
                            hq: r.item_key.hq_u8(),
                            sold_date,
                            world_id: i32::from(r.world_id),
                        }
                    })
                })
                .collect())
        })
        .await
    }

    /// Unified single-pass price density: eliminates ClickHouse's separate
    /// `price_min_max` scan in `Native` mode while preserving exact ClickHouse
    /// semantics in `ClickHouse` / `Shadow` mode.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn price_density_combined(
        &self,
        item_id: i32,
        world_ids: &[i32],
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        bucket_seconds: i64,
        bins: u16,
    ) -> Result<Option<(u32, f64, Vec<PriceDensityRow>)>, ClickHouseError> {
        match self.readers.charts {
            AnalyticsMode::ClickHouse => {
                self.ch_price_density_combined(
                    item_id,
                    world_ids,
                    hq,
                    from,
                    to,
                    bucket_seconds,
                    bins,
                )
                .await
            }
            AnalyticsMode::Native => {
                self.native_price_density_combined(
                    item_id,
                    world_ids,
                    hq,
                    from,
                    to,
                    bucket_seconds,
                    bins,
                )
                .await
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = self
                    .ch_price_density_combined(
                        item_id,
                        world_ids,
                        hq,
                        from,
                        to,
                        bucket_seconds,
                        bins,
                    )
                    .await;
                record_shadow_latency("clickhouse", "price_density", t0.elapsed());
                if let Some(sample) = self.shadow.sample("price_density", &primary) {
                    let backend = self.clone();
                    let world_ids = world_ids.to_owned();
                    sample.run(async move {
                        backend
                            .native_price_density_combined(
                                item_id,
                                &world_ids,
                                hq,
                                from,
                                to,
                                bucket_seconds,
                                bins,
                            )
                            .await
                    });
                }
                primary
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn ch_price_density_combined(
        &self,
        item_id: i32,
        world_ids: &[i32],
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        bucket_seconds: i64,
        bins: u16,
    ) -> Result<Option<(u32, f64, Vec<PriceDensityRow>)>, ClickHouseError> {
        let Some((lo, hi)) =
            ultros_clickhouse::queries::price_min_max(&self.ch, item_id, world_ids, hq, from, to)
                .await?
        else {
            return Ok(None);
        };
        let bin_width = crate::web::density_bin_width(lo, hi, bins);
        let rows = ultros_clickhouse::queries::price_density(
            &self.ch,
            item_id,
            world_ids,
            hq,
            from,
            to,
            bucket_seconds,
            lo,
            bin_width,
            bins,
        )
        .await?;
        Ok(Some((lo, bin_width, rows)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn native_price_density_combined(
        &self,
        item_id: i32,
        world_ids: &[i32],
        hq: HqFilter,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        bucket_seconds: i64,
        bins: u16,
    ) -> Result<Option<(u32, f64, Vec<PriceDensityRow>)>, ClickHouseError> {
        let store = self.require_sales(from.timestamp())?;
        let worlds = Self::to_u16_worlds(world_ids);
        let hq_opt = Self::hq_opt(hq);
        let from_u32 = from.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let bucket_u32 = bucket_seconds.clamp(1, i64::from(u32::MAX)) as u32;
        disk_read(move || {
            let Some((lo, hi, cells)) = store
                .price_density(
                    SaleFiles::Live,
                    item_id,
                    hq_opt,
                    &worlds,
                    from_u32,
                    to_u32,
                    bucket_u32,
                    bins,
                )
                .map_err(Self::map_store_err)?
            else {
                return Ok(None);
            };
            let bin_width = crate::web::density_bin_width(lo, hi, bins);
            let rows = cells
                .into_iter()
                .filter_map(|c| {
                    DateTime::from_timestamp(c.bucket_unix, 0).map(|bucket| PriceDensityRow {
                        bucket,
                        price_bin: c.price_bin,
                        n: c.count,
                    })
                })
                .collect();
            Ok(Some((lo, bin_width, rows)))
        })
        .await
    }

    pub(crate) async fn floor_history(
        &self,
        item_id: i32,
        worlds: &[i32],
        hq: HqFilter,
        requested_from: i64,
        to: i64,
    ) -> Result<FloorHistory, ClickHouseError> {
        match self.readers.floors {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::floor_history::history(
                    &self.ch,
                    item_id,
                    worlds,
                    hq,
                    requested_from,
                    to,
                )
                .await
            }
            AnalyticsMode::Native => {
                self.native_floor_history(item_id, worlds, hq, requested_from, to)
                    .await
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::floor_history::history(
                    &self.ch,
                    item_id,
                    worlds,
                    hq,
                    requested_from,
                    to,
                )
                .await;
                record_shadow_latency("clickhouse", "floor_history", t0.elapsed());
                if let Some(sample) = self.shadow.sample("floor_history", &primary) {
                    let backend = self.clone();
                    let worlds = worlds.to_owned();
                    sample.run(async move {
                        backend
                            .native_floor_history(item_id, &worlds, hq, requested_from, to)
                            .await
                    });
                }
                primary
            }
        }
    }

    pub(crate) async fn floor_history_batch(
        &self,
        worlds: &[i32],
        request: &FloorHistoryRequest,
    ) -> Result<FloorHistoryBatch, ClickHouseError> {
        match self.readers.floors {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::floor_history::batch(&self.ch, worlds, request).await
            }
            AnalyticsMode::Native => self.native_floor_history_batch(worlds, request).await,
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::floor_history::batch(&self.ch, worlds, request).await;
                record_shadow_latency("clickhouse", "floor_history_batch", t0.elapsed());
                if let Some(sample) = self.shadow.sample("floor_history_batch", &primary) {
                    let backend = self.clone();
                    let worlds = worlds.to_owned();
                    let request = request.to_owned();
                    sample.run(async move {
                        backend.native_floor_history_batch(&worlds, &request).await
                    });
                }
                primary
            }
        }
    }

    pub(crate) async fn floor_anchors(
        &self,
        worlds: &[i32],
    ) -> Result<FloorAnchors, ClickHouseError> {
        match self.readers.floors {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::floor_history::anchors(&self.ch, worlds).await
            }
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::floor_history::anchors(&self.ch, worlds).await;
                record_shadow_latency("clickhouse", "floor_anchors", t0.elapsed());
                if let Some(sample) = self.shadow.sample("floor_anchors", &primary) {
                    let backend = self.clone();
                    let worlds = worlds.to_owned();
                    sample.blocking(move || backend.native_floor_anchors(&worlds));
                }
                primary
            }
            AnalyticsMode::Native => self.native_floor_anchors(worlds),
        }
    }

    pub(crate) async fn undercut_pressure(
        &self,
        item_id: i32,
        world_id: i32,
        hq: HqFilter,
        params: PressureParams,
    ) -> Result<UndercutPressure, ClickHouseError> {
        match self.readers.floors {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::undercut_pressure::load(&self.ch, item_id, world_id, hq, params)
                    .await
            }
            AnalyticsMode::Native => {
                self.native_undercut_pressure(item_id, world_id, hq, params)
                    .await
            }
            AnalyticsMode::Shadow => {
                let shadow_params = PressureParams {
                    world_id: params.world_id,
                    from: params.from,
                    to: params.to,
                    bucket_seconds: params.bucket_seconds,
                    now: params.now,
                    anchor: params.anchor,
                };
                let t0 = Instant::now();
                let primary = ultros_clickhouse::undercut_pressure::load(
                    &self.ch, item_id, world_id, hq, params,
                )
                .await;
                record_shadow_latency("clickhouse", "undercut_pressure", t0.elapsed());
                if let Some(sample) = self.shadow.sample("undercut_pressure", &primary) {
                    let backend = self.clone();

                    sample.run(async move {
                        backend
                            .native_undercut_pressure(item_id, world_id, hq, shadow_params)
                            .await
                    });
                }
                primary
            }
        }
    }

    // -------------------------------------------------------------------------
    // Background Workers (`Native` / `Shadow` modes on `ultros-market`)
    // -------------------------------------------------------------------------

    /// Recover before accepting traffic. Run delivery independently of slow
    /// listing and rollup refreshes, and supervise both tasks until shutdown.
    pub(crate) async fn spawn_native_workers(
        &self,
        db: UltrosDb,
        sale_history_days: Option<u32>,
        token: CancellationToken,
    ) -> anyhow::Result<Option<JoinHandle<()>>> {
        let Some(store) = self.store.clone() else {
            return Ok(None);
        };
        crate::native_sales::prepare(&db, store.clone()).await?;
        let events = crate::native_market::Delivery::recover(db.clone(), store.clone()).await?;
        let footers = store.clone();
        // Not one of the workers below, which must never finish.
        tokio::task::spawn_blocking(move || {
            if let Err(error) = footers.warm_sale_footers() {
                warn!(?error, "could not preload sale file footers");
            }
        });
        let vendor_prices = self.vendor_prices.clone();
        let scopes = self.materialized_scopes.clone();
        let mut workers = tokio::task::JoinSet::new();
        workers.spawn(events.run(token.clone()));
        workers.spawn(crate::native_market::compact(store.clone(), token.clone()));
        workers.spawn(windows::run(
            self.native_windows.clone(),
            store.clone(),
            token.clone(),
        ));
        workers.spawn(crate::native_sales::run(
            db.clone(),
            store.clone(),
            token.clone(),
        ));
        if let Some(days) = sale_history_days {
            workers.spawn(crate::sale_trim::run(
                db.clone(),
                store.clone(),
                days,
                token.clone(),
            ));
        }
        let shutdown = token.clone();
        // Keep board refreshes independent of multi-hour sale windows. Sale
        // generations are built serially, once coverage is available, and
        // retried from the published timestamp after failures or a restart.
        let board = store.clone();
        let stop = token.clone();
        workers.spawn(async move {
            let mut timer = tokio::time::interval(Duration::from_secs(15 * 60));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _=stop.cancelled()=>break,
                    _=timer.tick()=>{}
                }
                if let Err(error) = refresh_listing_alive_from_pg(&db, &board).await {
                    warn!(?error, "native listing_alive refresh failed");
                }
            }
        });
        workers.spawn(async move {
            let mut timer=tokio::time::interval(Duration::from_secs(30));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _=token.cancelled()=>break,
                    _=timer.tick()=>{}
                }
                for days in ultros_store::SUPPORTED_WINDOWS {
                    if token.is_cancelled(){return;}
                    let now=Utc::now().timestamp();
                    let cadence=ultros_clickhouse::listing_snapshots::cadence(days).expect("supported window") as i64;
                    let age=store.window_as_of(days).ok().flatten().map(|at|now.saturating_sub(at));
                    let covered=store.sales_ready(now-i64::from(days)*86_400,now);
                    metrics::gauge!("ultros_native_window_age_seconds","days"=>days.to_string()).set(age.unwrap_or(-1) as f64);
                    if !covered || age.is_some_and(|a|(0..cadence).contains(&a)){continue;}
                    let s=store.clone();
                    let vp=vendor_prices.clone();
                    let sc=scopes.clone();
                    let start=Instant::now();
                    let result=tokio::task::spawn_blocking(move ||
                        s.refresh_window_rollup_with_scopes(days,SaleFiles::Live,&vp,&sc,now as u32)
                    ).await;
                    metrics::histogram!("ultros_native_window_refresh_seconds","days"=>days.to_string()).record(start.elapsed().as_secs_f64());
                    match result {
                        Ok(Ok(_))=>{},
                        Ok(Err(error))=>warn!(?error,days,"native rollup failed"),
                        Err(error)=>{warn!(?error,days,"native rollup task failed");return;}
                    }
                }
            }
        });
        Ok(Some(tokio::spawn(async move {
            let first = workers.join_next().await;
            if !shutdown.is_cancelled() {
                tracing::error!(?first, "native worker exited unexpectedly, shutting down");
                shutdown.cancel();
            }
            while let Some(result) = workers.join_next().await {
                if let Err(error) = result {
                    warn!(?error, "native worker failed during shutdown");
                }
            }
        })))
    }
}

/// Stream an unordered PostgreSQL snapshot through a bounded channel to a
/// blocking external sorter. EOF needs an explicit marker: a cancelled producer,
/// failed query or disappearing sender must not publish a partial generation.
pub(crate) async fn refresh_listing_alive_from_pg(
    db: &UltrosDb,
    store: &Arc<UltrosStore>,
) -> anyhow::Result<usize> {
    const BATCH: usize = 4096;
    let t0 = Instant::now();
    let now_unix = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
    let mut stream = db.stream_listing_observations().await?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Option<Vec<ListingObservation>>>(4);
    let store = store.clone();
    let consumer = tokio::task::spawn_blocking(move || {
        let mut batch = Vec::new().into_iter();
        let observations = std::iter::from_fn(|| {
            loop {
                if let Some(row) = batch.next() {
                    return Some(Ok(row));
                }
                match rx.blocking_recv() {
                    Some(Some(rows)) => batch = rows.into_iter(),
                    Some(None) => return None,
                    None => {
                        return Some(Err(ultros_store::StoreError::InvalidInput(
                            "incomplete active listing stream".into(),
                        )));
                    }
                }
            }
        });
        store.refresh_listing_alive(observations, now_unix)
    });
    let mut streamed = 0u64;
    let producer = async {
        let mut batch = Vec::with_capacity(BATCH);
        while let Some(row) = stream.try_next().await? {
            batch.push(ListingObservation {
                world: u16::try_from(row.world_id)?,
                key: PackedItemKey::new(row.item_id, row.hq),
                price: row.price_per_unit.max(0) as u32,
                quantity: row.quantity.max(0) as u32,
                reviewed: row
                    .timestamp
                    .and_utc()
                    .timestamp()
                    .clamp(0, i64::from(u32::MAX)) as u32,
                retainer: row.retainer_id,
            });
            streamed += 1;
            if batch.len() == BATCH {
                if tx.send(Some(batch)).await.is_err() {
                    return Ok::<_, anyhow::Error>(());
                }
                batch = Vec::with_capacity(BATCH);
            }
        }
        if !batch.is_empty() {
            let _ = tx.send(Some(batch)).await;
        }
        let _ = tx.send(None).await;
        Ok(())
    }
    .await;
    drop(stream);
    drop(tx);
    let result = consumer.await?;
    producer?;
    let count = result?;
    info!(
        streamed_listings = streamed,
        grouped_keys = count,
        elapsed_ms = t0.elapsed().as_millis() as u64,
        "refreshed native listing_alive directly from Postgres active_listing"
    );
    Ok(count)
}

/// The dashboard band and the vendor price of every item that has one, from the
/// same rules as the ClickHouse tables `item_category_map` and
/// `item_vendor_price`.
fn build_xiv_lookup_maps() -> (HashMap<i32, u8>, HashMap<i32, u32>) {
    use ultros_api_types::market_heat::market_heat_category;
    let data = xiv_gen_db::data();
    let mut categories = HashMap::new();
    let mut vendor_prices = HashMap::new();
    for (item_id, item) in &data.items {
        if item.price_mid > 0 {
            vendor_prices.insert(item_id.0, item.price_mid);
        }
        if item.item_search_category != 0
            && let Some(cat) = data
                .item_search_categorys
                .get(&xiv_gen::ItemSearchCategoryId(item.item_search_category))
            && let Some(band) = market_heat_category(cat.category, cat.key_id.0)
        {
            categories.insert(item_id.0, band);
        }
    }
    (categories, vendor_prices)
}

fn build_scope_maps(world_helper: &WorldHelper) -> (ScopeIndex, MaterializedScopes) {
    let mut index = HashMap::new();
    let mut scopes = Vec::new();
    let inner = world_helper.get_inner_data();
    for (r_idx, region) in inner.regions.iter().enumerate() {
        let mut region_worlds = Vec::new();
        for dc in &region.datacenters {
            let mut dc_worlds: Vec<u16> = dc
                .worlds
                .iter()
                .filter_map(|w| u16::try_from(w.id).ok())
                .collect();
            dc_worlds.sort_unstable();
            dc_worlds.dedup();
            if dc_worlds.len() > 1 {
                let dc_scope_id = SCOPE_DC_OFFSET.saturating_add(scopes.len() as u16 + 1);
                index.insert(dc_worlds.clone(), dc_scope_id);
                scopes.push((dc_scope_id, dc_worlds.clone()));
            }
            region_worlds.extend(dc_worlds);
        }
        region_worlds.sort_unstable();
        region_worlds.dedup();
        if region_worlds.len() > 1 {
            let reg_scope_id = SCOPE_REGION_OFFSET.saturating_add(r_idx as u16 + 1);
            index.insert(region_worlds.clone(), reg_scope_id);
            scopes.push((reg_scope_id, region_worlds));
        }
    }
    (index, scopes)
}

fn confidence_code_to_str(code: ultros_store::records::ConfidenceCode) -> &'static str {
    match code {
        ultros_store::records::ConfidenceCode::High => "high",
        ultros_store::records::ConfidenceCode::Medium => "medium",
        ultros_store::records::ConfidenceCode::Low => "low",
        ultros_store::records::ConfidenceCode::Unusable => "unusable",
        ultros_store::records::ConfidenceCode::Unknown => "unknown",
    }
}

fn record_shadow_latency(backend: &'static str, query: &'static str, elapsed: Duration) {
    metrics::histogram!(
        "ultros_analytics_shadow_latency_ms",
        "backend" => backend,
        "query" => query
    )
    .record(elapsed.as_secs_f64() * 1000.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelled_request_does_not_release_a_running_disk_read() {
        static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let (entered, started) = tokio::sync::oneshot::channel();
        let (unblock, blocked) = std::sync::mpsc::channel();
        let job = tokio::spawn(admitted_read(&ONE, move || {
            entered.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        }));
        started.await.unwrap();
        job.abort();
        assert!(job.await.unwrap_err().is_cancelled());
        assert_eq!(ONE.available_permits(), 0);
        unblock.send(()).unwrap();
        admitted_read(&ONE, || Ok(())).await.unwrap();
        assert_eq!(ONE.available_permits(), 1);
    }

    #[test]
    fn bulk_prices_round_like_clickhouse() {
        assert_eq!(rounded_price(5, 2), 2);
        assert_eq!(rounded_price(7, 2), 4);
        assert_eq!(rounded_price(8, 3), 3);
        assert_eq!(rounded_price(0, 0), 0);
    }

    #[test]
    fn every_dashboard_band_has_items() {
        let (categories, _) = build_xiv_lookup_maps();
        let mut bands: Vec<u8> = categories.into_values().collect();
        bands.sort_unstable();
        bands.dedup();
        assert_eq!(bands, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn analytics_mode_env_resolution() {
        assert_eq!(
            AnalyticsMode::from_env_value(None).unwrap(),
            AnalyticsMode::ClickHouse
        );
        assert!(AnalyticsMode::from_env_value(Some("unknown")).is_err());
        assert_eq!(
            AnalyticsMode::from_env_value(Some("shadow")).unwrap(),
            AnalyticsMode::Shadow
        );
        assert_eq!(
            AnalyticsMode::from_env_value(Some("native")).unwrap(),
            AnalyticsMode::Native
        );
    }

    #[test]
    fn native_sale_stats_wait_for_the_exact_scope_after_an_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let store = UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let now = Utc::now().timestamp() as u32;
        store.activate_sales(1).unwrap();
        store.sales_progress(Some(i64::from(now)));
        let sales: Vec<_> = (0..18)
            .map(|i| SaleRecord {
                pg_id: i + 1,
                world_id: if i == 17 { 73 } else { 40 },
                item_key: PackedItemKey::new(42, false),
                quantity: 1,
                price_per_item: if i < 9 { 10 } else { 1_000 },
                sold_date: now - 60,
                buying_character_id: i + 1,
            })
            .collect();
        store.append_sales(&sales).unwrap();
        let mut backend = AnalyticsBackend::stateless_web(ClickHouseClient::from_env());
        backend.store = Some(store.clone());
        let id = SCOPE_DC_OFFSET + 1;
        backend.scope_index = Arc::new(HashMap::from([(vec![40, 73], id)]));
        let publish = |scope| {
            store
                .refresh_window_rollup_with_scopes(
                    30,
                    SaleFiles::Live,
                    &HashMap::new(),
                    &[(scope, vec![40, 73])],
                    now,
                )
                .unwrap()
        };
        publish(10_001);
        assert!(
            backend
                .native_bulk_sale_stats(&[40, 73], 30)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            backend.native_bulk_sale_stats(&[40], 30).unwrap()[0].num_sold,
            17
        );
        for worlds in [[40, 74], [40, -1]] {
            assert!(matches!(
                backend.native_bulk_sale_stats(&worlds, 30),
                Err(ClickHouseError::SnapshotUnavailable(_))
            ));
        }
        publish(id);
        let rows = backend.native_bulk_sale_stats(&[73, 40, 73], 30).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].num_sold, rows[0].median_price), (18, 10));
    }

    #[tokio::test]
    async fn native_analytics_backend_serves_seeded_sales_and_listings() {
        let dir = tempfile::tempdir().unwrap();
        let store = UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let now = Utc::now().timestamp() as u32;
        store.activate_sales(1).unwrap();
        store.sales_progress(Some(i64::from(now)));
        let mut sales = Vec::new();
        for i in 0..20u32 {
            sales.push(SaleRecord {
                item_key: PackedItemKey::new(39727, true),
                world_id: 40,
                quantity: 5,
                sold_date: now - (20 - i) * 1800,
                price_per_item: 2000 + (i % 4) * 50,
                buying_character_id: (i % 8) as i32 + 1,
                pg_id: i as i32 + 1,
            });
        }
        store.append_sales(&sales).unwrap();
        store.flush_wal_to_daily_parquet("2026-12-14").unwrap();
        let files = store.all_sales_parquet_files().unwrap();
        store
            .refresh_window_rollup(30, &files, &HashMap::new(), now)
            .unwrap();
        store.refresh_daily_bars(&files, i64::from(now)).unwrap();
        store
            .publish_listing_alive(
                &[ListingAliveRecord {
                    world_id: 40,
                    _pad: 0,
                    item_key: PackedItemKey::new(39727, true),
                    alive_count: 7,
                    distinct_retainers: 4,
                    oldest_reviewed_at: now - 300,
                    floor_alive: 1950,
                    alive_units: 35,
                    median_age_secs: 180,
                    age_digest: CompactDigest8::from_sorted(&[100, 180, 300]),
                }],
                i64::from(now),
            )
            .unwrap();

        let backend = AnalyticsBackend {
            #[cfg(all(test, feature = "native-rehearsal"))]
            as_of: None,
            readers: Readers::all(AnalyticsMode::Native),
            shadow: shadow::Sampler::new(0),
            native_windows: Arc::default(),
            ch: ClickHouseClient::from_env(),
            store: Some(store),
            item_categories: Arc::new(HashMap::from([(39727, 4)])),
            vendor_prices: Arc::new(HashMap::new()),
            scope_index: Arc::new(HashMap::new()),
            materialized_scopes: Arc::new(Vec::new()),
        };

        assert!(matches!(
            backend.floor_anchors(&[40]).await,
            Err(ClickHouseError::SnapshotUnavailable(_))
        ));
        assert!(matches!(
            backend
                .listing_snapshot_and_stock(&[40], 30, i64::from(now))
                .await,
            Err(ClickHouseError::SnapshotUnavailable(_))
        ));
        let scans = backend
            .deep_scan_batch(30, &[(39727, 1, 40)])
            .await
            .unwrap();
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].sample_size, 20);

        let stats = backend.bulk_sale_stats(&[40], 30).await.unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].num_sold, 20);

        let conf = backend.bulk_confidence(40).await.unwrap();
        assert_eq!(conf.len(), 1);
        let quality = backend.flip_quality(40).await.unwrap();
        assert_eq!(quality.len(), 1);
        assert_eq!(quality[0].item_id, scans[0].item_id);
        assert_eq!(quality[0].hq, scans[0].hq);
        assert_eq!(quality[0].vwap, scans[0].vwap);
        assert_eq!(quality[0].sample_size, scans[0].sample_size);
        assert_eq!(quality[0].confidence_band_raw, conf[0].confidence_band_raw);
        assert!(backend.flip_quality(41).await.unwrap().is_empty());

        let alive_cnt = backend.active_listing_count(&[40]).await.unwrap();
        assert_eq!(alive_cnt, ActiveListingCount::Ready(7));

        let alive_rows = backend.bulk_listing_alive(&[40]).await.unwrap();
        assert_eq!(alive_rows.len(), 1);
        assert!((180..=185).contains(&alive_rows[0].median_age_secs));

        let pulse = backend.market_pulse(40, &[40]).await.unwrap();
        assert_eq!(pulse.sales_today, 20);

        let heat = backend.category_heat(40).await.unwrap();
        assert_eq!(heat.len(), 1);
        assert_eq!(heat[0].category_id, 4);

        let from = DateTime::from_timestamp(i64::from(now - 86_400 * 2), 0).unwrap();
        let to = DateTime::from_timestamp(i64::from(now + 60), 0).unwrap();
        let density = backend
            .price_density_combined(39727, &[40], HqFilter::Hq, from, to, 3600, 16)
            .await
            .unwrap();
        assert!(density.is_some());
        assert!(matches!(
            backend.bulk_sale_stats(&[40], 7).await,
            Err(ClickHouseError::SnapshotUnavailable(_))
        ));
        let store = backend.require_store().unwrap();
        store.sales_progress(None);
        assert!(matches!(
            backend.deep_scan_batch(30, &[(39727, 1, 40)]).await,
            Err(ClickHouseError::SnapshotUnavailable(_))
        ));
        store.sales_progress(Some(i64::from(now) - 120));
        assert!(matches!(
            backend.market_pulse(40, &[40]).await,
            Err(ClickHouseError::SnapshotUnavailable(_))
        ));
        store.activate_sales(i64::from(now) - 60).unwrap();
        store.sales_progress(Some(i64::from(now)));
        assert!(matches!(
            backend
                .raw_sales(39727, &[40], HqFilter::Any, from, to, 100)
                .await,
            Err(ClickHouseError::SnapshotUnavailable(_))
        ));
    }
}
