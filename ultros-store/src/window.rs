//! Build the item-first table in merge order. Transpose the other two tables
//! using one temporary stream per world. Only one item's reduced rows and
//! the I/O buffers need to be resident even for the 90-day window.
use super::*;
use crate::records::FixedRecord;
use crate::rollups::{append_materialized_scopes, window_groups};
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::marker::PhantomData;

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
        let refs: Vec<_> = scopes.iter().map(|(id, ws)| (*id, ws.as_slice())).collect();
        let mut group = Vec::<SaleStatsRecord>::new();
        let mut flush = |group: &mut Vec<SaleStatsRecord>| -> Result<(), StoreError> {
            append_materialized_scopes(group, &refs);
            for row in group.drain(..) {
                by_world.push(row.world_id, &row)?;
            }
            Ok(())
        };
        let cutoff = u32::try_from(computed - i64::from(days) * 86400).ok();
        let mut source = window_groups(merge, vendor, cutoff);
        let rows = std::iter::from_fn(|| {
            loop {
                let Some(next) = source.next() else {
                    return flush(&mut group).err().map(Err);
                };
                let (item, sale) = match next {
                    Ok(pair) => pair,
                    Err(e) => return Some(Err(e)),
                };
                if group.first().is_some_and(|r| r.item_key != sale.item_key)
                    && let Err(e) = flush(&mut group)
                {
                    return Some(Err(e));
                }
                group.push(sale);
                if let Some(item) = item {
                    if days == 30
                        && let Err(e) = quality.push(item.world_id, &item.into())
                    {
                        return Some(Err(e));
                    }
                    return Some(Ok(item));
                }
            }
        });
        let item_count = items.publish_stream(rows, computed)?.len();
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
