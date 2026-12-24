//! Compact, O(1)-updated in-RAM live ring buffers for short-horizon market
//! feeds:
//!
//! - [`WorldKpi5MinRing`]: trailing 50 hours of 5-minute buckets per world
//!   (~2 MiB total across 100 worlds) → serves `market_pulse` in **< 50 µs**
//!   (vs ClickHouse 17 ms p50 / 54 ms p95 / 173 ms p99).
//! - [`SalesHourlyRing`]: trailing 48 hours of per-`(world, item, hq)` hourly
//!   buckets (~35–60 MiB) → serves `top_movers`, `category_heat` (properly
//!   separating NQ & HQ!), `sparklines_batch`, and `sparklines_folded` in
//!   **< 1 ms** (vs ClickHouse 100 ms p50 / 301 ms p95).

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::records::{PackedItemKey, SaleRecord};

/// 5-minute KPI bucket for one world.
#[derive(Debug, Clone, Copy, Default)]
struct KpiBucket {
    bucket_start_unix: u32,
    sale_count: u64,
    unit_volume: u64,
    gil_volume: u64,
}

const KPI_BUCKET_SECS: u32 = 300;
/// 50 hours = 600 five-minute slots (covers 24h today + 24h yesterday + 2h buffer).
const KPI_SLOTS: usize = 600;

/// Rolling 50-hour per-world KPI ring (~1.9 MiB across 100 worlds).
#[derive(Default)]
pub struct WorldKpi5MinRing {
    worlds: HashMap<u16, Box<[KpiBucket; KPI_SLOTS]>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarketPulseSummary {
    pub sales_today: u64,
    pub sales_yesterday: u64,
    pub gil_volume_today: u64,
    pub gil_volume_yesterday: u64,
    pub unit_volume_today: u64,
    pub unit_volume_yesterday: u64,
}

impl WorldKpi5MinRing {
    #[inline]
    pub fn record(&mut self, sale: &SaleRecord) {
        let bucket_start = (sale.sold_date / KPI_BUCKET_SECS) * KPI_BUCKET_SECS;
        let slot = ((sale.sold_date / KPI_BUCKET_SECS) as usize) % KPI_SLOTS;
        let ring = self
            .worlds
            .entry(sale.world_id)
            .or_insert_with(|| Box::new([KpiBucket::default(); KPI_SLOTS]));
        let cell = &mut ring[slot];
        if cell.bucket_start_unix > bucket_start {
            // Backlog delivery can arrive more than one rotation late.
            return;
        }
        if cell.bucket_start_unix != bucket_start {
            *cell = KpiBucket {
                bucket_start_unix: bucket_start,
                sale_count: 0,
                unit_volume: 0,
                gil_volume: 0,
            };
        }
        cell.sale_count += 1;
        cell.unit_volume += u64::from(sale.quantity);
        cell.gil_volume += sale.total_gil();
    }

    /// Compute today (last 24h) vs yesterday (24–48h ago) across `world_ids`.
    pub fn market_pulse(&self, world_ids: &[u16], now_unix: u32) -> MarketPulseSummary {
        let cutoff_24h = now_unix.saturating_sub(24 * 3600);
        let cutoff_48h = now_unix.saturating_sub(48 * 3600);
        let mut out = MarketPulseSummary::default();
        for &w in world_ids {
            let Some(ring) = self.worlds.get(&w) else {
                continue;
            };
            for cell in ring.iter() {
                if cell.bucket_start_unix > cutoff_24h && cell.bucket_start_unix <= now_unix {
                    out.sales_today += cell.sale_count;
                    out.unit_volume_today += cell.unit_volume;
                    out.gil_volume_today += cell.gil_volume;
                } else if cell.bucket_start_unix > cutoff_48h
                    && cell.bucket_start_unix <= cutoff_24h
                {
                    out.sales_yesterday += cell.sale_count;
                    out.unit_volume_yesterday += cell.unit_volume;
                    out.gil_volume_yesterday += cell.gil_volume;
                }
            }
        }
        out
    }
}

/// Hourly aggregate for one `(item_key)` inside a single `(world, hour)` map.
#[derive(Debug, Clone, Copy, Default)]
pub struct HourAgg {
    pub sale_count: u32,
    pub unit_volume: u32,
    pub gil_volume: u64,
    pub min_price: u32,
    pub max_price: u32,
}

impl HourAgg {
    #[inline]
    pub fn vwap(&self) -> u32 {
        if self.unit_volume == 0 {
            0
        } else {
            (self.gil_volume / u64::from(self.unit_volume)).min(u64::from(u32::MAX)) as u32
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoverScope {
    World,
    Group,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoverDirection {
    Rising,
    Falling,
    Volume,
    Gil,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MoverRow {
    pub item_id: i32,
    pub hq: u8,
    pub world_id: i32,
    pub price_now: u32,
    pub pct_change_24h: f32,
    pub volume_24h: u32,
    pub gil_volume_24h: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CategoryHeatRow {
    pub category_id: u8,
    pub item_count: u32,
    pub avg_pct_change_24h: f32,
    pub gil_volume_24h: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparklineRow {
    pub item_id: i32,
    pub hq: u8,
    pub world_id: i32,
    pub points: Vec<u32>,
    pub first_price: u32,
    pub last_price: u32,
}

/// Rolling 48-hour hourly rollup keyed by `(hour_index = unix / 3600)` →
/// `world_id` → `item_key` → `HourAgg`.
///
/// Organizing outer-first by `hour` makes pruning expired hours an O(1) map
/// drop and keeps every world's 24-hour scan tight in cache!
pub struct SalesHourlyRing {
    /// `hour_id` (= `unix / 3600`) -> `world_id` -> `HashMap<PackedItemKey, HourAgg>`
    hours: BTreeMap<u32, HashMap<u16, HashMap<PackedItemKey, HourAgg>>>,
    retain_hours: u32,
}

impl Default for SalesHourlyRing {
    fn default() -> Self {
        Self::new(48)
    }
}

impl SalesHourlyRing {
    pub fn new(retain_hours: u32) -> Self {
        Self {
            hours: BTreeMap::new(),
            retain_hours: retain_hours.max(24),
        }
    }

    #[inline]
    pub fn record(&mut self, sale: &SaleRecord) {
        let hour = sale.sold_date / 3600;
        let world_map = self.hours.entry(hour).or_default();
        let item_map = world_map.entry(sale.world_id).or_default();
        let entry = item_map.entry(sale.item_key).or_insert(HourAgg {
            sale_count: 0,
            unit_volume: 0,
            gil_volume: 0,
            min_price: u32::MAX,
            max_price: 0,
        });
        entry.sale_count = entry.sale_count.saturating_add(1);
        entry.unit_volume = entry.unit_volume.saturating_add(u32::from(sale.quantity));
        entry.gil_volume = entry.gil_volume.saturating_add(sale.total_gil());
        entry.min_price = entry.min_price.min(sale.price_per_item);
        entry.max_price = entry.max_price.max(sale.price_per_item);
    }

    /// Evict hours strictly older than `now_unix / 3600 - retain_hours`.
    pub fn evict_expired(&mut self, now_unix: u32) {
        let cutoff = (now_unix / 3600).saturating_sub(self.retain_hours);
        self.hours.retain(|&h, _| h >= cutoff);
    }

    /// Trailing `hours` hourly VWAP series for explicit `(item_id, hq, world_id)`
    /// tuples.
    pub fn sparklines_batch(
        &self,
        requests: &[(i32, u8, u16)],
        hours: u16,
        now_unix: u32,
    ) -> Vec<SparklineRow> {
        let hours_u32 = u32::from(hours);
        if requests.is_empty() || hours_u32 == 0 {
            return Vec::new();
        }
        let end_hour = now_unix / 3600;
        let start_hour = end_hour.saturating_sub(hours_u32 - 1);
        let mut out = Vec::with_capacity(requests.len());
        for &(item_id, hq, world_id) in requests {
            let key = PackedItemKey::new(item_id, hq != 0);
            let mut points = vec![0u32; hours as usize];
            let mut first_price = 0u32;
            let mut last_price = 0u32;
            for (slot, point) in points.iter_mut().enumerate() {
                let h = start_hour + slot as u32;
                let vwap = self
                    .hours
                    .get(&h)
                    .and_then(|w| w.get(&world_id))
                    .and_then(|m| m.get(&key))
                    .map(HourAgg::vwap)
                    .unwrap_or(0);
                *point = vwap;
                if vwap > 0 {
                    if first_price == 0 {
                        first_price = vwap;
                    }
                    last_price = vwap;
                }
            }
            out.push(SparklineRow {
                item_id,
                hq,
                world_id: i32::from(world_id),
                points,
                first_price,
                last_price,
            });
        }
        out
    }

    /// Folded trailing `hours` hourly VWAP series across `world_ids` (DC or
    /// Region), matching `ultros-clickhouse::queries::sparklines_folded`.
    pub fn sparklines_folded(
        &self,
        scope_id: i32,
        world_ids: &[u16],
        items: &[(i32, u8)],
        hours: u16,
        now_unix: u32,
    ) -> Vec<SparklineRow> {
        let hours_u32 = u32::from(hours);
        if items.is_empty() || world_ids.is_empty() || hours_u32 == 0 {
            return Vec::new();
        }
        let end_hour = now_unix / 3600;
        let start_hour = end_hour.saturating_sub(hours_u32 - 1);
        let mut out = Vec::with_capacity(items.len());
        for &(item_id, hq) in items {
            let key = PackedItemKey::new(item_id, hq != 0);
            let mut points = vec![0u32; hours as usize];
            let mut first_price = 0u32;
            let mut last_price = 0u32;
            for (slot, point) in points.iter_mut().enumerate() {
                let h = start_hour + slot as u32;
                let mut units = 0u64;
                let mut gil = 0u64;
                if let Some(wmap) = self.hours.get(&h) {
                    for &w in world_ids {
                        if let Some(agg) = wmap.get(&w).and_then(|m| m.get(&key)) {
                            units += u64::from(agg.unit_volume);
                            gil += agg.gil_volume;
                        }
                    }
                }
                let vwap = gil
                    .checked_div(units)
                    .map_or(0, |v| v.min(u64::from(u32::MAX)) as u32);
                *point = vwap;
                if vwap > 0 {
                    if first_price == 0 {
                        first_price = vwap;
                    }
                    last_price = vwap;
                }
            }
            out.push(SparklineRow {
                item_id,
                hq,
                world_id: scope_id,
                points,
                first_price,
                last_price,
            });
        }
        out
    }

    /// Top `limit` movers over the trailing 24 hours across `world_ids`.
    pub fn top_movers(
        &self,
        scope_id: i32,
        world_ids: &[u16],
        scope: MoverScope,
        direction: MoverDirection,
        limit: usize,
        now_unix: u32,
    ) -> Vec<MoverRow> {
        if world_ids.is_empty() || limit == 0 {
            return Vec::new();
        }
        let end_hour = now_unix / 3600;
        let start_hour = end_hour.saturating_sub(23);
        let mid_hour = end_hour.saturating_sub(12);

        // Per-item 24-hour folded series: hour -> (sales, units, gil)
        let mut by_item: HashMap<PackedItemKey, Vec<(u32, u32, u32, u64)>> = HashMap::new();
        for (&hour, wmap) in self.hours.range(start_hour..=end_hour) {
            if world_ids.len() == 1 {
                if let Some(imap) = wmap.get(&world_ids[0]) {
                    for (&key, agg) in imap {
                        if agg.unit_volume == 0 {
                            continue;
                        }
                        by_item.entry(key).or_default().push((
                            hour,
                            agg.sale_count,
                            agg.unit_volume,
                            agg.gil_volume,
                        ));
                    }
                }
            } else {
                // Fold constituent worlds for this hour first.
                let mut hour_fold: HashMap<PackedItemKey, (u32, u32, u64)> = HashMap::new();
                for &w in world_ids {
                    if let Some(imap) = wmap.get(&w) {
                        for (&key, agg) in imap {
                            if agg.unit_volume == 0 {
                                continue;
                            }
                            let e = hour_fold.entry(key).or_default();
                            e.0 = e.0.saturating_add(agg.sale_count);
                            e.1 = e.1.saturating_add(agg.unit_volume);
                            e.2 = e.2.saturating_add(agg.gil_volume);
                        }
                    }
                }
                for (key, (s, u, g)) in hour_fold {
                    by_item.entry(key).or_default().push((hour, s, u, g));
                }
            }
        }

        let mut rows = Vec::with_capacity(by_item.len() / 2);
        let mut early = Vec::with_capacity(12);
        let mut late = Vec::with_capacity(12);
        for (key, series) in by_item {
            let mut total_sales = 0u64;
            let mut total_units = 0u64;
            let mut total_gil = 0u64;
            for &(_, s, u, g) in &series {
                total_sales += u64::from(s);
                total_units += u64::from(u);
                total_gil += g;
            }
            match scope {
                MoverScope::World => {
                    if total_sales < 3 {
                        continue;
                    }
                    let first = series.first().unwrap();
                    let last = series.last().unwrap();
                    let first_vwap = (first.3 / u64::from(first.2).max(1)) as u32;
                    let last_vwap = (last.3 / u64::from(last.2).max(1)) as u32;
                    if first_vwap == 0 || last_vwap == 0 {
                        continue;
                    }
                    let pct = ((f64::from(last_vwap) - f64::from(first_vwap))
                        / f64::from(first_vwap)
                        * 100.0) as f32;
                    rows.push(MoverRow {
                        item_id: key.item_id(),
                        hq: key.hq_u8(),
                        world_id: scope_id,
                        price_now: last_vwap,
                        pct_change_24h: pct,
                        volume_24h: total_units.min(u64::from(u32::MAX)) as u32,
                        gil_volume_24h: total_gil,
                    });
                }
                MoverScope::Group => {
                    if total_sales < 10 || total_gil < 1_000_000 {
                        continue;
                    }
                    early.clear();
                    late.clear();
                    for &(h, _, u, g) in &series {
                        let v = (g / u64::from(u).max(1)).min(u64::from(u32::MAX)) as u32;
                        if v == 0 {
                            continue;
                        }
                        if h <= mid_hour {
                            early.push(v);
                        } else {
                            late.push(v);
                        }
                    }
                    if early.len() < 3 || late.len() < 3 {
                        continue;
                    }
                    early.sort_unstable();
                    late.sort_unstable();
                    let early_price = early[early.len() / 2];
                    let price_now = late[late.len() / 2];
                    if early_price == 0 || price_now == 0 {
                        continue;
                    }
                    let pct = ((f64::from(price_now) - f64::from(early_price))
                        / f64::from(early_price)
                        * 100.0) as f32;
                    if !(-95.0..=1000.0).contains(&pct) {
                        continue;
                    }
                    rows.push(MoverRow {
                        item_id: key.item_id(),
                        hq: key.hq_u8(),
                        world_id: scope_id,
                        price_now,
                        pct_change_24h: pct,
                        volume_24h: total_units.min(u64::from(u32::MAX)) as u32,
                        gil_volume_24h: total_gil,
                    });
                }
            }
        }

        // Ties are common, so break them the same way on every request.
        let cmp = |a: &MoverRow, b: &MoverRow| {
            match direction {
                MoverDirection::Rising => b.pct_change_24h.total_cmp(&a.pct_change_24h),
                MoverDirection::Falling => a.pct_change_24h.total_cmp(&b.pct_change_24h),
                MoverDirection::Volume => b.volume_24h.cmp(&a.volume_24h),
                MoverDirection::Gil => b.gil_volume_24h.cmp(&a.gil_volume_24h),
            }
            .then_with(|| (a.item_id, a.hq).cmp(&(b.item_id, b.hq)))
        };
        if rows.len() > limit {
            rows.select_nth_unstable_by(limit, cmp);
            rows.truncate(limit);
        }
        rows.sort_unstable_by(cmp);
        rows
    }

    /// Volume-weighted 24h category heat for `world_id`.
    ///
    /// **Fixes the live ClickHouse bug (`queries.rs:456-468`)**: groups by
    /// `PackedItemKey` (keeping NQ and HQ separate!) instead of mixing NQ/HQ
    /// VWAPs together.
    pub fn category_heat(
        &self,
        world_id: u16,
        item_categories: &HashMap<i32, u8>,
        now_unix: u32,
    ) -> Vec<CategoryHeatRow> {
        let end_hour = now_unix / 3600;
        let start_hour = end_hour.saturating_sub(23);

        // key -> (first_vwap, last_vwap, gil_vol, sales_24h)
        let mut per_item: HashMap<PackedItemKey, (u32, u32, u64, u32)> = HashMap::new();
        for (&_hour, wmap) in self.hours.range(start_hour..=end_hour) {
            let Some(imap) = wmap.get(&world_id) else {
                continue;
            };
            for (&key, agg) in imap {
                let vwap = agg.vwap();
                if vwap == 0 {
                    continue;
                }
                per_item
                    .entry(key)
                    .and_modify(|e| {
                        e.1 = vwap;
                        e.2 = e.2.saturating_add(agg.gil_volume);
                        e.3 = e.3.saturating_add(agg.sale_count);
                    })
                    .or_insert((vwap, vwap, agg.gil_volume, agg.sale_count));
            }
        }

        // category_id -> (items, weighted_pct_num, total_gil). Both qualities
        // of an item weigh in, but it is one item.
        let mut by_cat: BTreeMap<u8, (HashSet<i32>, f64, u64)> = BTreeMap::new();
        for (key, (first_vwap, last_vwap, gil, sales)) in per_item {
            if sales < 2 || first_vwap == 0 || last_vwap == 0 {
                continue;
            }
            let Some(&cat) = item_categories.get(&key.item_id()) else {
                continue;
            };
            if cat == 0 {
                continue;
            }
            let pct_ratio = (f64::from(last_vwap) - f64::from(first_vwap)) / f64::from(first_vwap);
            let e = by_cat.entry(cat).or_default();
            e.0.insert(key.item_id());
            e.1 += (gil as f64) * pct_ratio;
            e.2 = e.2.saturating_add(gil);
        }

        by_cat
            .into_iter()
            .map(
                |(category_id, (items, num, gil_volume_24h))| CategoryHeatRow {
                    category_id,
                    item_count: items.len() as u32,
                    avg_pct_change_24h: (num * 100.0 / (gil_volume_24h.max(1) as f64)) as f32,
                    gil_volume_24h,
                },
            )
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kpi_and_hourly_rings_serve_pulse_movers_heat_and_sparklines() {
        let mut kpi = WorldKpi5MinRing::default();
        let mut hourly = SalesHourlyRing::default();
        let now = 1_734_100_000u32;

        // Yesterday sales
        for i in 0..5u32 {
            let s = SaleRecord {
                item_key: PackedItemKey::new(100, false),
                world_id: 40,
                quantity: 2,
                sold_date: now - 30 * 3600 + i * 60,
                price_per_item: 1000,
                buying_character_id: 1,
                pg_id: i as i32,
            };
            kpi.record(&s);
        }
        // Today sales (rising from 1000 -> 1500)
        for h in 0..6u32 {
            let s = SaleRecord {
                item_key: PackedItemKey::new(100, false),
                world_id: 40,
                quantity: 1,
                sold_date: now - (6 - h) * 3600,
                price_per_item: 1000 + h * 100,
                buying_character_id: 2,
                pg_id: 100 + h as i32,
            };
            kpi.record(&s);
            hourly.record(&s);
        }

        let pulse = kpi.market_pulse(&[40], now);
        assert_eq!(pulse.sales_today, 6);
        assert_eq!(pulse.sales_yesterday, 5);

        let movers = hourly.top_movers(
            40,
            &[40],
            MoverScope::World,
            MoverDirection::Rising,
            10,
            now,
        );
        assert_eq!(movers.len(), 1);
        assert!((movers[0].pct_change_24h - 50.0).abs() < 0.01);

        let cats = HashMap::from([(100, 4u8)]);
        let heat = hourly.category_heat(40, &cats, now);
        assert_eq!(heat.len(), 1);
        assert_eq!(heat[0].category_id, 4);
        assert!((heat[0].avg_pct_change_24h - 50.0).abs() < 0.01);

        let sparks = hourly.sparklines_batch(&[(100, 0, 40)], 24, now);
        assert_eq!(sparks.len(), 1);
        assert_eq!(sparks[0].first_price, 1000);
        assert_eq!(sparks[0].last_price, 1500);
    }

    #[test]
    fn heat_counts_items_and_ties_keep_their_order() {
        let mut hourly = SalesHourlyRing::default();
        let now = 1_734_100_000u32;
        let keys = [(102, false), (100, true), (101, false), (100, false)];
        for (n, (item, hq)) in keys.into_iter().enumerate() {
            for h in 0..6u32 {
                hourly.record(&SaleRecord {
                    item_key: PackedItemKey::new(item, hq),
                    world_id: 40,
                    quantity: 1,
                    sold_date: now - (6 - h) * 3600,
                    price_per_item: 1000 + h * 100,
                    buying_character_id: 1,
                    pg_id: (n as u32 * 10 + h) as i32,
                });
            }
        }

        let cats = HashMap::from([(100, 4u8), (101, 4), (102, 4)]);
        let heat = hourly.category_heat(40, &cats, now);
        assert_eq!(heat.len(), 1);
        assert_eq!(heat[0].item_count, 3, "both qualities are one item");

        for direction in [
            MoverDirection::Rising,
            MoverDirection::Falling,
            MoverDirection::Volume,
            MoverDirection::Gil,
        ] {
            let order = |limit| -> Vec<_> {
                hourly
                    .top_movers(40, &[40], MoverScope::World, direction, limit, now)
                    .iter()
                    .map(|row| (row.item_id, row.hq))
                    .collect()
            };
            let all = [(100, 0), (100, 1), (101, 0), (102, 0)];
            assert_eq!(order(10), all);
            assert_eq!(order(2), all[..2]);
        }
    }
}
