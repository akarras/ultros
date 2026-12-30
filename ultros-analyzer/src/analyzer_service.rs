use anyhow::Result;
use rkyv::{Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashSet, btree_map::Entry},
    fmt::Display,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use chrono::{Duration, NaiveDateTime, Utc};
use futures::TryStreamExt;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use tokio::fs;
use tracing::{error, info, warn};
use ultros_api_types::{ActiveListing, Retainer, websocket::ListingEventData};
use ultros_db::{
    UltrosDb,
    entity::{active_listing, sale_history},
};

use crate::event::{BusRecv, EventReceivers, handle_bus_recv};
use crate::trend_candidates::{TrendCandidate, select_trend_candidates};
use thiserror::Error;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use ultros_api_types::trends::{TrendItem, TrendsData};
use ultros_db::world_data::world_cache::{AnySelector, WorldCache};

pub const SALE_HISTORY_SIZE: usize = ultros_db::recent_sales::RECENT_SALE_LIMIT;

mod rebuild;
mod snapshot;

#[derive(Debug, Error)]
pub enum AnalyzerError {
    #[error("Still warming up with data, unable to serve requests.")]
    Uninitialized,
    #[error("Data not found")]
    NotFound,
}

/// Output of an analyzer query that optionally enriches in-memory market state
/// with ClickHouse analytics.
///
/// `degraded` is `true` whenever a ClickHouse round-trip failed and the method
/// fell back to partial, unfiltered, zero-filled, or empty data. HTTP handlers
/// must emit `Cache-Control: no-store` whenever `degraded` is `true` so
/// degraded responses are never cached locally or at the CDN.
#[derive(Debug, Clone)]
pub struct AnalyzerQueryResult<T> {
    pub data: T,
    pub degraded: bool,
}

#[derive(
    Hash,
    Eq,
    PartialEq,
    PartialOrd,
    Ord,
    Debug,
    Copy,
    Clone,
    Serialize,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
)]
#[archive(check_bytes)]
pub struct ItemKey {
    pub item_id: i32,
    pub hq: bool,
}

impl Ord for ArchivedItemKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.item_id
            .cmp(&other.item_id)
            .then_with(|| self.hq.cmp(&other.hq))
    }
}

impl PartialOrd for ArchivedItemKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for ArchivedItemKey {
    fn eq(&self, other: &Self) -> bool {
        self.item_id == other.item_id && self.hq == other.hq
    }
}

impl Eq for ArchivedItemKey {}

impl From<&active_listing::Model> for ItemKey {
    fn from(model: &active_listing::Model) -> Self {
        let active_listing::Model { item_id, hq, .. } = *model;
        Self { item_id, hq }
    }
}

impl From<&ActiveListing> for ItemKey {
    fn from(value: &ActiveListing) -> Self {
        let ActiveListing { item_id, hq, .. } = *value;
        Self { item_id, hq }
    }
}

impl From<&sale_history::Model> for ItemKey {
    fn from(model: &sale_history::Model) -> Self {
        let sale_history::Model {
            sold_item_id, hq, ..
        } = *model;
        Self {
            item_id: sold_item_id,
            hq,
        }
    }
}

impl From<&ultros_api_types::SaleHistory> for ItemKey {
    fn from(value: &ultros_api_types::SaleHistory) -> Self {
        Self {
            item_id: value.sold_item_id,
            hq: value.hq,
        }
    }
}

impl From<&ultros_db::sales::AbbreviatedSaleData> for ItemKey {
    fn from(sale_data: &ultros_db::sales::AbbreviatedSaleData) -> Self {
        Self {
            item_id: sale_data.sold_item_id,
            hq: sale_data.hq,
        }
    }
}

impl From<&ultros_db::listings::ListingSummary> for ItemKey {
    fn from(sum: &ultros_db::listings::ListingSummary) -> Self {
        Self {
            item_id: sum.item_id,
            hq: sum.hq,
        }
    }
}

#[derive(
    Debug, PartialEq, PartialOrd, Eq, Ord, Clone, Copy, Archive, RkyvDeserialize, RkyvSerialize,
)]
#[archive(check_bytes)]
pub struct SaleSummary {
    pub price_per_item: i32,
    pub sale_date: NaiveDateTime,
}

impl From<&ultros_db::sales::RecentProjectionSale> for ItemKey {
    fn from(sale: &ultros_db::sales::RecentProjectionSale) -> Self {
        Self {
            item_id: sale.sold_item_id,
            hq: sale.hq,
        }
    }
}

impl From<&ultros_db::sales::RecentProjectionSale> for SaleSummary {
    fn from(sale: &ultros_db::sales::RecentProjectionSale) -> Self {
        Self {
            sale_date: sale.sold_date,
            price_per_item: sale.price_per_item,
        }
    }
}

impl From<&ultros_db::sales::AbbreviatedSaleData> for SaleSummary {
    fn from(sale: &ultros_db::sales::AbbreviatedSaleData) -> Self {
        Self {
            sale_date: sale.sold_date,
            price_per_item: sale.price_per_item,
        }
    }
}

impl From<&ultros_db::entity::sale_history::Model> for SaleSummary {
    fn from(sale: &ultros_db::entity::sale_history::Model) -> Self {
        Self {
            sale_date: sale.sold_date,
            price_per_item: sale.price_per_item,
        }
    }
}

impl From<&ultros_api_types::SaleHistory> for SaleSummary {
    fn from(value: &ultros_api_types::SaleHistory) -> Self {
        Self {
            price_per_item: value.price_per_item,
            sale_date: value.sold_date,
        }
    }
}

#[derive(Debug, Default, Clone, Archive, RkyvDeserialize, RkyvSerialize)]
#[archive(check_bytes)]
pub struct SaleHistory {
    pub item_map: BTreeMap<ItemKey, arrayvec::ArrayVec<SaleSummary, SALE_HISTORY_SIZE>>,
}

impl SaleHistory {
    pub fn add_sale<'a, T>(&mut self, sale: &'a T)
    where
        &'a T: Into<SaleSummary> + Into<ItemKey>,
    {
        let entries = self.item_map.entry(sale.into()).or_default();
        let sale: SaleSummary = sale.into();
        if entries.len() == SALE_HISTORY_SIZE {
            let last_entry = entries.last().expect("We just checked len");
            if last_entry.sale_date < sale.sale_date {
                let _ = entries.pop();
                entries.push(sale);
            }
        } else {
            entries.push(sale);
        }
        entries.sort_by_key(|sale| Reverse(sale.sale_date));
    }
}

#[derive(Debug, Copy, Clone, Eq, Serialize, Archive, RkyvDeserialize, RkyvSerialize)]
#[archive(check_bytes)]
pub struct CheapestListingValue {
    pub price: i32,
    pub world_id: i32,
}

impl From<&ultros_db::entity::active_listing::Model> for CheapestListingValue {
    fn from(from: &ultros_db::entity::active_listing::Model) -> Self {
        Self {
            price: from.price_per_unit,
            world_id: from.world_id,
        }
    }
}

impl From<&ActiveListing> for CheapestListingValue {
    fn from(
        ActiveListing {
            world_id,
            price_per_unit,
            ..
        }: &ActiveListing,
    ) -> Self {
        Self {
            price: *price_per_unit,
            world_id: *world_id,
        }
    }
}

impl From<&ultros_db::listings::ListingSummary> for CheapestListingValue {
    fn from(from: &ultros_db::listings::ListingSummary) -> Self {
        Self {
            price: from.price_per_unit,
            world_id: from.world_id,
        }
    }
}

impl PartialEq for CheapestListingValue {
    fn eq(&self, other: &Self) -> bool {
        self.price == other.price
    }
}

impl PartialOrd for CheapestListingValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CheapestListingValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.price.cmp(&other.price)
    }
}

#[derive(Debug, Default, Archive, RkyvDeserialize, RkyvSerialize, Clone)]
#[archive(check_bytes)]
pub struct CheapestListings {
    pub item_map: BTreeMap<ItemKey, CheapestListingValue>,
}

impl CheapestListings {
    /// Folds `listing` into the map. Returns the new stored value when the
    /// call changed the map — the key was absent, or the listing is strictly
    /// cheaper than what was stored — so callers can record floor moves.
    /// Ties keep the existing entry (and its world).
    fn add_listing<'a, T>(&mut self, listing: &'a T) -> Option<CheapestListingValue>
    where
        &'a T: Into<CheapestListingValue> + Into<ItemKey>,
    {
        let candidate: CheapestListingValue = listing.into();
        match self.item_map.entry(listing.into()) {
            Entry::Vacant(vacant) => {
                vacant.insert(candidate);
                Some(candidate)
            }
            Entry::Occupied(mut occupied) => {
                if candidate.price < occupied.get().price {
                    *occupied.get_mut() = candidate;
                    Some(candidate)
                } else {
                    None
                }
            }
        }
    }

    /// Drops `listing` if it is at or below the stored cheapest price, returning
    /// the key whose price now has to be re-read from the database.
    ///
    /// Deliberately synchronous and DB-free. This used to run the refill query
    /// itself, which meant the caller held a write lock across a Postgres
    /// round-trip — for the region selector, one lock covering every item in the
    /// region, held across one query per removed listing. Splitting the decision
    /// from the refill lets the caller batch the queries and issue them with no
    /// lock held.
    fn remove_if_cheapest(&mut self, listing: &ActiveListing) -> Option<ItemKey> {
        let key = ItemKey::from(listing);
        match self.item_map.entry(key) {
            // Only drop the entry when the removed listing is the one the price
            // came from; a dearer listing disappearing changes nothing.
            Entry::Occupied(entry) if listing.price_per_unit <= entry.get().price => {
                entry.remove();
                Some(key)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Archive, RkyvDeserialize, RkyvSerialize)]
#[archive(check_bytes)]
struct AnalyzerState {
    recent_sale_history: BTreeMap<i32, SaleHistory>,
    cheapest_items: BTreeMap<AnySelector, CheapestListings>,
}

/// Every key whose world-level floor differs between `old` and `new`, as
/// `resync` rows: present→absent is price 0, absent→present and price changes
/// carry the new price. Unchanged keys emit nothing, so a warm boot (map
/// restored from a fresh snapshot) is a handful of rows and a cold boot is
/// one row per key — the series' anchor.
fn floor_diff(
    old: &BTreeMap<ItemKey, CheapestListingValue>,
    new: &BTreeMap<ItemKey, CheapestListingValue>,
    world_id: i32,
    at: chrono::DateTime<Utc>,
) -> Vec<ultros_clickhouse::rows::FloorChangeRow> {
    use ultros_clickhouse::rows::{FloorChangeReason, FloorChangeRow};
    let mut rows = Vec::new();
    for (key, value) in new {
        if old.get(key).map(|v| v.price) != Some(value.price) {
            rows.push(FloorChangeRow::new(
                at,
                key.item_id,
                key.hq,
                world_id,
                value.price,
                FloorChangeReason::Resync,
            ));
        }
    }
    for key in old.keys() {
        if !new.contains_key(key) {
            rows.push(FloorChangeRow::new(
                at,
                key.item_id,
                key.hq,
                world_id,
                0,
                FloorChangeReason::Resync,
            ));
        }
    }
    rows
}

/// How long before a board read a change may be stamped and still be missing
/// from it. The stamp is set before the commit, which can wait for the disk.
const FLOOR_COMMIT_ALLOWANCE: Duration = Duration::minutes(2);

/// Per-world floors as ClickHouse currently holds them, in `floor_diff`'s
/// `old` shape. An emptied board (`price == 0`) carries no floor, so it is
/// absent here exactly like a key ClickHouse never saw.
fn floor_baseline(
    rows: impl IntoIterator<Item = ultros_clickhouse::floor_history::LatestFloor>,
) -> BTreeMap<i32, BTreeMap<ItemKey, CheapestListingValue>> {
    let mut baseline: BTreeMap<i32, BTreeMap<ItemKey, CheapestListingValue>> = BTreeMap::new();
    for row in rows {
        if row.price == 0 {
            continue;
        }
        baseline.entry(row.world_id).or_default().insert(
            ItemKey {
                item_id: row.item_id,
                hq: row.hq != 0,
            },
            CheapestListingValue {
                price: row.price as i32,
                world_id: row.world_id,
            },
        );
    }
    baseline
}

/// Resync rows for one world: `fresh` (just read from Postgres) against what
/// the sink already carries. The in-memory map is
/// only a stand-in when the sink could not answer — diffing against it is
/// what left keys without any row: the analyzer snapshot restores the map
/// before the boot rebuild, so the "cold boot writes every key" anchor never
/// fired in production and keys whose floor never moved stayed unknown.
///
/// `recorded` holds what the sink recorded by itself around that read (see
/// [`FloorSink::recorded_since`](ultros_clickhouse::backend::FloorSink)). `fresh`
/// may be older than that, so those floors stay as they are.
fn resync_rows(
    baseline: Option<&BTreeMap<i32, BTreeMap<ItemKey, CheapestListingValue>>>,
    recorded: &HashSet<(i32, i32, bool)>,
    current: &BTreeMap<ItemKey, CheapestListingValue>,
    fresh: &BTreeMap<ItemKey, CheapestListingValue>,
    world_id: i32,
    at: chrono::DateTime<Utc>,
) -> Vec<ultros_clickhouse::rows::FloorChangeRow> {
    static EMPTY: BTreeMap<ItemKey, CheapestListingValue> = BTreeMap::new();
    let old = match baseline {
        Some(worlds) => worlds.get(&world_id).unwrap_or(&EMPTY),
        None => current,
    };
    let mut rows = floor_diff(old, fresh, world_id, at);
    rows.retain(|r| !recorded.contains(&(world_id, r.item_id, r.hq != 0)));
    rows
}

/// One `floor_anchors` row per world for a resync whose diff ran against
/// ClickHouse's own baseline: once that diff is stored, a key with no
/// `floor_changes` row on the world had no listing there at `at`. A diff
/// against the in-memory map proves nothing about absent keys, so it anchors
/// nothing.
fn anchor_rows(
    baseline_from_sink: bool,
    worlds: impl IntoIterator<Item = i32>,
    at: chrono::DateTime<Utc>,
) -> Vec<ultros_clickhouse::rows::FloorAnchorRow> {
    if !baseline_from_sink {
        return Vec::new();
    }
    worlds
        .into_iter()
        .map(|world_id| ultros_clickhouse::rows::FloorAnchorRow {
            anchored_at: at,
            world_id,
        })
        .collect()
}

/// Estimate what an item will actually **sell** for on the target world.
///
/// This is intentionally the same formula the Flip Finder uses client-side
/// (`ultros-app/src/routes/analyzer.rs`): the recent-sale median, capped by
/// the world's current floor when there is one — you don't reliably sell
/// above the cheapest competing listing, nor above what the item has been
/// going for lately. On an empty board the median stands on its own.
///
/// It is *not* "what should I list at" — no undercut is applied, and an
/// empty board gets no scarcity bump. Both of those used to live here, and
/// they made `/api/v1/best_deals` (the home page's Top Opportunities card)
/// quote different gil than the analyzer table it links to. If a
/// lister-facing valuation is ever needed, add a separate function next to
/// this one rather than skewing it back.
fn estimate_sale_price(median_price: i32, current_listing_price: Option<i32>) -> i32 {
    match current_listing_price {
        Some(price) => median_price.min(price),
        None => median_price,
    }
}

/// Mirrors `ROI_DISPLAY_CEILING` in `ultros-app/src/analysis.rs`. A 1-gil buy
/// against a seven-figure sale yields an ROI in the millions of percent,
/// which is noise wearing a percentage sign.
const ROI_CEILING: f32 = 100_000.0;

/// Post-tax profit and ROI for buying at `cost` and reselling at
/// `est_sale_price`, matching the Flip Finder's default (taxed) math.
///
/// Returns `None` when `cost` is nonpositive: a 0-gil listing is bad data or
/// a trade-channel handoff, and dividing by it puts `inf`/`NaN` into an `f32`
/// that goes on the wire (serde_json encodes non-finite floats as `null`,
/// which then fails to deserialize into the client's `f32`).
fn flip_profit_and_roi(est_sale_price: i32, cost: i32) -> Option<(i32, f32)> {
    if cost <= 0 {
        return None;
    }
    let profit = ultros_calc::analysis::flip_profit(est_sale_price, cost, true);
    let roi = (profit as f32 / cost as f32 * 100.0).clamp(-ROI_CEILING, ROI_CEILING);
    Some((profit, roi))
}

/// Oldest snapshot we're willing to restore.
///
/// Restoring does **not** skip the database: `run_worker` always rebuilds the
/// cheapest map from `active_listing` and reloads sale history from Postgres
/// before serving either (cheapest first, then history; see `cheapest_ready`
/// and `initiated`). The age cap bounds how far a restored snapshot can differ
/// from what those reloads replace. Snapshots are written every 10 minutes and
/// on shutdown, so a gap past a couple of hours means the process was down.
///
/// Boot cost is the reloads, not the snapshot: a `cheapest_listings` group-by
/// over `active_listing` (~30 s in production) and the history load. The
/// history load reads the compact `recent_sale_history` projection once it is
/// seeded (seconds). Until then it falls back to ranking all of `sale_history`,
/// which took about an hour in production. Seed it with
/// `recent_sales_backfill --single-pass`.
const MAX_SNAPSHOT_AGE: Duration = Duration::hours(3);

/// Cadence for background periodic snapshots. Frequent enough that graceful
/// deploys almost always find a fresh snapshot on disk and skip writing on
/// SIGTERM.
const PERIODIC_SNAPSHOT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Delay before the first periodic snapshot after boot so a newly started
/// process writes a fresh snapshot promptly once initialized without churning
/// during rapid restart loops.
const INITIAL_SNAPSHOT_DELAY: std::time::Duration = std::time::Duration::from_secs(2 * 60);

/// Maximum age of an existing on-disk snapshot that lets SIGTERM skip writing
/// another snapshot when `recent_sale_history` projection is complete. Keeps
/// shutdown off the multi-second gzip write path when a verified periodic
/// snapshot is already intact on disk; the next boot reloads authoritative
/// sale history from Postgres with `pg_id` deduplication.
const SHUTDOWN_SNAPSHOT_MAX_AGE: Duration = Duration::minutes(20);

/// How long `history_worker` retains Postgres `pg_id`s loaded at startup to
/// deduplicate live sale events broadcast across the boot-to-live handoff.
const BOOT_SALE_DEDUP_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

/// Short-lived deduplication set bridging startup Postgres loads/reconciles
/// and the live `event_receivers.history` stream so a sale committed during
/// startup is never double-counted. Automatically clears and frees its memory
/// once `expires_at` passes.
struct BootSaleDedup {
    loaded_pg_ids: std::collections::HashSet<i32>,
    expires_at: tokio::time::Instant,
}

impl BootSaleDedup {
    fn new(loaded_pg_ids: std::collections::HashSet<i32>, ttl: std::time::Duration) -> Self {
        Self {
            loaded_pg_ids,
            expires_at: tokio::time::Instant::now() + ttl,
        }
    }

    fn is_active(&self) -> bool {
        self.loaded_pg_ids.capacity() > 0
    }

    fn clear(&mut self) {
        self.loaded_pg_ids.clear();
        self.loaded_pg_ids.shrink_to_fit();
    }

    /// Returns `true` when `pg_id` was already loaded from Postgres during
    /// startup and should be skipped by the live consumer.
    fn should_skip(&mut self, pg_id: i32, now: tokio::time::Instant) -> bool {
        if self.loaded_pg_ids.is_empty() {
            if self.loaded_pg_ids.capacity() > 0 {
                self.loaded_pg_ids.shrink_to_fit();
            }
            return false;
        }
        if now >= self.expires_at {
            self.clear();
            return false;
        }
        let skipped = self.loaded_pg_ids.remove(&pg_id);
        if skipped && self.loaded_pg_ids.is_empty() {
            self.loaded_pg_ids.shrink_to_fit();
        }
        skipped
    }
}

/// Drain any broadcast events already queued before the startup Postgres query
/// begins: ingest always commits to Postgres before broadcasting on the event
/// bus, so every pre-query event is already visible to the query.
fn drain_pending_history(
    rx: &mut crate::event::EventBus<ultros_api_types::websocket::SaleEventData>,
) {
    loop {
        match rx.try_recv() {
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(
                tokio::sync::broadcast::error::TryRecvError::Empty
                | tokio::sync::broadcast::error::TryRecvError::Closed,
            ) => break,
        }
    }
}

/// Metadata for a snapshot generation that this process either wrote cleanly
/// via [`snapshot::write`] + atomic rename or decoded cleanly via
/// [`snapshot::read`]. Used at shutdown to decide in O(1) `stat` time whether
/// a restorable snapshot is still intact on disk without decompressing during
/// SIGTERM.
#[derive(Clone, Debug)]
struct VerifiedSnapshot {
    path: PathBuf,
    timestamp: chrono::DateTime<Utc>,
    len: u64,
    modified: Option<SystemTime>,
}

/// Whether `file_name` is a finished snapshot, as opposed to the
/// `.partial-snapshot-*` temp file `serialize_state` renames from or any
/// stray `.part` suffix.
fn is_snapshot_name(file_name: &str) -> bool {
    file_name.starts_with("snapshot-")
        && (file_name.ends_with(".columns.gz")
            || file_name.ends_with(".bin.gz")
            || file_name.ends_with(".bin"))
}

/// Age of a snapshot from its filename, which `serialize_state` writes as
/// `snapshot-<unix seconds>.columns.gz` (or a legacy `.bin.gz`).
///
/// `None` means the name didn't match — callers treat that as "unknown age",
/// which is not the same as "fresh".
fn snapshot_age(file_name: &str, now: chrono::DateTime<Utc>) -> Option<Duration> {
    let timestamp: i64 = file_name
        .strip_prefix("snapshot-")?
        .split('.')
        .next()?
        .parse()
        .ok()?;
    Some(now - chrono::DateTime::from_timestamp(timestamp, 0)?)
}

/// Counts an event the analyzer had to drop, so a lookup miss shows up on
/// `/metrics` instead of only in the logs.
///
/// Every `cheapest_items` / `recent_sale_history` key is materialised once at
/// startup from `WorldCache`, which is itself built exactly once in `main` — and
/// on a cold database that build races the task that populates the world table
/// (see the comment above `WorldCache::new` in `main.rs`). A world the cache
/// missed is therefore absent from these maps *for the lifetime of the process*.
///
/// These lookups used to `.expect()`. In the history loop that is fatal in the
/// worst possible way: the panic unwinds the spawned task, so live sale ingestion
/// and the ClickHouse dual-write both stop for good while axum keeps serving
/// requests from a frozen cache — the process looks perfectly healthy. Dropping
/// one event costs one sale; panicking costs every sale from then on.
fn skipped_event(op: &'static str, reason: &'static str) {
    metrics::counter!(
        "ultros_analyzer_skipped_events_total",
        "op" => op,
        "reason" => reason,
    )
    .increment(1);
}

/// Build a short list of all the items in the game that we think would sell well.
/// Implemented as an easily cloneable Arc monster
#[derive(Clone)]
pub struct AnalyzerService {
    /// world_id -> TopSellers
    recent_sale_history: Arc<BTreeMap<i32, RwLock<SaleHistory>>>,
    /// Cheapest items get stored as any anyselector. Currently exists for WorldID/RegionID, but not datacenter.
    cheapest_items: Arc<BTreeMap<AnySelector, RwLock<CheapestListings>>>,
    /// Both maps are loaded: sale history and cheapest listings. Gates every
    /// read that touches sale history, and snapshot writes.
    initiated: Arc<AtomicBool>,
    /// The cheapest-listing map is loaded and live. Set before `initiated`,
    /// because the map comes from `active_listing` and does not depend on the
    /// sale-history load.
    cheapest_ready: Arc<AtomicBool>,
    /// Set while a bus-lag rebuild of [`Self::cheapest_items`] is running.
    ///
    /// Lag arrives in bursts — one overloaded moment yields many consecutive
    /// `Lagged` results — and every one of them wants the same full rebuild. This
    /// collapses a burst into a single pass instead of queueing one per drop.
    cheapest_resync_in_flight: Arc<AtomicBool>,
    cheapest_rebuild: Arc<rebuild::RebuildTracker>,
    /// Most recent snapshot generation verified by this process via a clean
    /// [`snapshot::write`] + atomic rename or [`snapshot::read`].
    last_verified_snapshot: Arc<Mutex<Option<VerifiedSnapshot>>>,
    /// Set once startup confirms Postgres `recent_sale_history` backfill is
    /// complete. Only then can SIGTERM safely skip writing a shutdown snapshot,
    /// because the next boot reconciles authoritative boards straight from the
    /// compact projection without any lossy merge.
    projection_complete: Arc<AtomicBool>,
    floors: Vec<Arc<dyn ultros_clickhouse::backend::FloorSink>>,
    analytics: Arc<dyn ultros_clickhouse::backend::MarketReads>,
}

impl std::fmt::Debug for AnalyzerService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalyzerService")
            .field("recent_sale_history", &self.recent_sale_history)
            .field("cheapest_items", &self.cheapest_items)
            .field("initiated", &self.initiated)
            .field("cheapest_ready", &self.cheapest_ready)
            .field("floor_sinks", &self.floors.len())
            .finish()
    }
}

impl AnalyzerService {
    /// Construct an in-memory [`AnalyzerService`] from pre-populated maps and an
    /// analytics backend without spawning background workers. Intended for
    /// tests across workspace crates.
    #[doc(hidden)]
    pub fn from_test_parts(
        recent_sale_history: BTreeMap<i32, SaleHistory>,
        cheapest_items: BTreeMap<AnySelector, CheapestListings>,
        initiated: bool,
        analytics: Arc<dyn ultros_clickhouse::backend::MarketReads>,
    ) -> Self {
        Self {
            recent_sale_history: Arc::new(
                recent_sale_history
                    .into_iter()
                    .map(|(k, v)| (k, RwLock::new(v)))
                    .collect(),
            ),
            cheapest_items: Arc::new(
                cheapest_items
                    .into_iter()
                    .map(|(k, v)| (k, RwLock::new(v)))
                    .collect(),
            ),
            initiated: Arc::new(AtomicBool::new(initiated)),
            cheapest_ready: Arc::new(AtomicBool::new(initiated)),
            cheapest_resync_in_flight: Arc::new(AtomicBool::new(false)),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics,
        }
    }

    /// Starts the analyzer and returns its shutdown completion handle. Await the
    /// handle after cancellation to finish ingestion and persist the final snapshot.
    pub async fn start_analyzer(
        ultros_db: UltrosDb,
        event_receivers: EventReceivers,
        world_cache: Arc<WorldCache>,
        floors: Vec<Arc<dyn ultros_clickhouse::backend::FloorSink>>,
        analytics: Arc<dyn ultros_clickhouse::backend::MarketReads>,
        token: CancellationToken,
    ) -> (Self, tokio::task::JoinHandle<()>) {
        tokio::fs::create_dir_all("analyzer-data")
            .await
            .expect("Unable to create directory for analyzer");
        let cheapest_items: BTreeMap<AnySelector, RwLock<CheapestListings>> = world_cache
            .get_inner_data()
            .iter()
            .flat_map(|(region, dcs)| {
                [AnySelector::Region(region.id)]
                    .into_iter()
                    .chain(dcs.iter().flat_map(|(dc, worlds)| {
                        [AnySelector::Datacenter(dc.id)]
                            .into_iter()
                            .chain(worlds.iter().map(|w| AnySelector::World(w.id)))
                    }))
            })
            .map(|s| (s, RwLock::default()))
            .collect();
        let cheapest_items = Arc::new(cheapest_items);
        let recent_sale_history = Arc::new(
            world_cache
                .get_inner_data()
                .iter()
                .flat_map(|(_, dcs)| dcs.iter().flat_map(|(_, w)| w.iter().map(|w| w.id)))
                .map(|w| (w, RwLock::default()))
                .collect::<BTreeMap<i32, RwLock<SaleHistory>>>(),
        );
        let temp = Self {
            recent_sale_history,
            cheapest_items,
            initiated: Arc::default(),
            cheapest_ready: Arc::default(),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors,
            analytics,
        };

        let task_self = temp.clone();
        let worker_token = token.clone();
        let worker = tokio::spawn(async move {
            task_self
                .run_worker(ultros_db, event_receivers, world_cache, worker_token)
                .await;
        });

        let task_self = temp.clone();
        let serialize_token = token;
        let shutdown = tokio::spawn(async move {
            let mut interval = tokio::time::interval_at(
                tokio::time::Instant::now() + INITIAL_SNAPSHOT_DELAY,
                PERIODIC_SNAPSHOT_INTERVAL,
            );
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = serialize_token.cancelled() => {
                        // The worker joins its history consumer before returning,
                        // so any fallback shutdown snapshot includes in-flight
                        // sale batches.
                        if let Err(e) = worker.await {
                            error!("Analyzer worker failed during shutdown: {e:?}");
                        }
                        task_self
                            .serialize_state_on_shutdown_in(
                                Path::new("analyzer-data"),
                                Utc::now(),
                            )
                            .await;
                        break;
                    }
                    _ = interval.tick() => {
                        if let Err(e) = task_self.serialize_state(false).await {
                            error!("Error serializing state {e:?}");
                        }
                    }
                }
            }
        });

        (temp, shutdown)
    }

    fn record_verified_snapshot(
        &self,
        path: PathBuf,
        timestamp: chrono::DateTime<Utc>,
        meta: &std::fs::Metadata,
    ) {
        let mut guard = self
            .last_verified_snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(VerifiedSnapshot {
            path,
            timestamp,
            len: meta.len(),
            modified: meta.modified().ok(),
        });
    }

    async fn has_verified_recent_snapshot_in(
        &self,
        directory: &Path,
        now: chrono::DateTime<Utc>,
        max_age: Duration,
    ) -> bool {
        let verified = self
            .last_verified_snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(verified) = verified else {
            return false;
        };
        if verified.path.parent() != Some(directory) {
            return false;
        }
        let age = now - verified.timestamp;
        if age < Duration::zero() || age > max_age {
            return false;
        }
        let Ok(meta) = fs::metadata(&verified.path).await else {
            return false;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() != verified.len {
            return false;
        }
        if let Some(expected_mtime) = verified.modified
            && meta.modified().ok() != Some(expected_mtime)
        {
            return false;
        }
        true
    }

    async fn serialize_state_on_shutdown_in(&self, directory: &Path, now: chrono::DateTime<Utc>) {
        if !self.initiated.load(Ordering::Relaxed) {
            info!("Analyzer not initialized, skipping shutdown snapshot");
            metrics::counter!(
                "ultros_analyzer_shutdown_snapshot_total",
                "outcome" => "skipped_uninitialized"
            )
            .increment(1);
            return;
        }
        if self.projection_complete.load(Ordering::Acquire)
            && self
                .has_verified_recent_snapshot_in(directory, now, SHUTDOWN_SNAPSHOT_MAX_AGE)
                .await
        {
            info!(
                max_age_minutes = SHUTDOWN_SNAPSHOT_MAX_AGE.num_minutes(),
                "skipping shutdown analyzer snapshot; verified recent snapshot exists on disk"
            );
            metrics::counter!(
                "ultros_analyzer_shutdown_snapshot_total",
                "outcome" => "skipped_recent"
            )
            .increment(1);
            return;
        }
        match self.serialize_state_in(directory, true).await {
            Ok(()) => {
                metrics::counter!(
                    "ultros_analyzer_shutdown_snapshot_total",
                    "outcome" => "written"
                )
                .increment(1);
            }
            Err(e) => {
                error!("Error serializing state on shutdown: {e:?}");
                metrics::counter!(
                    "ultros_analyzer_shutdown_snapshot_total",
                    "outcome" => "failed"
                )
                .increment(1);
            }
        }
    }

    async fn serialize_state(&self, is_shutdown: bool) -> Result<()> {
        self.serialize_state_in(Path::new("analyzer-data"), is_shutdown)
            .await
    }

    async fn serialize_state_in(&self, directory: &Path, is_shutdown: bool) -> Result<()> {
        if !self.initiated.load(Ordering::Relaxed) {
            info!("Analyzer not initialized, skipping serialization");
            return Ok(());
        }
        let started = std::time::Instant::now();
        let timestamp = Utc::now().timestamp();
        let filename = directory.join(format!("snapshot-{timestamp}.columns.gz"));
        // Write somewhere the restore path cannot see, then rename into place.
        //
        // `fs::write` straight to `filename` is not atomic, and the shutdown
        // snapshot is written from a SIGTERM handler racing Docker's stop
        // grace period: kill the process partway through and a half-written
        // `snapshot-<ts>.bin.gz` is left on disk with a *newer* name than
        // every good snapshot. The next boot picks it first and dies on
        // `Error decompressing file ...: unexpected end of file` (GlitchTip
        // #7217). A rename inside one directory is atomic, so a reader either
        // sees the whole file or does not see it at all.
        //
        // The temp name deliberately does not start with `snapshot-`:
        // `snapshot_age` parses everything up to the first `.`, so a
        // `snapshot-<ts>.bin.gz.part` would still look like a legitimate,
        // freshest-on-disk snapshot to the restore scan.
        let temp_filename = directory.join(format!(".partial-snapshot-{timestamp}.columns.gz"));
        let this = self.clone();
        let path = temp_filename.clone();
        let result = tokio::task::spawn_blocking(move || {
            snapshot::write(&path, &this.cheapest_items, &this.recent_sale_history)
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|result| result);
        let stats = match result {
            Ok(stats) => stats,
            Err(error) => {
                let _ = fs::remove_file(&temp_filename).await;
                return Err(error);
            }
        };
        fs::rename(&temp_filename, &filename).await?;
        if let Some(snapshot_ts) = chrono::DateTime::from_timestamp(timestamp, 0)
            && let Ok(meta) = fs::metadata(&filename).await
        {
            self.record_verified_snapshot(filename.clone(), snapshot_ts, &meta);
        }
        metrics::gauge!("ultros_analyzer_snapshot_uncompressed_bytes")
            .set(stats.uncompressed_bytes as f64);
        metrics::gauge!("ultros_analyzer_snapshot_compressed_bytes")
            .set(stats.compressed_bytes as f64);
        metrics::gauge!("ultros_analyzer_snapshot_write_duration_seconds")
            .set(started.elapsed().as_secs_f64());
        info!(
            ?filename,
            uncompressed_bytes = stats.uncompressed_bytes,
            compressed_bytes = stats.compressed_bytes,
            "wrote columnar analyzer snapshot"
        );
        if !is_shutdown {
            let mut dir = fs::read_dir(directory).await?;
            let mut entries = vec![];
            while let Ok(Some(entry)) = dir.next_entry().await {
                entries.push(entry);
            }
            // Only rotate real snapshots. Counting a leftover `.partial-*`
            // (from a kill between the write and the rename) toward the
            // keep-4 budget would evict a good snapshot in its place.
            entries.retain(|e| is_snapshot_name(&e.file_name().to_string_lossy()));
            if entries.len() > 4 {
                entries.sort_by_key(|x| x.file_name());
                for entry in entries.iter().take(entries.len() - 4) {
                    fs::remove_file(entry.path()).await?;
                }
            }
        }
        Ok(())
    }

    async fn try_restore_from_snapshot(&self) -> Option<chrono::DateTime<Utc>> {
        self.try_restore_from_snapshot_in(Path::new("analyzer-data"), Utc::now())
            .await
    }

    /// `now` is injected so the age check can be tested without sleeping.
    /// Returns the timestamp embedded in the restored snapshot's filename so
    /// the caller can backfill newer sales from Postgres.
    async fn try_restore_from_snapshot_in(
        &self,
        directory: &Path,
        now: chrono::DateTime<Utc>,
    ) -> Option<chrono::DateTime<Utc>> {
        let mut dir = match fs::read_dir(directory).await {
            Ok(dir) => dir,
            Err(_) => return None,
        };
        let mut entries = vec![];
        while let Ok(Some(entry)) = dir.next_entry().await {
            // A `.partial-snapshot-*` left over from a kill between the write
            // and the rename is by definition incomplete. Skipping it here is
            // belt-and-braces — `snapshot_age` would reject the name anyway —
            // but it keeps a torn file from being logged as a mystery every
            // boot.
            if is_snapshot_name(&entry.file_name().to_string_lossy()) {
                entries.push(entry);
            }
        }
        entries.sort_by_key(|x| x.file_name());
        for entry in entries.iter().rev() {
            let path = entry.path();

            // Filenames are `snapshot-<unix seconds>.<format>.gz`, so age comes
            // straight off the name — no stat, and no chance of a file copy
            // resetting mtime and making a stale snapshot look fresh.
            let file_name = entry.file_name();
            let age = match snapshot_age(&file_name.to_string_lossy(), now) {
                Some(age) => age,
                None => {
                    warn!(
                        ?path,
                        "snapshot filename has no parseable timestamp, ignoring"
                    );
                    metrics::counter!("ultros_analyzer_snapshot_rejected_total", "reason" => "unparseable_name").increment(1);
                    continue;
                }
            };
            if age < Duration::zero() {
                // A future-dated filename means clock skew or a file copied
                // from another machine. A negative age would sail straight
                // through the `> MAX_SNAPSHOT_AGE` check below no matter how
                // wrong the clock is, and would poison the age gauge with a
                // negative value — treat "from the future" like "unknown age":
                // skip this file and keep looking at older ones.
                warn!(
                    ?path,
                    age_seconds = age.num_seconds(),
                    "snapshot filename is dated in the future (clock skew?), ignoring"
                );
                metrics::counter!("ultros_analyzer_snapshot_rejected_total", "reason" => "future_dated")
                    .increment(1);
                continue;
            }
            if age > MAX_SNAPSHOT_AGE {
                // Entries are sorted by name, i.e. by timestamp, and we walk them
                // newest-first — so everything left is older still.
                warn!(
                    ?path,
                    age_hours = age.num_hours(),
                    max_age_hours = MAX_SNAPSHOT_AGE.num_hours(),
                    "newest analyzer snapshot is too old to serve as live data, \
                     falling back to a full database load"
                );
                metrics::counter!("ultros_analyzer_snapshot_rejected_total", "reason" => "too_old")
                    .increment(1);
                return None;
            }

            let read_path = path.clone();
            let state = match tokio::task::spawn_blocking(move || snapshot::read(&read_path))
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result)
            {
                Ok(state) => state,
                Err(error) => {
                    error!(?path, ?error, "error reading analyzer snapshot");
                    metrics::counter!("ultros_analyzer_snapshot_rejected_total", "reason" => "corrupt")
                        .increment(1);
                    continue;
                }
            };
            // Keep the snapshot round-trip self-contained, but only a successful
            // Postgres rebuild makes these prices ready to serve. Restoring an
            // old phantom minimum must not make it survive another deploy.
            for (key, value) in state.cheapest_items {
                if let Some(lock) = self.cheapest_items.get(&key) {
                    let mut write = lock.write().await;
                    *write = value;
                }
            }
            for (key, value) in state.recent_sale_history {
                if let Some(lock) = self.recent_sale_history.get(&key) {
                    let mut write = lock.write().await;
                    *write = value;
                }
            }
            let snapshot_ts = now - age;
            if let Ok(meta) = fs::metadata(&path).await {
                self.record_verified_snapshot(path.clone(), snapshot_ts, &meta);
            }
            info!(
                ?path,
                age_seconds = age.num_seconds(),
                "restored analyzer snapshot"
            );
            metrics::gauge!("ultros_analyzer_snapshot_age_seconds").set(age.num_seconds() as f64);
            return Some(snapshot_ts);
        }
        None
    }

    /// Rebuilds [`Self::cheapest_items`] from Postgres, replacing whatever is
    /// there.
    ///
    /// **Replacing rather than merging is the whole point.** `add_listing` keeps
    /// the `min` of the old and new price, so merging fresh data into a map
    /// holding a phantom minimum leaves the phantom in place — the stored price
    /// can only ever move down. Overwriting each selector wholesale is the only
    /// thing that clears one.
    ///
    /// Phantoms arise because a dropped `listings/remove` event is unrecoverable:
    /// `remove_listing` is the sole path that can raise a stored price, and it is
    /// gated on the removed listing being at-or-below the stored minimum. Once a
    /// too-low price is in the map, every later remove fails that gate. Bus lag
    /// dropped ~99k listing events in one week, so this is routine, not exotic.
    ///
    /// The map is built into plain (unlocked) maps first, so no lock is held
    /// across the DB stream and readers never observe a half-filled map.
    async fn rebuild_cheapest_from_db(
        &self,
        ultros_db: &UltrosDb,
        world_cache: &WorldCache,
    ) -> Result<(), anyhow::Error> {
        let rebuild = self.cheapest_rebuild.begin()?;
        // Pre-seed every selector so one that has lost all of its listings is
        // reset to empty rather than keeping stale entries.
        let mut fresh: BTreeMap<AnySelector, CheapestListings> = self
            .cheapest_items
            .keys()
            .map(|key| (*key, CheapestListings::default()))
            .collect();

        // The board as of now. Reading it takes many seconds, and listings change
        // meanwhile. Stamping the result with the time it was complete would put
        // it after those changes and undo them.
        let at = Utc::now();
        let mut listings = ultros_db.cheapest_listings().await?;
        while let Some(value) = listings.try_next().await? {
            // The database can hold listings for worlds this process'
            // `WorldCache` never saw — skip them rather than fail the rebuild.
            let Ok(world) = world_cache.lookup_selector(&AnySelector::World(value.world_id)) else {
                skipped_event("db_reload_listing", "unknown_world");
                continue;
            };
            let Some(region) = world_cache.get_region(&world) else {
                skipped_event("db_reload_listing", "unknown_region");
                continue;
            };
            if let Some(entry) = fresh.get_mut(&AnySelector::Region(region.id)) {
                entry.add_listing(&value);
            }
            for dc in world_cache.get_datacenters(&world).unwrap_or_default() {
                if let Some(entry) = fresh.get_mut(&AnySelector::Datacenter(dc.id)) {
                    entry.add_listing(&value);
                }
            }
            if let Some(entry) = fresh.get_mut(&AnySelector::World(value.world_id)) {
                entry.add_listing(&value);
            }
        }

        // A new sink may have a completely different baseline. Never use
        // another sink's successful diff to certify an anchor here.
        let mut targets = Vec::with_capacity(self.floors.len());
        for sink in &self.floors {
            let baseline =
                match tokio::time::timeout(std::time::Duration::from_secs(90), sink.latest()).await
                {
                    Ok(Ok(rows)) => Some(floor_baseline(rows)),
                    Ok(Err(error)) => {
                        warn!(
                            ?error,
                            sink = sink.name(),
                            "floor baseline unavailable, skipping anchor"
                        );
                        None
                    }
                    Err(_) => {
                        warn!(
                            sink = sink.name(),
                            "floor baseline timed out, skipping anchor"
                        );
                        None
                    }
                };
            metrics::counter!("ultros_analyzer_floor_resync_total",
                "baseline" => if baseline.is_some() { sink.name() } else { "memory" })
            .increment(1);
            // Ask after the baseline, so nothing that it has is missing here.
            let recorded = match sink
                .recorded_since((at - FLOOR_COMMIT_ALLOWANCE).timestamp())
                .await
            {
                Ok(recorded) => recorded,
                Err(error) => {
                    warn!(?error, sink = sink.name(), "floor resync skipped");
                    continue;
                }
            };
            targets.push((sink.clone(), baseline, recorded, Vec::new()));
        }
        let mut worlds = Vec::new();
        for (selector, mut listings) in fresh {
            if let Some(lock) = self.cheapest_items.get(&selector) {
                let mut current = lock.write().await;
                rebuild.preserve_live_changes(selector, &current, &mut listings);
                if let AnySelector::World(world_id) = selector {
                    for (_, baseline, recorded, rows) in &mut targets {
                        rows.extend(resync_rows(
                            baseline.as_ref(),
                            recorded,
                            &current.item_map,
                            &listings.item_map,
                            world_id,
                            at,
                        ));
                    }
                    worlds.push(world_id);
                }
                *current = listings;
            }
        }
        for (sink, baseline, _, rows) in targets {
            let anchors = anchor_rows(baseline.is_some(), worlds.clone(), at);
            if rows.is_empty() && anchors.is_empty() {
                continue;
            }
            // Publish off the hot path. A failed diff never certifies an
            // anchor. The next rebuild reads the sink again to repair drift.
            tokio::spawn(async move {
                let count = rows.len();
                if let Err(error) = sink.resync(rows, anchors).await {
                    metrics::counter!("ultros_floor_changes_bulk_failures_total",
                        "reason" => "insert_failed", "sink" => sink.name())
                    .increment(count as u64);
                    warn!(?error, sink = sink.name(), "floor resync failed");
                }
            });
        }
        Ok(())
    }

    fn observe_floor(&self, row: ultros_clickhouse::rows::FloorChangeRow) {
        for sink in &self.floors {
            sink.observe(&row);
        }
    }

    /// Kicks off a background [`Self::rebuild_cheapest_from_db`] after the bus
    /// dropped events, unless one is already running.
    ///
    /// Recovery has to be asynchronous: the caller is the listings consumer, and
    /// blocking it on a full rebuild would starve the very bus that just
    /// overflowed.
    fn schedule_cheapest_resync(&self, ultros_db: &UltrosDb, world_cache: &Arc<WorldCache>) {
        if self.cheapest_resync_in_flight.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = self.clone();
        let ultros_db = ultros_db.clone();
        let world_cache = world_cache.clone();
        tokio::spawn(async move {
            warn!("listings bus lagged; rebuilding cheapest-listing map from the database");
            metrics::counter!("ultros_analyzer_cheapest_resync_total", "trigger" => "bus_lag")
                .increment(1);
            if let Err(e) = this
                .rebuild_cheapest_from_db(&ultros_db, &world_cache)
                .await
            {
                error!(error = ?e, "cheapest-listing resync failed");
            }
            this.cheapest_resync_in_flight
                .store(false, Ordering::Release);
        });
    }

    async fn run_worker(
        &self,
        ultros_db: UltrosDb,
        mut event_receivers: EventReceivers,
        world_cache: Arc<WorldCache>,
        token: CancellationToken,
    ) {
        // Skip hydrating the gzipped disk snapshot on boot by default: neither
        // `cheapest_items` (`cheapest_ready = false`) nor `recent_sale_history`
        // (`initiated = false`) is served until Postgres finishes rebuilding
        // them below, so eagerly loading the snapshot into RAM only doubled
        // boot peak RSS (~+1.0 GiB) with unread data. Opt in via
        // `ULTROS_RESTORE_ANALYZER_SNAPSHOT=true` if a disk floor-diff fallback
        // is explicitly desired when ClickHouse is unreachable at boot.
        let restore_enabled = std::env::var("ULTROS_RESTORE_ANALYZER_SNAPSHOT")
            .ok()
            .is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            });
        let restored_snapshot = if restore_enabled {
            self.try_restore_from_snapshot().await.is_some()
        } else {
            false
        };
        // Cheapest listings come from `active_listing` alone, so they go live
        // as soon as they are rebuilt — before the (potentially much slower)
        // sale-history load. Rebuild on every boot, including when a snapshot
        // restored. While the projection was unseeded, the history load was a
        // full ranking of `sale_history` (~1 h in production), and `/cheapest`
        // waited behind it for no reason.
        loop {
            metrics::counter!("ultros_analyzer_cheapest_resync_total", "trigger" => "boot")
                .increment(1);
            let result = tokio::select! {
                _ = token.cancelled() => return,
                result = self.rebuild_cheapest_from_db(&ultros_db, &world_cache) => result,
            };
            match result {
                Ok(()) => break,
                Err(error) => error!(
                    ?error,
                    "analyzer cheapest-listing load failed; retrying before serving cheapest"
                ),
            }
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
            }
        }
        self.cheapest_ready.store(true, Ordering::Release);
        info!("cheapest listings primed; serving them while sale history loads");

        // Sale history loads and then streams in its own task, so the listings
        // consumer below keeps the now-live cheapest map current meanwhile.
        let history_token = token.child_token();
        let history_shutdown = history_token.clone();
        let history_service = self.clone();
        let history_db = ultros_db.clone();
        let mut history_rx = event_receivers.history;
        let history_worker = tokio::spawn(async move {
            let Some(loaded_pg_ids) = history_service
                .load_history_until_ready(
                    &history_db,
                    &mut history_rx,
                    restored_snapshot,
                    &history_token,
                )
                .await
            else {
                return;
            };
            history_service.initiated.store(true, Ordering::Release);
            info!("worker primed, now using live data");
            let mut boot_dedup = BootSaleDedup::new(loaded_pg_ids, BOOT_SALE_DEDUP_WINDOW);
            let dedup_expiry = tokio::time::sleep_until(boot_dedup.expires_at);
            tokio::pin!(dedup_expiry);
            loop {
                tokio::select! {
                    _ = history_token.cancelled() => {
                        break;
                    }
                    _ = &mut dedup_expiry, if boot_dedup.is_active() => {
                        // Proactively free startup `pg_id` set even if no
                        // live sales arrive after the handoff window.
                        boot_dedup.clear();
                    }
                    history = history_rx.recv() => {
                        match handle_bus_recv("history", history) {
                            BusRecv::Msg(history) => match history {
                                crate::event::EventType::Remove(_) => {}
                                crate::event::EventType::Add(sales) => {
                                    let now = tokio::time::Instant::now();
                                    for (sale, _) in sales.sales.iter() {
                                        if boot_dedup.should_skip(sale.id, now) {
                                            continue;
                                        }
                                        history_service.add_sale(sale).await;
                                    }
                                }
                                crate::event::EventType::Update(_) => {}
                            },
                            // In-memory recent sale history missed events on
                            // the broadcast bus. ClickHouse `sales` is
                            // unaffected because it drains durably from
                            // Postgres `clickhouse_sale_outbox`.
                            BusRecv::Lagged => {
                                metrics::counter!("ultros_analyzer_history_recovery_required_total")
                                    .increment(1);
                                warn!("sale history bus lagged; in-memory analyzer history missed events");
                            }
                            // recv() on a closed bus returns instantly forever;
                            // looping here would hot-spin and emit one warn per
                            // iteration. Only happens at shutdown, when the
                            // cancellation arm above races us to the exit.
                            BusRecv::Closed => break,
                        }
                    }
                }
            }
        });
        loop {
            tokio::select! {
                _ = token.cancelled() => {
                    break;
                }
                listings = event_receivers.listings.recv() => {
                    match handle_bus_recv("listings", listings) {
                        BusRecv::Msg(listings) => match listings {
                            crate::event::EventType::Remove(remove) => {
                                let region = if let Some(region) = remove
                                    .listings
                                    .iter()
                                    .flat_map(|(w, _)| {
                                        world_cache
                                            .lookup_selector(&AnySelector::World(w.world_id))
                                            .map(|w| world_cache.get_region(&w))
                                    })
                                    .flatten()
                                    .next()
                                {
                                    region.id
                                } else {
                                    continue;
                                };
                                self.remove_listings(region, remove, &world_cache, &ultros_db)
                                    .await;
                            }
                            crate::event::EventType::Add(add) => {
                                self.add_listings(&add.listings, &world_cache).await;
                            }
                            // Nothing publishes `Update` on the listings bus; the
                            // sales arm treats it as a no-op and this used to be
                            // `todo!()`, i.e. a panic that would take the whole
                            // analyzer down if anything ever started to.
                            crate::event::EventType::Update(_) => {}
                        },
                        // Still live, positioned at the oldest survivor — but the
                        // skipped events are gone for good. A dropped remove
                        // strands a phantom minimum that no later event can clear,
                        // so recover by rebuilding the map from Postgres.
                        BusRecv::Lagged => {
                            self.schedule_cheapest_resync(&ultros_db, &world_cache)
                        }
                        // recv() on a closed bus returns instantly forever;
                        // looping here would hot-spin and emit one warn per
                        // iteration. Only happens at shutdown, when the
                        // cancellation arm above races us to the exit.
                        BusRecv::Closed => break,
                    }
                }
            }
        }
        history_shutdown.cancel();
        if let Err(error) = history_worker.await {
            error!(?error, "sale history worker failed during shutdown");
        }
    }

    /// Reload authoritative sale history (with `pg_id`s) until it succeeds.
    /// Returns `None` only when `token` is cancelled first.
    ///
    /// Always runs, snapshot or not. It reads the compact
    /// `recent_sale_history` projection when that is complete, or `sale_history`
    /// otherwise. This guarantees zero lost sales across skipped shutdown
    /// snapshots, crashes, or pre-backfill deploys, while populating the
    /// `pg_id`s used for idempotent live handoff.
    async fn load_history_until_ready(
        &self,
        ultros_db: &UltrosDb,
        history_rx: &mut crate::event::EventBus<ultros_api_types::websocket::SaleEventData>,
        restored_snapshot: bool,
        token: &CancellationToken,
    ) -> Option<std::collections::HashSet<i32>> {
        loop {
            // Drain events broadcast before our Postgres query starts so
            // already-committed sales are not replayed after the query.
            drain_pending_history(history_rx);
            let load = async {
                let (projection_complete, stream) = ultros_db
                    .last_n_sales_with_ids(SALE_HISTORY_SIZE as i32)
                    .await?;
                self.projection_complete
                    .store(projection_complete, Ordering::Release);
                let (history, pg_ids, loaded) = rebuild::load_history_with_ids(
                    self.recent_sale_history.keys().copied(),
                    stream,
                )
                .await?;
                for (world, history) in history {
                    *self.recent_sale_history[&world].write().await = history;
                }
                info!(
                    loaded_sales = loaded,
                    projection_complete,
                    restored_snapshot,
                    "loaded authoritative analyzer sale history"
                );
                anyhow::Ok(pg_ids)
            };
            let result = tokio::select! {
                _ = token.cancelled() => return None,
                result = load => result,
            };
            match result {
                Ok(pg_ids) => return Some(pg_ids),
                Err(error) => error!(
                    ?error,
                    "analyzer sale-history load failed; retrying before serving sale data"
                ),
            }
            tokio::select! {
                _ = token.cancelled() => return None,
                _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
            }
        }
    }

    pub async fn get_trends(&self, world_id: i32) -> Option<AnalyzerQueryResult<TrendsData>> {
        if !self.initiated.load(Ordering::Relaxed) {
            return None;
        }

        let sale_history_map = self.recent_sale_history.get(&world_id)?.read().await;
        let cheapest_listings = self
            .cheapest_items
            .get(&AnySelector::World(world_id))?
            .read()
            .await;

        let mut high_velocity = Vec::new();
        let mut rising_price = Vec::new();
        let mut falling_price = Vec::new();
        let now = Utc::now().naive_utc();

        for (key, sales) in &sale_history_map.item_map {
            // calculate velocity
            // sales per week
            // we have up to 6 sales
            // time range = oldest to newest (or now)
            if sales.is_empty() {
                continue;
            }

            // Filter out sales older than 30 days to keep "trends" relevant
            let count = sales
                .iter()
                .take_while(|s| (now - s.sale_date).num_days() < 30)
                .count();

            if count < 2 {
                continue;
            }

            let recent_sales = &sales[0..count];
            let newest = recent_sales.first()?;
            let oldest = recent_sales.last()?;
            let days_diff = (newest.sale_date - oldest.sale_date).num_days().max(1) as f32;
            let sales_count = recent_sales.len() as f32;
            let sales_per_week = (sales_count / days_diff) * 7.0;

            let avg_price = recent_sales
                .iter()
                .map(|s| s.price_per_item as f32)
                .sum::<f32>()
                / sales_count;

            // Calculate Standard Deviation
            let variance = recent_sales
                .iter()
                .map(|s| {
                    let diff = s.price_per_item as f32 - avg_price;
                    diff * diff
                })
                .sum::<f32>()
                / sales_count;
            let std_dev = variance.sqrt();

            if let Some(cheapest) = cheapest_listings.item_map.get(key) {
                let price_diff_ratio = cheapest.price as f32 / avg_price;

                let trend_item = TrendItem {
                    item_id: key.item_id,
                    hq: key.hq,
                    price: cheapest.price,
                    world_id,
                    average_sale_price: avg_price,
                    sales_per_week,
                    // Pass-1 defaults; enriched below if deep_scan succeeds.
                    vwap_30d: 0,
                    price_percentile_30d: 0,
                    confidence_band: ultros_api_types::trends::ConfidenceBand::Unknown,
                    sample_size_30d: 0,
                    launder_suspicion: 0.0,
                    // v2 fields: legacy v1 path leaves these zeroed —
                    // only the v2 codepath (`get_trends_v2`) populates them.
                    window_days: 0,
                    vwap_window: 0,
                    sales_in_window: 0,
                    unit_volume_window: 0,
                    gil_volume_window: 0,
                    sales_per_day: 0.0,
                    pct_change_window: 0.0,
                    sparkline_24h: Vec::new(),
                };

                if sales_per_week > 10.0 {
                    high_velocity.push(trend_item.clone());
                }

                // Rising: Current price is significantly higher than average (using SD or fixed ratio)
                // Use 1.5 ratio OR > 2 SDs if SD is significant relative to price
                // If SD is small, 1.5 ratio is safer. If SD is huge, 1.5 ratio might be within noise.
                // Let's keep 1.5 ratio as a base, but maybe refine it?
                // Actually, let's use SD if available and meaningful.
                // If price > avg + 1.0 * SD (and ratio > 1.2), it's rising.
                // But to keep it simple and consistent with "Rising Prices" meaning "Buy Low Sell High later" or "Market Spiking":
                // If we want to find "Rising" markets to maybe invest in? No, usually "Rising" means "Don't buy now".
                // Or does it mean "It's trending up, buy now before it goes higher"?
                // Let's stick to the previous logic but maybe make it a bit more statistically sound if possible.
                // For now, I'll stick to the requested improvement: Use Standard Deviation.

                // If price is > 2 standard deviation above average, and at least 20% higher.
                if (cheapest.price as f32 > avg_price + (2.0 * std_dev)) && price_diff_ratio > 1.2 {
                    rising_price.push(trend_item.clone());
                }
                // Falling: Price < 2 SD below average, and at least 20% lower.
                else if (cheapest.price as f32) < (avg_price - (2.0 * std_dev))
                    && price_diff_ratio < 0.8
                {
                    falling_price.push(trend_item.clone());
                }
            }
        }

        // ⚡ Bolt: Optimization: Use select_nth_unstable_by before sorting to extract the top N elements.
        // This reduces time complexity from O(N log N) (full sort) to O(N) (partial select) + O(k log k)
        // (sorting the selected subset, where k=50).
        let cmp_velocity = |a: &TrendItem, b: &TrendItem| {
            b.sales_per_week
                .partial_cmp(&a.sales_per_week)
                .unwrap_or(std::cmp::Ordering::Equal)
        };
        if high_velocity.len() > 50 {
            high_velocity.select_nth_unstable_by(50, cmp_velocity);
            high_velocity.truncate(50);
        }
        high_velocity.sort_unstable_by(cmp_velocity);

        // ⚡ Bolt: Optimization: Use select_nth_unstable_by to avoid O(N log N) sorting.
        let cmp_rising = |a: &TrendItem, b: &TrendItem| {
            (b.price as f32 / b.average_sale_price)
                .partial_cmp(&(a.price as f32 / a.average_sale_price))
                .unwrap_or(std::cmp::Ordering::Equal)
        };
        if rising_price.len() > 50 {
            rising_price.select_nth_unstable_by(50, cmp_rising);
            rising_price.truncate(50);
        }
        rising_price.sort_unstable_by(cmp_rising);

        // ⚡ Bolt: Optimization: Use select_nth_unstable_by to avoid O(N log N) sorting.
        let cmp_falling = |a: &TrendItem, b: &TrendItem| {
            (a.price as f32 / a.average_sale_price)
                .partial_cmp(&(b.price as f32 / b.average_sale_price))
                .unwrap_or(std::cmp::Ordering::Equal)
        };
        if falling_price.len() > 50 {
            falling_price.select_nth_unstable_by(50, cmp_falling);
            falling_price.truncate(50);
        }
        falling_price.sort_unstable_by(cmp_falling);

        // === Phase 2 deep-scan enrichment for trends ===
        //
        // Each bucket holds up to 50 items, all on `world_id`. One batch
        // query covers all three buckets at once via a deduplicated request
        // list, then we re-walk the buckets to attach the data.
        let mut scan_req: Vec<(i32, u8, i32)> = high_velocity
            .iter()
            .chain(rising_price.iter())
            .chain(falling_price.iter())
            .map(|t| (t.item_id, t.hq as u8, world_id))
            .collect();
        scan_req.sort_unstable();
        scan_req.dedup();

        let (scan_by_key, degraded): (
            std::collections::HashMap<(i32, u8, i32), ultros_clickhouse::queries::DeepScan>,
            bool,
        ) = match self.analytics.deep_scan_batch(30, &scan_req).await {
            Ok(rows) => (
                rows.into_iter()
                    .map(|d| ((d.item_id, d.hq, d.world_id), d))
                    .collect(),
                false,
            ),
            Err(e) => {
                tracing::warn!(error = ?e, world_id, "deep-scan enrichment unavailable for trends");
                (std::collections::HashMap::new(), true)
            }
        };

        let enrich = |t: &mut TrendItem| {
            if let Some(d) = scan_by_key.get(&(t.item_id, t.hq as u8, t.world_id)) {
                t.vwap_30d = d.vwap as i32;
                t.price_percentile_30d = d.price_percentile(t.price as u32);
                t.confidence_band = d.confidence_band();
                t.sample_size_30d = d.sample_size;
                t.launder_suspicion = d.launder_suspicion_pct;
            }
        };
        for t in high_velocity.iter_mut() {
            enrich(t);
        }
        for t in rising_price.iter_mut() {
            enrich(t);
        }
        for t in falling_price.iter_mut() {
            enrich(t);
        }

        // Drop Unusable from all three buckets — these are launder-polluted
        // items where the Pass-1 trend classification is meaningless.
        let drop_unusable = |v: &mut Vec<TrendItem>| {
            v.retain(|t| {
                !matches!(
                    t.confidence_band,
                    ultros_api_types::trends::ConfidenceBand::Unusable
                )
            })
        };
        drop_unusable(&mut high_velocity);
        drop_unusable(&mut rising_price);
        drop_unusable(&mut falling_price);

        Some(AnalyzerQueryResult {
            data: TrendsData {
                items: vec![],
                high_velocity,
                rising_price,
                falling_price,
            },
            degraded,
        })
    }

    /// CH-backed Trends page data source.
    ///
    /// Replaces the 6-sample in-memory bucketing in `get_trends` with
    /// real per-window aggregates from `item_stats_window`. One DB
    /// roundtrip via `deep_scan_batch`, one via `sparklines_batch`. Rows
    /// without CH coverage are dropped — the Trends page is by
    /// definition only useful for items the rollup knows about.
    pub async fn get_trends_v2(
        &self,
        world_id: i32,
        window_days: u16,
        include_suspicious: bool,
    ) -> Option<AnalyzerQueryResult<Vec<TrendItem>>> {
        if !self.initiated.load(Ordering::Relaxed) {
            return None;
        }
        let sale_lock = self.recent_sale_history.get(&world_id)?;
        let cheapest_lock = self.cheapest_items.get(&AnySelector::World(world_id))?;

        // Snapshot each map under its own brief read lock — never holding both
        // locks at once, and dropping both before any sorting or ClickHouse I/O
        // so live listing and sale ingest writers are not starved.
        let cheapest_entries: Vec<(ItemKey, i32)> = {
            let cheapest = cheapest_lock.read().await;
            cheapest
                .item_map
                .iter()
                .map(|(&key, value)| (key, value.price))
                .collect()
        };
        if cheapest_entries.is_empty() {
            return Some(AnalyzerQueryResult {
                data: Vec::new(),
                degraded: false,
            });
        }

        // Both `cheapest_entries` and `sale_history.item_map` are sorted by
        // `ItemKey`, so a linear merge-join collects every candidate without
        // 30k BTree lookups while holding the read lock.
        let raw_candidates: Vec<TrendCandidate> = {
            let sale_history = sale_lock.read().await;
            let mut raw = Vec::with_capacity(cheapest_entries.len());
            let mut sales_iter = sale_history.item_map.iter().peekable();
            for &(key, _) in &cheapest_entries {
                while let Some(&(sale_key, _)) = sales_iter.peek() {
                    if *sale_key < key {
                        sales_iter.next();
                    } else {
                        break;
                    }
                }
                let buffered = match sales_iter.peek() {
                    Some(&(sale_key, sales)) if *sale_key == key => Some(sales),
                    _ => None,
                };
                raw.push(TrendCandidate {
                    item_id: key.item_id,
                    hq: key.hq,
                    // `SaleHistory::add_sale` keeps the buffer sorted
                    // newest-first, so the head is the latest sale.
                    last_sale: buffered.and_then(|s| s.first()).map(|s| s.sale_date),
                    buffered_sales: buffered.map_or(0, |s| s.len() as u8),
                });
            }
            raw
        };

        // Build the request tuple list from the items the cheapest map
        // knows about on this world, capped to a sane upper bound so a
        // world with tens of thousands of listings doesn't blow up the
        // SQL. Which items make the cut is a real decision rather than a
        // truncation: the map is keyed on item id, so taking the first N
        // would ask only about the N lowest ids in the game. Run the 30k-item
        // selection off the async worker threads.
        const MAX_TUPLES: usize = 1500;
        let (prices, requests) = tokio::task::spawn_blocking(move || {
            let candidates = select_trend_candidates(raw_candidates, MAX_TUPLES);
            let mut prices = BTreeMap::new();
            let mut requests = Vec::with_capacity(candidates.len());
            for candidate in candidates {
                let key = ItemKey {
                    item_id: candidate.item_id,
                    hq: candidate.hq,
                };
                if let Ok(idx) = cheapest_entries.binary_search_by_key(&key, |(k, _)| *k) {
                    prices.insert(key, cheapest_entries[idx].1);
                }
                requests.push((candidate.item_id, candidate.hq as u8, world_id));
            }
            requests.sort_unstable();
            requests.dedup();
            (prices, requests)
        })
        .await
        .ok()?;

        if requests.is_empty() {
            return Some(AnalyzerQueryResult {
                data: Vec::new(),
                degraded: false,
            });
        }

        // One analytics call to pull the window aggregates.
        let scans = match self.analytics.deep_scan_batch(window_days, &requests).await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(error = ?e, world_id, window_days, "trends v2 deep_scan_batch failed");
                return Some(AnalyzerQueryResult {
                    data: Vec::new(),
                    degraded: true,
                });
            }
        };

        let filter = if include_suspicious {
            ultros_clickhouse::ResaleQualityFilter::show_all()
        } else {
            ultros_clickhouse::ResaleQualityFilter::default()
        };

        let mut items: Vec<TrendItem> = scans
            .iter()
            .filter(|d| filter.keep(Some(d)))
            .filter_map(|d| {
                // Skip rows where the rollup ran but produced an empty
                // window (no sales in the period). The FE renders these
                // as noise; honest empty buckets aren't "trends" to
                // surface.
                if d.sample_size == 0 || d.vwap == 0 {
                    return None;
                }
                let key = ItemKey {
                    item_id: d.item_id,
                    hq: d.hq != 0,
                };
                let cheapest_price = *prices.get(&key)?;
                let window_days_f32 = (window_days as f32).max(1.0);
                let sales_per_day = d.cleaned_sample_size as f32 / window_days_f32;
                let pct_change_window = if d.vwap > 0 {
                    (cheapest_price as f32 - d.vwap as f32) / d.vwap as f32 * 100.0
                } else {
                    0.0
                };

                Some(TrendItem {
                    item_id: d.item_id,
                    hq: d.hq != 0,
                    price: cheapest_price,
                    world_id,
                    // Legacy fields — set to sensible v2 equivalents so
                    // the FE that reads the old field also gets a value
                    // if someone forgot to switch.
                    average_sale_price: d.vwap as f32,
                    sales_per_week: sales_per_day * 7.0,
                    vwap_30d: if window_days == 30 { d.vwap as i32 } else { 0 },
                    price_percentile_30d: if window_days == 30 {
                        d.price_percentile(cheapest_price as u32)
                    } else {
                        0
                    },
                    confidence_band: d.confidence_band(),
                    sample_size_30d: d.sample_size,
                    launder_suspicion: d.launder_suspicion_pct,
                    // v2 fields.
                    window_days,
                    vwap_window: d.vwap as i32,
                    sales_in_window: d.cleaned_sample_size,
                    unit_volume_window: d.unit_volume,
                    gil_volume_window: d.gil_volume,
                    sales_per_day,
                    pct_change_window,
                    sparkline_24h: Vec::new(),
                })
            })
            .collect();

        // Default sort: units traded descending — the most useful
        // initial view ("what's actually moving"). FE applies further
        // sort/filter locally. Partition and truncate to the surviving top 500
        // BEFORE fetching sparklines so ClickHouse only aggregates sparklines
        // for items that are actually returned.
        // ⚡ Bolt: Optimization: Use select_nth_unstable_by to avoid O(N log N) sorting.
        const MAX_TREND_ITEMS: usize = 500;
        let cmp_unit_volume = |a: &TrendItem, b: &TrendItem| {
            b.unit_volume_window
                .cmp(&a.unit_volume_window)
                .then_with(|| a.item_id.cmp(&b.item_id))
                .then_with(|| a.hq.cmp(&b.hq))
        };
        if items.len() > MAX_TREND_ITEMS {
            items.select_nth_unstable_by(MAX_TREND_ITEMS, cmp_unit_volume);
            items.truncate(MAX_TREND_ITEMS);
        }
        items.sort_unstable_by(cmp_unit_volume);

        if items.is_empty() {
            return Some(AnalyzerQueryResult {
                data: items,
                degraded: false,
            });
        }

        let mut spark_req: Vec<(i32, u8, i32)> = items
            .iter()
            .map(|item| (item.item_id, item.hq as u8, item.world_id))
            .collect();
        spark_req.sort_unstable();
        spark_req.dedup();

        let (sparks, degraded) = match self.analytics.sparklines_batch(&spark_req, 24).await {
            Ok(rows) => (rows, false),
            Err(e) => {
                tracing::warn!(error = ?e, world_id, window_days, "trends v2 sparklines_batch failed");
                (Vec::new(), true)
            }
        };
        let spark_by_key: std::collections::HashMap<(i32, u8, i32), Vec<u32>> = sparks
            .into_iter()
            .map(|s| ((s.item_id, s.hq, s.world_id), s.points))
            .collect();

        for item in &mut items {
            item.sparkline_24h = spark_by_key
                .get(&(item.item_id, item.hq as u8, item.world_id))
                .cloned()
                .unwrap_or_else(|| vec![0; 24]);
        }

        Some(AnalyzerQueryResult {
            data: items,
            degraded,
        })
    }

    pub async fn get_best_resale(
        &self,
        world_id: i32,
        region_id: i32,
        resale_options: ResaleOptions,
        world_cache: &Arc<WorldCache>,
    ) -> Option<AnalyzerQueryResult<Vec<ResaleStats>>> {
        if !self.initiated.load(Ordering::Relaxed) {
            return None;
        }
        let datacenter_filters_worlds = resale_options.filter_datacenter.and_then(|w| {
            world_cache
                .lookup_selector(&AnySelector::Datacenter(w))
                .ok()
                .and_then(|w| world_cache.get_all_worlds_in(&w))
        });
        let sale_lock = self.recent_sale_history.get(&world_id)?;
        let region_lock = self.cheapest_items.get(&AnySelector::Region(region_id))?;
        let world_lock = self.cheapest_items.get(&AnySelector::World(world_id))?;

        // Snapshot each map under its own brief read lock so live Universalis
        // listing/sale writers are never starved across a 30k-40k item scan
        // and no two locks are ever held simultaneously.
        let raw_sales: Vec<(ItemKey, arrayvec::ArrayVec<SaleSummary, SALE_HISTORY_SIZE>)> = {
            let sale = sale_lock.read().await;
            sale.item_map
                .iter()
                .map(|(&item, values)| (item, values.clone()))
                .collect()
        };
        if raw_sales.is_empty() {
            return Some(AnalyzerQueryResult {
                data: Vec::new(),
                degraded: false,
            });
        }
        let region_entries: Vec<(ItemKey, CheapestListingValue)> = {
            let region = region_lock.read().await;
            region
                .item_map
                .iter()
                .map(|(&item, &cheapest)| (item, cheapest))
                .collect()
        };
        if region_entries.is_empty() {
            return Some(AnalyzerQueryResult {
                data: Vec::new(),
                degraded: false,
            });
        }
        let world_entries: Vec<(ItemKey, i32)> = {
            let sale_world_listings = world_lock.read().await;
            sale_world_listings
                .item_map
                .iter()
                .map(|(&item, cheapest)| (item, cheapest.price))
                .collect()
        };

        let include_suspicious = resale_options.include_suspicious;
        let now = Utc::now().naive_utc();
        // Offload the 3-way sorted merge-join, median/velocity math, vendor
        // lookups, eligibility checks, and top-200 selection onto Tokio's
        // blocking pool so async worker threads stay responsive.
        let mut possible_sales = tokio::task::spawn_blocking(move || {
            // Eligibility runs here, inside the join, so it is applied *before*
            // the DEEP_SCAN_TOP_N truncation below. Filtering after the
            // truncation would leave the deep-scan budget being spent on
            // laundering rows — the original bug in a subtler form.
            let policy = crate::resale_eligibility::EligibilityPolicy {
                min_velocity_per_day: resale_options.min_velocity_per_day,
                min_buffer_sales: resale_options.min_buffer_sales,
                max_roi: resale_options.max_roi,
            };
            let game_data = xiv_gen_db::data();
            let mut possible_sales = Vec::new();
            let mut sales_idx = 0usize;
            let mut world_idx = 0usize;

            for (item_key, cheapest_price) in region_entries {
                if let Some(filter_world) = resale_options.filter_world
                    && cheapest_price.world_id != filter_world
                {
                    continue;
                }
                if let Some(dc) = datacenter_filters_worlds.as_ref()
                    && !dc.contains(&cheapest_price.world_id)
                {
                    continue;
                }

                while sales_idx < raw_sales.len() && raw_sales[sales_idx].0 < item_key {
                    sales_idx += 1;
                }
                let Some((_, values)) = raw_sales.get(sales_idx).filter(|(k, _)| *k == item_key)
                else {
                    continue;
                };

                while world_idx < world_entries.len() && world_entries[world_idx].0 < item_key {
                    world_idx += 1;
                }
                let current_cheapest_on_sale_world = world_entries
                    .get(world_idx)
                    .filter(|(k, _)| *k == item_key)
                    .map(|(_, price)| *price);

                let sold_within = SoldWithin::calculate(values.iter(), now);
                if let Some(sold) = resale_options.filter_sale.as_ref() {
                    let keep = sold
                        .partial_cmp(&sold_within)
                        .map(|c| c.is_gt() || c.is_eq())
                        .unwrap_or(true);
                    if !keep {
                        continue;
                    }
                }

                let mut prices: smallvec::SmallVec<[i32; SALE_HISTORY_SIZE]> = values
                    .iter()
                    .filter(|sale| {
                        resale_options
                            .filter_sale
                            .as_ref()
                            .map(|sale_within| {
                                let sale_within = Duration::from(sale_within);
                                now.signed_duration_since(sale.sale_date).lt(&sale_within)
                            })
                            .unwrap_or(true)
                    })
                    .map(|sale| sale.price_per_item)
                    .collect();
                if prices.is_empty() {
                    continue;
                }
                let Some(&price_low) = prices.iter().min() else {
                    continue;
                };
                let Some(&price_high) = prices.iter().max() else {
                    continue;
                };
                // Lower-middle median: the upper-middle pick resolves a
                // two-sale laundering pair to the higher of the two.
                // ⚡ Bolt: Optimization: Use select_nth_unstable instead of sort_unstable for median calculation.
                // This reduces time complexity from O(N log N) to O(N).
                let median = crate::resale_eligibility::conservative_median(&mut prices);

                // Velocity uses the whole buffer, not the filtered window: it
                // is a rate estimate, and `sold_within` already carries the
                // windowed view.
                let span_days = values
                    .iter()
                    .map(|s| s.sale_date)
                    .min()
                    .map(|oldest| now.signed_duration_since(oldest).num_seconds() as f32 / 86_400.0)
                    .unwrap_or(0.0);
                let velocity_per_day =
                    crate::resale_eligibility::velocity_per_day(values.len(), span_days);
                let buffer_sale_count = values.len().min(u8::MAX as usize) as u8;

                let est_sale_price = estimate_sale_price(median, current_cheapest_on_sale_world);
                // Drop rows whose buy price is nonpositive rather than
                // emitting an inf/NaN ROI.
                let Some((profit, return_on_investment)) =
                    flip_profit_and_roi(est_sale_price, cheapest_price.price)
                else {
                    continue;
                };
                if let Some(min_profit) = resale_options.minimum_profit
                    && profit <= min_profit
                {
                    continue;
                }

                // Eligibility judges the pre-tax list price against the
                // vendor anchor (that is the price a laundering listing
                // actually claims) but the post-tax ROI, since that is the
                // figure both this card and the Flip Finder display.
                let vendor_price = game_data
                    .items
                    .get(&xiv_gen::ItemId(item_key.item_id))
                    .map(|i| i.price_mid)
                    .unwrap_or(0);
                if !policy.accepts(&crate::resale_eligibility::Candidate {
                    est_sale_price,
                    return_on_investment,
                    velocity_per_day,
                    buffer_sale_count,
                    vendor_price,
                }) {
                    continue;
                }

                possible_sales.push(ResaleStats {
                    profit,
                    item_id: item_key.item_id,
                    hq: item_key.hq,
                    return_on_investment,
                    buy_price: cheapest_price.price,
                    est_sale_price,
                    world_id: cheapest_price.world_id,
                    sold_within,
                    velocity_per_day,
                    buffer_sale_count,
                    recent_price_low: price_low,
                    recent_price_high: price_high,
                    // Pass-1 defaults; the deep-scan pass fills these in.
                    confidence_band: ultros_api_types::trends::ConfidenceBand::Unknown,
                    vwap_30d: 0,
                    sample_size_30d: 0,
                    launder_suspicion: 0.0,
                });
            }

            // === Phase 2 deep-scan enrichment prep ===
            //
            // Rank by profit and take the top N before batch-fetching
            // ClickHouse stats so the deep-scan only fires for the N
            // candidates a user would actually see.
            rank_resale_candidates(&mut possible_sales);
            possible_sales
        })
        .await
        .ok()?;

        // === Phase 2 deep-scan enrichment ===
        //
        // Batch-fetch ClickHouse stats and suppress unusable rows. The
        // deep-scan pass is async and optional: a ClickHouse outage degrades
        // to "all rows return at ConfidenceBand::Unknown" without errors
        // propagating to the caller.
        //
        // Read the sale_world_id off `world_id` arg — `s.world_id` on the
        // stats is the *source* world (where the cheapest listing is), but
        // for deep-scan we want the *sale* world (where the user lists it).
        let scan_req: Vec<(i32, u8, i32)> = possible_sales
            .iter()
            .map(|s| (s.item_id, s.hq as u8, world_id))
            .collect();
        let scans = match self.analytics.deep_scan_batch(30, &scan_req).await {
            Ok(rows) => rows,
            Err(e) => {
                // Log-and-degrade. PG + RAM caches still produced a
                // valid Pass-1 answer; the frontend will just render
                // confidence_band=Unknown chips.
                tracing::warn!(
                    error = ?e,
                    world_id,
                    "deep-scan enrichment unavailable; returning Pass-1 results only",
                );
                return Some(AnalyzerQueryResult {
                    data: possible_sales,
                    degraded: true,
                });
            }
        };

        // Build a lookup keyed by (item_id, hq, world_id). The map only
        // contains rows that exist in the rollup; missing entries leave
        // the stat at its Pass-1 ConfidenceBand::Unknown default, which
        // the frontend treats as "use cautiously".
        let scan_by_key: std::collections::HashMap<
            (i32, u8, i32),
            &ultros_clickhouse::queries::DeepScan,
        > = scans
            .iter()
            .map(|d| ((d.item_id, d.hq, d.world_id), d))
            .collect();

        for stats in possible_sales.iter_mut() {
            if let Some(d) = scan_by_key.get(&(stats.item_id, stats.hq as u8, world_id)) {
                stats.confidence_band = d.confidence_band();
                stats.vwap_30d = d.vwap as i32;
                stats.sample_size_30d = d.sample_size;
                stats.launder_suspicion = d.launder_suspicion_pct;
            }
        }

        // Apply the cross-cutting junk filter — same policy the Trends
        // page and the Top Opportunities card use. Default policy drops
        // Unusable + launder_suspicion > 0.7; callers can pass
        // ResaleOptions::include_suspicious=true to bypass.
        let filter = if include_suspicious {
            ultros_clickhouse::ResaleQualityFilter::show_all()
        } else {
            ultros_clickhouse::ResaleQualityFilter::default()
        };
        possible_sales.retain(|s| {
            let scan = scan_by_key.get(&(s.item_id, s.hq as u8, world_id)).copied();
            filter.keep(scan)
        });

        Some(AnalyzerQueryResult {
            data: possible_sales,
            degraded: false,
        })
    }

    /// process listings in bulk.
    async fn add_listings(
        &self,
        listings: &[(ActiveListing, Retainer)],
        world_cache: &Arc<WorldCache>,
    ) {
        // process all listings from one world at a time
        let listings = listings
            .iter()
            .into_grouping_map_by(|l| (l.0.world_id, l.0.hq))
            .min_by_key(|_key, val| val.0.price_per_unit);
        let listings = listings.into_iter().flat_map(|(_, (l, _))| {
            let result = world_cache
                .lookup_selector(&AnySelector::World(l.world_id))
                .ok()?;
            Some((
                AnySelector::World(l.world_id),
                AnySelector::Region(world_cache.get_region(&result)?.id),
                world_cache
                    .get_datacenters(&result)
                    .unwrap_or_default()
                    .first()
                    .map(|d| AnySelector::Datacenter(d.id)),
                l,
            ))
        });
        for (world_selector, region_selector, dc_selector, listing) in listings {
            // Resolve both required entries before writing either, so a missing
            // world can't leave the region map holding a price the world map
            // never learned about.
            let (Some(region_entry), Some(world_entry)) = (
                self.cheapest_items.get(&region_selector),
                self.cheapest_items.get(&world_selector),
            ) else {
                warn!(
                    ?region_selector,
                    ?world_selector,
                    item_id = listing.item_id,
                    "no cheapest-listing entry for selector, skipping listing"
                );
                skipped_event("add_listings", "unknown_selector");
                continue;
            };
            {
                let mut region = region_entry.write().await;
                self.cheapest_rebuild
                    .record(region_selector, listing.into());
                region.add_listing(listing);
            }
            if let Some(dc_selector) = dc_selector {
                #[allow(clippy::collapsible_if)]
                if let Some(entry) = self.cheapest_items.get(&dc_selector) {
                    let mut dc = entry.write().await;
                    self.cheapest_rebuild.record(dc_selector, listing.into());
                    dc.add_listing(listing);
                }
            }
            let floor = {
                let mut world = world_entry.write().await;
                self.cheapest_rebuild.record(world_selector, listing.into());
                world.add_listing(listing)
            };
            if let Some(floor) = floor {
                self.observe_floor(ultros_clickhouse::rows::FloorChangeRow::new(
                    Utc::now(),
                    listing.item_id,
                    listing.hq,
                    listing.world_id,
                    floor.price,
                    ultros_clickhouse::rows::FloorChangeReason::Listing,
                ));
            }
        }
    }

    /// remove listings in bulk. can handle multiple item types, but must have only one region.
    ///
    /// Every listing touches three levels of the map — its world, each datacenter
    /// containing that world, and the region — so the work is grouped by selector
    /// first and each selector is then handled in one pass. Previously each
    /// (listing, level) pair was handled individually, and each one could issue
    /// its own refill query while holding that level's write lock.
    async fn remove_listings(
        &self,
        region_id: i32,
        listings: Arc<ListingEventData>,
        world_cache: &WorldCache,
        ultros_db: &UltrosDb,
    ) {
        let mut by_selector: BTreeMap<AnySelector, Vec<&ActiveListing>> = BTreeMap::new();
        for (listing, _) in listings.listings.iter() {
            // A missing region only costs us the region-level removal — keep going
            // so the datacenter and world maps still drop the listing. Leaving a
            // sold listing in place is what makes prices read as stale.
            by_selector
                .entry(AnySelector::Region(region_id))
                .or_default()
                .push(listing);
            by_selector
                .entry(AnySelector::World(listing.world_id))
                .or_default()
                .push(listing);
            match world_cache.lookup_selector(&AnySelector::World(listing.world_id)) {
                Ok(world) => {
                    for dc in world_cache.get_datacenters(&world).unwrap_or_default() {
                        by_selector
                            .entry(AnySelector::Datacenter(dc.id))
                            .or_default()
                            .push(listing);
                    }
                }
                Err(_) => {
                    warn!(
                        world_id = listing.world_id,
                        item_id = listing.item_id,
                        "unknown world, skipping datacenter-level removal"
                    );
                    skipped_event("remove_listings", "unknown_world");
                }
            }
        }

        for (selector, listings) in by_selector {
            self.remove_from_selector(selector, &listings, world_cache, ultros_db)
                .await;
        }
    }

    /// Drops the given listings from one selector's map and refills any price
    /// they were the source of.
    ///
    /// Structured in three phases so that **no lock is ever held across a
    /// database round-trip**:
    ///
    /// 1. under the write lock, purely in memory, work out which keys went stale;
    /// 2. with the lock released, fetch their real cheapest prices in one query;
    /// 3. re-acquire and apply.
    ///
    /// The old shape held the region's write lock — one lock covering every item
    /// in the region — across a sequence of queries, one per removed listing, and
    /// each of those was itself a (world × item) fan-out. An 18-listing removal on
    /// an 8-world region meant ~144 sequential round-trips under that lock, which
    /// is what let the consumer fall behind the listings bus.
    async fn remove_from_selector(
        &self,
        selector: AnySelector,
        listings: &[&ActiveListing],
        world_cache: &WorldCache,
        ultros_db: &UltrosDb,
    ) {
        let Some(lock) = self.cheapest_items.get(&selector) else {
            warn!(
                ?selector,
                "no cheapest-listing entry for selector, skipping removal"
            );
            skipped_event("remove_listings", "unknown_selector");
            return;
        };

        // Phase 1: in-memory only. The lock is held for microseconds. Remember
        // the price each dropped key held so phase 3 can tell a real floor
        // move from a refill that landed on the same price.
        let dropped: BTreeMap<ItemKey, i32> = {
            let mut map = lock.write().await;
            for listing in listings {
                self.cheapest_rebuild.record(selector, (*listing).into());
            }
            listings
                .iter()
                .filter_map(|listing| {
                    let old = map.item_map.get(&ItemKey::from(*listing))?.price;
                    map.remove_if_cheapest(listing).map(|key| (key, old))
                })
                .collect()
        };
        if dropped.is_empty() {
            return;
        }
        let stale: BTreeSet<i32> = dropped.keys().map(|key| key.item_id).collect();

        // Phase 2: the refill, with no lock held.
        let Some(worlds) = world_cache
            .lookup_selector(&selector)
            .map(|r| world_cache.get_all_worlds_in(&r))
            .ok()
            .flatten()
        else {
            // Same outcome as the query failing: the entries stay removed and the
            // next listing event for those items refills them.
            warn!(
                ?selector,
                "no worlds for selector, skipping cheapest-listing refill"
            );
            skipped_event("remove_listing", "unknown_selector");
            return;
        };
        let items: Vec<i32> = stale.into_iter().collect();
        let refill = match ultros_db.cheapest_listings_for_items(&worlds, &items).await {
            Ok(refill) => refill,
            Err(e) => {
                error!(error = ?e, ?selector, "cheapest-listing refill query failed");
                skipped_event("remove_listing", "refill_query_failed");
                return;
            }
        };

        // Phase 3: apply. `add_listing` keys on (item, hq), so both qualities from
        // the one query land on the right entries. Only world floors are
        // recorded; a refill that restores the same price is not a move.
        let now = Utc::now();
        let mut map = lock.write().await;
        for summary in &refill {
            let key = ItemKey::from(summary);
            self.cheapest_rebuild.record(selector, key);
            if let (Some(floor), AnySelector::World(world_id)) =
                (map.add_listing(summary), selector)
                && dropped.get(&key) != Some(&floor.price)
            {
                self.observe_floor(ultros_clickhouse::rows::FloorChangeRow::new(
                    now,
                    key.item_id,
                    key.hq,
                    world_id,
                    floor.price,
                    ultros_clickhouse::rows::FloorChangeReason::Refill,
                ));
            }
        }
        if let AnySelector::World(world_id) = selector {
            for key in dropped.keys() {
                if !map.item_map.contains_key(key) {
                    self.observe_floor(ultros_clickhouse::rows::FloorChangeRow::new(
                        now,
                        key.item_id,
                        key.hq,
                        world_id,
                        0,
                        ultros_clickhouse::rows::FloorChangeReason::Refill,
                    ));
                }
            }
        }
    }

    /// Records a sale into the in-RAM history.
    ///
    /// Only the RAM cache is keyed by world here — the caller still mirrors the
    /// sale into ClickHouse even when this drops it, because the ClickHouse row
    /// carries the world id as a plain column and needs no `WorldCache` lookup.
    async fn add_sale(&self, sale: &ultros_api_types::SaleHistory) {
        let Some(entry) = self.recent_sale_history.get(&sale.world_id) else {
            warn!(
                world_id = sale.world_id,
                item_id = sale.sold_item_id,
                "no sale history for world, dropping sale from the in-RAM cache"
            );
            skipped_event("add_sale", "unknown_world");
            return;
        };
        entry.write().await.add_sale(sale);
    }

    pub async fn read_cheapest_items<T, O>(
        &self,
        selector: &AnySelector,
        extract: T,
    ) -> Result<O, AnalyzerError>
    where
        T: FnOnce(&CheapestListings) -> O,
    {
        if self.cheapest_ready.load(Ordering::Acquire) {
            let read = self
                .cheapest_items
                .get(selector)
                .ok_or(AnalyzerError::NotFound)?
                .read()
                .await;
            Ok(extract(&read))
        } else {
            Err(AnalyzerError::Uninitialized)
        }
    }

    pub async fn read_sale_history<T, O>(
        &self,
        selector: &AnySelector,
        extract: T,
    ) -> Result<O, AnalyzerError>
    where
        T: FnOnce(&SaleHistory) -> O,
    {
        if self.initiated.load(Ordering::Relaxed) {
            let read = self
                .recent_sale_history
                .get(&match selector {
                    AnySelector::World(world) => *world,
                    _ => return Err(AnalyzerError::NotFound),
                })
                .ok_or(AnalyzerError::NotFound)?
                .read()
                .await;
            Ok(extract(&read))
        } else {
            Err(AnalyzerError::Uninitialized)
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct SoldAmount(pub u8);

impl Display for SoldAmount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 >= SALE_HISTORY_SIZE as u8 {
            write!(f, "{}+", SALE_HISTORY_SIZE)
        } else {
            write!(f, "{}", self.0)
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum SoldWithin {
    NoSales,
    Today(SoldAmount),
    Week(SoldAmount),
    Month(SoldAmount),
    Year(SoldAmount),
    YearsAgo(u8, SoldAmount),
}

impl PartialOrd for SoldWithin {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (SoldWithin::NoSales, SoldWithin::NoSales) => Some(std::cmp::Ordering::Equal),
            (SoldWithin::NoSales, _) => None,
            (_, SoldWithin::NoSales) => None,
            (SoldWithin::Today(a), SoldWithin::Today(b)) => Some(b.cmp(a)),
            (SoldWithin::Today(_), _) => Some(std::cmp::Ordering::Less),
            (SoldWithin::Week(_), SoldWithin::Today(_)) => Some(std::cmp::Ordering::Greater),
            (SoldWithin::Week(a), SoldWithin::Week(b)) => Some(b.cmp(a)),
            (SoldWithin::Week(_), _) => Some(std::cmp::Ordering::Less),
            (SoldWithin::Month(_), SoldWithin::Today(_) | SoldWithin::Week(_)) => {
                Some(std::cmp::Ordering::Greater)
            }
            (SoldWithin::Month(a), SoldWithin::Month(b)) => Some(b.cmp(a)),
            (SoldWithin::Month(_), SoldWithin::Year(_) | SoldWithin::YearsAgo(_, _)) => {
                Some(std::cmp::Ordering::Less)
            }
            (
                SoldWithin::Year(_),
                SoldWithin::Today(_) | SoldWithin::Week(_) | SoldWithin::Month(_),
            ) => Some(std::cmp::Ordering::Greater),
            (SoldWithin::Year(a), SoldWithin::Year(b)) => Some(b.cmp(a)),
            (SoldWithin::Year(_), SoldWithin::YearsAgo(_, _)) => Some(std::cmp::Ordering::Less),
            (SoldWithin::YearsAgo(a, aa), SoldWithin::YearsAgo(b, bb)) => {
                Some(a.cmp(b).then_with(|| aa.cmp(bb)))
            }
            (SoldWithin::YearsAgo(_, _), _) => Some(std::cmp::Ordering::Greater),
        }
    }
}

impl Display for SoldWithin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SoldWithin::NoSales => write!(f, "No sales"),
            SoldWithin::Today(d) => write!(f, "{d} sold today"),
            SoldWithin::Week(w) => write!(f, "{w} sold this week"),
            SoldWithin::Month(m) => write!(f, "{m} sold this month"),
            SoldWithin::Year(y) => write!(f, "{y} sold this year"),
            SoldWithin::YearsAgo(i, y) => write!(f, "{y} sold {i} years ago"),
        }
    }
}

impl From<&SoldWithin> for Duration {
    fn from(sold: &SoldWithin) -> Self {
        match sold {
            SoldWithin::NoSales => Duration::days(0),
            SoldWithin::Today(_) => Duration::days(1),
            SoldWithin::Week(_) => Duration::weeks(1),
            SoldWithin::Month(_) => Duration::weeks(4),
            SoldWithin::Year(_) => Duration::weeks(52),
            SoldWithin::YearsAgo(year, _) => Duration::weeks((*year as i64) * 52),
        }
    }
}

impl SoldWithin {
    fn calculate<'a>(iter: impl IntoIterator<Item = &'a SaleSummary>, now: NaiveDateTime) -> Self {
        let mut iter = iter.into_iter().peekable();
        let first_sale = match iter.peek() {
            Some(s) => s,
            None => return SoldWithin::NoSales,
        };
        let duration_since = now.signed_duration_since(first_sale.sale_date);
        enum SaleMarker {
            Today,
            Week,
            Month,
            Year,
            YearsAgo(i64),
        }
        let (marker, end_date) = if duration_since.num_days() < 1 {
            (SaleMarker::Today, now.checked_sub_signed(Duration::days(1)))
        } else if duration_since.num_weeks() < 1 {
            (SaleMarker::Week, now.checked_sub_signed(Duration::weeks(1)))
        } else if duration_since.num_weeks() < 4 {
            (
                SaleMarker::Month,
                now.checked_sub_signed(Duration::weeks(4)),
            )
        } else if duration_since.num_weeks() < 52 {
            (
                SaleMarker::Year,
                now.checked_sub_signed(Duration::weeks(52)),
            )
        } else {
            let years = duration_since.num_weeks() / 52;
            (
                SaleMarker::YearsAgo(years),
                now.checked_sub_signed(Duration::weeks((years + 1) * 52)),
            )
        };
        let end_date = match end_date {
            Some(d) => d,
            None => return SoldWithin::NoSales,
        };
        let sold_amount = iter.filter(|sale| sale.sale_date.gt(&end_date)).count() as u8;
        let sold_amount = SoldAmount(sold_amount);
        match marker {
            SaleMarker::Today => SoldWithin::Today(sold_amount),
            SaleMarker::Week => SoldWithin::Week(sold_amount),
            SaleMarker::Month => SoldWithin::Month(sold_amount),
            SaleMarker::Year => SoldWithin::Year(sold_amount),
            SaleMarker::YearsAgo(year) => SoldWithin::YearsAgo(year as u8, sold_amount),
        }
    }
}

impl<'a> FromIterator<&'a SaleSummary> for SoldWithin {
    fn from_iter<T: IntoIterator<Item = &'a SaleSummary>>(iter: T) -> Self {
        SoldWithin::calculate(iter, Utc::now().naive_utc())
    }
}

/// Per-item statistics derived from the bounded recent-sales buffer.
/// Everything here has 100% coverage — no ClickHouse dependency.
#[derive(Debug, Clone, Copy)]
pub struct SaleHistoryStats {
    /// Lower-middle median of the in-window prices.
    pub median: i32,
    pub sold_within: SoldWithin,
    /// Lowest and highest in-window price, for the card's "recent" range.
    pub price_low: i32,
    pub price_high: i32,
    /// Number of sales in the buffer (not the window) — the velocity basis.
    pub buffer_sale_count: u8,
    pub velocity_per_day: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
pub struct ResaleStats {
    pub profit: i32,
    pub item_id: i32,
    pub hq: bool,
    pub sold_within: SoldWithin,
    pub return_on_investment: f32,
    /// What the flip costs: the cheapest region listing. Always > 0 — rows
    /// with a nonpositive buy price are dropped by `flip_profit_and_roi`.
    pub buy_price: i32,
    /// Pre-tax estimate of what the item sells for, i.e. the price to list
    /// at. `profit` is this net of the 5% cut, minus `buy_price`, so
    /// `buy_price + profit` is what you *keep*, not what you list at.
    pub est_sale_price: i32,
    pub world_id: i32,
    // === Buffer-derived, 100% coverage ===
    pub velocity_per_day: Option<f32>,
    pub buffer_sale_count: u8,
    pub recent_price_low: i32,
    pub recent_price_high: i32,
    // === Phase 2 deep-scan enrichment ===
    //
    // Filled in by the second pass against ClickHouse. Pass-1 results
    // default to ConfidenceBand::Unknown so the UI can render a "loading…"
    // chip until the deep-scan refines them.
    pub confidence_band: ultros_api_types::trends::ConfidenceBand,
    pub vwap_30d: i32,
    pub sample_size_30d: u32,
    pub launder_suspicion: f32,
}

/// Keep the same ties at both the scan cutoff and every page boundary.
/// The item and quality uniquely identify each regional offer. Iteration
/// order can differ after a refresh or on a different market replica.
fn rank_resale_candidates(candidates: &mut Vec<ResaleStats>) {
    const DEEP_SCAN_TOP_N: usize = 200;
    let key = |s: &ResaleStats| (std::cmp::Reverse(s.profit), s.item_id, s.hq, s.world_id);
    if candidates.len() > DEEP_SCAN_TOP_N {
        candidates.select_nth_unstable_by_key(DEEP_SCAN_TOP_N, key);
        candidates.truncate(DEEP_SCAN_TOP_N);
    }
    candidates.sort_unstable_by_key(key);
}

#[derive(Default)]
pub struct ResaleOptions {
    pub minimum_profit: Option<i32>,
    pub filter_world: Option<i32>,
    pub filter_datacenter: Option<i32>,
    pub filter_sale: Option<SoldWithin>,
    /// When true, skip the cross-cutting quality filter so the caller
    /// sees suspicious (`Unusable` / high-launder) rows. Used by the
    /// analyzer's "Show suspicious" toggle.
    pub include_suspicious: bool,
    /// Reject rows selling slower than this. `None` disables the floor.
    pub min_velocity_per_day: Option<f32>,
    /// Reject rows with fewer than this many sales in the buffer.
    pub min_buffer_sales: Option<u8>,
    /// Reject rows above this ROI percentage. Covers the velocity floor's
    /// blind spot: laundering compressed into a short burst.
    pub max_roi: Option<f32>,
}

#[cfg(test)]
mod test {
    use chrono::{Duration, Utc};
    use ultros_db::sales::AbbreviatedSaleData;

    use crate::analyzer_service::{
        CheapestListingValue, CheapestListings, ItemKey, SALE_HISTORY_SIZE,
    };
    use std::collections::{BTreeMap, HashSet};

    use super::{
        SaleHistory, SaleSummary, SoldAmount, SoldWithin, anchor_rows, estimate_sale_price,
        flip_profit_and_roi, floor_baseline, floor_diff, resync_rows,
    };
    use ultros_api_types::ActiveListing;
    use ultros_db::listings::ListingSummary;

    fn active_listing(item_id: i32, price: i32, hq: bool) -> ActiveListing {
        ActiveListing {
            id: 1,
            world_id: 54,
            item_id,
            retainer_id: 1,
            price_per_unit: price,
            quantity: 1,
            hq,
            timestamp: chrono::DateTime::from_timestamp(0, 0).unwrap().naive_utc(),
        }
    }

    fn analyzer_with_client(
        ch_client: ultros_clickhouse::ClickHouseClient,
    ) -> super::AnalyzerService {
        use std::sync::{Arc, atomic::AtomicBool};
        use tokio::sync::RwLock;
        use ultros_db::world_data::world_cache::AnySelector;

        let mut cheapest = CheapestListings::default();
        cheapest.add_listing(&active_listing(1, 100, false));
        super::AnalyzerService {
            recent_sale_history: Arc::new(BTreeMap::from([(54, RwLock::default())])),
            cheapest_items: Arc::new(BTreeMap::from([
                (AnySelector::World(54), RwLock::new(cheapest.clone())),
                (AnySelector::Region(1), RwLock::new(cheapest)),
            ])),
            initiated: Arc::new(AtomicBool::new(true)),
            cheapest_ready: Arc::new(AtomicBool::new(true)),
            cheapest_resync_in_flight: Arc::new(AtomicBool::new(false)),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ch_client),
        }
    }

    #[tokio::test]
    async fn a_stalled_trends_query_does_not_block_live_cache_writes() {
        use tokio::io::AsyncReadExt;
        use ultros_db::world_data::world_cache::AnySelector;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            assert!(socket.read(&mut buffer).await.unwrap() > 0);
            started_tx.send(()).unwrap();
            release_rx.await.unwrap();
        });
        let analyzer = analyzer_with_client(ultros_clickhouse::ClickHouseClient::from_client(
            clickhouse::Client::default().with_url(url),
        ));
        let reader = analyzer.clone();
        let query = tokio::spawn(async move { reader.get_trends_v2(54, 30, false).await });
        tokio::time::timeout(std::time::Duration::from_secs(5), started_rx)
            .await
            .expect("the query must reach the local HTTP endpoint")
            .unwrap();

        assert!(!query.is_finished(), "the HTTP response is still stalled");
        assert!(
            analyzer.cheapest_items[&AnySelector::World(54)]
                .try_write()
                .is_ok(),
            "a ClickHouse round trip must not hold the world's listing lock"
        );
        assert!(analyzer.recent_sale_history[&54].try_write().is_ok());
        release_tx.send(()).unwrap();
        server.await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), query)
            .await
            .unwrap()
            .unwrap();
    }

    /// `remove_if_cheapest` decides, without touching the database, whether a
    /// removed listing invalidates the stored price. The caller batches the refill
    /// for whatever it reports, so this gate has to stay exact: reporting too
    /// little strands a sold-out price, reporting too much costs a query.
    #[test]
    fn remove_if_cheapest_only_reports_keys_whose_price_actually_went_stale() {
        let mut map = CheapestListings::default();
        map.add_listing(&active_listing(1, 100, false));
        map.add_listing(&active_listing(2, 500, false));
        // Same item, different quality — a distinct key.
        map.add_listing(&active_listing(1, 900, true));

        // A dearer listing disappearing leaves the stored price alone.
        assert_eq!(map.remove_if_cheapest(&active_listing(1, 250, false)), None);
        assert_eq!(
            map.item_map
                .get(&ItemKey {
                    item_id: 1,
                    hq: false
                })
                .unwrap()
                .price,
            100
        );

        // Removing the listing the price came from invalidates that key only.
        assert_eq!(
            map.remove_if_cheapest(&active_listing(1, 100, false)),
            Some(ItemKey {
                item_id: 1,
                hq: false
            })
        );
        assert!(!map.item_map.contains_key(&ItemKey {
            item_id: 1,
            hq: false
        }));
        // The HQ entry for the same item is untouched.
        assert_eq!(
            map.item_map
                .get(&ItemKey {
                    item_id: 1,
                    hq: true
                })
                .unwrap()
                .price,
            900
        );

        // An item we never stored reports nothing rather than a spurious refill.
        assert_eq!(map.remove_if_cheapest(&active_listing(99, 1, false)), None);
    }

    /// `add_listing` stores the `min` of the existing and incoming price, so a
    /// stranded low price survives any amount of fresh data merged on top of it.
    ///
    /// That asymmetry is why `rebuild_cheapest_from_db` overwrites each selector
    /// wholesale instead of merging, and why the cheapest map is no longer
    /// restored from the snapshot: a phantom written into the snapshot would be
    /// read back on every restart and no later event could ever raise it, because
    /// `remove_listing` — the only path that can — is itself gated on the removed
    /// listing being at-or-below the stored price.
    #[test]
    fn merging_fresh_data_cannot_clear_a_phantom_minimum_but_replacing_does() {
        let summary = |price| ListingSummary {
            item_id: 52267,
            hq: false,
            price_per_unit: price,
            world_id: 54,
        };
        let key = ItemKey {
            item_id: 52267,
            hq: false,
        };

        // A price left behind by a dropped `listings/remove`: the listing is long
        // gone from the board, but the map still believes in it.
        let mut stranded = CheapestListings::default();
        stranded.add_listing(&summary(6_769));

        // Merging in what the database actually holds changes nothing.
        stranded.add_listing(&summary(379_996));
        assert_eq!(
            stranded.item_map.get(&key).unwrap().price,
            6_769,
            "merging cannot raise a stored price, so the phantom survives"
        );

        // Rebuilding the selector from scratch is what clears it.
        let mut rebuilt = CheapestListings::default();
        rebuilt.add_listing(&summary(379_996));
        assert_eq!(
            rebuilt.item_map.get(&key).unwrap().price,
            379_996,
            "a wholesale replace reflects the real cheapest listing"
        );
    }

    /// The formula here must stay identical to the Flip Finder's
    /// `estimated_sale_price` in `ultros-app/src/routes/analyzer.rs`, which is
    /// `median.min(world_floor)` with the bare median on an empty board.
    #[test]
    fn test_estimate_sale_price() {
        // Empty board: the median, with no scarcity bump.
        assert_eq!(estimate_sale_price(100, None), 100);
        assert_eq!(estimate_sale_price(10, None), 10);

        // Floor above the median: the median caps it.
        assert_eq!(estimate_sale_price(100, Some(200)), 100);

        // Floor below the median: the floor caps it. No undercut is applied,
        // so this is the floor itself and not floor - 1.
        assert_eq!(estimate_sale_price(100, Some(90)), 90);

        // Floor equal to the median.
        assert_eq!(estimate_sale_price(100, Some(100)), 100);

        // Degenerate floors pass straight through; `flip_profit_and_roi` is
        // what keeps a nonpositive *buy* price out of the results.
        assert_eq!(estimate_sale_price(100, Some(1)), 1);
        assert_eq!(estimate_sale_price(1, Some(1)), 1);
        assert_eq!(estimate_sale_price(100, Some(0)), 0);
    }

    #[test]
    fn flip_tax_agrees_with_the_item_page_above_float_precision() {
        assert_eq!(flip_profit_and_roi(999_999_999, 1).unwrap().0, 949_999_998);
    }

    #[test]
    fn profit_and_roi_apply_the_market_tax() {
        // 1000 gil sale nets 950 post-tax; buying at 500 profits 450, not 500.
        let (profit, roi) = flip_profit_and_roi(1000, 500).expect("positive cost is kept");
        assert_eq!(profit, 450);
        assert!((roi - 90.0).abs() < 1e-3, "roi was {roi}");

        // The tax alone can flip a "profitable" row negative: 1000 gil sale
        // bought at 960 loses 10 gil once the marketboard takes its cut.
        let (profit, roi) = flip_profit_and_roi(1000, 960).expect("positive cost is kept");
        assert_eq!(profit, -10);
        assert!(roi < 0.0);
    }

    #[test]
    fn profit_and_roi_reject_nonpositive_cost() {
        // A 0-gil listing used to divide by zero and serialize inf/NaN.
        assert_eq!(flip_profit_and_roi(1_000_000, 0), None);
        assert_eq!(flip_profit_and_roi(1_000_000, -5), None);
        // 1 gil is the cheapest legitimate buy and must survive.
        assert!(flip_profit_and_roi(1_000_000, 1).is_some());
    }

    #[test]
    fn roi_is_clamped_and_always_finite() {
        let (_, roi) = flip_profit_and_roi(i32::MAX, 1).expect("positive cost is kept");
        assert!(roi.is_finite());
        assert_eq!(roi, super::ROI_CEILING);
    }

    #[test]
    fn test_sale_history_sort() {
        let mut sale_history = SaleHistory::default();
        for i in 0..10 {
            sale_history.add_sale(&AbbreviatedSaleData {
                sold_item_id: 101,
                hq: true,
                price_per_item: i,
                sold_date: Utc::now()
                    .naive_utc()
                    .checked_add_signed(Duration::seconds(i as i64))
                    .unwrap(),
                world_id: 0,
            });
        }
        let map = sale_history
            .item_map
            .get(&ItemKey {
                item_id: 101,
                hq: true,
            })
            .unwrap();
        assert_eq!(map[0].price_per_item, 9);
        assert_eq!(map[1].price_per_item, 8);
    }

    #[test]
    fn test_sold_within_calculation() {
        let now = Utc::now().naive_utc();

        // Helper to create a SaleSummary
        let make_sale = |offset_duration: Duration| -> SaleSummary {
            SaleSummary {
                price_per_item: 100,
                sale_date: now + offset_duration,
            }
        };

        // Case 1: No sales
        let sales: Vec<SaleSummary> = vec![];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::NoSales,
            "Empty sales should result in NoSales"
        );

        // Case 2: Sold Today
        // Sale just happened (0 seconds ago)
        let sales = vec![make_sale(Duration::seconds(0))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Today(SoldAmount(1)),
            "Sale at now should be SoldWithin::Today"
        );

        // Sale 23 hours ago is still "Today" if we consider < 24h as logic (which num_days() < 1 implies, wait check impl)
        // logic: duration_since.num_days() < 1. duration_since is now - first_sale.
        // if first_sale is 23h ago, duration_since is 23h. num_days() is 0. So it is Today.
        let sales = vec![make_sale(-Duration::hours(23))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Today(SoldAmount(1)),
            "Sale 23 hours ago should be SoldWithin::Today"
        );

        // Case 3: Sold This Week
        // Sale 25 hours ago. num_days() is 1. num_weeks() is 0. So Week.
        let sales = vec![make_sale(-Duration::hours(25))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Week(SoldAmount(1)),
            "Sale 25 hours ago should be SoldWithin::Week"
        );

        // Sale 6 days ago. num_days() is 6. num_weeks() is 0. So Week.
        let sales = vec![make_sale(-Duration::days(6))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Week(SoldAmount(1)),
            "Sale 6 days ago should be SoldWithin::Week"
        );

        // Case 4: Sold This Month
        // Sale 8 days ago. num_weeks() is 1. So Month. (logic: < 4 weeks is Month)
        let sales = vec![make_sale(-Duration::days(8))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Month(SoldAmount(1)),
            "Sale 8 days ago should be SoldWithin::Month"
        );

        // Sale 3 weeks ago. num_weeks() is 3. So Month.
        let sales = vec![make_sale(-Duration::weeks(3))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Month(SoldAmount(1)),
            "Sale 3 weeks ago should be SoldWithin::Month"
        );

        // Case 5: Sold This Year
        // Sale 5 weeks ago. num_weeks() is 5. So Year. (logic: < 52 weeks is Year)
        let sales = vec![make_sale(-Duration::weeks(5))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Year(SoldAmount(1)),
            "Sale 5 weeks ago should be SoldWithin::Year"
        );

        // Case 6: Sold Years Ago
        // Sale 53 weeks ago. num_weeks() is 53. 53/52 = 1. So YearsAgo(1).
        let sales = vec![make_sale(-Duration::weeks(53))];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::YearsAgo(1, SoldAmount(1)),
            "Sale 53 weeks ago should be SoldWithin::YearsAgo(1)"
        );

        // Case 7: Multiple sales count
        // 3 sales today
        let sales = vec![
            make_sale(-Duration::hours(1)),
            make_sale(-Duration::hours(2)),
            make_sale(-Duration::hours(3)),
        ];
        // The logic uses the first sale (from peek) to determine the "marker".
        // The list is usually sorted by date desc?
        // Wait, SaleHistory.add_sale sorts by date desc (Reverse).
        // Let's assume input is sorted desc (newest first).
        // But `FromIterator` impl takes an iterator. It peeks the first one.
        // In `SoldWithin::calculate`, `iter` is just an iterator.
        // It peeks to find the *most recent* sale to determine the "bucket" (Today/Week/etc).
        // Then it counts how many sales fit in that bucket.
        //
        // Logic detail:
        // marker determined by `now - first_sale`.
        // end_date determined by marker.
        // sold_amount = iter.filter(|sale| sale.sale_date.gt(&end_date)).count()
        //
        // If sales are sorted desc:
        // 1h ago, 2h ago, 3h ago.
        // first = 1h ago. Marker = Today. end_date = now - 1 day.
        // All 3 are > end_date. Count should be 3.
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Today(SoldAmount(3)),
            "3 sales today should be counted correctly"
        );

        // Case 8: Mixed sales
        // 1 sale today, 1 sale yesterday (Week bucket).
        // If sorted desc: first is Today. Marker = Today. end_date = now - 1 day.
        // Today sale > end_date. Yesterday sale (say 25h ago) < end_date.
        // Count should be 1.
        let sales = vec![
            make_sale(-Duration::hours(1)),
            make_sale(-Duration::hours(25)),
        ];
        assert_eq!(
            SoldWithin::calculate(&sales, now),
            SoldWithin::Today(SoldAmount(1)),
            "Should only count sales within the 'Today' window"
        );
    }

    #[test]
    fn sold_amount_display_caps_at_history_size() {
        // SALE_HISTORY_SIZE is 6 and anything ≥ that should render as "6+".
        assert_eq!(SoldAmount(0).to_string(), "0");
        assert_eq!(SoldAmount(5).to_string(), "5");
        assert_eq!(
            SoldAmount(SALE_HISTORY_SIZE as u8).to_string(),
            format!("{}+", SALE_HISTORY_SIZE)
        );
        assert_eq!(
            SoldAmount(SALE_HISTORY_SIZE as u8 + 3).to_string(),
            format!("{}+", SALE_HISTORY_SIZE)
        );
    }

    #[test]
    fn sold_within_display_describes_bucket() {
        assert_eq!(SoldWithin::NoSales.to_string(), "No sales");
        assert_eq!(SoldWithin::Today(SoldAmount(2)).to_string(), "2 sold today");
        assert_eq!(
            SoldWithin::Week(SoldAmount(1)).to_string(),
            "1 sold this week"
        );
        assert_eq!(
            SoldWithin::Month(SoldAmount(3)).to_string(),
            "3 sold this month"
        );
        assert_eq!(
            SoldWithin::Year(SoldAmount(4)).to_string(),
            "4 sold this year"
        );
        assert_eq!(
            SoldWithin::YearsAgo(2, SoldAmount(5)).to_string(),
            "5 sold 2 years ago"
        );
    }

    #[test]
    fn sold_within_duration_conversion_matches_bucket_size() {
        assert_eq!(Duration::from(&SoldWithin::NoSales), Duration::days(0));
        assert_eq!(
            Duration::from(&SoldWithin::Today(SoldAmount(0))),
            Duration::days(1)
        );
        assert_eq!(
            Duration::from(&SoldWithin::Week(SoldAmount(0))),
            Duration::weeks(1)
        );
        assert_eq!(
            Duration::from(&SoldWithin::Month(SoldAmount(0))),
            Duration::weeks(4)
        );
        assert_eq!(
            Duration::from(&SoldWithin::Year(SoldAmount(0))),
            Duration::weeks(52)
        );
        assert_eq!(
            Duration::from(&SoldWithin::YearsAgo(3, SoldAmount(0))),
            Duration::weeks(3 * 52)
        );
    }

    #[test]
    fn sold_within_partial_ord_orders_smaller_window_as_less() {
        // Smaller (more recent) window is "less than" a larger window.
        let today = SoldWithin::Today(SoldAmount(1));
        let week = SoldWithin::Week(SoldAmount(1));
        let month = SoldWithin::Month(SoldAmount(1));
        let year = SoldWithin::Year(SoldAmount(1));
        let years = SoldWithin::YearsAgo(2, SoldAmount(1));

        assert!(today < week);
        assert!(week < month);
        assert!(month < year);
        assert!(year < years);
    }

    #[test]
    fn sold_within_no_sales_compared_to_other_buckets_is_unordered() {
        let no_sales = SoldWithin::NoSales;
        let today = SoldWithin::Today(SoldAmount(0));
        assert_eq!(no_sales.partial_cmp(&today), None);
        assert_eq!(today.partial_cmp(&no_sales), None);
        // NoSales == NoSales
        assert_eq!(
            no_sales.partial_cmp(&SoldWithin::NoSales),
            Some(std::cmp::Ordering::Equal)
        );
    }

    #[test]
    fn sold_within_within_same_bucket_orders_by_count_desc() {
        // Per the PartialOrd impl, comparing two Same-bucket variants flips the order
        // (b.cmp(a)) so a *larger* count is "less" — meaning a fresher market.
        let a = SoldWithin::Today(SoldAmount(5));
        let b = SoldWithin::Today(SoldAmount(2));
        assert!(a < b);
    }

    #[test]
    fn cheapest_listing_value_compares_only_by_price() {
        let a = CheapestListingValue {
            price: 100,
            world_id: 1,
        };
        let b = CheapestListingValue {
            price: 100,
            world_id: 999,
        };
        let c = CheapestListingValue {
            price: 200,
            world_id: 1,
        };
        // Different world_id but same price ⇒ equal under PartialEq + total ordering by price
        assert_eq!(a, b);
        assert!(a < c);
        assert!(c > b);
    }

    #[test]
    fn cheapest_listings_add_listing_keeps_cheapest_for_item() {
        let mut cheapest = CheapestListings::default();
        let make = |item_id, world_id, price| ultros_db::listings::ListingSummary {
            item_id,
            world_id,
            price_per_unit: price,
            hq: false,
        };

        // Insert three listings for the same item, cheapest second.
        cheapest.add_listing(&make(7, 1, 500));
        cheapest.add_listing(&make(7, 2, 100));
        cheapest.add_listing(&make(7, 3, 250));

        let key = ItemKey {
            item_id: 7,
            hq: false,
        };
        let stored = cheapest.item_map.get(&key).unwrap();
        assert_eq!(stored.price, 100);
        assert_eq!(stored.world_id, 2);
    }

    #[test]
    fn add_listing_reports_a_change_only_when_the_floor_moves_down_or_appears() {
        let mut cheapest = CheapestListings::default();
        let make = |price| ultros_db::listings::ListingSummary {
            item_id: 7,
            world_id: 1,
            price_per_unit: price,
            hq: false,
        };
        assert_eq!(
            cheapest.add_listing(&make(500)).map(|v| v.price),
            Some(500),
            "first listing creates the floor"
        );
        assert_eq!(
            cheapest.add_listing(&make(700)).map(|v| v.price),
            None,
            "a dearer listing changes nothing"
        );
        assert_eq!(
            cheapest.add_listing(&make(500)).map(|v| v.price),
            None,
            "an equal price is not a change"
        );
        assert_eq!(
            cheapest.add_listing(&make(450)).map(|v| v.price),
            Some(450),
            "a cheaper listing lowers the floor"
        );
    }

    #[test]
    fn floor_diff_reports_appearances_disappearances_and_price_changes_only() {
        let key = |item_id, hq| ItemKey { item_id, hq };
        let val = |price| CheapestListingValue {
            price,
            world_id: 40,
        };
        let old: BTreeMap<ItemKey, CheapestListingValue> = [
            (key(1, false), val(100)), // unchanged
            (key(2, false), val(200)), // price moves
            (key(3, true), val(300)),  // disappears
        ]
        .into_iter()
        .collect();
        let new: BTreeMap<ItemKey, CheapestListingValue> = [
            (key(1, false), val(100)),
            (key(2, false), val(250)),
            (key(4, false), val(400)), // appears
        ]
        .into_iter()
        .collect();
        let at = Utc::now();

        let mut rows = floor_diff(&old, &new, 40, at);
        rows.sort_by_key(|r| r.item_id);

        let summary: Vec<(i32, u8, u32)> = rows
            .iter()
            .map(|r| (r.item_id, r.hq, r.price_per_unit))
            .collect();
        assert_eq!(summary, vec![(2, 0, 250), (3, 1, 0), (4, 0, 400)]);
        assert!(
            rows.iter()
                .all(|r| r.reason == ultros_clickhouse::rows::FloorChangeReason::Resync)
        );
        assert!(rows.iter().all(|r| r.world_id == 40 && r.event_time == at));
    }

    #[test]
    fn floor_diff_from_an_empty_map_emits_every_key() {
        let new: BTreeMap<ItemKey, CheapestListingValue> = [
            (
                ItemKey {
                    item_id: 1,
                    hq: false,
                },
                CheapestListingValue {
                    price: 10,
                    world_id: 40,
                },
            ),
            (
                ItemKey {
                    item_id: 1,
                    hq: true,
                },
                CheapestListingValue {
                    price: 20,
                    world_id: 40,
                },
            ),
        ]
        .into_iter()
        .collect();
        let rows = floor_diff(&BTreeMap::new(), &new, 40, Utc::now());
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn floor_baseline_groups_by_world_and_treats_empty_board_rows_as_absent() {
        use ultros_clickhouse::floor_history::LatestFloor;
        let rows = vec![
            LatestFloor {
                item_id: 1,
                hq: 0,
                world_id: 40,
                price: 100,
            },
            LatestFloor {
                item_id: 1,
                hq: 1,
                world_id: 40,
                price: 0, // board emptied: no floor to carry
            },
            LatestFloor {
                item_id: 2,
                hq: 0,
                world_id: 41,
                price: 7,
            },
        ];
        let baseline = floor_baseline(rows);
        assert_eq!(baseline.len(), 2);
        let w40 = &baseline[&40];
        assert_eq!(w40.len(), 1);
        assert_eq!(
            w40[&ItemKey {
                item_id: 1,
                hq: false
            }]
                .price,
            100
        );
        assert_eq!(
            w40[&ItemKey {
                item_id: 1,
                hq: false
            }]
                .world_id,
            40
        );
        assert_eq!(baseline[&41].len(), 1);
    }

    /// The bug behind #1342's empty floor series: the rkyv snapshot restores
    /// the cheapest map before the boot rebuild, so diffing against it never
    /// writes the per-key anchor and keys whose floor never moved stay unknown.
    #[test]
    fn resync_rows_diff_against_clickhouse_baseline_not_the_restored_map() {
        let key = ItemKey {
            item_id: 1,
            hq: false,
        };
        let val = CheapestListingValue {
            price: 100,
            world_id: 40,
        };
        let restored: BTreeMap<ItemKey, CheapestListingValue> = [(key, val)].into_iter().collect();
        let fresh = restored.clone();
        // ClickHouse has never seen world 40: every fresh key is an anchor.
        let baseline: BTreeMap<i32, BTreeMap<ItemKey, CheapestListingValue>> = BTreeMap::new();
        let none = HashSet::new();
        let rows = resync_rows(Some(&baseline), &none, &restored, &fresh, 40, Utc::now());
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].item_id, rows[0].price_per_unit), (1, 100));

        // ClickHouse already holds the same floor: nothing to write.
        let mut known = BTreeMap::new();
        known.insert(40, restored.clone());
        assert!(resync_rows(Some(&known), &none, &restored, &fresh, 40, Utc::now()).is_empty());

        // ClickHouse unreachable: fall back to the in-memory map as before.
        assert!(resync_rows(None, &none, &restored, &fresh, 40, Utc::now()).is_empty());
    }

    /// Reading the board takes many seconds. A sink that records floors with the
    /// board change has newer ones by then, and the older board must not undo
    /// them. It still repairs every other floor.
    #[test]
    fn a_resync_leaves_floors_that_changed_during_the_read_alone() {
        let key = |item_id, hq| ItemKey { item_id, hq };
        let prices = |values: &[(ItemKey, i32)]| {
            values
                .iter()
                .map(|&(key, price)| {
                    let world_id = 40;
                    (key, CheapestListingValue { price, world_id })
                })
                .collect::<BTreeMap<_, _>>()
        };
        // Read as 100, 200, 300 and 400. Since then the first was undercut and
        // the second sold out. The third was missed at some earlier time.
        let fresh = prices(&[
            (key(1, false), 100),
            (key(2, false), 200),
            (key(3, false), 300),
            (key(1, true), 400),
        ]);
        let held = prices(&[
            (key(1, false), 90),
            (key(3, false), 310),
            (key(1, true), 410),
        ]);
        let baseline = BTreeMap::from([(40, held)]);
        let recorded = HashSet::from([(40, 1, false), (40, 2, false), (41, 3, false)]);
        let mut rows = resync_rows(
            Some(&baseline),
            &recorded,
            &BTreeMap::new(),
            &fresh,
            40,
            Utc::now(),
        );
        rows.sort_by_key(|r| r.item_id);
        assert_eq!(
            rows.iter()
                .map(|r| (r.item_id, r.hq, r.price_per_unit))
                .collect::<Vec<_>>(),
            [(1, 1, 400), (3, 0, 300)]
        );
    }

    /// Only a diff against ClickHouse's own baseline proves that a key with
    /// no row had no listing; a diff against the in-memory map anchors nothing.
    #[test]
    fn anchor_rows_record_every_world_only_for_a_clickhouse_baseline() {
        let at = Utc::now();
        let rows = anchor_rows(true, [40, 41], at);
        assert_eq!(
            rows.iter()
                .map(|r| (r.world_id, r.anchored_at))
                .collect::<Vec<_>>(),
            vec![(40, at), (41, at)]
        );
        assert!(anchor_rows(false, [40, 41], at).is_empty());
    }

    #[test]
    fn cheapest_listings_keeps_separate_entries_per_quality() {
        let mut cheapest = CheapestListings::default();
        let make = |hq, price| ultros_db::listings::ListingSummary {
            item_id: 9,
            world_id: 1,
            price_per_unit: price,
            hq,
        };
        cheapest.add_listing(&make(false, 50));
        cheapest.add_listing(&make(true, 75));
        assert_eq!(cheapest.item_map.len(), 2);
        assert_eq!(
            cheapest
                .item_map
                .get(&ItemKey {
                    item_id: 9,
                    hq: false
                })
                .unwrap()
                .price,
            50
        );
        assert_eq!(
            cheapest
                .item_map
                .get(&ItemKey {
                    item_id: 9,
                    hq: true
                })
                .unwrap()
                .price,
            75
        );
    }

    #[test]
    fn sale_history_replaces_oldest_when_full_and_new_sale_is_newer() {
        let mut sale_history = SaleHistory::default();
        let now = Utc::now().naive_utc();
        // Fill to capacity (SALE_HISTORY_SIZE = 6) with progressively newer sales.
        for i in 0..SALE_HISTORY_SIZE {
            sale_history.add_sale(&AbbreviatedSaleData {
                sold_item_id: 1,
                hq: false,
                price_per_item: i as i32,
                sold_date: now - Duration::hours((SALE_HISTORY_SIZE - i) as i64),
                world_id: 0,
            });
        }
        let key = ItemKey {
            item_id: 1,
            hq: false,
        };
        assert_eq!(
            sale_history.item_map.get(&key).unwrap().len(),
            SALE_HISTORY_SIZE
        );

        // Add a sale newer than the newest. Oldest should be dropped.
        sale_history.add_sale(&AbbreviatedSaleData {
            sold_item_id: 1,
            hq: false,
            price_per_item: 999,
            sold_date: now + Duration::hours(1),
            world_id: 0,
        });
        let entries = sale_history.item_map.get(&key).unwrap();
        assert_eq!(entries.len(), SALE_HISTORY_SIZE);
        // Newest sale should now be at the front.
        assert_eq!(entries[0].price_per_item, 999);
        // The slot at the previous tail position should now be the second-newest.
    }

    #[test]
    fn sale_history_ignores_older_sale_when_full() {
        let mut sale_history = SaleHistory::default();
        let now = Utc::now().naive_utc();
        for i in 0..SALE_HISTORY_SIZE {
            // Newer sales (smaller `i` → bigger offset back, so use reversed).
            sale_history.add_sale(&AbbreviatedSaleData {
                sold_item_id: 2,
                hq: true,
                price_per_item: 10 + i as i32,
                sold_date: now - Duration::minutes(i as i64),
                world_id: 0,
            });
        }
        let key = ItemKey {
            item_id: 2,
            hq: true,
        };
        let snapshot_prices: Vec<i32> = sale_history
            .item_map
            .get(&key)
            .unwrap()
            .iter()
            .map(|s| s.price_per_item)
            .collect();

        // Try to insert a sale older than every existing one — should be ignored.
        sale_history.add_sale(&AbbreviatedSaleData {
            sold_item_id: 2,
            hq: true,
            price_per_item: 9999,
            sold_date: now - Duration::days(100),
            world_id: 0,
        });
        let after_prices: Vec<i32> = sale_history
            .item_map
            .get(&key)
            .unwrap()
            .iter()
            .map(|s| s.price_per_item)
            .collect();
        assert_eq!(snapshot_prices, after_prices);
        assert!(!after_prices.contains(&9999));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempfile::tempdir;
    use tokio::time::sleep;

    #[tokio::test]
    async fn test_persistence() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("analyzer-data");
        tokio::fs::create_dir_all(&data_dir).await.unwrap();

        // Part 1: Serialization and Deserialization
        let mut cheapest_items = BTreeMap::new();
        let mut recent_sale_history = BTreeMap::new();

        // Add some data to the service
        let mut sale_history = SaleHistory::default();
        sale_history.add_sale(&ultros_api_types::SaleHistory {
            id: 0,
            hq: true,
            price_per_item: 100,
            quantity: 1,
            buyer_name: Some("Test Buyer".to_string()),
            buying_character_id: 0,
            sold_date: Utc::now().naive_utc(),
            world_id: 1,
            sold_item_id: 1,
        });
        recent_sale_history.insert(1, RwLock::new(sale_history));

        let mut cheapest_listings = CheapestListings::default();
        cheapest_listings.add_listing(&ultros_db::listings::ListingSummary {
            item_id: 1,
            world_id: 1,
            price_per_unit: 100,
            hq: true,
        });
        cheapest_items.insert(AnySelector::World(1), RwLock::new(cheapest_listings));

        let analyzer_service = AnalyzerService {
            recent_sale_history: Arc::new(recent_sale_history),
            cheapest_items: Arc::new(cheapest_items),
            initiated: Arc::new(AtomicBool::new(false)),
            cheapest_ready: Arc::new(AtomicBool::new(false)),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ultros_clickhouse::ClickHouseClient::from_env()),
        };

        // Serialize the state
        analyzer_service
            .serialize_state_in(&data_dir, false)
            .await
            .unwrap();

        // Verify no snapshot exists because we aren't initiated.
        let mut entries = tokio::fs::read_dir(&data_dir).await.unwrap();
        let mut found = false;
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().ends_with(".columns.gz") {
                found = true;
            }
        }
        assert!(!found, "Should not have created a column snapshot");

        analyzer_service.initiated.store(true, Ordering::Relaxed);
        analyzer_service
            .serialize_state_in(&data_dir, false)
            .await
            .unwrap();

        // Verify a column snapshot exists.
        let mut entries = tokio::fs::read_dir(&data_dir).await.unwrap();
        let mut found = false;
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().ends_with(".columns.gz") {
                found = true;
            }
        }
        assert!(found, "Should have created a column snapshot");

        // Create a new service and restore from the snapshot
        let mut new_cheapest_items_map = BTreeMap::new();
        new_cheapest_items_map.insert(
            AnySelector::World(1),
            RwLock::new(CheapestListings::default()),
        );
        let new_cheapest_items = Arc::new(new_cheapest_items_map);

        let mut new_recent_sale_history_map = BTreeMap::new();
        new_recent_sale_history_map.insert(1, RwLock::new(SaleHistory::default()));
        let new_recent_sale_history = Arc::new(new_recent_sale_history_map);

        let new_analyzer_service = AnalyzerService {
            recent_sale_history: new_recent_sale_history.clone(),
            cheapest_items: new_cheapest_items.clone(),
            initiated: Arc::new(AtomicBool::new(false)),
            cheapest_ready: Arc::new(AtomicBool::new(false)),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ultros_clickhouse::ClickHouseClient::from_env()),
        };
        assert!(
            new_analyzer_service
                .try_restore_from_snapshot_in(&data_dir, Utc::now())
                .await
                .is_some()
        );

        // Check that the data was restored correctly.
        //
        // These guards must not outlive this block. `restore_dc_analyzer_service`
        // below shares `new_recent_sale_history`, and restoring takes a *write*
        // lock on it — holding a read guard across that call deadlocks the test
        // outright, which is why nothing past this point used to run.
        let cheapest_listings = {
            let sale_history = new_recent_sale_history.get(&1).unwrap().read().await;
            assert_eq!(sale_history.item_map.len(), 1);
            let cheapest_listings = new_cheapest_items
                .get(&AnySelector::World(1))
                .unwrap()
                .read()
                .await;
            assert_eq!(cheapest_listings.item_map.len(), 1);
            cheapest_listings.clone()
        };

        // Check Datacenter support
        let mut dc_cheapest_items = BTreeMap::new();
        dc_cheapest_items.insert(AnySelector::Datacenter(1), RwLock::new(cheapest_listings));
        let dc_cheapest_items = Arc::new(dc_cheapest_items);
        let dc_analyzer_service = AnalyzerService {
            recent_sale_history: new_recent_sale_history.clone(),
            cheapest_items: dc_cheapest_items.clone(),
            initiated: Arc::new(AtomicBool::new(true)),
            cheapest_ready: Arc::new(AtomicBool::new(true)),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ultros_clickhouse::ClickHouseClient::from_env()),
        };
        // Serialize
        dc_analyzer_service
            .serialize_state_in(&data_dir, false)
            .await
            .unwrap();
        // Restore
        let mut restore_dc_cheapest_items = BTreeMap::new();
        restore_dc_cheapest_items.insert(
            AnySelector::Datacenter(1),
            RwLock::new(CheapestListings::default()),
        );
        let restore_dc_cheapest_items = Arc::new(restore_dc_cheapest_items);
        let restore_dc_analyzer_service = AnalyzerService {
            recent_sale_history: new_recent_sale_history.clone(),
            cheapest_items: restore_dc_cheapest_items.clone(),
            initiated: Arc::new(AtomicBool::new(false)),
            cheapest_ready: Arc::new(AtomicBool::new(false)),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ultros_clickhouse::ClickHouseClient::from_env()),
        };
        assert!(
            restore_dc_analyzer_service
                .try_restore_from_snapshot_in(&data_dir, Utc::now())
                .await
                .is_some()
        );
        let restored_listings = restore_dc_cheapest_items
            .get(&AnySelector::Datacenter(1))
            .unwrap()
            .read()
            .await;
        assert_eq!(restored_listings.item_map.len(), 1);

        // Part 2: Snapshot Rotation
        // Create 5 more snapshots (total 6)
        for _ in 0..5 {
            analyzer_service
                .serialize_state_in(&data_dir, false)
                .await
                .unwrap();
            // Sleep for a second to ensure the timestamps are different
            sleep(Duration::from_secs(1)).await;
        }

        // Check that only 4 snapshots remain
        let mut entries = tokio::fs::read_dir(&data_dir).await.unwrap();
        let mut count = 0;
        while entries.next_entry().await.unwrap().is_some() {
            count += 1;
        }
        assert_eq!(count, 4);

        // Part 3: Snapshot Age
        // Restoring skips the Postgres reload entirely, so an old snapshot means
        // the analyzer serves old prices as live with nothing to show for it.
        // Every snapshot on disk was written just now, so a "now" far enough in
        // the future makes all of them stale without touching the clock.
        let restore_target = AnalyzerService {
            recent_sale_history: Arc::new(
                [(1, RwLock::new(SaleHistory::default()))]
                    .into_iter()
                    .collect(),
            ),
            cheapest_items: Arc::new(
                [(
                    AnySelector::World(1),
                    RwLock::new(CheapestListings::default()),
                )]
                .into_iter()
                .collect(),
            ),
            initiated: Arc::new(AtomicBool::new(false)),
            cheapest_ready: Arc::new(AtomicBool::new(false)),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ultros_clickhouse::ClickHouseClient::from_env()),
        };
        assert!(
            restore_target
                .try_restore_from_snapshot_in(&data_dir, Utc::now())
                .await
                .is_some(),
            "a snapshot written seconds ago must still be restorable"
        );
        assert!(
            restore_target
                .try_restore_from_snapshot_in(
                    &data_dir,
                    Utc::now() + MAX_SNAPSHOT_AGE + chrono::Duration::minutes(1)
                )
                .await
                .is_none(),
            "a snapshot past MAX_SNAPSHOT_AGE must be rejected so run_worker falls back to the DB"
        );
        assert!(
            restore_target
                .try_restore_from_snapshot_in(&data_dir, Utc::now() - chrono::Duration::hours(1))
                .await
                .is_none(),
            "a future-dated snapshot (clock skew / copied file) must be rejected, \
             not treated as fresh because its negative age passes the max-age check"
        );

        // Part 4: Torn writes (GlitchTip #7217).
        //
        // `serialize_state` must leave nothing behind that the restore scan
        // could mistake for a snapshot, and a truncated file that predates
        // this fix must be stepped over rather than taken as the newest.
        let leftovers: Vec<String> = {
            let mut dir = tokio::fs::read_dir(&data_dir).await.unwrap();
            let mut names = vec![];
            while let Ok(Some(e)) = dir.next_entry().await {
                names.push(e.file_name().to_string_lossy().into_owned());
            }
            names
        };
        assert!(
            leftovers.iter().all(|n| is_snapshot_name(n)),
            "serialize_state left a temp file behind: {leftovers:?}"
        );

        // Plant a torn gzip under a name *newer* than every good snapshot —
        // exactly what a SIGKILL partway through the shutdown write produced.
        let torn = data_dir.join(format!("snapshot-{}.bin.gz", Utc::now().timestamp() + 1));
        tokio::fs::write(&torn, &[0x1f, 0x8b, 0x08, 0x00, 0x00])
            .await
            .unwrap();
        assert!(
            restore_target
                .try_restore_from_snapshot_in(&data_dir, Utc::now() + chrono::Duration::seconds(2))
                .await
                .is_some(),
            "a truncated newest snapshot must be skipped, not abort the restore"
        );
        tokio::fs::remove_file(&torn).await.unwrap();

        // A leftover partial must never be picked up as the freshest snapshot,
        // which is why the temp name does not start with `snapshot-`: the
        // extension-stripping in `snapshot_age` would happily parse it.
        let partial = data_dir.join(format!(
            ".partial-snapshot-{}.bin.gz",
            Utc::now().timestamp() + 1
        ));
        tokio::fs::write(&partial, &[0x1f, 0x8b, 0x08, 0x00, 0x00])
            .await
            .unwrap();
        assert!(
            restore_target
                .try_restore_from_snapshot_in(&data_dir, Utc::now() + chrono::Duration::seconds(2))
                .await
                .is_some(),
            "a leftover partial write must be invisible to the restore scan"
        );
        tokio::fs::remove_file(&partial).await.unwrap();
    }

    #[test]
    fn partial_writes_are_not_mistaken_for_snapshots() {
        assert!(is_snapshot_name("snapshot-1787249095.bin.gz"));
        assert!(is_snapshot_name("snapshot-1787249095.columns.gz"));
        assert!(!is_snapshot_name(".partial-snapshot-1787249095.bin.gz"));
        assert!(!is_snapshot_name("snapshot-1787249095.columns.gz.part"));

        // The reason the temp file is not named `snapshot-<ts>.bin.gz.part`:
        // `snapshot_age` stops at the first `.`, so such a name would parse as
        // a perfectly fresh snapshot and sort newest.
        let now = chrono::DateTime::from_timestamp(1_787_249_100, 0).unwrap();
        assert_eq!(
            snapshot_age("snapshot-1787249095.bin.gz.part", now),
            Some(chrono::Duration::seconds(5)),
            "the age parser cannot be relied on to reject a partial name"
        );
        assert_eq!(
            snapshot_age(".partial-snapshot-1787249095.bin.gz", now),
            None
        );
    }

    #[test]
    fn snapshot_age_reads_the_timestamp_out_of_the_filename() {
        let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
        assert_eq!(
            snapshot_age("snapshot-9400.bin.gz", now),
            Some(chrono::Duration::seconds(600))
        );
        // Uncompressed snapshots are still readable by try_restore_from_snapshot.
        assert_eq!(
            snapshot_age("snapshot-10000.bin", now),
            Some(chrono::Duration::zero())
        );
        // A future-dated name yields a negative age, which the restore path
        // must reject rather than let slide under MAX_SNAPSHOT_AGE.
        assert_eq!(
            snapshot_age("snapshot-10600.bin.gz", now),
            Some(chrono::Duration::seconds(-600))
        );
    }

    /// An unreadable name must not be treated as fresh — the whole point of the
    /// check is that "we don't know how old this is" is a reason to reload from
    /// Postgres, not a reason to serve it.
    #[test]
    fn snapshot_age_rejects_names_it_cannot_parse() {
        let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
        assert_eq!(snapshot_age("snapshot.bin.gz", now), None);
        assert_eq!(snapshot_age("snapshot-notanumber.bin.gz", now), None);
        assert_eq!(snapshot_age("some-other-file.bin.gz", now), None);
        assert_eq!(snapshot_age("", now), None);
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;

        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = socket.read(&mut chunk).await.unwrap();
            if n == 0 {
                return String::from_utf8_lossy(&buf).into_owned();
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let is_chunked = headers.lines().any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("transfer-encoding")
                    && value.to_ascii_lowercase().contains("chunked")
            })
        });
        if is_chunked {
            while !buf[header_end..].windows(5).any(|w| w == b"0\r\n\r\n") {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        } else {
            let content_len = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    async fn spawn_recording_mock_clickhouse(
        responses: Vec<(u16, Vec<u8>)>,
    ) -> (
        ultros_clickhouse::ClickHouseClient,
        Arc<Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_clone = Arc::clone(&recorded);
        let handle = tokio::spawn(async move {
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let req = read_http_request(&mut socket).await;
                recorded_clone.lock().unwrap().push(req);
                let reason = if status == 200 {
                    "OK"
                } else {
                    "Internal Server Error"
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
                let _ = socket.shutdown().await;
            }
        });
        let client = ultros_clickhouse::ClickHouseClient::from_client(
            clickhouse::Client::default()
                .with_url(url)
                .with_compression(clickhouse::Compression::None)
                .with_validation(false),
        );
        (client, recorded, handle)
    }

    async fn spawn_mock_clickhouse(
        responses: Vec<(u16, Vec<u8>)>,
    ) -> (
        ultros_clickhouse::ClickHouseClient,
        tokio::task::JoinHandle<()>,
    ) {
        let (client, _recorded, handle) = spawn_recording_mock_clickhouse(responses).await;
        (client, handle)
    }

    fn encode_deep_scan_row(item_id: i32, hq: u8, world_id: i32, window_days: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&item_id.to_le_bytes());
        out.push(hq);
        out.extend_from_slice(&world_id.to_le_bytes());
        out.extend_from_slice(&window_days.to_le_bytes());
        // vwap, p50, p10, p25, p75, p90, median_abs_deviation
        for v in [5000u32, 5000, 4500, 4800, 5200, 5500, 200] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        // sample_size, cleaned_sample_size, excluded_count
        for v in [25u32, 24, 1] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        // unit_volume, gil_volume
        out.extend_from_slice(&50u64.to_le_bytes());
        out.extend_from_slice(&250_000u64.to_le_bytes());
        // unique_buyers, quality_score
        out.extend_from_slice(&12u32.to_le_bytes());
        out.push(90u8);
        // confidence_band_raw ("high")
        out.push(4u8);
        out.extend_from_slice(b"high");
        // launder_suspicion_pct
        out.extend_from_slice(&0.05f32.to_le_bytes());
        out
    }

    fn populated_analyzer(ch_client: ultros_clickhouse::ClickHouseClient) -> AnalyzerService {
        use ultros_db::entity::sale_history;

        let now = Utc::now().naive_utc();
        let mut history = SaleHistory::default();
        for hours_ago in [1, 2, 3] {
            history.add_sale(&sale_history::Model {
                id: hours_ago,
                quantity: 1,
                price_per_item: 5000,
                buying_character_id: hours_ago,
                hq: false,
                sold_item_id: 1,
                sold_date: now - chrono::Duration::hours(hours_ago.into()),
                world_id: 54,
            });
        }

        let listing = |price: i32| ActiveListing {
            id: 1,
            world_id: 54,
            item_id: 1,
            retainer_id: 1,
            price_per_unit: price,
            quantity: 1,
            hq: false,
            timestamp: now,
        };
        let mut world_cheapest = CheapestListings::default();
        world_cheapest.add_listing(&listing(5000));
        let mut region_cheapest = CheapestListings::default();
        region_cheapest.add_listing(&listing(1000));

        AnalyzerService {
            recent_sale_history: Arc::new(BTreeMap::from([(54, RwLock::new(history))])),
            cheapest_items: Arc::new(BTreeMap::from([
                (AnySelector::World(54), RwLock::new(world_cheapest)),
                (AnySelector::Region(1), RwLock::new(region_cheapest)),
            ])),
            initiated: Arc::new(AtomicBool::new(true)),
            cheapest_ready: Arc::new(AtomicBool::new(true)),
            cheapest_resync_in_flight: Arc::new(AtomicBool::new(false)),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ch_client),
        }
    }

    /// Boot order: the cheapest map is live once rebuilt, while everything that
    /// reads sale history keeps reporting warm-up until that load finishes.
    #[tokio::test]
    async fn cheapest_serves_before_sale_history_is_loaded() {
        let (ch, _server) = spawn_mock_clickhouse(vec![]).await;
        let analyzer = populated_analyzer(ch);
        analyzer.initiated.store(false, Ordering::Release);
        analyzer.cheapest_ready.store(false, Ordering::Release);
        let count = |listings: &CheapestListings| listings.item_map.len();

        assert!(matches!(
            analyzer
                .read_cheapest_items(&AnySelector::World(54), count)
                .await,
            Err(AnalyzerError::Uninitialized)
        ));

        // Cheapest rebuilt, sale history still loading.
        analyzer.cheapest_ready.store(true, Ordering::Release);
        assert_eq!(
            analyzer
                .read_cheapest_items(&AnySelector::World(54), count)
                .await
                .unwrap(),
            1
        );
        assert!(matches!(
            analyzer
                .read_sale_history(&AnySelector::World(54), |_| ())
                .await,
            Err(AnalyzerError::Uninitialized)
        ));
        assert!(analyzer.get_trends(54).await.is_none());

        // Sale history loaded too.
        analyzer.initiated.store(true, Ordering::Release);
        assert!(
            analyzer
                .read_sale_history(&AnySelector::World(54), |_| ())
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn trends_v1_marks_degraded_when_deep_scan_fails() {
        let (ch, server) = spawn_mock_clickhouse(vec![
            (500, b"Code: 241. MEMORY_LIMIT_EXCEEDED".to_vec()),
            (200, Vec::new()),
        ])
        .await;
        let analyzer = populated_analyzer(ch);

        let failed = analyzer
            .get_trends(54)
            .await
            .expect("analyzer is initiated");
        assert!(
            failed.degraded,
            "ClickHouse error must mark trends v1 degraded"
        );
        assert!(
            !failed.data.high_velocity.is_empty(),
            "Pass-1 trend bucket must still be returned"
        );

        let healthy = analyzer
            .get_trends(54)
            .await
            .expect("analyzer is initiated");
        assert!(
            !healthy.degraded,
            "successful deep_scan_batch must not mark trends v1 degraded"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn trends_v2_marks_degraded_when_deep_scan_or_sparklines_fail() {
        let (ch, server) = spawn_mock_clickhouse(vec![
            // Case 1: deep_scan_batch fails -> empty data + degraded = true
            (500, b"Code: 241. MEMORY_LIMIT_EXCEEDED".to_vec()),
            // Case 2: deep_scan_batch succeeds, sparklines_batch fails -> zero-filled sparklines + degraded = true
            (200, encode_deep_scan_row(1, 0, 54, 30)),
            (500, b"Code: 159. TIMEOUT_EXCEEDED".to_vec()),
            // Case 3: both succeed -> degraded = false
            (200, encode_deep_scan_row(1, 0, 54, 30)),
            (200, Vec::new()),
        ])
        .await;
        let analyzer = populated_analyzer(ch);

        let deep_scan_failed = analyzer
            .get_trends_v2(54, 30, false)
            .await
            .expect("analyzer is initiated");
        assert!(deep_scan_failed.degraded);
        assert!(deep_scan_failed.data.is_empty());

        let sparklines_failed = analyzer
            .get_trends_v2(54, 30, false)
            .await
            .expect("analyzer is initiated");
        assert!(
            sparklines_failed.degraded,
            "sparklines_batch failure must mark trends v2 degraded"
        );
        assert_eq!(sparklines_failed.data.len(), 1);
        assert_eq!(sparklines_failed.data[0].sparkline_24h, vec![0; 24]);

        let healthy = analyzer
            .get_trends_v2(54, 30, false)
            .await
            .expect("analyzer is initiated");
        assert!(!healthy.degraded);
        assert_eq!(healthy.data.len(), 1);
        server.await.unwrap();
    }

    #[test]
    fn equal_profit_on_different_replicas_keeps_the_same_scan_and_page_boundaries() {
        let mut rows: Vec<_> = (0..405)
            .map(|id| ResaleStats {
                profit: if id == 404 { 200 } else { 100 },
                item_id: id / 2,
                hq: id % 2 == 1,
                world_id: 54,
                sold_within: SoldWithin::Today(SoldAmount(1)),
                return_on_investment: 100.0,
                buy_price: 100,
                est_sale_price: 211,
                velocity_per_day: None,
                buffer_sale_count: 1,
                recent_price_low: 211,
                recent_price_high: 211,
                confidence_band: ultros_api_types::trends::ConfidenceBand::Unknown,
                vwap_30d: 0,
                sample_size_30d: 0,
                launder_suspicion: 0.0,
            })
            .collect();
        for _ in 0..3 {
            rows.rotate_left(67);
            rows.reverse();
            let mut ranked = rows.clone();
            rank_resale_candidates(&mut ranked);
            let ids: Vec<_> = ranked
                .into_iter()
                .map(|s| s.item_id * 2 + i32::from(s.hq))
                .collect();
            assert_eq!(ids, std::iter::once(404).chain(0..199).collect::<Vec<_>>());
        }
    }

    #[tokio::test]
    async fn best_resale_marks_degraded_when_deep_scan_fails() {
        use ultros_db::entity::{datacenter, region, world};

        let world_cache = Arc::new(WorldCache::from_models(
            vec![world::Model {
                id: 54,
                name: "Sargatanas".into(),
                datacenter_id: 10,
            }],
            vec![datacenter::Model {
                id: 10,
                name: "Aether".into(),
                region_id: 1,
            }],
            vec![region::Model {
                id: 1,
                name: "North-America".into(),
            }],
        ));

        let (ch, server) = spawn_mock_clickhouse(vec![
            (500, b"Code: 241. MEMORY_LIMIT_EXCEEDED".to_vec()),
            (200, Vec::new()),
        ])
        .await;
        let analyzer = populated_analyzer(ch);

        let failed = analyzer
            .get_best_resale(54, 1, ResaleOptions::default(), &world_cache)
            .await
            .expect("analyzer is initiated");
        assert!(
            failed.degraded,
            "deep_scan_batch failure must mark best_resale degraded"
        );
        assert_eq!(failed.data.len(), 1);

        let healthy = analyzer
            .get_best_resale(54, 1, ResaleOptions::default(), &world_cache)
            .await
            .expect("analyzer is initiated");
        assert!(
            !healthy.degraded,
            "successful deep_scan_batch must not mark best_resale degraded"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_snapshot_requires_verified_restorable_generation() {
        let dir = tempfile::tempdir().unwrap();
        let analyzer = populated_analyzer(ultros_clickhouse::ClickHouseClient::from_env());

        let snapshot_files = || {
            let mut paths: Vec<PathBuf> = std::fs::read_dir(dir.path())
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(is_snapshot_name)
                })
                .collect();
            paths.sort();
            paths
        };

        // Corrupt, truncated, and `.part` files on disk must NEVER suppress a
        // shutdown write — even with recent timestamps.
        let now = Utc::now();
        let truncated = dir
            .path()
            .join(format!("snapshot-{}.columns.gz", now.timestamp() - 30));
        tokio::fs::write(&truncated, &[0x1f, 0x8b, 0x08, 0x00, 0x00])
            .await
            .unwrap();
        let part_file = dir
            .path()
            .join(format!("snapshot-{}.columns.gz.part", now.timestamp() - 10));
        tokio::fs::write(&part_file, b"partial-tail").await.unwrap();

        // Attempt to restore from the corrupt directory -> fails, leaves
        // `last_verified_snapshot` empty.
        assert!(
            analyzer
                .try_restore_from_snapshot_in(dir.path(), now)
                .await
                .is_none()
        );
        assert!(
            !analyzer
                .has_verified_recent_snapshot_in(dir.path(), now, SHUTDOWN_SNAPSHOT_MAX_AGE)
                .await
        );

        // Shutdown must therefore write a real, restorable snapshot.
        analyzer
            .serialize_state_on_shutdown_in(dir.path(), now)
            .await;
        let files = snapshot_files();
        assert_eq!(
            files.len(),
            2,
            "shutdown must write a real snapshot when only a truncated file exists"
        );
        let written_path = files
            .iter()
            .find(|p| *p != &truncated)
            .expect("new snapshot written")
            .clone();
        // Verify the written file is genuinely restorable.
        snapshot::read(&written_path).expect("shutdown snapshot must decode cleanly");

        // While `projection_complete` is false, even a verified intact snapshot
        // must NOT suppress a shutdown write (the pre-backfill path relies on
        // the shutdown snapshot to avoid a lossy merge).
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let before_incomplete = snapshot_files().len();
        analyzer
            .serialize_state_on_shutdown_in(dir.path(), Utc::now() + chrono::Duration::seconds(2))
            .await;
        assert_eq!(
            snapshot_files().len(),
            before_incomplete + 1,
            "shutdown must not skip while recent_sale_history projection is incomplete"
        );

        // Once `projection_complete` is true and this analyzer holds a verified
        // intact recent snapshot generation, shutdown within
        // `SHUTDOWN_SNAPSHOT_MAX_AGE` skips writing.
        analyzer.projection_complete.store(true, Ordering::Release);
        let written_path = snapshot_files().into_iter().last().unwrap();
        let before_count = snapshot_files().len();
        analyzer
            .serialize_state_on_shutdown_in(dir.path(), Utc::now() + chrono::Duration::seconds(5))
            .await;
        assert_eq!(
            snapshot_files().len(),
            before_count,
            "verified intact snapshot within skip window must suppress shutdown write"
        );

        // If the verified snapshot ages past `SHUTDOWN_SNAPSHOT_MAX_AGE`,
        // shutdown must NOT skip.
        assert!(
            !analyzer
                .has_verified_recent_snapshot_in(
                    dir.path(),
                    Utc::now() + SHUTDOWN_SNAPSHOT_MAX_AGE + chrono::Duration::seconds(60),
                    SHUTDOWN_SNAPSHOT_MAX_AGE,
                )
                .await
        );

        // If the verified snapshot on disk is truncated, the O(1) metadata
        // check must catch it and force a fresh shutdown write.
        tokio::fs::write(&written_path, b"trunc").await.unwrap();
        assert!(
            !analyzer
                .has_verified_recent_snapshot_in(dir.path(), Utc::now(), SHUTDOWN_SNAPSHOT_MAX_AGE)
                .await
        );
        // Sleep 1s so the new snapshot filename gets a distinct second.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        analyzer
            .serialize_state_on_shutdown_in(dir.path(), Utc::now())
            .await;
        assert_eq!(
            snapshot_files().len(),
            before_count + 1,
            "truncating the verified snapshot must trigger a fresh shutdown write"
        );
    }

    #[tokio::test]
    async fn authoritative_projection_load_preserves_multiplicity_late_sales_and_live_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let source = populated_analyzer(ultros_clickhouse::ClickHouseClient::from_env());
        source.serialize_state_in(dir.path(), false).await.unwrap();

        let target = AnalyzerService {
            recent_sale_history: Arc::new(BTreeMap::from([(54, RwLock::default())])),
            cheapest_items: Arc::new(BTreeMap::from([(
                AnySelector::World(54),
                RwLock::default(),
            )])),
            initiated: Arc::new(AtomicBool::new(false)),
            cheapest_ready: Arc::new(AtomicBool::new(false)),
            cheapest_resync_in_flight: Arc::default(),
            cheapest_rebuild: Arc::default(),
            last_verified_snapshot: Arc::default(),
            projection_complete: Arc::default(),
            floors: Vec::new(),
            analytics: Arc::new(ultros_clickhouse::ClickHouseClient::from_env()),
        };

        let restored_ts = target
            .try_restore_from_snapshot_in(dir.path(), Utc::now() + chrono::Duration::seconds(1))
            .await
            .expect("real snapshot must restore");
        assert!(
            target
                .has_verified_recent_snapshot_in(
                    dir.path(),
                    restored_ts + chrono::Duration::seconds(30),
                    SHUTDOWN_SNAPSHOT_MAX_AGE,
                )
                .await,
            "restored snapshot must count as a verified generation"
        );

        let existing_sale = {
            let guard = target.recent_sale_history[&54].read().await;
            guard.item_map[&ItemKey {
                item_id: 1,
                hq: false,
            }][0]
        };

        let newer_date = existing_sale.sale_date + chrono::Duration::minutes(5);
        let late_arriving_old_date = existing_sale.sale_date - chrono::Duration::hours(4);
        let rows = [
            // Two distinct purchases at the EXACT same second & price.
            Ok::<_, &str>(ultros_db::sales::RecentProjectionSale {
                pg_id: 101,
                sold_item_id: 1,
                hq: false,
                price_per_item: existing_sale.price_per_item,
                sold_date: existing_sale.sale_date,
                world_id: 54,
            }),
            Ok(ultros_db::sales::RecentProjectionSale {
                pg_id: 102,
                sold_item_id: 1,
                hq: false,
                price_per_item: existing_sale.price_per_item,
                sold_date: existing_sale.sale_date,
                world_id: 54,
            }),
            // Newer sale after snapshot.
            Ok(ultros_db::sales::RecentProjectionSale {
                pg_id: 103,
                sold_item_id: 1,
                hq: false,
                price_per_item: 2_500,
                sold_date: newer_date,
                world_id: 54,
            }),
            // Late-arriving sale whose `sold_date` predates the snapshot by hours.
            Ok(ultros_db::sales::RecentProjectionSale {
                pg_id: 104,
                sold_item_id: 1,
                hq: false,
                price_per_item: 4_200,
                sold_date: late_arriving_old_date,
                world_id: 54,
            }),
        ];
        let (history, loaded_pg_ids, loaded) =
            rebuild::load_history_with_ids([54].into_iter(), futures::stream::iter(rows))
                .await
                .unwrap();
        assert_eq!(loaded, 4);
        assert!(loaded_pg_ids.contains(&101));
        assert!(loaded_pg_ids.contains(&102));
        assert!(loaded_pg_ids.contains(&103));
        assert!(loaded_pg_ids.contains(&104));

        let sales = &history[&54].item_map[&ItemKey {
            item_id: 1,
            hq: false,
        }];
        assert_eq!(sales.len(), 4);
        assert_eq!(sales[0].price_per_item, 2_500);
        let same_ts_count = sales
            .iter()
            .filter(|s| {
                s.sale_date == existing_sale.sale_date
                    && s.price_per_item == existing_sale.price_per_item
            })
            .count();
        assert_eq!(
            same_ts_count, 2,
            "both distinct same-second/same-price sales must be preserved"
        );
        assert!(
            sales
                .iter()
                .any(|s| s.sale_date == late_arriving_old_date && s.price_per_item == 4_200),
            "late-arriving sale older than snapshot must not be dropped"
        );

        // Boot-to-live handoff deduplication skips already-loaded `pg_id`s
        // once, allows fresh live events, and clears proactively on expiry.
        let mut dedup = BootSaleDedup::new(loaded_pg_ids, std::time::Duration::from_secs(60));
        let now = tokio::time::Instant::now();
        assert!(dedup.is_active());
        assert!(dedup.should_skip(103, now));
        assert!(!dedup.should_skip(999, now));
        dedup.clear();
        assert!(!dedup.is_active());
        assert!(!dedup.should_skip(102, now));
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_custom_deep_scan_row(
        item_id: i32,
        hq: u8,
        world_id: i32,
        window_days: u16,
        vwap: u32,
        sample_size: u32,
        unit_volume: u64,
        confidence_band_raw: &str,
        launder_suspicion_pct: f32,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&item_id.to_le_bytes());
        out.push(hq);
        out.extend_from_slice(&world_id.to_le_bytes());
        out.extend_from_slice(&window_days.to_le_bytes());
        for v in [vwap, vwap, vwap, vwap, vwap, vwap, 100u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [sample_size, sample_size, 0u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&unit_volume.to_le_bytes());
        out.extend_from_slice(&(unit_volume * u64::from(vwap)).to_le_bytes());
        out.extend_from_slice(&10u32.to_le_bytes());
        out.push(90u8);
        out.push(confidence_band_raw.len() as u8);
        out.extend_from_slice(confidence_band_raw.as_bytes());
        out.extend_from_slice(&launder_suspicion_pct.to_le_bytes());
        out
    }

    fn encode_sparkline_row(item_id: i32, hq: u8, world_id: i32, points: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&item_id.to_le_bytes());
        out.push(hq);
        out.extend_from_slice(&world_id.to_le_bytes());
        out.push(points.len() as u8);
        for &p in points {
            out.extend_from_slice(&p.to_le_bytes());
        }
        let first = points.iter().copied().find(|&p| p > 0).unwrap_or(0);
        let last = points.iter().rev().copied().find(|&p| p > 0).unwrap_or(0);
        out.extend_from_slice(&first.to_le_bytes());
        out.extend_from_slice(&last.to_le_bytes());
        out
    }

    #[tokio::test]
    async fn trends_v2_only_requests_sparklines_for_surviving_top_500_items() {
        use ultros_db::entity::sale_history;

        let now = Utc::now().naive_utc();
        let mut history = SaleHistory::default();
        let mut cheapest = CheapestListings::default();
        let mut deep_scan_body = Vec::new();

        // 550 healthy items: unit_volume grows with item_id so items 51..=550
        // form the surviving top 500 and items 1..=50 are truncated away.
        // Plus 35 suspicious items (551..=585) and 35 empty-window items
        // (586..=620) with huge volume that must be filtered out BEFORE
        // sparklines_batch is requested.
        for id in 1..=620i32 {
            history.add_sale(&sale_history::Model {
                id,
                quantity: 1,
                price_per_item: 5000,
                buying_character_id: id,
                hq: false,
                sold_item_id: id,
                sold_date: now - chrono::Duration::minutes(10),
                world_id: 54,
            });
            cheapest.item_map.insert(
                ItemKey {
                    item_id: id,
                    hq: false,
                },
                CheapestListingValue {
                    price: 4800,
                    world_id: 54,
                },
            );

            let row = if id <= 550 {
                encode_custom_deep_scan_row(id, 0, 54, 30, 5000, 25, (id as u64) * 10, "high", 0.05)
            } else if id <= 585 {
                encode_custom_deep_scan_row(
                    id,
                    0,
                    54,
                    30,
                    5000,
                    25,
                    1_000_000 + id as u64,
                    "unusable",
                    0.95,
                )
            } else {
                encode_custom_deep_scan_row(id, 0, 54, 30, 0, 0, 2_000_000 + id as u64, "high", 0.0)
            };
            deep_scan_body.extend_from_slice(&row);
        }

        let top_points: Vec<u32> = (1..=24).map(|h| 5000 + h * 10).collect();
        let cutoff_points: Vec<u32> = (1..=24).map(|h| 4000 + h * 5).collect();
        let mut sparklines_body = Vec::new();
        sparklines_body.extend_from_slice(&encode_sparkline_row(550, 0, 54, &top_points));
        sparklines_body.extend_from_slice(&encode_sparkline_row(51, 0, 54, &cutoff_points));

        let (ch, recorded, server) =
            spawn_recording_mock_clickhouse(vec![(200, deep_scan_body), (200, sparklines_body)])
                .await;

        let analyzer = AnalyzerService::from_test_parts(
            BTreeMap::from([(54, history)]),
            BTreeMap::from([(AnySelector::World(54), cheapest)]),
            true,
            Arc::new(ch),
        );

        let result = analyzer
            .get_trends_v2(54, 30, false)
            .await
            .expect("analyzer is initiated");
        server.await.unwrap();

        assert!(!result.degraded);
        assert_eq!(result.data.len(), 500);
        assert_eq!(result.data[0].item_id, 550);
        assert_eq!(result.data[0].sparkline_24h, top_points);
        assert_eq!(result.data[499].item_id, 51);
        assert_eq!(result.data[499].sparkline_24h, cutoff_points);

        let requests = recorded.lock().unwrap();
        assert_eq!(
            requests.len(),
            2,
            "expected exactly one deep_scan_batch and one sparklines_batch"
        );
        let spark_req = &requests[1];
        assert!(
            spark_req.contains("sales_hourly FINAL"),
            "second ClickHouse query should be sparklines_batch"
        );

        let array_start = spark_req
            .find("arrayJoin([")
            .expect("sparklines query must contain arrayJoin([")
            + "arrayJoin([".len();
        let array_end = spark_req[array_start..]
            .find("])")
            .expect("sparklines arrayJoin must close")
            + array_start;
        let tuple_list = &spark_req[array_start..array_end];
        let requested_ids: std::collections::BTreeSet<i32> = tuple_list
            .split("),(")
            .map(|entry| {
                let cleaned = entry.trim_matches(|c| c == '(' || c == ')');
                cleaned
                    .split(',')
                    .next()
                    .unwrap()
                    .parse::<i32>()
                    .expect("valid item_id in tuple")
            })
            .collect();
        let expected_ids: std::collections::BTreeSet<i32> = (51..=550).collect();
        assert_eq!(
            requested_ids, expected_ids,
            "sparklines_batch must only request the 500 surviving top-N items"
        );
    }

    #[tokio::test]
    async fn trends_v2_skips_sparklines_query_when_no_items_survive_filtering() {
        let filtered_out =
            encode_custom_deep_scan_row(1, 0, 54, 30, 5000, 25, 100, "unusable", 0.9);
        let (ch, recorded, server) =
            spawn_recording_mock_clickhouse(vec![(200, filtered_out)]).await;
        let analyzer = populated_analyzer(ch);

        let result = analyzer
            .get_trends_v2(54, 30, false)
            .await
            .expect("analyzer is initiated");
        server.await.unwrap();

        assert!(!result.degraded);
        assert!(result.data.is_empty());
        assert_eq!(
            recorded.lock().unwrap().len(),
            1,
            "sparklines_batch must be skipped when 0 rows survive filtering"
        );
    }

    #[tokio::test]
    async fn a_stalled_best_resale_query_does_not_block_live_cache_writes() {
        use tokio::io::AsyncReadExt;
        use ultros_db::entity::{datacenter, region, world};

        let world_cache = Arc::new(WorldCache::from_models(
            vec![world::Model {
                id: 54,
                name: "Sargatanas".into(),
                datacenter_id: 10,
            }],
            vec![datacenter::Model {
                id: 10,
                name: "Aether".into(),
                region_id: 1,
            }],
            vec![region::Model {
                id: 1,
                name: "North-America".into(),
            }],
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            assert!(socket.read(&mut buffer).await.unwrap() > 0);
            started_tx.send(()).unwrap();
            release_rx.await.unwrap();
        });

        let analyzer = populated_analyzer(ultros_clickhouse::ClickHouseClient::from_client(
            clickhouse::Client::default().with_url(url),
        ));
        let reader = analyzer.clone();
        let wc = Arc::clone(&world_cache);
        let query = tokio::spawn(async move {
            reader
                .get_best_resale(54, 1, ResaleOptions::default(), &wc)
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), started_rx)
            .await
            .expect("the query must reach the local HTTP endpoint")
            .unwrap();

        assert!(!query.is_finished(), "the HTTP response is still stalled");
        assert!(
            analyzer.recent_sale_history[&54].try_write().is_ok(),
            "a ClickHouse round trip must not hold sale_history read lock"
        );
        assert!(
            analyzer.cheapest_items[&AnySelector::Region(1)]
                .try_write()
                .is_ok(),
            "a ClickHouse round trip must not hold region cheapest lock"
        );
        assert!(
            analyzer.cheapest_items[&AnySelector::World(54)]
                .try_write()
                .is_ok(),
            "a ClickHouse round trip must not hold world cheapest lock"
        );

        release_tx.send(()).unwrap();
        server.await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), query)
            .await
            .unwrap()
            .unwrap();
    }
}
