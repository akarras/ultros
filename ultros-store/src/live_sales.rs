//! The WAL survives until every touched UTC day has been published. Repeating
//! a partially completed flush must preserve both historical and new records.
use super::*;
use std::borrow::Cow;
use std::path::Path;

/// Live readers discover new partitions under the same read lock as the WAL
/// snapshot. Offline tools can still supply an explicit selection of files.
pub enum SaleFiles<'a> {
    Live,
    Selected(&'a [PathBuf]),
}

impl<'a, T: AsRef<[PathBuf]> + ?Sized> From<&'a T> for SaleFiles<'a> {
    fn from(paths: &'a T) -> Self {
        Self::Selected(paths.as_ref())
    }
}

/// Live files can only change through this store's writer lease. Keep the
/// small min/max summary independent of the evictable decoded Parquet cache.
type PartitionTimes = BTreeMap<PathBuf, Option<(u32, u32)>>;

#[derive(Default)]
pub(super) struct SaleCatalog {
    partitions: Mutex<Option<PartitionTimes>>,
}

impl UltrosStore {
    pub(super) fn live_sale_files(&self, from: u32, to: u32) -> Result<Vec<PathBuf>, StoreError> {
        let mut guard = self
            .sale_catalog
            .partitions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(
                self.all_sales_parquet_files()?
                    .into_iter()
                    .map(|path| (path, None))
                    .collect(),
            );
        }
        let mut paths = Vec::new();
        for (path, slot) in guard.as_mut().unwrap().iter_mut() {
            let (min, max) = match *slot {
                Some(range) => range,
                None => {
                    let range = crate::parquet_io::sale_time_bounds(path)?;
                    *slot = Some(range);
                    range
                }
            };
            if min < to && max >= from {
                paths.push(path.clone());
            }
        }
        Ok(paths)
    }

    pub(super) fn sale_partition_published(&self, path: &Path) {
        self.parquet_meta_cache.forget(path);
        if let Some(files) = self
            .sale_catalog
            .partitions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            files.insert(path.to_owned(), None);
        }
    }
}

impl<'a> SaleFiles<'a> {
    pub(super) fn in_window(
        self,
        store: &UltrosStore,
        from: u32,
        to: u32,
    ) -> Result<Cow<'a, [PathBuf]>, StoreError> {
        match self {
            Self::Live => Ok(Cow::Owned(store.live_sale_files(from, to)?)),
            Self::Selected(paths) => Ok(Cow::Borrowed(paths)),
        }
    }
    pub(super) fn resolve(self, store: &UltrosStore) -> Result<Cow<'a, [PathBuf]>, StoreError> {
        match self {
            Self::Live => Ok(Cow::Owned(store.all_sales_parquet_files()?)),
            Self::Selected(paths) => Ok(Cow::Borrowed(paths)),
        }
    }
}

/// Capture starts before history is loaded, so the first days it recorded are
/// also in that year's archive. Price-only reads need full keys to tell.
pub(super) fn archive_overlaps_days(paths: &[PathBuf]) -> bool {
    let names = || paths.iter().filter_map(|p| p.file_name()?.to_str());
    names()
        .filter_map(|n| n.strip_prefix("sales-")?.strip_suffix(".parquet"))
        .any(|year| names().any(|day| day.strip_prefix(year).is_some_and(|d| d.starts_with('-'))))
}

pub(crate) fn sync_dir(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

impl UltrosStore {
    /// Called under the single-writer lock before reconciling the recovered
    /// WAL with the database. Even a complete frame from an interrupted
    /// append must be synced before it can authorize an acknowledgement.
    pub fn recover_live_sales(&self) -> Result<Vec<SaleRecord>, StoreError> {
        if !self.cfg.fsync_wal {
            return Err(StoreError::InvalidInput(
                "live delivery requires WAL fsync".into(),
            ));
        }
        let wal = self.sales_wal.lock().unwrap_or_else(|e| e.into_inner());
        wal.sync()?;
        let root = self.root_dir().canonicalize()?;
        for dir in ["wal", "parquet/sales/daily", "parquet/sales", "parquet", ""] {
            sync_dir(&root.join(dir))?;
        }
        if let Some(parent) = root.parent() {
            sync_dir(parent)?;
        }
        Ok(self
            .wal_tail
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .rows
            .clone())
    }

    /// Seal a recovered WAL only after all ambiguous database acknowledgements
    /// have been resolved. Rebuild from scratch so a crash between publishing
    /// Parquet and truncating the WAL cannot count a sale twice in live KPIs.
    pub fn rebuild_live_rings(&self, now: u32) -> Result<(), StoreError> {
        self.flush_live_sales()?;
        let mut merge = KWaySaleMerge::open(
            &self.live_sale_files(now.saturating_sub(50 * 3600), now.saturating_add(1))?,
            Vec::new(),
            now.saturating_sub(50 * 3600),
            now.saturating_add(1),
        )?
        .reject_conflicts();
        let mut kpi = WorldKpi5MinRing::default();
        let mut hourly = SalesHourlyRing::default();
        while let Some(sale) = merge.next_record()? {
            kpi.record(&sale);
            hourly.record(&sale);
        }
        hourly.evict_expired(now);
        *self.kpi_ring.write().unwrap_or_else(|e| e.into_inner()) = kpi;
        *self.hourly_ring.write().unwrap_or_else(|e| e.into_inner()) = hourly;
        Ok(())
    }

    pub fn evict_expired_sales(&self, now: u32) {
        self.hourly_ring
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .evict_expired(now);
    }

    pub fn flush_live_sales(&self) -> Result<(), StoreError> {
        self.flush_sales(None)
    }

    pub(super) fn flush_sales(&self, label: Option<&str>) -> Result<(), StoreError> {
        let mut wal = self.sales_wal.lock().unwrap_or_else(|e| e.into_inner());
        let mut tail = self.wal_tail.write().unwrap_or_else(|e| e.into_inner());
        if tail.rows.is_empty() {
            return Ok(());
        }
        let dir = self.root_dir().join("parquet/sales/daily");
        let mut days = BTreeMap::<u32, Vec<SaleRecord>>::new();
        for &sale in tail.rows.iter() {
            if sale.sold_date == u32::MAX {
                return Err(StoreError::InvalidInput(
                    "sale exceeds exclusive timestamp bound".into(),
                ));
            }
            let day = if label.is_some() {
                0
            } else {
                sale.sold_date / 86_400
            };
            days.entry(day).or_default().push(sale);
        }
        tail.may_overlap = true;
        for (day, rows) in days {
            let day_label = label.map(str::to_owned).unwrap_or_else(|| {
                chrono::DateTime::from_timestamp(i64::from(day) * 86_400, 0)
                    .expect("u32 Unix seconds fit UTC")
                    .format("%Y-%m-%d")
                    .to_string()
            });
            let path = dir.join(format!("{day_label}.parquet"));
            let existing = if path.try_exists()? {
                std::slice::from_ref(&path)
            } else {
                &[]
            };
            let mut merge = KWaySaleMerge::open(existing, rows, 0, u32::MAX)?.reject_conflicts();
            let iter = std::iter::from_fn(|| merge.next_record().transpose());
            write_sales_parquet_stream(&path, iter, self.cfg.zstd_level, DEFAULT_ROW_GROUP_ROWS)?;
            self.sale_partition_published(&path);
        }
        sync_dir(&dir)?;
        if label.is_none() {
            self.commit_sale_checkpoint(&tail.rows)?;
        }
        wal.reset()?;
        tail.rows.clear();
        tail.may_overlap = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sale() -> SaleRecord {
        SaleRecord {
            item_key: PackedItemKey::new(20, true),
            world_id: 40,
            quantity: 1,
            sold_date: 1_704_067_200,
            price_per_item: 123,
            buying_character_id: -5,
            pg_id: i32::MIN,
        }
    }

    #[test]
    fn live_catalog_uses_real_bounds_and_reloads_each_published_day() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(dir.path()))?;
        let t = sale().sold_date;
        assert!(store.live_sale_files(t, t + 1)?.is_empty());
        store.append_sales(&[sale()])?;
        let mislabeled = store.flush_wal_to_daily_parquet("2023-01-01")?;
        assert_eq!(store.live_sale_files(t, t + 1)?, [mislabeled]);
        assert!(store.live_sale_files(t - 1, t)?.is_empty());
        let earlier = SaleRecord {
            sold_date: t - 86400,
            pg_id: 1,
            ..sale()
        };
        store.append_sales(&[earlier])?;
        store.flush_live_sales()?;
        assert_eq!(store.live_sale_files(t - 86400, t)?.len(), 1);
        assert!(store.live_sale_files(t - 1, t)?.is_empty());
        let late = SaleRecord {
            sold_date: t - 1,
            pg_id: 2,
            ..sale()
        };
        store.append_sales(&[late])?;
        store.flush_live_sales()?;
        assert_eq!(
            store.raw_sales(SaleFiles::Live, 20, None, &[40], t - 1, t, 0)?,
            [late]
        );
        assert_eq!(store.live_sale_files(t - 1, t + 1)?.len(), 2);
        Ok(())
    }

    #[test]
    fn partial_multi_day_flush_replays_once_and_keeps_late_sales() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let open = || UltrosStore::open(StoreConfig::new(dir.path()));
        let store = open()?;
        let now = sale().sold_date + 300;
        let earlier = SaleRecord {
            sold_date: sale().sold_date - 50 * 3600,
            pg_id: -3,
            ..sale()
        };
        let rows = [sale(), earlier];
        store.append_sales(&rows)?;
        // The late sale shares a ring slot with the newer sale.
        assert_eq!(store.market_pulse(&[40], now).sales_today, 1);
        let daily = dir.path().join("parquet/sales/daily");
        let blocked = daily.join("2024-01-01.parquet.tmp");
        fs::create_dir(&blocked)?;
        assert!(store.flush_live_sales().is_err());
        assert!(daily.join("2023-12-29.parquet").is_file());
        assert_eq!(store.recover_live_sales()?, rows);
        let check = |s: &UltrosStore| -> Result<(), StoreError> {
            let raw = s.raw_sales(SaleFiles::Live, 20, None, &[40], 0, now, 0)?;
            assert_eq!(raw, [earlier, sale()]);
            let (_, _, cells) = s
                .price_density(SaleFiles::Live, 20, None, &[40], 0, now, 300, 2)?
                .unwrap();
            assert_eq!(cells.iter().map(|c| c.count).sum::<u64>(), 2);
            Ok(())
        };
        check(&store)?;
        drop(store);
        fs::remove_dir(blocked)?;
        let store = open()?;
        assert_eq!(store.recover_live_sales()?, rows);
        store.rebuild_live_rings(now)?;
        check(&store)?;
        assert!(daily.join("2024-01-01.parquet").is_file());
        assert!(store.recover_live_sales()?.is_empty());
        assert_eq!(store.market_pulse(&[40], now).sales_today, 1);
        // Recreate the crash window after every rename but before WAL reset.
        store.append_sales(&rows)?;
        drop(store);
        let store = open()?;
        store.rebuild_live_rings(now)?;
        check(&store)?;
        assert_eq!(store.market_pulse(&[40], now).sales_today, 1);
        Ok(())
    }

    #[test]
    fn conflicting_sale_cannot_replace_a_published_day() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(dir.path()))?;
        store.append_sales(&[sale()])?;
        store.flush_live_sales()?;
        let path = store.list_daily_sales_parquet()?.pop().unwrap();
        let original = fs::read(&path)?;
        let changed = SaleRecord {
            quantity: 2,
            ..sale()
        };
        store.append_sales(&[changed])?;
        assert!(store.flush_live_sales().is_err());
        assert_eq!(store.recover_live_sales()?, [changed]);
        assert_eq!(fs::read(path)?, original);
        Ok(())
    }

    #[test]
    fn outbox_recovery_requires_synchronous_writes() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let mut cfg = StoreConfig::new(dir.path());
        cfg.fsync_wal = false;
        assert!(UltrosStore::open(cfg)?.recover_live_sales().is_err());
        Ok(())
    }
}
