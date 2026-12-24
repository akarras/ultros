//! `ultros-store`: pure-Rust Parquet + `mmap` market analytics and cold archive
//! engine for Ultros.
//!
//! Experimental secondary store. Keep the original PostgreSQL and ClickHouse
//! data until completeness, recovery and resource use have been validated.

pub mod archive;
pub mod backup;
mod coverage;
pub mod events;
pub mod install;
mod listing_alive;
pub mod listing_snapshots;
pub use listing_alive::ListingObservation;
pub mod live_rings;
mod live_sales;
pub mod mmap_table;
pub mod parquet_io;
pub mod records;
pub mod rollups;
mod series_partitions;
mod sorted_runs;
pub mod wal;
mod window;

/// Lowercase hex of a digest, the way the rest of the workspace does it.
///
/// sha2 0.11 returns a `digest::Array` newtype which — unlike 0.10's
/// `GenericArray` — does not implement `LowerHex`, so `format!("{:x}", ..)`
/// no longer compiles. This produces the same 64 lowercase hex digits the
/// old formatting did, so archive manifests, backup records, coverage keys
/// and snapshot filenames written before the bump still verify.
pub(crate) fn hex_digest(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex
}

#[cfg(test)]
mod hex_digest_tests {
    use sha2::{Digest, Sha256};

    /// Pins the exact strings the old `format!("{:x}", ..)` produced, since
    /// they are persisted in archive manifests, backup records and snapshot
    /// filenames on disk.
    #[test]
    fn hex_digest_matches_known_sha256_vectors() {
        assert_eq!(
            super::hex_digest(&Sha256::digest(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            super::hex_digest(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(super::hex_digest(&[0x00, 0x0f, 0xff]), "000fff");
    }
}

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use thiserror::Error;

use crate::archive::{
    ArchiveManifest, ArchiveYearEntry, PriceDensityCell, PriceSeriesBucket,
    aggregate_daily_bars_to_series, aggregate_raw_sales_to_series, compact_year_archive,
    compute_price_density_from_pairs, query_raw_sales_files_cached, read_manifest,
};
use crate::live_rings::{
    CategoryHeatRow, MarketPulseSummary, MoverDirection, MoverRow, MoverScope, SalesHourlyRing,
    SparklineRow, WorldKpi5MinRing,
};
pub use crate::live_sales::SaleFiles;
use crate::mmap_table::VersionedTable;
use crate::parquet_io::{
    DEFAULT_ROW_GROUP_ROWS, KWaySaleMerge, ParquetMetaCache, query_sales_prices_parquet_cached,
    query_undercuts_parquet, write_sales_parquet_stream, write_undercut_parquet,
};
use crate::records::{
    CompactDigest8, DailyBarRecord, FloorChangeRecord, ItemStatsRecord, ListingAliveRecord,
    PackedItemKey, QualityScoreRecord, SaleRecord, SaleStatsRecord, UndercutRecord,
};
use crate::rollups::{WorldTotals, compute_daily_bars};
use crate::wal::{WalWriter, replay_wal};

pub const SUPPORTED_WINDOWS: [u16; 4] = [1, 7, 30, 90];

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Arrow error: {0}")]
    Arrow(#[from] arrow_schema::ArrowError),
    #[error("Parquet error: {0}")]
    Parquet(String),
    #[error("Corrupt serving table: {0}")]
    CorruptTable(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
}

impl From<parquet::errors::ParquetError> for StoreError {
    fn from(e: parquet::errors::ParquetError) -> Self {
        Self::Parquet(e.to_string())
    }
}

/// Configuration for [`UltrosStore`].
#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub root_dir: PathBuf,
    /// ZSTD compression level for daily & cold archive Parquet files (default 3).
    pub zstd_level: i32,
    /// Whether WAL appends call `sync_data` immediately.
    pub fsync_wal: bool,
}

impl StoreConfig {
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        Self {
            root_dir: root_dir.into(),
            zstd_level: 3,
            fsync_wal: true,
        }
    }
}

/// Merged bulk listing-alive row for one `(item_id, hq)` across a world, DC, or
/// Region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BulkListingAlive {
    pub item_id: i32,
    pub hq: u8,
    pub alive_count: u32,
    pub alive_units: u64,
    pub distinct_retainers: u32,
    pub oldest_reviewed_at: u32,
    pub median_age_secs: u32,
    pub floor_alive: u32,
}

struct WalTail {
    rows: Vec<SaleRecord>,
    // A failed flush can leave a published partition overlapping the WAL.
    // Price-only reads need full keys until successful compaction.
    may_overlap: bool,
}

/// Unified pure-Rust analytics & archive store handle.
pub struct UltrosStore {
    events: events::Journal,
    sales_status: coverage::SalesStatus,
    cfg: StoreConfig,
    _writer_lock: fs::File,
    sales_wal: Mutex<WalWriter<SaleRecord>>,
    wal_tail: RwLock<WalTail>,
    kpi_ring: RwLock<WorldKpi5MinRing>,
    hourly_ring: RwLock<SalesHourlyRing>,

    // Fixed-layout mmap serving tables (hot-swapped atomically via ArcSwap).
    item_stats_1d: VersionedTable<ItemStatsRecord>,
    item_stats_7d: VersionedTable<ItemStatsRecord>,
    item_stats_30d: VersionedTable<ItemStatsRecord>,
    item_stats_90d: VersionedTable<ItemStatsRecord>,

    sale_stats_1d: VersionedTable<SaleStatsRecord>,
    sale_stats_7d: VersionedTable<SaleStatsRecord>,
    sale_stats_30d: VersionedTable<SaleStatsRecord>,
    sale_stats_90d: VersionedTable<SaleStatsRecord>,

    quality_scores: VersionedTable<QualityScoreRecord>,
    sales_daily: VersionedTable<DailyBarRecord>,
    series: Mutex<series_partitions::SeriesPartitions>,
    listing_alive: VersionedTable<ListingAliveRecord>,
    /// Precomputed per-world sum of `alive_count` (~1.5 KB across 96 worlds)
    /// so `active_listing_count` runs in <1 µs instead of scanning 800k rows.
    listing_alive_totals: ArcSwap<HashMap<u16, u64>>,
    floor_changes: VersionedTable<FloorChangeRecord>,
    floor_anchors: RwLock<BTreeMap<u16, i64>>,
    undercuts: VersionedTable<UndercutRecord>,
    parquet_meta_cache: ParquetMetaCache,
    sale_catalog: live_sales::SaleCatalog,
}

impl UltrosStore {
    pub fn open(cfg: StoreConfig) -> Result<Arc<Self>, StoreError> {
        let wal_dir = cfg.root_dir.join("wal");
        let serving_dir = cfg.root_dir.join("serving");
        fs::create_dir_all(&wal_dir)?;
        let writer_lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(wal_dir.join("writer.lock"))?;
        writer_lock
            .try_lock()
            .map_err(|err| StoreError::Io(err.into()))?;
        fs::create_dir_all(&serving_dir)?;
        fs::create_dir_all(cfg.root_dir.join("parquet/sales/daily"))?;
        fs::create_dir_all(cfg.root_dir.join("parquet/sales/archive"))?;
        fs::create_dir_all(cfg.root_dir.join("parquet/undercuts/daily"))?;
        archive::postgres::finish_install(&cfg.root_dir)?;

        let wal_path = wal_dir.join("sales.wal");
        let recovered = replay_wal::<SaleRecord>(&wal_path)?;
        let mut kpi_ring = WorldKpi5MinRing::default();
        let mut hourly_ring = SalesHourlyRing::default();
        for s in &recovered {
            kpi_ring.record(s);
            hourly_ring.record(s);
        }
        let sales_wal = WalWriter::open(&wal_path)?;

        let listing_alive =
            VersionedTable::<ListingAliveRecord>::open_latest(&serving_dir, "listing_alive")?;
        let mut initial_totals: HashMap<u16, u64> = HashMap::new();
        if let Some(tbl) = listing_alive.load() {
            for idx in 0..tbl.len() {
                let raw = tbl.raw_record(idx);
                let w = ListingAliveRecord::decode_world_id(raw);
                let c = u64::from(ListingAliveRecord::decode_alive_count(raw));
                *initial_totals.entry(w).or_default() += c;
            }
        }

        let anchors_path = serving_dir.join("floor_anchors.json");
        let initial_anchors: BTreeMap<u16, i64> = if anchors_path.exists() {
            fs::read(&anchors_path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };

        Ok(Arc::new(Self {
            events: events::Journal::open(&cfg.root_dir)?,
            sales_status: coverage::SalesStatus::default(),
            item_stats_1d: VersionedTable::open_latest(&serving_dir, "item_stats_1d")?,
            item_stats_7d: VersionedTable::open_latest(&serving_dir, "item_stats_7d")?,
            item_stats_30d: VersionedTable::open_latest(&serving_dir, "item_stats_30d")?,
            item_stats_90d: VersionedTable::open_latest(&serving_dir, "item_stats_90d")?,
            sale_stats_1d: VersionedTable::open_latest(&serving_dir, "sale_stats_1d")?,
            sale_stats_7d: VersionedTable::open_latest(&serving_dir, "sale_stats_7d")?,
            sale_stats_30d: VersionedTable::open_latest(&serving_dir, "sale_stats_30d")?,
            sale_stats_90d: VersionedTable::open_latest(&serving_dir, "sale_stats_90d")?,
            quality_scores: VersionedTable::open_latest(&serving_dir, "item_quality")?,
            sales_daily: VersionedTable::open_latest(&serving_dir, "sales_daily")?,
            series: Mutex::default(),
            listing_alive,
            listing_alive_totals: ArcSwap::from_pointee(initial_totals),
            floor_changes: VersionedTable::open_latest(&serving_dir, "floor_changes")?,
            floor_anchors: RwLock::new(initial_anchors),
            undercuts: VersionedTable::open_latest(&serving_dir, "undercuts")?,
            parquet_meta_cache: ParquetMetaCache::default(),
            sale_catalog: live_sales::SaleCatalog::default(),
            cfg,
            _writer_lock: writer_lock,
            sales_wal: Mutex::new(sales_wal),
            wal_tail: RwLock::new(WalTail {
                may_overlap: !recovered.is_empty(),
                rows: recovered,
            }),
            kpi_ring: RwLock::new(kpi_ring),
            hourly_ring: RwLock::new(hourly_ring),
        }))
    }

    /// Like [`Self::open`], but give the process that has the store, usually a
    /// stopping worker, up to `wait` to let go of it.
    pub fn open_within(cfg: StoreConfig, wait: Duration) -> Result<Arc<Self>, StoreError> {
        let deadline = Instant::now() + wait;
        loop {
            match Self::open(cfg.clone()) {
                Err(StoreError::Io(err))
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                other => return other,
            }
        }
    }

    pub fn root_dir(&self) -> &Path {
        &self.cfg.root_dir
    }

    pub fn archive_dir(&self) -> PathBuf {
        self.cfg.root_dir.join("parquet/sales/archive")
    }

    pub fn archive_manifest(&self) -> Result<ArchiveManifest, StoreError> {
        read_manifest(&self.archive_dir())
    }

    /// Timestamp (`computed_at_unix`) of the active `listing_alive` table, or
    /// `None` before the first refresh.
    pub fn listing_alive_computed_at(&self) -> Option<i64> {
        self.listing_alive.load().map(|t| t.computed_at_unix())
    }

    /// Record (or preserve earliest) per-world floor coverage anchor timestamp
    /// and persist `serving/floor_anchors.json`.
    pub fn record_floor_anchors(
        &self,
        world_ids: &[u16],
        anchor_unix: i64,
    ) -> Result<(), StoreError> {
        let mut guard = self
            .floor_anchors
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for &w in world_ids {
            guard
                .entry(w)
                .and_modify(|existing| {
                    if anchor_unix < *existing {
                        *existing = anchor_unix;
                        changed = true;
                    }
                })
                .or_insert_with(|| {
                    changed = true;
                    anchor_unix
                });
        }
        if changed {
            let path = self.cfg.root_dir.join("serving/floor_anchors.json");
            let tmp = self.cfg.root_dir.join("serving/floor_anchors.json.tmp");
            if let Ok(body) = serde_json::to_vec_pretty(&*guard) {
                fs::write(&tmp, body)?;
                fs::rename(&tmp, &path)?;
            }
        }
        Ok(())
    }

    pub fn floor_anchors(&self, world_ids: &[u16]) -> BTreeMap<i32, i64> {
        let guard = self.floor_anchors.read().unwrap_or_else(|e| e.into_inner());
        world_ids
            .iter()
            .filter_map(|&w| guard.get(&w).map(|&ts| (i32::from(w), ts)))
            .collect()
    }

    /// Append live sales to the crash-safe WAL and update the in-RAM live rings
    /// in O(1) per sale.
    pub fn append_sales(&self, sales: &[SaleRecord]) -> Result<(), StoreError> {
        if sales.is_empty() {
            return Ok(());
        }
        {
            let mut wal = self.sales_wal.lock().unwrap_or_else(|e| e.into_inner());
            wal.append_batch(sales, self.cfg.fsync_wal)?;
            let mut tail = self.wal_tail.write().unwrap_or_else(|e| e.into_inner());
            tail.rows.extend_from_slice(sales);
            self.series
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .invalidate(sales);
        }
        self.warm_live_rings(sales);
        Ok(())
    }

    /// Seed the in-RAM 50h KPI and 48h hourly rings without writing to the WAL
    /// (used at startup to warm the rings from recent daily Parquet files).
    pub fn warm_live_rings(&self, sales: &[SaleRecord]) {
        if sales.is_empty() {
            return;
        }
        {
            let mut kpi = self.kpi_ring.write().unwrap_or_else(|e| e.into_inner());
            for s in sales {
                kpi.record(s);
            }
        }
        {
            let mut hourly = self.hourly_ring.write().unwrap_or_else(|e| e.into_inner());
            for s in sales {
                hourly.record(s);
            }
        }
    }

    /// Flush the current WAL tail into a sorted, deduplicated daily Parquet
    /// file (`parquet/sales/daily/{label}.parquet`) and reset the WAL.
    ///
    /// If `{label}.parquet` already exists (e.g. repeated intraday flushes on
    /// the same UTC day), merges the existing file and drained WAL records
    /// via streaming k-way merge so earlier flushes are never overwritten.
    pub fn flush_wal_to_daily_parquet(&self, label: &str) -> Result<PathBuf, StoreError> {
        self.flush_sales(Some(label))?;
        Ok(self
            .root_dir()
            .join("parquet/sales/daily")
            .join(format!("{label}.parquet")))
    }

    /// Return all daily + archive sales Parquet files (sorted deterministically).
    pub fn all_sales_parquet_files(&self) -> Result<Vec<PathBuf>, StoreError> {
        let mut files = self.list_archive_sales_parquet()?;
        files.extend(self.list_daily_sales_parquet()?);
        Ok(files)
    }

    /// List all daily Parquet files in `parquet/sales/daily/`.
    pub fn list_daily_sales_parquet(&self) -> Result<Vec<PathBuf>, StoreError> {
        list_parquet_files(&self.cfg.root_dir.join("parquet/sales/daily"))
    }

    /// List all cold yearly archive Parquet files in `parquet/sales/archive/`.
    pub fn list_archive_sales_parquet(&self) -> Result<Vec<PathBuf>, StoreError> {
        list_parquet_files(&self.cfg.root_dir.join("parquet/sales/archive"))
    }

    /// Compact `daily_files` into an immutable yearly cold archive Parquet file
    /// (`parquet/sales/archive/sales-{year}.parquet`) with verified SHA-256.
    pub fn compact_year_archive(
        &self,
        year: i32,
        daily_files: &[PathBuf],
    ) -> Result<ArchiveYearEntry, StoreError> {
        let entry = compact_year_archive(
            &self.cfg.root_dir.join("parquet/sales/archive"),
            year,
            daily_files,
            self.cfg.zstd_level,
        )?;
        self.sale_partition_published(&self.archive_dir().join(&entry.filename));
        Ok(entry)
    }

    /// Recompute `item_stats`, `sale_stats` (optionally pre-materializing DC /
    /// Region scopes), and (for 30d) `quality_scores` via streaming k-way merge
    /// over `parquet_files` + WAL tail and atomically publish new `.ustore`
    /// `mmap` tables.
    pub fn refresh_window_rollup(
        &self,
        window_days: u16,
        parquet_files: &[PathBuf],
        vendor_prices: &HashMap<i32, u32>,
        now_unix: u32,
    ) -> Result<(usize, usize), StoreError> {
        self.refresh_window_rollup_with_scopes(
            window_days,
            parquet_files,
            vendor_prices,
            &[],
            now_unix,
        )
    }

    pub fn refresh_window_rollup_with_scopes<'a>(
        &self,
        window_days: u16,
        parquet_files: impl Into<SaleFiles<'a>>,
        vendor_prices: &HashMap<i32, u32>,
        scopes: &[(u16, Vec<u16>)],
        now_unix: u32,
    ) -> Result<(usize, usize), StoreError> {
        let from_ts = now_unix.saturating_sub(u32::from(window_days) * 86_400);
        let merge = {
            let tail = self.wal_tail.read().unwrap_or_else(|e| e.into_inner());
            let to_ts = now_unix.saturating_add(1);
            let paths = parquet_files.into().in_window(self, from_ts, to_ts)?;
            KWaySaleMerge::open(&paths, tail.rows.clone(), from_ts, to_ts)?
        };
        self.publish_window(
            window_days,
            merge,
            vendor_prices,
            scopes,
            i64::from(now_unix),
        )
    }

    /// Directly publish prebuilt window tables (useful for seeding, backfill,
    /// or benchmarks).
    pub fn publish_window_tables(
        &self,
        window_days: u16,
        item_stats: &[ItemStatsRecord],
        sale_stats: &[SaleStatsRecord],
        quality_scores: Option<&[QualityScoreRecord]>,
        computed_at_unix: i64,
    ) -> Result<(), StoreError> {
        self.item_stats_table(window_days)?
            .publish(item_stats, computed_at_unix)?;
        self.sale_stats_table(window_days)?
            .publish(sale_stats, computed_at_unix)?;
        if let Some(q) = quality_scores {
            self.quality_scores.publish(q, computed_at_unix)?;
        }
        Ok(())
    }

    /// Recompute `sales_daily` from sorted Parquet files + WAL and publish to
    /// `mmap`.
    pub fn refresh_daily_bars<'a>(
        &self,
        parquet_files: impl Into<SaleFiles<'a>>,
        computed_at_unix: i64,
    ) -> Result<usize, StoreError> {
        let merge = {
            let tail = self.wal_tail.read().unwrap_or_else(|e| e.into_inner());
            let paths = parquet_files.into().resolve(self)?;
            KWaySaleMerge::open(&paths, tail.rows.clone(), 0, u32::MAX)?
        };
        let table = self
            .sales_daily
            .publish_stream(compute_daily_bars(merge), computed_at_unix)?;
        Ok(table.len())
    }

    pub fn publish_daily_bars(
        &self,
        bars: &[DailyBarRecord],
        computed_at_unix: i64,
    ) -> Result<(), StoreError> {
        self.sales_daily.publish(bars, computed_at_unix)?;
        Ok(())
    }

    pub fn publish_listing_alive(
        &self,
        rows: &[ListingAliveRecord],
        computed_at_unix: i64,
    ) -> Result<(), StoreError> {
        let mut totals: HashMap<u16, u64> = HashMap::new();
        for r in rows {
            *totals.entry(r.world_id).or_default() += u64::from(r.alive_count);
        }
        self.listing_alive.publish(rows, computed_at_unix)?;
        self.listing_alive_totals.store(Arc::new(totals));
        Ok(())
    }

    pub fn has_listing_history(&self) -> bool {
        self.floor_changes.load().is_some() && self.undercuts.load().is_some()
    }

    pub fn publish_floor_changes(
        &self,
        rows: &[FloorChangeRecord],
        computed_at_unix: i64,
    ) -> Result<(), StoreError> {
        self.floor_changes.publish(rows, computed_at_unix)?;
        Ok(())
    }

    pub fn publish_undercuts(
        &self,
        rows: &[UndercutRecord],
        computed_at_unix: i64,
    ) -> Result<(), StoreError> {
        self.undercuts.publish(rows, computed_at_unix)?;
        Ok(())
    }

    pub fn write_daily_undercuts_parquet(
        &self,
        label: &str,
        rows: &mut [UndercutRecord],
    ) -> Result<PathBuf, StoreError> {
        let path = self
            .cfg
            .root_dir
            .join("parquet/undercuts/daily")
            .join(format!("{label}.parquet"));
        write_undercut_parquet(&path, rows, self.cfg.zstd_level)?;
        Ok(path)
    }

    // -------------------------------------------------------------------------
    // Hot Read Queries (beating every ClickHouse query family!)
    // -------------------------------------------------------------------------

    /// O(log N) `mmap` binary search per tuple (replaces ClickHouse
    /// `deep_scan_batch` — 37 ms p50 / 202 ms p95 / 920 ms p99 / 941 MiB RAM!).
    pub fn deep_scan_batch(
        &self,
        window_days: u16,
        requests: &[(i32, u8, u16)],
    ) -> Result<Vec<ItemStatsRecord>, StoreError> {
        let Some(table) = self.item_stats_table(window_days)?.load() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(requests.len());
        for &(item_id, hq, world_id) in requests {
            let target = ItemStatsRecord::key_u64(PackedItemKey::new(item_id, hq != 0), world_id);
            if let Some(row) = table.binary_search_by_key(target, ItemStatsRecord::decode_key) {
                out.push(row);
            }
        }
        Ok(out)
    }

    /// A single world or materialized scope has its own median. An ad hoc
    /// combination of world rows can only estimate it from their digests.
    pub fn bulk_sale_stats(
        &self,
        world_ids: &[u16],
        window_days: u16,
    ) -> Result<Vec<SaleStatsRecord>, StoreError> {
        if world_ids.is_empty() {
            return Ok(Vec::new());
        }
        let Some(table) = self.sale_stats_table(window_days)?.load() else {
            return Ok(Vec::new());
        };
        if world_ids.len() == 1 {
            let range = table.equal_range_by_key(world_ids[0], SaleStatsRecord::decode_world_id);
            return Ok(table.iter_range(range).collect());
        }
        // Allocation-free sorted k-way merge straight over the mmap world
        // slices (every world slice is sorted by `item_key`).
        let mut cursors: Vec<(usize, usize, u32)> = Vec::with_capacity(world_ids.len());
        let mut est_items = 0usize;
        for &w in world_ids {
            let range = table.equal_range_by_key(w, SaleStatsRecord::decode_world_id);
            if !range.is_empty() {
                est_items = est_items.max(range.len());
                let first_key = SaleStatsRecord::decode_item_key_u32(table.raw_record(range.start));
                cursors.push((range.start, range.end, first_key));
            }
        }
        if cursors.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(est_items + est_items / 4);
        let mut digests: Vec<CompactDigest8> = Vec::with_capacity(cursors.len());
        let mut pts_scratch: Vec<(u32, u64)> =
            Vec::with_capacity(cursors.len() * CompactDigest8::CAP);
        loop {
            let mut min_key = u32::MAX;
            for &(_, _, k) in &cursors {
                if k < min_key {
                    min_key = k;
                }
            }
            if min_key == u32::MAX {
                break;
            }
            let mut totals = WorldTotals::new(0);
            let mut single_median = 0u32;
            digests.clear();

            for c in &mut cursors {
                if c.2 == min_key {
                    let r = table.get(c.0);
                    totals.add(&r);
                    single_median = r.median_price;
                    digests.push(r.digest);
                    c.0 += 1;
                    c.2 = if c.0 < c.1 {
                        SaleStatsRecord::decode_item_key_u32(table.raw_record(c.0))
                    } else {
                        u32::MAX
                    };
                }
            }
            if digests.len() == 1 {
                totals.row.median_price = single_median;
                totals.row.digest = digests[0];
            } else {
                totals.row.median_price =
                    CompactDigest8::merge_quantile_into(digests.iter(), 0.5, &mut pts_scratch);
            }
            out.push(totals.row);
        }
        Ok(out)
    }

    /// Contiguous world-slice `mmap` read (replaces ClickHouse `bulk_confidence`
    /// — 54 ms p50 / 128 ms p95 / 32.4B rows read!).
    pub fn bulk_confidence(&self, world_id: u16) -> Vec<QualityScoreRecord> {
        let Some(table) = self.quality_scores.load() else {
            return Vec::new();
        };
        let range = table.equal_range_by_key(world_id, QualityScoreRecord::decode_world_id);
        table.iter_range(range).collect()
    }

    /// O(1) per-world precomputed alive listing sum (replaces ClickHouse
    /// `active_listing_count` — 61 ms p50 / 147 ms p95 + 10 GiB OOM!).
    pub fn active_listing_count(&self, world_ids: &[u16]) -> u64 {
        let totals = self.listing_alive_totals.load();
        world_ids
            .iter()
            .filter_map(|w| totals.get(w))
            .copied()
            .sum()
    }

    /// Contiguous world-slice `mmap` read + zero-allocation sorted k-way merge
    /// (replaces ClickHouse `bulk_listing_alive` — 62 ms p50 / 142 ms p95!).
    pub fn bulk_listing_alive(&self, world_ids: &[u16]) -> Vec<BulkListingAlive> {
        let Some(table) = self.listing_alive.load() else {
            return Vec::new();
        };
        if world_ids.is_empty() {
            return Vec::new();
        }
        if world_ids.len() == 1 {
            let range = table.equal_range_by_key(world_ids[0], ListingAliveRecord::decode_world_id);
            let mut out = Vec::with_capacity(range.len());
            for r in table.iter_range(range) {
                if r.alive_count > 0 {
                    out.push(BulkListingAlive {
                        item_id: r.item_key.item_id(),
                        hq: r.item_key.hq_u8(),
                        alive_count: r.alive_count,
                        alive_units: r.alive_units,
                        distinct_retainers: r.distinct_retainers,
                        oldest_reviewed_at: r.oldest_reviewed_at,
                        median_age_secs: r.median_age_secs,
                        floor_alive: r.floor_alive,
                    });
                }
            }
            return out;
        }
        let mut cursors: Vec<(usize, usize, u32)> = Vec::with_capacity(world_ids.len());
        let mut est_items = 0usize;
        for &w in world_ids {
            let range = table.equal_range_by_key(w, ListingAliveRecord::decode_world_id);
            if !range.is_empty() {
                est_items = est_items.max(range.len());
                let first_key =
                    ListingAliveRecord::decode_item_key_u32(table.raw_record(range.start));
                cursors.push((range.start, range.end, first_key));
            }
        }
        if cursors.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(est_items + est_items / 4);
        let mut digests: Vec<CompactDigest8> = Vec::with_capacity(cursors.len());
        let mut pts_scratch: Vec<(u32, u64)> =
            Vec::with_capacity(cursors.len() * CompactDigest8::CAP);
        loop {
            let mut min_key = u32::MAX;
            for &(_, _, k) in &cursors {
                if k < min_key {
                    min_key = k;
                }
            }
            if min_key == u32::MAX {
                break;
            }
            let mut alive_count = 0u32;
            let mut alive_units = 0u64;
            let mut distinct_retainers = 0u32;
            let mut oldest = u32::MAX;
            let mut floor = u32::MAX;
            let mut single_median_age = 0u32;
            digests.clear();

            for c in &mut cursors {
                if c.2 == min_key {
                    let r = table.get(c.0);
                    if r.alive_count > 0 {
                        alive_count = alive_count.saturating_add(r.alive_count);
                        alive_units = alive_units.saturating_add(r.alive_units);
                        distinct_retainers =
                            distinct_retainers.saturating_add(r.distinct_retainers);
                        if r.oldest_reviewed_at > 0 {
                            oldest = oldest.min(r.oldest_reviewed_at);
                        }
                        if r.floor_alive > 0 {
                            floor = floor.min(r.floor_alive);
                        }
                        single_median_age = r.median_age_secs;
                        digests.push(r.age_digest);
                    }
                    c.0 += 1;
                    c.2 = if c.0 < c.1 {
                        ListingAliveRecord::decode_item_key_u32(table.raw_record(c.0))
                    } else {
                        u32::MAX
                    };
                }
            }
            if alive_count == 0 {
                continue;
            }
            let key = PackedItemKey(min_key);
            let median_age_secs = if digests.len() == 1 {
                single_median_age
            } else {
                CompactDigest8::merge_quantile_into(digests.iter(), 0.5, &mut pts_scratch)
            };
            out.push(BulkListingAlive {
                item_id: key.item_id(),
                hq: key.hq_u8(),
                alive_count,
                alive_units,
                distinct_retainers,
                oldest_reviewed_at: if oldest == u32::MAX { 0 } else { oldest },
                median_age_secs,
                floor_alive: if floor == u32::MAX { 0 } else { floor },
            });
        }
        out
    }

    /// Live reads use exact raw sales and a bounded cache of completed ranges.
    /// Only an explicit offline selection may consult a frozen daily table.
    #[allow(clippy::too_many_arguments)]
    pub fn price_series<'a>(
        &self,
        item_id: i32,
        world_to_group: &[(u16, i32)],
        hq: Option<bool>,
        from_ts: u32,
        to_ts: u32,
        bucket_seconds: u32,
        parquet_files: impl Into<SaleFiles<'a>>,
    ) -> Result<Vec<PriceSeriesBucket>, StoreError> {
        let parquet_files = parquet_files.into();
        if bucket_seconds >= 86_400 && matches!(parquet_files, SaleFiles::Live) {
            return self.live_series(item_id, world_to_group, hq, from_ts..to_ts, bucket_seconds);
        }
        if bucket_seconds >= 86_400
            && let Some(daily) = self.sales_daily.load()
        {
            let range = daily.equal_range_by_key(item_id, DailyBarRecord::decode_item_id);
            let bars: Vec<DailyBarRecord> = daily.iter_range(range).collect();
            return Ok(aggregate_daily_bars_to_series(
                &bars,
                world_to_group,
                hq,
                from_ts,
                to_ts,
                bucket_seconds,
            ));
        }
        let worlds: Vec<u16> = world_to_group.iter().map(|&(w, _)| w).collect();
        let raw = self.raw_sales(parquet_files, item_id, hq, &worlds, from_ts, to_ts, 0)?;
        Ok(aggregate_raw_sales_to_series(
            &raw,
            world_to_group,
            bucket_seconds,
        ))
    }

    /// Load the footer of every live sale file. A busy year's takes a few
    /// tenths of a second, which the first long chart would otherwise wait for.
    pub fn warm_sale_footers(&self) -> Result<(), StoreError> {
        for path in self.live_sale_files(0, u32::MAX)?.iter() {
            self.parquet_meta_cache.warm(path)?;
        }
        Ok(())
    }

    /// Row-group + Page-Index pruned raw sales query over Parquet + WAL
    /// (replaces ClickHouse `raw_sales` — 42 ms p50 / 123 ms p95!).
    #[allow(clippy::too_many_arguments)]
    pub fn raw_sales<'a>(
        &self,
        parquet_files: impl Into<SaleFiles<'a>>,
        item_id: i32,
        hq: Option<bool>,
        world_ids: &[u16],
        from_ts: u32,
        to_ts: u32,
        limit: usize,
    ) -> Result<Vec<SaleRecord>, StoreError> {
        let wal_guard = self.wal_tail.read().unwrap_or_else(|e| e.into_inner());
        let paths = parquet_files.into().in_window(self, from_ts, to_ts)?;
        query_raw_sales_files_cached(
            Some(&self.parquet_meta_cache),
            &paths,
            &wal_guard.rows,
            item_id,
            hq,
            world_ids,
            from_ts,
            to_ts,
            limit,
        )
    }

    /// Single-pass, column-projected, Page-Index-pruned price density heatmap
    /// (replaces ClickHouse `price_min_max` + `price_density` — 236 + 198 ms p50!).
    #[allow(clippy::too_many_arguments)]
    pub fn price_density<'a>(
        &self,
        parquet_files: impl Into<SaleFiles<'a>>,
        item_id: i32,
        hq: Option<bool>,
        world_ids: &[u16],
        from_ts: u32,
        to_ts: u32,
        bucket_seconds: u32,
        bins: u16,
    ) -> Result<Option<(u32, u32, Vec<PriceDensityCell>)>, StoreError> {
        let wal_guard = self.wal_tail.read().unwrap_or_else(|e| e.into_inner());
        let paths = parquet_files.into().in_window(self, from_ts, to_ts)?;
        if wal_guard.may_overlap || live_sales::archive_overlaps_days(&paths) {
            let rows = query_raw_sales_files_cached(
                Some(&self.parquet_meta_cache),
                &paths,
                &wal_guard.rows,
                item_id,
                hq,
                world_ids,
                from_ts,
                to_ts,
                0,
            )?;
            let pairs: Vec<_> = rows
                .into_iter()
                .map(|s| (s.sold_date, s.price_per_item))
                .collect();
            return Ok(compute_price_density_from_pairs(
                &pairs,
                bucket_seconds,
                bins,
            ));
        }
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for p in paths.iter() {
            query_sales_prices_parquet_cached(
                Some(&self.parquet_meta_cache),
                p,
                item_id,
                hq,
                world_ids,
                from_ts,
                to_ts,
                &mut pairs,
            )?;
        }
        for &r in wal_guard.rows.iter() {
            if r.item_key.item_id() != item_id {
                continue;
            }
            if let Some(wanted) = hq
                && r.item_key.hq() != wanted
            {
                continue;
            }
            if !world_ids.is_empty() && !world_ids.contains(&r.world_id) {
                continue;
            }
            if r.sold_date < from_ts || r.sold_date >= to_ts {
                continue;
            }
            pairs.push((r.sold_date, r.price_per_item));
        }
        Ok(compute_price_density_from_pairs(
            &pairs,
            bucket_seconds,
            bins,
        ))
    }

    /// O(log N) item-slice read of `floor_changes` `mmap` (replaces ClickHouse
    /// `floor_load_changes` + `floor_first_ts` — 200k runs / 72h!).
    pub fn floor_changes_for_item(
        &self,
        item_id: i32,
        world_ids: &[u16],
        hq: Option<bool>,
        from_ts: u32,
        to_ts: u32,
    ) -> (Option<u32>, Vec<FloorChangeRecord>) {
        let Some(table) = self.floor_changes.load() else {
            return (None, Vec::new());
        };
        let range = table.equal_range_by_key(item_id, FloorChangeRecord::decode_item_id);
        let mut first_ts: Option<u32> = None;
        let mut baselines: HashMap<(u16, u8), FloorChangeRecord> = HashMap::new();
        let mut in_window = Vec::new();
        for rec in table.iter_range(range) {
            if !world_ids.contains(&rec.world_id) {
                continue;
            }
            if let Some(wanted) = hq
                && rec.item_key.hq() != wanted
            {
                continue;
            }
            if rec.event_time >= to_ts {
                continue;
            }
            first_ts = Some(first_ts.map_or(rec.event_time, |f| f.min(rec.event_time)));
            if rec.event_time <= from_ts {
                baselines
                    .entry((rec.world_id, rec.item_key.hq_u8()))
                    .and_modify(|old| {
                        if (rec.event_time, std::cmp::Reverse(rec.price_per_unit))
                            > (old.event_time, std::cmp::Reverse(old.price_per_unit))
                        {
                            *old = rec;
                        }
                    })
                    .or_insert(rec);
            } else {
                in_window.push(rec);
            }
        }
        let mut out: Vec<FloorChangeRecord> = baselines.into_values().collect();
        out.extend(in_window);
        out.sort_unstable_by_key(|r| r.event_time);
        (first_ts, out)
    }

    /// O(log N) pre-paired undercut events lookup from `mmap` (or fallback
    /// Parquet files) — replaces ClickHouse `undercut_events` (39 ms p50 /
    /// 118 ms p95 / 291 ms p99!).
    pub fn undercut_events(
        &self,
        item_id: i32,
        world_id: u16,
        hq: Option<bool>,
        from_ts: u32,
        to_ts: u32,
        parquet_files: &[PathBuf],
    ) -> Result<Vec<UndercutRecord>, StoreError> {
        let mut out = Vec::new();
        if let Some(table) = self.undercuts.load() {
            let range = table.equal_range_by_key(item_id, UndercutRecord::decode_item_id);
            for rec in table.iter_range(range) {
                if rec.world_id != world_id {
                    continue;
                }
                if let Some(wanted) = hq
                    && rec.item_key.hq() != wanted
                {
                    continue;
                }
                if rec.event_time >= from_ts && rec.event_time < to_ts {
                    out.push(rec);
                }
            }
        }
        for p in parquet_files {
            query_undercuts_parquet(p, item_id, hq, world_id, from_ts, to_ts, &mut out)?;
        }
        out.sort_unstable_by_key(|r| r.event_time);
        Ok(out)
    }

    // Live ring queries (< 1 ms!).

    pub fn market_pulse(&self, world_ids: &[u16], now_unix: u32) -> MarketPulseSummary {
        self.kpi_ring
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .market_pulse(world_ids, now_unix)
    }

    pub fn top_movers(
        &self,
        scope_id: i32,
        world_ids: &[u16],
        scope: MoverScope,
        direction: MoverDirection,
        limit: usize,
        now_unix: u32,
    ) -> Vec<MoverRow> {
        self.hourly_ring
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .top_movers(scope_id, world_ids, scope, direction, limit, now_unix)
    }

    pub fn category_heat(
        &self,
        world_id: u16,
        item_categories: &HashMap<i32, u8>,
        now_unix: u32,
    ) -> Vec<CategoryHeatRow> {
        self.hourly_ring
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .category_heat(world_id, item_categories, now_unix)
    }

    pub fn sparklines_batch(
        &self,
        requests: &[(i32, u8, u16)],
        hours: u16,
        now_unix: u32,
    ) -> Vec<SparklineRow> {
        self.hourly_ring
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .sparklines_batch(requests, hours, now_unix)
    }

    pub fn sparklines_folded(
        &self,
        scope_id: i32,
        world_ids: &[u16],
        items: &[(i32, u8)],
        hours: u16,
        now_unix: u32,
    ) -> Vec<SparklineRow> {
        self.hourly_ring
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .sparklines_folded(scope_id, world_ids, items, hours, now_unix)
    }

    fn item_stats_table(
        &self,
        window_days: u16,
    ) -> Result<&VersionedTable<ItemStatsRecord>, StoreError> {
        match window_days {
            1 => Ok(&self.item_stats_1d),
            7 => Ok(&self.item_stats_7d),
            30 => Ok(&self.item_stats_30d),
            90 => Ok(&self.item_stats_90d),
            other => Err(StoreError::InvalidInput(format!(
                "unsupported window_days {other}"
            ))),
        }
    }

    fn sale_stats_table(
        &self,
        window_days: u16,
    ) -> Result<&VersionedTable<SaleStatsRecord>, StoreError> {
        match window_days {
            1 => Ok(&self.sale_stats_1d),
            7 => Ok(&self.sale_stats_7d),
            30 => Ok(&self.sale_stats_30d),
            90 => Ok(&self.sale_stats_90d),
            other => Err(StoreError::InvalidInput(format!(
                "unsupported window_days {other}"
            ))),
        }
    }
}

fn list_parquet_files(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if p.extension().and_then(|e| e.to_str()) == Some("parquet") {
            paths.push(p);
        }
    }
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parquet_io::write_sales_parquet;

    #[test]
    fn end_to_end_wal_parquet_rollup_archive_and_queries() {
        let dir = tempfile::tempdir().unwrap();
        let store = UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        assert!(UltrosStore::open(StoreConfig::new(dir.path())).is_err());
        let now = 1_734_100_000u32;

        // 1. Ingest live sales across 2 worlds + 1 launder outlier.
        let mut batch = Vec::new();
        for i in 0..30u32 {
            batch.push(SaleRecord {
                item_key: PackedItemKey::new(39727, true),
                world_id: if i % 2 == 0 { 40 } else { 73 },
                quantity: 5,
                sold_date: now - (30 - i) * 3600,
                price_per_item: 2000 + (i % 5) * 50,
                buying_character_id: (i % 12) as i32 + 1,
                pg_id: i as i32 + 1,
            });
        }
        batch.push(SaleRecord {
            item_key: PackedItemKey::new(39727, true),
            world_id: 40,
            quantity: 1,
            sold_date: now - 100,
            price_per_item: 99_000_000,
            buying_character_id: 999,
            pg_id: 999,
        });
        store.append_sales(&batch).unwrap();
        let blocked = dir.path().join("parquet/sales/daily/blocked.parquet");
        fs::create_dir(&blocked).unwrap();
        assert!(store.flush_wal_to_daily_parquet("blocked").is_err());
        assert_eq!(store.wal_tail.read().unwrap().rows, batch);
        fs::remove_dir(&blocked).unwrap();

        // 2. Flush WAL to daily ZSTD Parquet.
        let day_path = store.flush_wal_to_daily_parquet("2026-12-14").unwrap();
        assert!(day_path.exists());

        // 3. Recompute 30d window rollups + daily bars from Parquet.
        let files = store.list_daily_sales_parquet().unwrap();
        let (items_n, sales_n) = store
            .refresh_window_rollup(30, &files, &HashMap::new(), now)
            .unwrap();
        assert_eq!(items_n, 2);
        assert_eq!(sales_n, 2);
        let daily_n = store.refresh_daily_bars(&files, i64::from(now)).unwrap();
        assert!(daily_n >= 2);

        // 4. Verify every read path.
        let scans = store
            .deep_scan_batch(30, &[(39727, 1, 40), (39727, 1, 73)])
            .unwrap();
        assert_eq!(scans.len(), 2);
        assert_eq!(scans[0].excluded_count, 1, "launder outlier filtered");

        let bulk_dc = store.bulk_sale_stats(&[40, 73], 30).unwrap();
        assert_eq!(bulk_dc.len(), 1);
        assert_eq!(bulk_dc[0].sale_count, 31);

        let conf = store.bulk_confidence(40);
        assert_eq!(conf.len(), 1);

        let series_daily = store
            .price_series(
                39727,
                &[(40, 40), (73, 73)],
                Some(true),
                now - 86_400 * 7,
                now + 86_400,
                86_400,
                &files,
            )
            .unwrap();
        assert!(!series_daily.is_empty());

        let density = store
            .price_density(
                &files,
                39727,
                Some(true),
                &[40, 73],
                now - 86_400 * 7,
                now + 1,
                3600,
                16,
            )
            .unwrap();
        assert!(density.is_some());

        // 5. Compact cold yearly Parquet archive with SHA-256 manifest entry.
        let entry = store.compact_year_archive(2024, &files).unwrap();
        assert_eq!(entry.row_count, 31);
        assert_eq!(entry.sha256.len(), 64);

        // 6. Repeated intraday WAL flush into the same day label merges cleanly.
        store
            .append_sales(&[SaleRecord {
                item_key: PackedItemKey::new(39727, true),
                world_id: 40,
                quantity: 2,
                sold_date: now - 10,
                price_per_item: 2100,
                buying_character_id: 777,
                pg_id: 10_000,
            }])
            .unwrap();
        let day_path_2 = store.flush_wal_to_daily_parquet("2026-12-14").unwrap();
        assert_eq!(day_path_2, day_path);
        let merged = store
            .raw_sales(&[day_path_2], 39727, Some(true), &[40, 73], 0, now + 1, 0)
            .unwrap();
        assert_eq!(merged.len(), 32, "intraday flush must merge, not overwrite");
    }

    #[test]
    fn narrow_price_ranges_use_one_gil_bins() {
        let (_, _, cells) =
            archive::compute_price_density_from_pairs(&[(60, 100), (60, 101)], 60, 32).unwrap();
        assert_eq!(cells[0].price_bin, 0);
        assert_eq!(cells[1].price_bin, 1);
    }

    #[test]
    fn external_parquet_import_manifest_and_filename_validation() {
        use crate::archive::{
            import_external_parquet_to_year_archive, is_valid_archive_filename, read_manifest,
        };
        assert!(is_valid_archive_filename("sales-2024.parquet"));
        assert!(!is_valid_archive_filename("../sales-2024.parquet"));
        assert!(!is_valid_archive_filename("sales-24.parquet"));
        assert!(!is_valid_archive_filename("sales-2024.parquet.tmp"));

        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("raw-2024.parquet");
        let mut raw = vec![
            SaleRecord {
                item_key: PackedItemKey::new(5057, false),
                world_id: 40,
                quantity: 10,
                sold_date: 1_710_000_000,
                price_per_item: 500,
                buying_character_id: 1,
                pg_id: 10,
            },
            SaleRecord {
                item_key: PackedItemKey::new(5057, false),
                world_id: 40,
                quantity: 10,
                sold_date: 1_710_000_000,
                price_per_item: 500,
                buying_character_id: 1,
                pg_id: 10, // duplicate pg_id
            },
        ];
        write_sales_parquet(&src_path, &mut raw, 1).unwrap();
        let archive_dir = dir.path().join("archive");
        let inputs = std::slice::from_ref(&src_path);
        assert!(import_external_parquet_to_year_archive(&archive_dir, 2023, inputs, 3).is_err());
        assert!(!archive_dir.join("sales-2023.parquet").exists());
        assert!(read_manifest(&archive_dir).unwrap().entries.is_empty());
        let entry = import_external_parquet_to_year_archive(&archive_dir, 2024, inputs, 3).unwrap();
        assert!(import_external_parquet_to_year_archive(&archive_dir, 2024, inputs, 3).is_err());
        assert_eq!(entry.year, 2024);
        assert_eq!(entry.row_count, 1);
        let manifest = read_manifest(&archive_dir).unwrap();
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries[0], entry);
    }
}
