//! Sort the active board locally instead of imposing a large ORDER BY on
//! PostgreSQL. Keeping one group's ages is enough for exact median and digest.
use super::*;
use crate::records::FixedRecord;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListingObservation {
    pub world: u16,
    pub key: PackedItemKey,
    pub retainer: i32,
    pub reviewed: u32,
    pub price: u32,
    pub quantity: u32,
}

impl FixedRecord for ListingObservation {
    const SIZE: usize = 22;
    const SCHEMA_TAG: [u8; 4] = *b"LOBS";
    fn encode(&self, buf: &mut [u8]) {
        buf[..2].copy_from_slice(&self.world.to_le_bytes());
        buf[2..6].copy_from_slice(&self.key.0.to_le_bytes());
        buf[6..10].copy_from_slice(&self.retainer.to_le_bytes());
        buf[10..14].copy_from_slice(&self.reviewed.to_le_bytes());
        buf[14..18].copy_from_slice(&self.price.to_le_bytes());
        buf[18..22].copy_from_slice(&self.quantity.to_le_bytes());
    }
    fn decode(buf: &[u8]) -> Self {
        Self {
            world: u16::from_le_bytes(buf[..2].try_into().unwrap()),
            key: PackedItemKey(u32::from_le_bytes(buf[2..6].try_into().unwrap())),
            retainer: i32::from_le_bytes(buf[6..10].try_into().unwrap()),
            reviewed: u32::from_le_bytes(buf[10..14].try_into().unwrap()),
            price: u32::from_le_bytes(buf[14..18].try_into().unwrap()),
            quantity: u32::from_le_bytes(buf[18..22].try_into().unwrap()),
        }
    }
}

impl UltrosStore {
    pub fn refresh_listing_alive(
        &self,
        rows: impl IntoIterator<Item = Result<ListingObservation, StoreError>>,
        now: u32,
    ) -> Result<usize, StoreError> {
        self.reduce_listings(rows, now, 1 << 19)
    }

    fn reduce_listings(
        &self,
        rows: impl IntoIterator<Item = Result<ListingObservation, StoreError>>,
        now: u32,
        chunk_rows: usize,
    ) -> Result<usize, StoreError> {
        let mut source = crate::sorted_runs::sort(self.root_dir(), rows, chunk_rows)?.peekable();
        let mut ages = Vec::new();
        let mut totals = HashMap::<u16, u64>::new();
        let groups = std::iter::from_fn(|| {
            let mut row = match source.next()? {
                Ok(r) => r,
                Err(e) => return Some(Err(e)),
            };
            let mut group = ListingAliveRecord {
                world_id: row.world,
                item_key: row.key,
                ..Default::default()
            };
            ages.clear();
            let mut retainer = None;
            loop {
                if retainer != Some(row.retainer) {
                    group.distinct_retainers += 1;
                    retainer = Some(row.retainer);
                }
                if row.reviewed != 0
                    && (group.oldest_reviewed_at == 0 || row.reviewed < group.oldest_reviewed_at)
                {
                    group.oldest_reviewed_at = row.reviewed;
                }
                if row.price != 0 && (group.floor_alive == 0 || row.price < group.floor_alive) {
                    group.floor_alive = row.price;
                }
                group.alive_count += 1;
                group.alive_units += u64::from(row.quantity);
                ages.push(now.saturating_sub(row.reviewed));
                let Some(Ok(next)) = source.next_if(|r| {
                    r.as_ref()
                        .is_ok_and(|r| (r.world, r.key) == (group.world_id, group.item_key))
                }) else {
                    break;
                };
                row = next;
            }
            ages.sort_unstable();
            group.median_age_secs = ages[(ages.len() - 1) / 2];
            group.age_digest = CompactDigest8::from_sorted(&ages);
            *totals.entry(group.world_id).or_default() += u64::from(group.alive_count);
            Some(Ok(group))
        });
        let table = self.listing_alive.publish_stream(groups, i64::from(now))?;
        self.listing_alive_totals.store(Arc::new(totals));
        Ok(table.len())
    }
}

impl UltrosStore {
    /// The sale and item generations are a pair. A failed publish must never
    /// make a mixture of different cutoffs look current to readers.
    pub fn window_as_of(&self, days: u16) -> Result<Option<i64>, StoreError> {
        let Some(items) = self.item_stats_table(days)?.load() else {
            return Ok(None);
        };
        let Some(sales) = self.sale_stats_table(days)?.load() else {
            return Ok(None);
        };
        let at = sales.computed_at_unix();
        Ok((items.computed_at_unix() == at
            && (days != 30
                || self
                    .quality_scores
                    .load()
                    .is_some_and(|q| q.computed_at_unix() == at)))
        .then_some(at))
    }

    /// Keep the authoritative raw-sale stream pinned while matching receipt
    /// evidence. Open all file handles and take the WAL cut under the same lock.
    pub fn sales_for_window(&self, from: u32, to: u32) -> Result<KWaySaleMerge, StoreError> {
        let tail = self.wal_tail.read().unwrap_or_else(|e| e.into_inner());
        KWaySaleMerge::open(
            &self.live_sale_files(from, to)?,
            tail.rows.clone(),
            from,
            to,
        )
    }

    /// Stock requires positive freshness evidence for *every* member of the
    /// scope in both tables. A missing world is unknown, not zero turnover.
    pub fn stock_units(
        &self,
        worlds: &[u16],
        days: u16,
        to: i64,
        sales_age: i64,
        board_age: i64,
    ) -> Result<HashMap<(i32, bool), Option<u64>>, StoreError> {
        let Some(sales) = self.sale_stats_table(days)?.load() else {
            return Ok(HashMap::new());
        };
        let board = self.listing_alive.load();
        let from = to - i64::from(days) * 86_400;
        let fresh = (to - sales_age..=to).contains(&sales.computed_at_unix())
            && board
                .as_ref()
                .is_some_and(|b| (to - board_age..=to).contains(&b.computed_at_unix()));
        let mut worlds = worlds.to_vec();
        worlds.sort_unstable();
        worlds.dedup();
        let mut totals = HashMap::<PackedItemKey, (u64, usize)>::new();
        for &world in &worlds {
            let range = sales.equal_range_by_key(world, SaleStatsRecord::decode_world_id);
            let mut active = board
                .as_ref()
                .map(|b| b.equal_range_by_key(world, ListingAliveRecord::decode_world_id))
                .unwrap_or_default();
            for sale in sales.iter_range(range) {
                let (units, covered) = totals.entry(sale.item_key).or_default();
                *units = units.saturating_add(sale.units_sold);
                if fresh
                    && (sale.units_sold == 0
                        || (from..to).contains(&i64::from(sale.last_sold_unix)))
                    && let Some(board) = &board
                {
                    while active.start < active.end
                        && board.get(active.start).item_key < sale.item_key
                    {
                        active.start += 1;
                    }
                    if active.start < active.end
                        && board.get(active.start).item_key == sale.item_key
                    {
                        *covered += 1;
                    }
                }
            }
        }
        Ok(totals
            .into_iter()
            .map(|(key, (units, covered))| {
                (
                    (key.item_id(), key.hq()),
                    (covered == worlds.len()).then_some(units),
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spill_multiple_levels_and_abort_on_incomplete_board() -> Result<(), StoreError> {
        let temp = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(temp.path()))?;
        let row = |i: u32| ListingObservation {
            key: PackedItemKey::new(17, false),
            world: if i % 2 == 1 { 9 } else { 6 },
            retainer: (i % 6) as i32 - 1,
            reviewed: 500 - i,
            price: i,
            quantity: 10,
        };
        assert_eq!(
            store.reduce_listings((0..200).rev().map(|i| Ok(row(i))), 500, 2)?,
            2
        );
        let six = store.bulk_listing_alive(&[6])[0];
        assert_eq!(
            (six.alive_count, six.distinct_retainers, six.alive_units),
            (100, 3, 1000)
        );
        assert_eq!(
            (six.median_age_secs, six.oldest_reviewed_at, six.floor_alive),
            (98, 302, 2)
        );
        assert_eq!(store.active_listing_count(&[6, 9]), 200);
        let broken = [
            Ok(row(1)),
            Err(StoreError::InvalidInput("truncated board".into())),
        ];
        assert!(store.reduce_listings(broken, 600, 1).is_err());
        assert_eq!(store.listing_alive_computed_at(), Some(500));
        assert_eq!(store.active_listing_count(&[6, 9]), 200);
        assert_eq!(store.refresh_listing_alive([], 700)?, 0);
        assert_eq!(store.active_listing_count(&[6, 9]), 0);
        Ok(())
    }
}
