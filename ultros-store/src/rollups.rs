//! Merge sorted sales by item, quality and world. The serving builder streams
//! the current group and partitions its reduced output on disk. Small offline
//! callers can also collect the same iterator in memory.

use std::collections::HashMap;

use crate::StoreError;
use crate::parquet_io::KWaySaleMerge;
use crate::records::{
    CompactDigest8, ConfidenceCode, DailyBarRecord, ItemStatsRecord, PackedItemKey,
    QualityScoreRecord, SaleRecord, SaleStatsRecord,
};

/// Result of a single streaming window rollup pass (for 1, 7, 30, or 90 days).
pub struct WindowRollupOutput {
    /// Sorted by `(item_key, world_id)` — backs `deep_scan_batch`.
    pub item_stats: Vec<ItemStatsRecord>,
    /// Sorted by `(world_id, item_key)` — backs `bulk_sale_stats`.
    pub sale_stats: Vec<SaleStatsRecord>,
    /// Sorted by `(world_id, item_key)` — backs `bulk_confidence` (populated
    /// for 30d window).
    pub quality_scores: Vec<QualityScoreRecord>,
}

/// Reusable scratch buffers so processing millions of `(item_key, world_id)`
/// groups performs **zero heap allocations per group**.
#[derive(Default)]
struct GroupScratch {
    raw_prices: Vec<u32>,
    vendor_clean_prices: Vec<u32>,
    l2_excluded: Vec<bool>,
    abs_devs: Vec<u64>,
    clean_prices: Vec<u32>,
    clean_buyers: Vec<i32>,
}

impl GroupScratch {
    fn clear(&mut self) {
        self.raw_prices.clear();
        self.vendor_clean_prices.clear();
        self.l2_excluded.clear();
        self.abs_devs.clear();
        self.clean_prices.clear();
        self.clean_buyers.clear();
    }
}

/// Exact quantile on a sorted non-empty slice matching ClickHouse's
/// `quantileExact(q)` lower-nearest index convention (`floor(q * (n - 1))` or
/// `min(floor(q * n), n - 1)` — ClickHouse `quantileExact` uses
/// `sorted[(q * n).min(n - 1)]`).
#[inline]
fn quantile_exact_sorted_u32(sorted: &[u32], q: f64) -> u32 {
    debug_assert!(!sorted.is_empty());
    let idx = ((sorted.len() as f64) * q).floor() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[inline]
fn median_exact_unsorted_u32(values: &mut [u32]) -> u32 {
    debug_assert!(!values.is_empty());
    let mid = values.len() / 2;
    let (_, &mut v, _) = values.select_nth_unstable(mid);
    v
}

#[inline]
fn median_exact_unsorted_u64(values: &mut [u64]) -> u64 {
    debug_assert!(!values.is_empty());
    let mid = values.len() / 2;
    let (_, &mut v, _) = values.select_nth_unstable(mid);
    v
}

/// Compute both [`ItemStatsRecord`] (noise-filtered, exact percentiles & MAD,
/// embedded quality score) and [`SaleStatsRecord`] (raw un-filtered window
/// stats + mergeable [`CompactDigest8`]) for one `(item_key, world_id)` group.
fn reduce_group(
    item_key: PackedItemKey,
    world_id: u16,
    sales: &[SaleRecord],
    vendor_price: u32,
    scratch: &mut GroupScratch,
) -> (Option<ItemStatsRecord>, SaleStatsRecord) {
    scratch.clear();
    let sample_size = sales.len() as u32;

    // 1. Raw stats for `sale_stats_window` + raw median for Layer 2 filter.
    let mut raw_min = u32::MAX;
    let mut raw_price_sum: u64 = 0;
    let mut raw_units: u64 = 0;
    let mut raw_gil: u64 = 0;
    let mut last_sold: u32 = 0;
    scratch.raw_prices.reserve(sales.len());
    for s in sales {
        raw_min = raw_min.min(s.price_per_item);
        raw_price_sum += u64::from(s.price_per_item);
        raw_units += u64::from(s.quantity);
        raw_gil += s.total_gil();
        last_sold = last_sold.max(s.sold_date);
        scratch.raw_prices.push(s.price_per_item);
    }
    scratch.raw_prices.sort_unstable();
    let p50_raw = quantile_exact_sorted_u32(&scratch.raw_prices, 0.50);
    let digest = CompactDigest8::from_sorted(&scratch.raw_prices);

    // 2. Layer 2 (heuristic) filter:
    //    First apply the absolute NPC vendor ground-truth cap (>100× vendor) so
    //    a majority-laundered item does not drag `p50_ref` up and falsely reject
    //    the real low-priced sales under the `<0.1× p50` tripwire!
    let vendor_cap = u64::from(vendor_price).saturating_mul(100);
    let p50_ref_u64 = if vendor_price > 0 {
        for s in sales {
            let vendor_bad = s.quantity == 1 && u64::from(s.price_per_item) > vendor_cap;
            if !vendor_bad {
                scratch.vendor_clean_prices.push(s.price_per_item);
            }
        }
        if scratch.vendor_clean_prices.is_empty() {
            u64::from(p50_raw)
        } else {
            u64::from(median_exact_unsorted_u32(&mut scratch.vendor_clean_prices))
        }
    } else {
        u64::from(p50_raw)
    };

    scratch.l2_excluded.reserve(sales.len());
    scratch.abs_devs.reserve(sales.len());
    for s in sales {
        let p = u64::from(s.price_per_item);
        let l2 = s.quantity == 1
            && ((vendor_price > 0 && p > vendor_cap)
                || p > p50_ref_u64.saturating_mul(10)
                || p.saturating_mul(10) < p50_ref_u64);
        scratch.l2_excluded.push(l2);
        if !l2 {
            scratch.abs_devs.push(p.abs_diff(p50_ref_u64));
        }
    }

    // 3. Layer 1 (statistical) filter: |price - p50_ref| > 5 * MAD on L2-clean subset.
    let mad_raw = if scratch.abs_devs.is_empty() {
        0
    } else {
        median_exact_unsorted_u64(&mut scratch.abs_devs)
    };
    let mad_cap = mad_raw.saturating_mul(5);

    let mut clean_units: u64 = 0;
    let mut clean_gil: u64 = 0;
    let mut excluded_count: u32 = 0;
    for (i, s) in sales.iter().enumerate() {
        let l2 = scratch.l2_excluded[i];
        let l1 = mad_raw > 0 && u64::from(s.price_per_item).abs_diff(p50_ref_u64) > mad_cap;
        if l1 || l2 {
            excluded_count += 1;
        } else {
            clean_units += u64::from(s.quantity);
            clean_gil += s.total_gil();
            scratch.clean_prices.push(s.price_per_item);
            scratch.clean_buyers.push(s.buying_character_id);
        }
    }

    let cleaned_sample_size = sample_size - excluded_count;
    let (item_stat, quality_score, confidence_band) = if cleaned_sample_size > 0 {
        scratch.clean_prices.sort_unstable();
        let p10 = quantile_exact_sorted_u32(&scratch.clean_prices, 0.10);
        let p25 = quantile_exact_sorted_u32(&scratch.clean_prices, 0.25);
        let p50 = quantile_exact_sorted_u32(&scratch.clean_prices, 0.50);
        let p75 = quantile_exact_sorted_u32(&scratch.clean_prices, 0.75);
        let p90 = quantile_exact_sorted_u32(&scratch.clean_prices, 0.90);

        scratch.abs_devs.clear();
        for &p in &scratch.clean_prices {
            scratch.abs_devs.push(u64::from(p).abs_diff(u64::from(p50)));
        }
        let mad_clean =
            median_exact_unsorted_u64(&mut scratch.abs_devs).min(u64::from(u32::MAX)) as u32;

        scratch.clean_buyers.sort_unstable();
        scratch.clean_buyers.dedup();
        let unique_buyers = scratch.clean_buyers.len() as u32;

        let vwap = (clean_gil / clean_units.max(1)).min(u64::from(u32::MAX)) as u32;
        let (q_score, band, suspicion) = compute_quality(
            sample_size,
            cleaned_sample_size,
            excluded_count,
            unique_buyers,
        );

        (
            Some(ItemStatsRecord {
                item_key,
                world_id,
                quality_score: q_score,
                confidence_band: band,
                sample_size,
                cleaned_sample_size,
                excluded_count,
                vwap,
                p10,
                p25,
                p50,
                p75,
                p90,
                median_abs_deviation: mad_clean,
                unique_buyers,
                launder_suspicion_pct: suspicion,
                unit_volume: clean_units,
                gil_volume: clean_gil,
            }),
            q_score,
            band,
        )
    } else {
        let (q_score, band, _) = compute_quality(sample_size, 0, excluded_count, 0);
        (None, q_score, band)
    };

    let sale_stat = SaleStatsRecord {
        world_id,
        confidence_band,
        quality_score,
        item_key,
        min_price: raw_min,
        // The raw projection uses quantileTDigestMerge, which picks the
        // lower central observation for small even samples. Clean deep scans
        // above use quantileExact and must keep the upper median.
        median_price: scratch.raw_prices[(scratch.raw_prices.len() - 1) / 2],
        last_sold_unix: last_sold,
        sale_count: sample_size,
        price_sum: raw_price_sum,
        units_sold: raw_units,
        gil_volume: raw_gil,
        digest,
    };

    (item_stat, sale_stat)
}

/// Exact quality score and confidence band derivation matching
/// `ultros-clickhouse/src/rollups.rs:263-292`.
#[inline]
pub fn compute_quality(
    sample_size: u32,
    cleaned_sample_size: u32,
    excluded_count: u32,
    unique_buyers: u32,
) -> (u8, ConfidenceCode, f32) {
    let sample_comp = 0.40 * f64::from(sample_size.min(100));
    let diversity_comp = if cleaned_sample_size > 0 {
        0.30 * (100.0 * f64::from(unique_buyers) / f64::from(cleaned_sample_size))
    } else {
        0.0
    };
    let clean_comp = if sample_size > 0 {
        0.30 * (100.0 * f64::from(cleaned_sample_size) / f64::from(sample_size))
    } else {
        0.0
    };
    let score = (sample_comp + diversity_comp + clean_comp).clamp(0.0, 100.0) as u8;
    let band = if sample_size > 0 && u64::from(excluded_count) * 2 >= u64::from(sample_size) {
        ConfidenceCode::Unusable
    } else if score >= 75 {
        ConfidenceCode::High
    } else if score >= 40 {
        ConfidenceCode::Medium
    } else if score >= 15 {
        ConfidenceCode::Low
    } else {
        ConfidenceCode::Unusable
    };
    let suspicion = if sample_size > 0 {
        excluded_count as f32 / sample_size as f32
    } else {
        0.0
    };
    (score, band, suspicion)
}

/// Emit raw world stats with their sorted prices before reusing the scratch
/// space for the clean item window. The final flag marks the last world for
/// this (item, quality), when all of its scope medians can be finalized.
pub(crate) fn window_groups(
    mut merge: KWaySaleMerge,
    vendor_prices: &HashMap<i32, u32>,
    exclusive_item_cutoff: Option<u32>,
    mut on_world: impl FnMut(SaleStatsRecord, &[u32], bool) -> Result<(), StoreError>,
) -> impl Iterator<Item = Result<ItemStatsRecord, StoreError>> {
    let mut buf = Vec::with_capacity(256);
    let mut scratch = GroupScratch::default();
    let mut pending = None;
    std::iter::from_fn(move || {
        let first: SaleRecord = match pending.take() {
            Some(s) => s,
            None => match merge.next_record().transpose()? {
                Ok(s) => s,
                Err(e) => return Some(Err(e)),
            },
        };
        buf.clear();
        buf.push(first);
        loop {
            match merge.next_record() {
                Ok(Some(s)) if (s.item_key, s.world_id) == (first.item_key, first.world_id) => {
                    buf.push(s)
                }
                Ok(next) => {
                    pending = next;
                    break;
                }
                Err(e) => return Some(Err(e)),
            }
        }
        let vendor = vendor_prices
            .get(&first.item_key.item_id())
            .copied()
            .unwrap_or(0);
        let (mut item, sale) =
            reduce_group(first.item_key, first.world_id, &buf, vendor, &mut scratch);
        let last = pending.is_none_or(|row| row.item_key != first.item_key);
        if let Err(error) = on_world(sale, &scratch.raw_prices, last) {
            return Some(Err(error));
        }
        // sale_stats_window uses >=, while item_stats_window excludes
        // the exact lower second. Only split a group at that boundary.
        if Some(first.sold_date) == exclusive_item_cutoff {
            let skip = buf.partition_point(|s| s.sold_date == first.sold_date);
            item = (skip < buf.len())
                .then(|| {
                    reduce_group(
                        first.item_key,
                        first.world_id,
                        &buf[skip..],
                        vendor,
                        &mut scratch,
                    )
                    .0
                })
                .flatten();
        }
        Some(Ok(item))
    })
    .filter_map(Result::transpose)
}

impl From<ItemStatsRecord> for QualityScoreRecord {
    fn from(row: ItemStatsRecord) -> Self {
        Self {
            world_id: row.world_id,
            quality_score: row.quality_score,
            confidence_band: row.confidence_band,
            item_key: row.item_key,
        }
    }
}

/// Collect a small rollup in memory. The serving builder uses `window_groups` directly.
pub fn compute_window_rollup(
    merge: KWaySaleMerge,
    vendor_prices: &HashMap<i32, u32>,
    include_quality_table: bool,
) -> Result<WindowRollupOutput, StoreError> {
    let mut item_stats = Vec::new();
    let mut sale_stats = Vec::new();
    let mut quality_scores = Vec::<QualityScoreRecord>::new();
    let groups = window_groups(merge, vendor_prices, None, |sale, _, _| {
        sale_stats.push(sale);
        Ok(())
    });
    for item in groups {
        let row = item?;
        item_stats.push(row);
        if include_quality_table {
            quality_scores.push(row.into());
        }
    }

    // `item_stats` is already in exact `(item_key, world_id)` sorted order from
    // the k-way merge! Reorder `sale_stats` and `quality_scores` to world-first
    // `(world_id, item_key)` so whole-world reads are single contiguous slices.
    sale_stats.sort_unstable_by_key(|r| (r.world_id, r.item_key.0));
    quality_scores.sort_unstable_by_key(|r| (r.world_id, r.item_key.0));

    Ok(WindowRollupOutput {
        item_stats,
        sale_stats,
        quality_scores,
    })
}

/// Emit bars in (item, HQ, world, day) order. The item range stays contiguous
/// without materializing and re-sorting years of bars on the heap.
pub fn compute_daily_bars(
    mut merge: KWaySaleMerge,
) -> impl Iterator<Item = Result<DailyBarRecord, StoreError>> {
    let mut rows = std::iter::from_fn(move || merge.next_record().transpose()).peekable();
    let mut prices = Vec::with_capacity(128);
    std::iter::from_fn(move || {
        let first = match rows.next()? {
            Ok(row) => row,
            Err(err) => return Some(Err(err)),
        };
        let day = first.sold_date / 86_400;
        let mut bar = DailyBarRecord {
            item_key: first.item_key,
            day: day as u16,
            world_id: first.world_id,
            open: first.price_per_item,
            first_ts: first.sold_date,
            low: u32::MAX,
            ..Default::default()
        };
        prices.clear();
        let mut row = first;
        loop {
            bar.close = row.price_per_item;
            bar.last_ts = row.sold_date;
            bar.high = bar.high.max(row.price_per_item);
            bar.low = bar.low.min(row.price_per_item);
            bar.units = bar.units.saturating_add(u32::from(row.quantity));
            bar.sales += 1;
            bar.gil += row.total_gil();
            prices.push(row.price_per_item);
            let Some(Ok(next)) = rows.next_if(|r| {
                r.as_ref().is_ok_and(|s| {
                    s.group_key() == first.group_key() && s.sold_date / 86_400 == day
                })
            }) else {
                break;
            };
            row = next;
        }
        prices.sort_unstable();
        bar.p25 = quantile_exact_sorted_u32(&prices, 0.25);
        bar.p50 = quantile_exact_sorted_u32(&prices, 0.50);
        bar.p75 = quantile_exact_sorted_u32(&prices, 0.75);
        Some(Ok(bar))
    })
}

/// Additive fields and confidence selection are the same for a materialized
/// scope and an ad hoc merge. The caller chooses how to compute the median
/// based on whether it still has the original observations.
pub(crate) struct WorldTotals {
    pub row: SaleStatsRecord,
    largest_sample: u32,
}

impl WorldTotals {
    pub fn new(world_id: u16) -> Self {
        Self {
            row: SaleStatsRecord {
                world_id,
                min_price: u32::MAX,
                ..Default::default()
            },
            largest_sample: 0,
        }
    }

    pub fn add(&mut self, world: &SaleStatsRecord) {
        let row = &mut self.row;
        row.item_key = world.item_key;
        row.min_price = row.min_price.min(world.min_price);
        row.price_sum = row.price_sum.saturating_add(world.price_sum);
        row.sale_count = row.sale_count.saturating_add(world.sale_count);
        row.last_sold_unix = row.last_sold_unix.max(world.last_sold_unix);
        row.units_sold = row.units_sold.saturating_add(world.units_sold);
        row.gil_volume = row.gil_volume.saturating_add(world.gil_volume);
        if world.sale_count > self.largest_sample {
            self.largest_sample = world.sale_count;
            row.confidence_band = world.confidence_band;
            row.quality_score = world.quality_score;
        }
    }
}

/// Build [`SaleStatsRecord`] directly for a multi-world scope (Datacenter or
/// Region) by merging sorted per-world [`SaleStatsRecord`] slices. Medians
/// from multiple worlds are estimates because the original prices are gone.
pub fn merge_sale_stats_across_worlds(
    scope_world_id: u16,
    per_world_slices: &[&[SaleStatsRecord]],
) -> Vec<SaleStatsRecord> {
    let mut cursors: Vec<(usize, usize, u32)> = Vec::with_capacity(per_world_slices.len());
    let mut est = 0usize;
    for (si, slice) in per_world_slices.iter().enumerate() {
        if !slice.is_empty() {
            est = est.max(slice.len());
            cursors.push((si, 0, slice[0].item_key.0));
        }
    }
    if cursors.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(est + est / 4);
    let mut digests: Vec<CompactDigest8> = Vec::with_capacity(cursors.len());
    let mut pts_scratch: Vec<(u32, u64)> = Vec::with_capacity(cursors.len() * CompactDigest8::CAP);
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
        let mut totals = WorldTotals::new(scope_world_id);
        let mut single_median = 0u32;
        digests.clear();

        for c in &mut cursors {
            if c.2 == min_key {
                let slice = per_world_slices[c.0];
                let r = &slice[c.1];
                totals.add(r);
                single_median = r.median_price;
                digests.push(r.digest);
                c.1 += 1;
                c.2 = if c.1 < slice.len() {
                    slice[c.1].item_key.0
                } else {
                    u32::MAX
                };
            }
        }
        let median_price = if digests.len() == 1 {
            single_median
        } else {
            CompactDigest8::merge_quantile_into(digests.iter(), 0.5, &mut pts_scratch)
        };
        let digest = if digests.len() == 1 {
            digests[0]
        } else {
            CompactDigest8::merge_into(digests.iter())
        };
        totals.row.median_price = median_price;
        totals.row.digest = digest;
        out.push(totals.row);
    }
    out
}

/// Append estimated scopes to an already reduced, world-sorted vector.
/// Use `UltrosStore::refresh_window_rollup_with_scopes` to publish exact
/// medians while the original prices are still available.
pub fn append_materialized_scopes(sale_stats: &mut Vec<SaleStatsRecord>, scopes: &[(u16, &[u16])]) {
    if scopes.is_empty() || sale_stats.is_empty() {
        return;
    }
    let base_len = sale_stats.len();
    let mut world_ranges: HashMap<u16, (usize, usize)> = HashMap::new();
    let mut i = 0usize;
    while i < base_len {
        let w = sale_stats[i].world_id;
        let start = i;
        while i < base_len && sale_stats[i].world_id == w {
            i += 1;
        }
        world_ranges.insert(w, (start, i));
    }

    let mut extra = Vec::new();
    for &(scope_id, members) in scopes {
        let mut slices: Vec<&[SaleStatsRecord]> = Vec::with_capacity(members.len());
        for &w in members {
            if let Some(&(s, e)) = world_ranges.get(&w) {
                slices.push(&sale_stats[s..e]);
            }
        }
        if !slices.is_empty() {
            extra.extend(merge_sale_stats_across_worlds(scope_id, &slices));
        }
    }
    sale_stats.extend(extra);
    sale_stats.sort_unstable_by_key(|r| (r.world_id, r.item_key.0));
}

/// Fast median helper exposed for tests and live queries.
pub fn fast_median_u32(values: &mut [u32]) -> Option<u32> {
    if values.is_empty() {
        None
    } else {
        Some(median_exact_unsorted_u32(values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(price: u32, qty: u16, buyer: i32, ts: u32, pg_id: i32) -> SaleRecord {
        SaleRecord {
            item_key: PackedItemKey::new(5057, false),
            world_id: 40,
            quantity: qty,
            sold_date: ts,
            price_per_item: price,
            buying_character_id: buyer,
            pg_id,
        }
    }

    #[test]
    fn odd_sample_count_does_not_round_down_the_unusable_threshold() {
        assert_eq!(compute_quality(1, 1, 0, 1).1, ConfidenceCode::Medium);
        assert_eq!(compute_quality(3, 2, 1, 2).1, ConfidenceCode::Medium);
        assert_eq!(compute_quality(4, 2, 2, 2).1, ConfidenceCode::Unusable);
    }

    #[test]
    fn raw_and_clean_even_sample_medians_follow_their_distinct_aggregates() {
        let rows = vec![mk(8, 2, 1, 10, 1), mk(12, 2, 2, 11, 2)];
        let merge = KWaySaleMerge::open(&[], rows, 0, 20).unwrap();
        let out = compute_window_rollup(merge, &HashMap::new(), false).unwrap();
        assert_eq!(out.item_stats[0].p50, 12);
        assert_eq!(out.sale_stats[0].median_price, 8);
    }

    #[test]
    fn noise_filter_drops_launder_and_vendor_outliers() {
        let mut sales = Vec::new();
        // 20 legitimate sales around 1000 gil by 10 distinct buyers
        for i in 0..20u32 {
            sales.push(mk(
                980 + (i % 5) * 10,
                10,
                (i % 10) as i32 + 1,
                1000 + i,
                i as i32,
            ));
        }
        // 2 single-unit launder sales at 50,000,000 gil
        sales.push(mk(50_000_000, 1, 999, 2000, 100));
        sales.push(mk(10, 1, 998, 2001, 101));

        let merge = KWaySaleMerge::open(&[], sales, 0, 10_000).unwrap();
        let out = compute_window_rollup(merge, &HashMap::new(), true).unwrap();
        assert_eq!(out.item_stats.len(), 1);
        let st = out.item_stats[0];
        assert_eq!(st.sample_size, 22);
        assert_eq!(st.cleaned_sample_size, 20);
        assert_eq!(st.excluded_count, 2);
        assert_eq!(st.unique_buyers, 10);
        assert!((980..=1020).contains(&st.p50));
        assert!((980..=1020).contains(&st.vwap));
    }

    #[test]
    fn vendor_price_catches_majority_laundered_item() {
        let mut sales = Vec::new();
        // 8 laundered sales at 500,000 gil on a 50-gil vendor item (>100× vendor!)
        for i in 0..8u32 {
            sales.push(mk(500_000, 1, i as i32 + 1, 1000 + i, i as i32));
        }
        // 2 real sales at 100 gil
        sales.push(mk(100, 1, 50, 2000, 50));
        sales.push(mk(120, 1, 51, 2001, 51));

        let vendor = HashMap::from([(5057, 50u32)]);
        let merge = KWaySaleMerge::open(&[], sales, 0, 10_000).unwrap();
        let out = compute_window_rollup(merge, &vendor, true).unwrap();
        let st = out.item_stats[0];
        assert_eq!(st.excluded_count, 8);
        assert_eq!(st.cleaned_sample_size, 2);
        assert_eq!(st.confidence_band, ConfidenceCode::Unusable);
    }
}
