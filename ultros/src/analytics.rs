//! Unified analytics backend routing queries across `ClickHouse`, pure-Rust
//! `ultros-store` (`Native`), or dual-read `Shadow` parity mode.
//!
//! Configured via environment variables:
//! - `ULTROS_ANALYTICS_BACKEND`: `clickhouse` (default), `native`, or `shadow`.
//! - `ULTROS_STORE_DIR`: root directory for `ultros-store` WAL, Parquet daily &
//!   yearly archives, and `mmap` serving tables (default `data/ultros-store`).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures::TryStreamExt;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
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
        CategoryHeatRow, DeepScan, LISTING_ALIVE_MAX_STALENESS_SECS, MarketPulse, MoverDirection,
        MoverRow, MoverScope, PriceDensityRow, PriceSeriesRow, RawSaleRow, SparklineRow,
    },
    undercut_pressure::{PressureParams, UndercutEvent},
};
use ultros_db::UltrosDb;
use ultros_store::{
    StoreConfig, UltrosStore,
    live_rings::{MoverDirection as NativeMoverDirection, MoverScope as NativeMoverScope},
    records::{CompactDigest8, ListingAliveRecord, PackedItemKey, SaleRecord},
};

use crate::event::EventReceivers;

/// Virtual scope ID offsets used when pre-materializing Datacenter and Region
/// slices inside `ultros-store` `sale_stats` `.ustore` tables.
pub(crate) const SCOPE_DC_OFFSET: u16 = 10_000;
pub(crate) const SCOPE_REGION_OFFSET: u16 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnalyticsMode {
    ClickHouse,
    Native,
    Shadow,
}

impl AnalyticsMode {
    fn from_env_value(backend_var: Option<&str>) -> Self {
        if let Some(raw) = backend_var.map(str::trim).filter(|s| !s.is_empty()) {
            match raw.to_ascii_lowercase().as_str() {
                "native" | "store" | "ultros-store" => return Self::Native,
                "shadow" | "dual" => return Self::Shadow,
                "clickhouse" | "ch" => return Self::ClickHouse,
                other => {
                    warn!(
                        value = other,
                        "unknown ULTROS_ANALYTICS_BACKEND; falling back to clickhouse"
                    );
                    return Self::ClickHouse;
                }
            }
        }
        Self::ClickHouse
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ClickHouse => "clickhouse",
            Self::Native => "native",
            Self::Shadow => "shadow",
        }
    }
}

type ScopeIndex = HashMap<Vec<u16>, u16>;
type MaterializedScopes = Vec<(u16, Vec<u16>)>;

#[derive(Clone)]
pub(crate) struct AnalyticsBackend {
    mode: AnalyticsMode,
    ch: ClickHouseClient,
    store: Option<Arc<UltrosStore>>,
    item_categories: Arc<HashMap<i32, u8>>,
    vendor_prices: Arc<HashMap<i32, u32>>,
    /// Maps sorted constituent `world_id` lists (for Datacenters and Regions)
    /// to pre-materialized virtual scope IDs inside `sale_stats`.
    scope_index: Arc<ScopeIndex>,
    materialized_scopes: Arc<MaterializedScopes>,
}

impl AnalyticsBackend {
    /// Construct from environment (`ULTROS_ANALYTICS_BACKEND`, `ULTROS_STORE_DIR`).
    pub(crate) fn from_env(
        ch: ClickHouseClient,
        world_helper: &WorldHelper,
    ) -> anyhow::Result<Self> {
        let backend_var = std::env::var("ULTROS_ANALYTICS_BACKEND").ok();
        let store_dir_var = std::env::var("ULTROS_STORE_DIR").ok();
        let mode = AnalyticsMode::from_env_value(backend_var.as_deref());
        let store = match mode {
            AnalyticsMode::ClickHouse => None,
            AnalyticsMode::Native | AnalyticsMode::Shadow => {
                let dir = store_dir_var
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("data/ultros-store"));
                let opened = UltrosStore::open(StoreConfig::new(&dir))?;
                info!(
                    mode = mode.as_str(),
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
            mode,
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
            mode: AnalyticsMode::ClickHouse,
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

    fn lookup_materialized_scope(&self, worlds_u16: &[u16]) -> Option<u16> {
        if worlds_u16.len() <= 1 {
            return None;
        }
        let mut sorted = worlds_u16.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        self.scope_index.get(&sorted).copied()
    }

    // -------------------------------------------------------------------------
    // Core Query Surface
    // -------------------------------------------------------------------------

    pub(crate) async fn deep_scan_batch(
        &self,
        window_days: u16,
        requests: &[(i32, u8, i32)],
    ) -> Result<Vec<DeepScan>, ClickHouseError> {
        match self.mode {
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
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_deep_scan_batch(window_days, requests);
                    record_shadow_latency("native", "deep_scan_batch", t1.elapsed());
                    record_shadow_count_diff(
                        "deep_scan_batch",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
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
        let store = self.require_store()?;
        let mapped: Vec<(i32, u8, u16)> = requests
            .iter()
            .filter_map(|&(item_id, hq, world_id)| {
                u16::try_from(world_id).ok().map(|w| (item_id, hq, w))
            })
            .collect();
        let rows = store
            .deep_scan_batch(window_days, &mapped)
            .map_err(Self::map_store_err)?;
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
        match self.mode {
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
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_bulk_sale_stats(world_ids, window_days);
                    record_shadow_latency("native", "bulk_sale_stats", t1.elapsed());
                    record_shadow_count_diff(
                        "bulk_sale_stats",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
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
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        // Hit pre-materialized DC/Region scope slice (<1 ms!) when present,
        // falling back seamlessly to zero-alloc k-way merge otherwise.
        let rows = if let Some(scope_id) = self.lookup_materialized_scope(&worlds) {
            let scoped = store
                .bulk_sale_stats(&[scope_id], window_days)
                .map_err(Self::map_store_err)?;
            if !scoped.is_empty() {
                scoped
            } else {
                store
                    .bulk_sale_stats(&worlds, window_days)
                    .map_err(Self::map_store_err)?
            }
        } else {
            store
                .bulk_sale_stats(&worlds, window_days)
                .map_err(Self::map_store_err)?
        };
        Ok(rows
            .into_iter()
            .map(|r| {
                let avg_price = r
                    .price_sum
                    .checked_div(u64::from(r.sale_count))
                    .map_or(0, |v| v.min(u64::from(u32::MAX)) as u32);
                let vwap = r
                    .gil_volume
                    .checked_div(r.units_sold)
                    .map_or(0, |v| v.min(u64::from(u32::MAX)) as u32);
                BulkSaleStatsRow {
                    item_id: r.item_key.item_id(),
                    hq: r.item_key.hq_u8(),
                    min_price: r.min_price.min(i32::MAX as u32) as i32,
                    median_price: r.median_price.min(i32::MAX as u32) as i32,
                    avg_price: avg_price.min(i32::MAX as u32) as i32,
                    num_sold: i64::from(r.sale_count),
                    last_sold_unix: i64::from(r.last_sold_unix),
                    units_sold: r.units_sold,
                    vwap: vwap.min(i32::MAX as u32) as i32,
                    gil_volume: r.gil_volume,
                }
            })
            .collect())
    }

    pub(crate) async fn bulk_confidence(
        &self,
        world_id: i32,
    ) -> Result<Vec<BulkConfidenceRow>, ClickHouseError> {
        match self.mode {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::bulk_confidence(&self.ch, world_id).await
            }
            AnalyticsMode::Native => self.native_bulk_confidence(world_id),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::bulk_confidence(&self.ch, world_id).await;
                record_shadow_latency("clickhouse", "bulk_confidence", t0.elapsed());
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_bulk_confidence(world_id);
                    record_shadow_latency("native", "bulk_confidence", t1.elapsed());
                    record_shadow_count_diff(
                        "bulk_confidence",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
                }
                primary
            }
        }
    }

    fn native_bulk_confidence(
        &self,
        world_id: i32,
    ) -> Result<Vec<BulkConfidenceRow>, ClickHouseError> {
        let store = self.require_store()?;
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
        match self.mode {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::active_listing_count(&self.ch, world_ids).await
            }
            AnalyticsMode::Native => self.native_active_listing_count(world_ids),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::active_listing_count(&self.ch, world_ids).await;
                record_shadow_latency("clickhouse", "active_listing_count", t0.elapsed());
                let t1 = Instant::now();
                let _ = self.native_active_listing_count(world_ids);
                record_shadow_latency("native", "active_listing_count", t1.elapsed());
                primary
            }
        }
    }

    fn native_active_listing_count(
        &self,
        world_ids: &[i32],
    ) -> Result<ActiveListingCount, ClickHouseError> {
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let count = store.active_listing_count(&worlds);
        let now = Utc::now().timestamp();
        let ready = store
            .listing_alive_computed_at()
            .is_some_and(|ts| now - ts <= LISTING_ALIVE_MAX_STALENESS_SECS);
        if ready {
            Ok(ActiveListingCount::Ready(count))
        } else {
            Ok(ActiveListingCount::NotReady { count })
        }
    }

    pub(crate) async fn bulk_listing_alive(
        &self,
        world_ids: &[i32],
    ) -> Result<Vec<BulkListingAliveRow>, ClickHouseError> {
        match self.mode {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::bulk_listing_alive(&self.ch, world_ids).await
            }
            AnalyticsMode::Native => self.native_bulk_listing_alive(world_ids),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::bulk_listing_alive(&self.ch, world_ids).await;
                record_shadow_latency("clickhouse", "bulk_listing_alive", t0.elapsed());
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_bulk_listing_alive(world_ids);
                    record_shadow_latency("native", "bulk_listing_alive", t1.elapsed());
                    record_shadow_count_diff(
                        "bulk_listing_alive",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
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
                median_age_secs: r.median_age_secs,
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
        // Windowed snapshots still depend on listing_events in all modes.
        let (to, history) =
            ultros_clickhouse::listing_snapshots::read(&self.ch, world_ids, days, now).await?;
        let stock =
            ultros_clickhouse::listing_history::stock(&self.ch, world_ids, days, now).await?;
        Ok((to, history, stock))
    }

    pub(crate) async fn market_pulse(
        &self,
        scope_id: i32,
        world_ids: &[i32],
    ) -> Result<MarketPulse, ClickHouseError> {
        match self.mode {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::market_pulse(&self.ch, scope_id, world_ids).await
            }
            AnalyticsMode::Native => self.native_market_pulse(scope_id, world_ids),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::market_pulse(&self.ch, scope_id, world_ids).await;
                record_shadow_latency("clickhouse", "market_pulse", t0.elapsed());
                let t1 = Instant::now();
                let _ = self.native_market_pulse(scope_id, world_ids);
                record_shadow_latency("native", "market_pulse", t1.elapsed());
                primary
            }
        }
    }

    fn native_market_pulse(
        &self,
        scope_id: i32,
        world_ids: &[i32],
    ) -> Result<MarketPulse, ClickHouseError> {
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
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
        match self.mode {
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
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native =
                        self.native_top_movers(scope_id, world_ids, scope, direction, limit);
                    record_shadow_latency("native", "top_movers", t1.elapsed());
                    record_shadow_count_diff("top_movers", ch_rows.len(), native.map(|r| r.len()));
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
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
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
        match self.mode {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::category_heat(&self.ch, world_id).await
            }
            AnalyticsMode::Native => self.native_category_heat(world_id),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary = ultros_clickhouse::queries::category_heat(&self.ch, world_id).await;
                record_shadow_latency("clickhouse", "category_heat", t0.elapsed());
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_category_heat(world_id);
                    record_shadow_latency("native", "category_heat", t1.elapsed());
                    record_shadow_count_diff(
                        "category_heat",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
                }
                primary
            }
        }
    }

    fn native_category_heat(&self, world_id: i32) -> Result<Vec<CategoryHeatRow>, ClickHouseError> {
        let store = self.require_store()?;
        let Ok(w) = u16::try_from(world_id) else {
            return Ok(Vec::new());
        };
        let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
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
        match self.mode {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::queries::sparklines_batch(&self.ch, requests, hours).await
            }
            AnalyticsMode::Native => self.native_sparklines_batch(requests, hours),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::queries::sparklines_batch(&self.ch, requests, hours).await;
                record_shadow_latency("clickhouse", "sparklines_batch", t0.elapsed());
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_sparklines_batch(requests, hours);
                    record_shadow_latency("native", "sparklines_batch", t1.elapsed());
                    record_shadow_count_diff(
                        "sparklines_batch",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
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
        let store = self.require_store()?;
        let mapped: Vec<(i32, u8, u16)> = requests
            .iter()
            .filter_map(|&(item_id, hq, w)| u16::try_from(w).ok().map(|w| (item_id, hq, w)))
            .collect();
        let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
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
        match self.mode {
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
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self.native_sparklines_folded(scope_id, world_ids, items, hours);
                    record_shadow_latency("native", "sparklines_folded", t1.elapsed());
                    record_shadow_count_diff(
                        "sparklines_folded",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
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
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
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
        match self.mode {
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
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self
                        .native_price_series(item_id, world_to_group, hq, from, to, bucket_seconds)
                        .await;
                    record_shadow_latency("native", "price_series", t1.elapsed());
                    record_shadow_count_diff(
                        "price_series",
                        ch_rows.len(),
                        native.map(|r| r.len()),
                    );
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
        let store = self.require_store()?;
        let w2g: Vec<(u16, i32)> = world_to_group
            .iter()
            .filter_map(|&(w, g)| u16::try_from(w).ok().map(|w16| (w16, g)))
            .collect();
        let hq_opt = Self::hq_opt(hq);
        let from_u32 = from.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let bucket_u32 = bucket_seconds.clamp(1, i64::from(u32::MAX)) as u32;
        tokio::task::spawn_blocking(move || {
            // Without a published daily table even long ranges need the raw files.
            let files = store
                .all_sales_parquet_files()
                .map_err(Self::map_store_err)?;
            let buckets = store
                .price_series(item_id, &w2g, hq_opt, from_u32, to_u32, bucket_u32, &files)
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
        .map_err(|e| ClickHouseError::Backfill(format!("price_series task join error: {e}")))?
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
        match self.mode {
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
                if let Ok(ref ch_rows) = primary {
                    let t1 = Instant::now();
                    let native = self
                        .native_raw_sales(item_id, world_ids, hq, from, to, limit)
                        .await;
                    record_shadow_latency("native", "raw_sales", t1.elapsed());
                    record_shadow_count_diff("raw_sales", ch_rows.len(), native.map(|r| r.len()));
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
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let hq_opt = Self::hq_opt(hq);
        let from_u32 = from.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let limit_usize = usize::try_from(limit).unwrap_or(usize::MAX);
        tokio::task::spawn_blocking(move || {
            let files = store
                .all_sales_parquet_files()
                .map_err(Self::map_store_err)?;
            let rows = store
                .raw_sales(
                    &files,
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
        .map_err(|e| ClickHouseError::Backfill(format!("raw_sales task join error: {e}")))?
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
        match self.mode {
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
                if let Ok(ref ch_opt) = primary {
                    let t1 = Instant::now();
                    let native = self
                        .native_price_density_combined(
                            item_id,
                            world_ids,
                            hq,
                            from,
                            to,
                            bucket_seconds,
                            bins,
                        )
                        .await;
                    record_shadow_latency("native", "price_density", t1.elapsed());
                    let ch_n = ch_opt.as_ref().map_or(0, |(_, _, r)| r.len());
                    record_shadow_count_diff(
                        "price_density",
                        ch_n,
                        native.map(|o| o.map_or(0, |(_, _, r)| r.len())),
                    );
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
        let store = self.require_store()?;
        let worlds = Self::to_u16_worlds(world_ids);
        let hq_opt = Self::hq_opt(hq);
        let from_u32 = from.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.timestamp().clamp(0, i64::from(u32::MAX)) as u32;
        let bucket_u32 = bucket_seconds.clamp(1, i64::from(u32::MAX)) as u32;
        tokio::task::spawn_blocking(move || {
            let files = store
                .all_sales_parquet_files()
                .map_err(Self::map_store_err)?;
            let Some((lo, hi, cells)) = store
                .price_density(
                    &files, item_id, hq_opt, &worlds, from_u32, to_u32, bucket_u32, bins,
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
        .map_err(|e| ClickHouseError::Backfill(format!("price_density task join error: {e}")))?
    }

    // The sales importer does not seed floor or undercut events. Keep
    // serving the existing history instead of reporting an empty market.
    fn listing_history_mode(&self) -> AnalyticsMode {
        if self.mode == AnalyticsMode::Native
            && !self.store.as_ref().is_some_and(|s| s.has_listing_history())
        {
            return AnalyticsMode::ClickHouse;
        }
        self.mode
    }

    pub(crate) async fn floor_history(
        &self,
        item_id: i32,
        worlds: &[i32],
        hq: HqFilter,
        requested_from: i64,
        to: i64,
    ) -> Result<FloorHistory, ClickHouseError> {
        match self.listing_history_mode() {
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
                if let Ok(ref ch_h) = primary {
                    let t1 = Instant::now();
                    let native = self.native_floor_history(item_id, worlds, hq, requested_from, to);
                    record_shadow_latency("native", "floor_history", t1.elapsed());
                    record_shadow_count_diff(
                        "floor_history",
                        ch_h.points.len(),
                        native.map(|h| h.points.len()),
                    );
                }
                primary
            }
        }
    }

    fn native_floor_history(
        &self,
        item_id: i32,
        worlds: &[i32],
        hq: HqFilter,
        requested_from: i64,
        to: i64,
    ) -> Result<FloorHistory, ClickHouseError> {
        let store = self.require_store()?;
        let worlds_u16 = Self::to_u16_worlds(worlds);
        let from_u32 = requested_from.clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = to.clamp(0, i64::from(u32::MAX)) as u32;
        let (first_ts, recs) =
            store.floor_changes_for_item(item_id, &worlds_u16, Self::hq_opt(hq), from_u32, to_u32);
        let rows: Vec<WindowChange> = recs
            .into_iter()
            .map(|r| WindowChange {
                item_id: r.item_key.item_id(),
                hq: r.item_key.hq_u8(),
                world_id: i32::from(r.world_id),
                timestamp: i64::from(r.event_time),
                price: r.price_per_unit,
            })
            .collect();
        Ok(ultros_clickhouse::floor_history::reduce_history(
            first_ts.map(i64::from),
            &rows,
            requested_from,
            to,
        ))
    }

    pub(crate) async fn floor_history_batch(
        &self,
        worlds: &[i32],
        request: &FloorHistoryRequest,
    ) -> Result<FloorHistoryBatch, ClickHouseError> {
        match self.listing_history_mode() {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::floor_history::batch(&self.ch, worlds, request).await
            }
            AnalyticsMode::Native => self.native_floor_history_batch(worlds, request),
            AnalyticsMode::Shadow => {
                let t0 = Instant::now();
                let primary =
                    ultros_clickhouse::floor_history::batch(&self.ch, worlds, request).await;
                record_shadow_latency("clickhouse", "floor_history_batch", t0.elapsed());
                if let Ok(ref ch_b) = primary {
                    let t1 = Instant::now();
                    let native = self.native_floor_history_batch(worlds, request);
                    record_shadow_latency("native", "floor_history_batch", t1.elapsed());
                    record_shadow_count_diff(
                        "floor_history_batch",
                        ch_b.series.len(),
                        native.map(|b| b.series.len()),
                    );
                }
                primary
            }
        }
    }

    fn native_floor_history_batch(
        &self,
        worlds: &[i32],
        request: &FloorHistoryRequest,
    ) -> Result<FloorHistoryBatch, ClickHouseError> {
        let store = self.require_store()?;
        let worlds_u16 = Self::to_u16_worlds(worlds);
        let from_u32 = request.from.clamp(0, i64::from(u32::MAX)) as u32;
        let to_u32 = request.to.clamp(0, i64::from(u32::MAX)) as u32;
        let mut rows = Vec::new();
        for &item_id in &request.item_ids {
            let (_, recs) =
                store.floor_changes_for_item(item_id, &worlds_u16, request.hq, from_u32, to_u32);
            for r in recs {
                rows.push(WindowChange {
                    item_id: r.item_key.item_id(),
                    hq: r.item_key.hq_u8(),
                    world_id: i32::from(r.world_id),
                    timestamp: i64::from(r.event_time),
                    price: r.price_per_unit,
                });
            }
        }
        let anchors: FloorAnchors = store.floor_anchors(&worlds_u16);
        Ok(ultros_clickhouse::floor_history::reduce_batch(
            &rows, &anchors, worlds, request,
        ))
    }

    pub(crate) async fn floor_anchors(
        &self,
        worlds: &[i32],
    ) -> Result<FloorAnchors, ClickHouseError> {
        match self.listing_history_mode() {
            AnalyticsMode::ClickHouse | AnalyticsMode::Shadow => {
                ultros_clickhouse::floor_history::anchors(&self.ch, worlds).await
            }
            AnalyticsMode::Native => {
                let store = self.require_store()?;
                Ok(store.floor_anchors(&Self::to_u16_worlds(worlds)))
            }
        }
    }

    pub(crate) async fn undercut_pressure(
        &self,
        item_id: i32,
        world_id: i32,
        hq: HqFilter,
        params: PressureParams,
    ) -> Result<UndercutPressure, ClickHouseError> {
        match self.listing_history_mode() {
            AnalyticsMode::ClickHouse => {
                ultros_clickhouse::undercut_pressure::load(&self.ch, item_id, world_id, hq, params)
                    .await
            }
            AnalyticsMode::Native => self.native_undercut_pressure(item_id, world_id, hq, params),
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
                if let Ok(ref ch_p) = primary {
                    let t1 = Instant::now();
                    let native =
                        self.native_undercut_pressure(item_id, world_id, hq, shadow_params);
                    record_shadow_latency("native", "undercut_pressure", t1.elapsed());
                    record_shadow_count_diff(
                        "undercut_pressure",
                        ch_p.buckets.len(),
                        native.map(|p| p.buckets.len()),
                    );
                }
                primary
            }
        }
    }

    fn native_undercut_pressure(
        &self,
        item_id: i32,
        world_id: i32,
        hq: HqFilter,
        params: PressureParams,
    ) -> Result<UndercutPressure, ClickHouseError> {
        let store = self.require_store()?;
        let world_u16 = u16::try_from(world_id).unwrap_or(0);
        let read_from = params
            .from
            .min(params.now - 86_400)
            .clamp(0, i64::from(u32::MAX)) as u32;
        let read_to = params.to.max(params.now).clamp(0, i64::from(u32::MAX)) as u32;
        let events: Vec<UndercutEvent> = store
            .undercut_events(
                item_id,
                world_u16,
                Self::hq_opt(hq),
                read_from,
                read_to,
                &[],
            )
            .map_err(Self::map_store_err)?
            .into_iter()
            .map(|r| UndercutEvent {
                time: i64::from(r.event_time),
                retainer_id: r.retainer_id,
                prev_price: r.prev_price,
                price: r.price,
            })
            .collect();
        let (_, floor_recs) = store.floor_changes_for_item(
            item_id,
            &[world_u16],
            Self::hq_opt(hq),
            read_from,
            read_to,
        );
        let floor_rows: Vec<WindowChange> = floor_recs
            .into_iter()
            .map(|r| WindowChange {
                item_id: r.item_key.item_id(),
                hq: r.item_key.hq_u8(),
                world_id: i32::from(r.world_id),
                timestamp: i64::from(r.event_time),
                price: r.price_per_unit,
            })
            .collect();
        Ok(ultros_clickhouse::undercut_pressure::pressure(
            &events,
            &floor_rows,
            &params,
        ))
    }

    // -------------------------------------------------------------------------
    // Background Workers (`Native` / `Shadow` modes on `ultros-market`)
    // -------------------------------------------------------------------------

    /// Spawn the live sale WAL/ring subscriber and periodic rollup + Postgres
    /// `active_listing` -> `listing_alive` streaming refresher. No-op in
    /// `ClickHouse`-only mode.
    pub(crate) fn spawn_native_workers(
        &self,
        db: UltrosDb,
        mut receivers: EventReceivers,
        token: CancellationToken,
    ) -> Option<JoinHandle<()>> {
        let store = self.store.clone()?;
        let vendor_prices = self.vendor_prices.clone();
        let scopes = self.materialized_scopes.clone();
        Some(tokio::spawn(async move {
            // 1. Warm 48h/50h live rings from the newest 3 daily Parquet files.
            let warm_store = store.clone();
            let _ = tokio::task::spawn_blocking(move || warm_rings_from_recent_daily(&warm_store))
                .await;

            // 2. Initial streaming refresh of `listing_alive` directly from
            //    Postgres `active_listing` (one accumulator per listing group).
            if let Err(e) = refresh_listing_alive_from_pg(&db, &store).await {
                warn!(error = ?e, "initial native listing_alive refresh from Postgres failed");
            }

            let mut flush_15m = tokio::time::interval(Duration::from_secs(15 * 60));
            flush_15m.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            flush_15m.tick().await;

            let mut rollup_60m = tokio::time::interval(Duration::from_secs(60 * 60));
            rollup_60m.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            rollup_60m.tick().await;

            let mut rollup_6h = tokio::time::interval(Duration::from_secs(6 * 60 * 60));
            rollup_6h.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            rollup_6h.tick().await;

            loop {
                tokio::select! {
                    _ = token.cancelled() => {
                        let label = Utc::now().format("%Y-%m-%d").to_string();
                        let s = store.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            if let Err(e) = s.flush_wal_to_daily_parquet(&label) {
                                warn!(error = ?e, "shutdown WAL flush failed");
                            }
                        }).await;
                        break;
                    }
                    msg = receivers.history.recv() => {
                        if let Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) = &msg {
                            warn!(skipped, "native sales feed lagged; reconcile against source before use");
                            metrics::counter!("ultros_store_history_lagged_total").increment(*skipped);
                        }
                        if matches!(&msg, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                            break;
                        }
                        if let Ok(crate::event::EventType::Add(batch)) = msg {
                            let records: Vec<SaleRecord> = batch
                                .sales
                                .iter()
                                .filter_map(|(sale, _)| {
                                    let world_id = u16::try_from(sale.world_id).ok()?;
                                    let sold_date = sale
                                        .sold_date
                                        .and_utc()
                                        .timestamp()
                                        .clamp(0, i64::from(u32::MAX)) as u32;
                                    let price_per_item = u32::try_from(sale.price_per_item.max(0)).ok()?;
                                    let quantity = u16::try_from(sale.quantity.clamp(0, i32::from(u16::MAX))).ok()?;
                                    Some(SaleRecord {
                                        item_key: PackedItemKey::new(sale.sold_item_id, sale.hq),
                                        world_id,
                                        quantity,
                                        sold_date,
                                        price_per_item,
                                        buying_character_id: sale.buying_character_id,
                                        pg_id: sale.id,
                                    })
                                })
                                .collect();
                            if !records.is_empty()
                                && let Err(e) = store.append_sales(&records)
                            {
                                warn!(error = ?e, "ultros-store append_sales failed");
                            }
                        }
                    }
                    _ = flush_15m.tick() => {
                        let label = Utc::now().format("%Y-%m-%d").to_string();
                        let s = store.clone();
                        let vp = vendor_prices.clone();
                        let sc = scopes.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
                            if let Err(e) = s.flush_wal_to_daily_parquet(&label) {
                                warn!(error = ?e, "15m WAL flush failed");
                            }
                            if let Ok(files) = s.all_sales_parquet_files()
                                && let Err(e) = s.refresh_window_rollup_with_scopes(1, &files, &vp, &sc, now)
                            {
                                warn!(error = ?e, "1d native rollup failed");
                            }
                        }).await;
                        if let Err(e) = refresh_listing_alive_from_pg(&db, &store).await {
                            warn!(error = ?e, "15m native listing_alive refresh failed");
                        }
                    }
                    _ = rollup_60m.tick() => {
                        let s = store.clone();
                        let vp = vendor_prices.clone();
                        let sc = scopes.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
                            if let Ok(files) = s.all_sales_parquet_files()
                                && let Err(e) = s.refresh_window_rollup_with_scopes(7, &files, &vp, &sc, now)
                            {
                                warn!(error = ?e, "7d native rollup failed");
                            }
                        }).await;
                    }
                    _ = rollup_6h.tick() => {
                        let s = store.clone();
                        let vp = vendor_prices.clone();
                        let sc = scopes.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
                            if let Ok(files) = s.all_sales_parquet_files() {
                                for w in [30u16, 90u16] {
                                    if let Err(e) = s.refresh_window_rollup_with_scopes(w, &files, &vp, &sc, now) {
                                        warn!(error = ?e, window_days = w, "native rollup failed");
                                    }
                                }
                                if let Err(e) = s.refresh_daily_bars(&files, i64::from(now)) {
                                    warn!(error = ?e, "native sales_daily refresh failed");
                                }
                            }
                        }).await;
                    }
                }
            }
        }))
    }
}

/// Stream Postgres `active_listing` directly into `UltrosStore::publish_listing_alive`
/// using per-group accumulators. Peak memory includes ages and retainer ids
/// for the entire board plus the published records.
pub(crate) async fn refresh_listing_alive_from_pg(
    db: &UltrosDb,
    store: &UltrosStore,
) -> anyhow::Result<usize> {
    let t0 = Instant::now();
    let now_unix = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
    let mut stream = db.stream_active_listings().await?;

    struct GroupAcc {
        alive_count: u32,
        alive_units: u64,
        oldest_reviewed_at: u32,
        floor_alive: u32,
        retainers: Vec<i32>,
        ages: Vec<u32>,
    }

    let mut groups: HashMap<(u16, PackedItemKey), GroupAcc> = HashMap::new();
    let mut streamed: u64 = 0;
    while let Some(model) = stream.try_next().await? {
        let Ok(world_id) = u16::try_from(model.world_id) else {
            continue;
        };
        let key = (world_id, PackedItemKey::new(model.item_id, model.hq));
        let price = u32::try_from(model.price_per_unit.max(0)).unwrap_or(0);
        let qty = u64::try_from(model.quantity.max(0)).unwrap_or(0);
        let reviewed = model
            .timestamp
            .and_utc()
            .timestamp()
            .clamp(0, i64::from(u32::MAX)) as u32;
        let age = now_unix.saturating_sub(reviewed);

        let entry = groups.entry(key).or_insert_with(|| GroupAcc {
            alive_count: 0,
            alive_units: 0,
            oldest_reviewed_at: u32::MAX,
            floor_alive: u32::MAX,
            retainers: Vec::new(),
            ages: Vec::new(),
        });
        entry.alive_count = entry.alive_count.saturating_add(1);
        entry.alive_units = entry.alive_units.saturating_add(qty);
        if reviewed > 0 {
            entry.oldest_reviewed_at = entry.oldest_reviewed_at.min(reviewed);
        }
        if price > 0 {
            entry.floor_alive = entry.floor_alive.min(price);
        }
        entry.retainers.push(model.retainer_id);
        entry.ages.push(age);
        streamed += 1;
    }

    let mut records: Vec<ListingAliveRecord> = Vec::with_capacity(groups.len());
    for ((world_id, item_key), mut acc) in groups {
        acc.retainers.sort_unstable();
        acc.retainers.dedup();
        acc.ages.sort_unstable();
        let median_age_secs = if acc.ages.is_empty() {
            0
        } else {
            acc.ages[acc.ages.len() / 2]
        };
        let age_digest = CompactDigest8::from_sorted(&acc.ages);
        records.push(ListingAliveRecord {
            world_id,
            _pad: 0,
            item_key,
            alive_count: acc.alive_count,
            distinct_retainers: acc.retainers.len() as u32,
            oldest_reviewed_at: if acc.oldest_reviewed_at == u32::MAX {
                0
            } else {
                acc.oldest_reviewed_at
            },
            floor_alive: if acc.floor_alive == u32::MAX {
                0
            } else {
                acc.floor_alive
            },
            alive_units: acc.alive_units,
            median_age_secs,
            age_digest,
        });
    }
    records.sort_unstable_by_key(|r| (r.world_id, r.item_key.0));
    let count = records.len();
    store.publish_listing_alive(&records, i64::from(now_unix))?;
    info!(
        streamed_listings = streamed,
        grouped_keys = count,
        elapsed_ms = t0.elapsed().as_millis() as u64,
        "refreshed native listing_alive directly from Postgres active_listing"
    );
    Ok(count)
}

fn warm_rings_from_recent_daily(store: &UltrosStore) {
    let Ok(files) = store.list_daily_sales_parquet() else {
        return;
    };
    let tail_files: Vec<PathBuf> = files.into_iter().rev().take(3).collect();
    if tail_files.is_empty() {
        return;
    }
    let now = Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32;
    let cutoff = now.saturating_sub(50 * 3600);
    if let Ok(mut merge) =
        ultros_store::parquet_io::KWaySaleMerge::open(&tail_files, Vec::new(), cutoff, now + 1)
    {
        let mut chunk = Vec::with_capacity(16_384);
        let mut total = 0u64;
        while let Ok(Some(rec)) = merge.next_record() {
            chunk.push(rec);
            if chunk.len() >= 16_384 {
                store.warm_live_rings(&chunk);
                total += chunk.len() as u64;
                chunk.clear();
            }
        }
        if !chunk.is_empty() {
            store.warm_live_rings(&chunk);
            total += chunk.len() as u64;
        }
        info!(
            warmed_sales = total,
            "warmed ultros-store 50h/48h live rings"
        );
    }
}

fn build_xiv_lookup_maps() -> (HashMap<i32, u8>, HashMap<i32, u32>) {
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
            && cat.category != 0
        {
            categories.insert(item_id.0, cat.category);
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

fn record_shadow_count_diff(
    query: &'static str,
    ch_count: usize,
    native_res: Result<usize, ClickHouseError>,
) {
    match native_res {
        Ok(native_count) if native_count == ch_count => {
            metrics::counter!(
                "ultros_analytics_shadow_diff_total",
                "query" => query,
                "status" => "match"
            )
            .increment(1);
        }
        Ok(native_count) => {
            metrics::counter!(
                "ultros_analytics_shadow_diff_total",
                "query" => query,
                "status" => "count_mismatch"
            )
            .increment(1);
            debug!(
                query,
                ch_count, native_count, "shadow analytics row-count delta"
            );
        }
        Err(e) => {
            metrics::counter!(
                "ultros_analytics_shadow_diff_total",
                "query" => query,
                "status" => "error"
            )
            .increment(1);
            debug!(query, error = ?e, "shadow native analytics query failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytics_mode_env_resolution() {
        assert_eq!(
            AnalyticsMode::from_env_value(None),
            AnalyticsMode::ClickHouse
        );
        assert_eq!(
            AnalyticsMode::from_env_value(Some("unknown")),
            AnalyticsMode::ClickHouse
        );
        assert_eq!(
            AnalyticsMode::from_env_value(Some("shadow")),
            AnalyticsMode::Shadow
        );
        assert_eq!(
            AnalyticsMode::from_env_value(Some("native")),
            AnalyticsMode::Native
        );
    }

    #[tokio::test]
    async fn native_analytics_backend_serves_seeded_sales_and_listings() {
        let dir = tempfile::tempdir().unwrap();
        let store = UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let now = Utc::now().timestamp() as u32;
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
            mode: AnalyticsMode::Native,
            ch: ClickHouseClient::from_env(),
            store: Some(store),
            item_categories: Arc::new(HashMap::from([(39727, 4)])),
            vendor_prices: Arc::new(HashMap::new()),
            scope_index: Arc::new(HashMap::new()),
            materialized_scopes: Arc::new(Vec::new()),
        };

        assert_eq!(backend.listing_history_mode(), AnalyticsMode::ClickHouse);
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

        let alive_cnt = backend.active_listing_count(&[40]).await.unwrap();
        assert_eq!(alive_cnt, ActiveListingCount::Ready(7));

        let alive_rows = backend.bulk_listing_alive(&[40]).await.unwrap();
        assert_eq!(alive_rows.len(), 1);
        assert_eq!(alive_rows[0].median_age_secs, 180);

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
    }
}
