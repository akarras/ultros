//! Exact daily and wider bars. Cache small runs of UTC-aligned buckets for
//! the requested item, quality and world grouping. Quantiles must come from
//! the underlying prices, including at a partially clipped range boundary.
//! Nothing scans the full sales history on a timer.
use super::*;
use lru::LruCache;
use std::num::NonZeroUsize;
use std::ops::Range;

const BUCKETS: u64 = 32;
const MAX_KEYS: usize = 16_384;
const BUDGET: usize = 32 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    item: i32,
    hq: Option<bool>,
    worlds: Arc<[(u16, i32)]>,
    seconds: u32,
    range: Range<u32>,
}

impl Key {
    fn size(&self, rows: &[PriceSeriesBucket]) -> usize {
        // Charge shared scope storage in full for each partition.
        std::mem::size_of::<Self>()
            + 128
            + std::mem::size_of_val(&*self.worlds)
            + std::mem::size_of_val(rows)
    }
}

pub(super) struct SeriesPartitions {
    entries: LruCache<Key, Box<[PriceSeriesBucket]>>,
    bytes: usize,
}

impl Default for SeriesPartitions {
    fn default() -> Self {
        Self {
            entries: LruCache::new(NonZeroUsize::new(MAX_KEYS).unwrap()),
            bytes: 0,
        }
    }
}

impl SeriesPartitions {
    /// Called while holding the WAL tail write lock. Readers hold the
    /// corresponding read lock until publishing all cache misses.
    pub(super) fn invalidate(&mut self, sales: &[SaleRecord]) {
        if self.entries.is_empty() {
            return;
        }
        let mut changes = HashMap::<i32, Vec<u32>>::new();
        for s in sales {
            changes
                .entry(s.item_key.item_id())
                .or_default()
                .push(s.sold_date);
        }
        self.entries.retain(|key, rows| {
            let stale = changes
                .get(&key.item)
                .is_some_and(|times| times.iter().any(|ts| key.range.contains(ts)));
            if stale {
                self.bytes -= key.size(rows);
            }
            !stale
        });
    }

    fn insert(&mut self, key: Key, rows: Box<[PriceSeriesBucket]>) {
        let size = key.size(&rows);
        if size > BUDGET {
            return;
        }
        if let Some((old_key, old_rows)) = self.entries.push(key, rows) {
            self.bytes -= old_key.size(&old_rows);
        }
        self.bytes += size;
        while self.bytes > BUDGET {
            let Some((key, rows)) = self.entries.pop_lru() else {
                break;
            };
            self.bytes -= key.size(&rows);
        }
    }
}

impl UltrosStore {
    pub(super) fn live_series(
        &self,
        item: i32,
        worlds: &[(u16, i32)],
        hq: Option<bool>,
        range: Range<u32>,
        seconds: u32,
    ) -> Result<Vec<PriceSeriesBucket>, StoreError> {
        if range.is_empty() || worlds.is_empty() {
            return Ok(Vec::new());
        }
        let worlds: Arc<[(u16, i32)]> = worlds.into();
        let span = u64::from(seconds) * BUCKETS;
        let tail = self.wal_tail.read().unwrap_or_else(|e| e.into_inner());
        let mut result = Vec::new();
        let mut missing = Vec::new();
        {
            let mut cache = self.series.lock().unwrap_or_else(|e| e.into_inner());
            let mut from = range.start;
            while from < range.end {
                let next = (u64::from(from) / span + 1) * span;
                let end = next.min(u64::from(range.end)) as u32;
                let key = Key {
                    item,
                    hq,
                    worlds: worlds.clone(),
                    seconds,
                    range: from..end,
                };
                if let Some(rows) = cache.entries.get(&key) {
                    result.extend_from_slice(rows);
                } else {
                    missing.push(key);
                }
                from = end;
            }
        }
        if !missing.is_empty() {
            let ids = worlds.iter().map(|p| p.0).collect::<Vec<_>>();
            // One pruned scan per contiguous miss, even on a cold start.
            let mut pending = missing.as_slice();
            while let Some(first) = pending.first() {
                let mut count = 1;
                let mut end = first.range.end;
                while count < pending.len() && pending[count].range.start == end {
                    end = pending[count].range.end;
                    count += 1;
                }
                let paths = self.live_sale_files(first.range.start, end)?;
                let rows = query_raw_sales_files_cached(
                    Some(&self.parquet_meta_cache),
                    &paths,
                    &tail.rows,
                    item,
                    hq,
                    &ids,
                    first.range.start,
                    end,
                    0,
                )?;
                let mut rest = rows.as_slice();
                for key in &pending[..count] {
                    let n = rest.partition_point(|s| s.sold_date < key.range.end);
                    let bars = aggregate_raw_sales_to_series(&rest[..n], &worlds, seconds);
                    result.extend_from_slice(&bars);
                    self.series
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(key.clone(), bars.into_boxed_slice());
                    rest = &rest[n..];
                }
                pending = &pending[count..];
            }
        }
        result.sort_unstable_by_key(|bar| (bar.series_id, bar.bucket_unix));
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_quantiles_respect_grouping_clipped_days_and_late_updates() -> Result<(), StoreError> {
        let root = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(root.path()))?;
        let day = 86_400;
        let sale = |pg_id, world_id, sold_date, price_per_item| SaleRecord {
            pg_id,
            world_id,
            sold_date,
            price_per_item,
            quantity: 2,
            item_key: PackedItemKey::new(5, world_id == 2),
            ..Default::default()
        };
        let rows = [
            sale(1, 1, day, 1),
            sale(2, 1, day + 2, 10),
            sale(3, 1, day + 3, 13),
            sale(4, 1, day + 4, 15),
            sale(5, 2, day + 5, 1000),
            sale(6, 2, 70 * day + 1, 100),
            sale(7, 1, 70 * day + 10, 777),
        ];
        store.append_sales(&rows)?;
        store.flush_live_sales()?;
        let query = || {
            store.price_series(
                5,
                &[(1, 77), (2, 77)],
                None,
                day + 1,
                70 * day + 10,
                day,
                SaleFiles::Live,
            )
        };
        let warm = query()?;
        assert_eq!(warm.len(), 2);
        assert_eq!(
            (warm[0].open, warm[0].p50, warm[0].sales, warm[1].close),
            (10, 15, 4, 100)
        );
        assert_eq!(query()?, warm);
        assert_eq!(store.series.lock().unwrap().entries.len(), 3);
        store.append_sales(&[sale(-8, 1, day + 1, 8)])?;
        assert_eq!(
            store.series.lock().unwrap().entries.len(),
            2,
            "only the affected partition is stale"
        );
        let changed = query()?;
        assert_eq!(
            (changed[0].open, changed[0].p50, changed[0].sales),
            (8, 13, 5)
        );
        assert_eq!(changed[1], warm[1]);
        store.flush_live_sales()?;
        assert_eq!(query()?, changed);
        let other = store.price_series(
            5,
            &[(2, 42)],
            Some(true),
            day,
            2 * day,
            day,
            SaleFiles::Live,
        )?;
        assert_eq!((other[0].series_id, other[0].p50), (42, 1000));
        Ok(())
    }
}
