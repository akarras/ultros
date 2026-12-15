//! Build the item-first table in merge order. Transpose the other two tables
//! using one temporary stream per world. Keep one item's prices at a time
//! so overlapping datacenters and regions can share the same sorted runs.
use super::*;
use crate::records::FixedRecord;
use crate::rollups::window_groups;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::marker::PhantomData;
use std::ops::Range;

struct Transpose<'a, T> {
    dir: &'a Path,
    files: BTreeMap<u16, BufWriter<fs::File>>,
    buffer: Vec<u8>,
    _row: PhantomData<T>,
}

impl<'a, T: FixedRecord> Transpose<'a, T> {
    fn new(dir: &'a Path) -> Self {
        Self {
            dir,
            files: BTreeMap::new(),
            buffer: vec![0; T::SIZE],
            _row: PhantomData,
        }
    }

    fn push(&mut self, world: u16, row: &T) -> Result<(), StoreError> {
        use std::collections::btree_map::Entry;
        let w = match self.files.entry(world) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(BufWriter::new(tempfile::tempfile_in(self.dir)?)),
        };
        row.encode(&mut self.buffer);
        w.write_all(&self.buffer)?;
        Ok(())
    }

    fn rows(self) -> Result<impl Iterator<Item = Result<T, StoreError>>, StoreError> {
        let mut streams = Vec::with_capacity(self.files.len());
        for writer in self.files.into_values() {
            let mut file = writer.into_inner().map_err(|e| e.into_error())?;
            let bytes = file.stream_position()?;
            if bytes % T::SIZE as u64 != 0 {
                return Err(StoreError::CorruptTable("partial rollup record".into()));
            }
            file.rewind()?;
            streams.push((file, bytes / T::SIZE as u64));
        }
        Ok(streams.into_iter().flat_map(move |(file, count)| {
            let mut reader = BufReader::new(file);
            let mut buffer = self.buffer.clone();
            (0..count).map(move |_| {
                reader.read_exact(&mut buffer)?;
                Ok(T::decode(&buffer))
            })
        }))
    }
}

/// Select the lower middle price from nonempty, sorted world runs. Counting
/// prices at or below a candidate avoids copying or re-sorting every sale
/// for each scope. Both equal prices and even populations keep their rank.
fn scope_median(runs: &[&[u32]]) -> u32 {
    if let [run] = runs {
        return run[(run.len() - 1) / 2];
    }
    let mut lo = u32::MAX;
    let mut hi = 0;
    let mut count = 0;
    for run in runs {
        lo = lo.min(run[0]);
        hi = hi.max(run[run.len() - 1]);
        count += run.len();
    }
    let rank = (count - 1) / 2;
    while lo < hi {
        let mid = lo.midpoint(hi);
        let below: usize = runs
            .iter()
            .map(|run| run.partition_point(|&p| p <= mid))
            .sum();
        if below > rank {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

#[derive(Default)]
struct ScopePrices {
    prices: Vec<u32>,
    worlds: HashMap<u16, (SaleStatsRecord, Range<usize>)>,
}

impl ScopePrices {
    fn add(&mut self, row: SaleStatsRecord, sorted: &[u32]) {
        let start = self.prices.len();
        self.prices.extend_from_slice(sorted);
        self.worlds
            .insert(row.world_id, (row, start..self.prices.len()));
    }

    fn finish_item(
        &mut self,
        scopes: &[(u16, Vec<u16>)],
        out: &mut Transpose<'_, SaleStatsRecord>,
    ) -> Result<(), StoreError> {
        let mut runs = Vec::new();
        let mut digests = Vec::new();
        for (id, members) in scopes {
            runs.clear();
            digests.clear();
            let mut totals = WorldTotals::new(*id);
            for world in members {
                if let Some((row, range)) = self.worlds.get(world) {
                    totals.add(row);
                    runs.push(&self.prices[range.clone()]);
                    digests.push(row.digest);
                }
            }
            if runs.is_empty() {
                continue;
            }
            totals.row.median_price = scope_median(&runs);
            totals.row.digest = if digests.len() == 1 {
                digests[0]
            } else {
                CompactDigest8::merge_into(&digests)
            };
            out.push(*id, &totals.row)?;
        }
        self.prices.clear();
        self.worlds.clear();
        Ok(())
    }
}

impl UltrosStore {
    pub(crate) fn publish_window(
        &self,
        days: u16,
        merge: KWaySaleMerge,
        vendor: &HashMap<i32, u32>,
        scopes: &[(u16, Vec<u16>)],
        computed: i64,
    ) -> Result<(usize, usize), StoreError> {
        let items = self.item_stats_table(days)?;
        let sales = self.sale_stats_table(days)?;
        let mut by_world = Transpose::<SaleStatsRecord>::new(self.root_dir());
        let mut quality = Transpose::<QualityScoreRecord>::new(self.root_dir());
        let mut grouped = ScopePrices::default();
        let cutoff = u32::try_from(computed - i64::from(days) * 86400).ok();
        let source = window_groups(merge, vendor, cutoff, |sale, prices, last| {
            by_world.push(sale.world_id, &sale)?;
            if !scopes.is_empty() {
                grouped.add(sale, prices);
                if last {
                    grouped.finish_item(scopes, &mut by_world)?;
                }
            }
            Ok(())
        });
        let rows = source.map(|item| {
            let item = item?;
            if days == 30 {
                quality.push(item.world_id, &item.into())?;
            }
            Ok(item)
        });
        let item_count = items.publish_stream(rows, computed)?.len();
        drop(grouped);
        let sale_count = sales.publish_stream(by_world.rows()?, computed)?.len();
        if days == 30 {
            self.quality_scores
                .publish_stream(quality.rows()?, computed)?;
        }
        Ok((item_count, sale_count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rollups::append_materialized_scopes;

    #[test]
    fn scope_median_matches_sorted_rank_across_price_extremes() {
        let runs: &[&[u32]] = &[
            &[0, 0, 1, 5, 7, u32::MAX],
            &[1, 5, 5, 5, 6],
            &[u32::MAX - 1, u32::MAX],
            &[u32::MAX],
        ];
        for start in 0..runs.len() {
            for end in start + 1..=runs.len() {
                let group = &runs[start..end];
                let mut prices = group.concat();
                prices.sort_unstable();
                assert_eq!(scope_median(group), prices[(prices.len() - 1) / 2]);
            }
        }
    }

    #[test]
    fn scope_medians_use_individual_prices_before_filtering_or_compression()
    -> Result<(), StoreError> {
        let root = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(root.path()))?;
        let mut rows = Vec::new();
        let mut add = |world_id, price_per_item, hq, sold_date| {
            rows.push(SaleRecord {
                item_key: PackedItemKey::new(42, hq),
                world_id,
                price_per_item,
                quantity: if price_per_item == 10 { 99 } else { 1 },
                buying_character_id: 1,
                pg_id: rows.len() as i32,
                sold_date,
            });
        };
        // The raw window includes the first second. A compressed bin can
        // straddle the jump from 10 to 1000 and invent a price in between.
        for i in 0..17 {
            add(1, if i < 9 { 10 } else { 1000 }, false, 1000);
        }
        add(2, 1000, false, 1001);
        add(3, 1000, false, 1001);
        add(1, 4000, true, 1001);
        add(2, 3000, true, 1001);
        add(4, 1, false, 1001);
        store.append_sales(&rows)?;
        let scopes = [
            (10001, vec![2, 1]),
            (20001, vec![1, 2, 3]),
            (10002, vec![3, 5]),
        ];
        store.refresh_window_rollup_with_scopes(
            1,
            SaleFiles::Live,
            &HashMap::from([(42, 1)]),
            &scopes,
            87_400,
        )?;
        let dc = store.bulk_sale_stats(&[10001], 1)?;
        assert_eq!((dc[0].sale_count, dc[0].median_price), (18, 10));
        assert_eq!((dc[1].sale_count, dc[1].median_price), (2, 3000));
        let region = store.bulk_sale_stats(&[20001], 1)?;
        assert_eq!((region[0].sale_count, region[0].median_price), (19, 1000));
        assert_eq!(region[1].median_price, 3000);
        assert_eq!(store.bulk_sale_stats(&[10002], 1)?[0].median_price, 1000);
        Ok(())
    }

    #[test]
    fn sale_boundary_has_distinct_raw_and_clean_semantics() -> Result<(), StoreError> {
        let root = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(root.path()))?;
        let row = SaleRecord {
            pg_id: 1,
            item_key: PackedItemKey::new(9, false),
            world_id: 1,
            sold_date: 1000,
            quantity: 2,
            price_per_item: 20,
            buying_character_id: 5,
        };
        store.append_sales(&[
            row,
            SaleRecord {
                pg_id: 2,
                sold_date: 1001,
                ..row
            },
        ])?;
        store.refresh_window_rollup_with_scopes(
            1,
            SaleFiles::Live,
            &HashMap::new(),
            &[],
            87_400,
        )?;
        assert_eq!(store.bulk_sale_stats(&[1], 1)?[0].sale_count, 2);
        assert_eq!(store.deep_scan_batch(1, &[(9, 0, 1)])?[0].sample_size, 1);
        Ok(())
    }

    #[test]
    fn streamed_windows_match_reference_for_scopes_quality_and_empty_inputs()
    -> Result<(), StoreError> {
        let root = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(root.path()))?;
        let vendor = HashMap::from([(4, 10)]);
        let scopes = [(10_001, vec![3, 1]), (20_001, vec![1, 2, 3])];
        let rows: Vec<_> = (1..4000_i32)
            .rev()
            .map(|i| SaleRecord {
                pg_id: i,
                item_key: PackedItemKey::new(i % 17 + 1, i % 2 == 0),
                world_id: (i % 3 + 1) as u16,
                sold_date: 1_000 + i as u32,
                quantity: (i % 10 + 1) as u16,
                price_per_item: (i % 211 + 1) as u32,
                buying_character_id: i % 89,
            })
            .collect();
        store.append_sales(&rows)?;
        for now in [6000_u32, 10_000_000] {
            let merge =
                KWaySaleMerge::open(&[], rows.clone(), now.saturating_sub(30 * 86400), now + 1)?;
            let mut expected = crate::rollups::compute_window_rollup(merge, &vendor, true)?;
            append_materialized_scopes(
                &mut expected.sale_stats,
                &[(10001, &[3, 1]), (20001, &[1, 2, 3])],
            );
            // The reference merge has only compressed world rows. Rank the
            // source prices independently for the two materialized medians.
            for row in &mut expected.sale_stats {
                if let Some((_, members)) = scopes.iter().find(|(id, _)| *id == row.world_id) {
                    let mut prices: Vec<_> = rows
                        .iter()
                        .filter(|s| s.item_key == row.item_key && members.contains(&s.world_id))
                        .map(|s| s.price_per_item)
                        .collect();
                    prices.sort_unstable();
                    row.median_price = prices[(prices.len() - 1) / 2];
                }
            }
            let counts = store.refresh_window_rollup_with_scopes(
                30,
                SaleFiles::Live,
                &vendor,
                &scopes,
                now,
            )?;
            assert_eq!(
                counts,
                (expected.item_stats.len(), expected.sale_stats.len())
            );
            let items = store.item_stats_30d.load().unwrap();
            let sales = store.sale_stats_30d.load().unwrap();
            let quality = store.quality_scores.load().unwrap();
            for (i, r) in expected.item_stats.iter().enumerate() {
                assert_eq!(items.get(i), *r);
            }
            for (i, r) in expected.sale_stats.iter().enumerate() {
                assert_eq!(sales.get(i), *r);
            }
            assert_eq!(quality.len(), expected.quality_scores.len());
            for (i, r) in expected.quality_scores.iter().enumerate() {
                assert_eq!(quality.get(i), *r);
            }
        }
        Ok(())
    }
}
