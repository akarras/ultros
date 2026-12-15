//! Compact fixed-layout binary record types for WAL, mmap serving tables, and
//! Parquet columnar archives.
//!
//! Every record encodes/decodes via explicit little-endian byte slices so mmap
//! reads require zero `unsafe` pointer casts, have zero alignment pitfalls, and
//! compile down to direct load/store instructions.

use ultros_api_types::trends::ConfidenceBand;

/// Bit-packed `(item_id, hq)` key: `(item_id << 1) | (hq as u32)`.
///
/// FFXIV item IDs are positive 32-bit integers well below `2^30`, so bit 0
/// cleanly encodes HQ (`0` = NQ, `1` = HQ) while preserving lexicographical
/// `(item_id, hq)` sort order!
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct PackedItemKey(pub u32);

impl PackedItemKey {
    #[inline]
    pub const fn new(item_id: i32, hq: bool) -> Self {
        Self(((item_id as u32) << 1) | (hq as u32))
    }

    #[inline]
    pub const fn item_id(self) -> i32 {
        (self.0 >> 1) as i32
    }

    #[inline]
    pub const fn hq(self) -> bool {
        (self.0 & 1) != 0
    }

    #[inline]
    pub const fn hq_u8(self) -> u8 {
        (self.0 & 1) as u8
    }
}

/// Fixed-size binary codec implemented by every WAL and `.ustore` mmap record.
pub trait FixedRecord: Copy + Clone + Send + Sync + 'static {
    /// Fixed encoded width in bytes.
    const SIZE: usize;
    /// Stable 4-byte schema tag embedded in `.ustore` headers.
    const SCHEMA_TAG: [u8; 4];

    fn encode(&self, out: &mut [u8]);
    fn decode(bytes: &[u8]) -> Self;
}

/// Compact raw sale record (**24 bytes**), matching ClickHouse `sales` without
/// unused strings.
///
/// Canonical sort/dedup order: `(item_key, world_id, sold_date, pg_id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SaleRecord {
    pub item_key: PackedItemKey,
    pub world_id: u16,
    pub quantity: u16,
    pub sold_date: u32,
    pub price_per_item: u32,
    pub buying_character_id: i32,
    pub pg_id: i32,
}

impl SaleRecord {
    #[inline]
    pub const fn sort_key(&self) -> (u32, u16, u32, i32) {
        (self.item_key.0, self.world_id, self.sold_date, self.pg_id)
    }

    #[inline]
    pub const fn group_key(&self) -> (u32, u16) {
        (self.item_key.0, self.world_id)
    }

    #[inline]
    pub const fn total_gil(&self) -> u64 {
        (self.price_per_item as u64) * (self.quantity as u64)
    }
}

impl FixedRecord for SaleRecord {
    const SIZE: usize = 24;
    const SCHEMA_TAG: [u8; 4] = *b"SALE";

    #[inline]
    fn encode(&self, out: &mut [u8]) {
        debug_assert!(out.len() >= Self::SIZE);
        out[0..4].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[4..6].copy_from_slice(&self.world_id.to_le_bytes());
        out[6..8].copy_from_slice(&self.quantity.to_le_bytes());
        out[8..12].copy_from_slice(&self.sold_date.to_le_bytes());
        out[12..16].copy_from_slice(&self.price_per_item.to_le_bytes());
        out[16..20].copy_from_slice(&self.buying_character_id.to_le_bytes());
        out[20..24].copy_from_slice(&self.pg_id.to_le_bytes());
    }

    #[inline]
    fn decode(b: &[u8]) -> Self {
        Self {
            item_key: PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())),
            world_id: u16::from_le_bytes(b[4..6].try_into().unwrap()),
            quantity: u16::from_le_bytes(b[6..8].try_into().unwrap()),
            sold_date: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            price_per_item: u32::from_le_bytes(b[12..16].try_into().unwrap()),
            buying_character_id: i32::from_le_bytes(b[16..20].try_into().unwrap()),
            pg_id: i32::from_le_bytes(b[20..24].try_into().unwrap()),
        }
    }
}

/// Compact 8-centroid quantile sketch (`64 bytes`) stored inline in
/// [`SaleStatsRecord`] and [`ListingAliveRecord`] so Datacenter and Region
/// medians merge accurately across constituent worlds without re-scanning raw
/// sales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompactDigest8 {
    pub means: [u32; 8],
    pub weights: [u32; 8],
}

impl CompactDigest8 {
    pub const CAP: usize = 8;

    /// Build a compact 8-centroid sketch from an already-sorted non-empty slice
    /// of values by partitioning into 8 equal-mass quantile bins (preserving
    /// exact bin means and counts).
    pub fn from_sorted(sorted: &[u32]) -> Self {
        let mut out = Self::default();
        if sorted.is_empty() {
            return out;
        }
        let n = sorted.len();
        if n <= Self::CAP {
            for (i, &v) in sorted.iter().enumerate() {
                out.means[i] = v;
                out.weights[i] = 1;
            }
            return out;
        }
        for bin in 0..Self::CAP {
            let start = bin * n / Self::CAP;
            let end = (bin + 1) * n / Self::CAP;
            if start >= end {
                continue;
            }
            let slice = &sorted[start..end];
            let sum: u64 = slice.iter().map(|&v| u64::from(v)).sum();
            let count = slice.len() as u64;
            out.means[bin] = (sum / count).min(u64::from(u32::MAX)) as u32;
            out.weights[bin] = count.min(u64::from(u32::MAX)) as u32;
        }
        out
    }

    /// Merge multiple world digests and estimate quantile `q` (in `0.0..=1.0`,
    /// e.g. `0.5` for median) via linear interpolation over sorted centroids.
    pub fn merge_quantile<'a>(digests: impl IntoIterator<Item = &'a Self>, q: f64) -> u32 {
        let mut pts: Vec<(u32, u64)> = Vec::with_capacity(64);
        Self::merge_quantile_into(digests, q, &mut pts)
    }

    /// Allocation-free variant of [`Self::merge_quantile`] that reuses caller
    /// scratch storage across thousands of items in a bulk multi-world merge.
    pub fn merge_quantile_into<'a>(
        digests: impl IntoIterator<Item = &'a Self>,
        q: f64,
        pts: &mut Vec<(u32, u64)>,
    ) -> u32 {
        pts.clear();
        let mut total_weight: u64 = 0;
        for d in digests {
            for i in 0..Self::CAP {
                let w = u64::from(d.weights[i]);
                if w > 0 {
                    pts.push((d.means[i], w));
                    total_weight += w;
                }
            }
        }
        if total_weight == 0 {
            return 0;
        }
        pts.sort_unstable_by_key(|&(mean, _)| mean);
        // For sparse scopes the sketch still contains every observation.
        // Preserve the lower-middle median before any centroid interpolation.
        if q == 0.5 && total_weight == pts.len() as u64 {
            return pts[(pts.len() - 1) / 2].0;
        }
        // Merge identical means in-place without allocating a second Vec.
        let mut write = 0usize;
        for read in 0..pts.len() {
            let (m, w) = pts[read];
            if write > 0 && pts[write - 1].0 == m {
                pts[write - 1].1 += w;
            } else {
                pts[write] = (m, w);
                write += 1;
            }
        }
        let merged = &pts[..write];
        if merged.len() == 1 {
            return merged[0].0;
        }
        let target = q.clamp(0.0, 1.0) * (total_weight as f64);
        let mut cum = 0.0;
        for i in 0..merged.len() {
            let m = f64::from(merged[i].0);
            let w = merged[i].1 as f64;
            let mid = cum + w * 0.5;
            if i == 0 && target <= mid {
                return merged[0].0;
            }
            if i + 1 < merged.len() {
                let nm = f64::from(merged[i + 1].0);
                let nw = merged[i + 1].1 as f64;
                let next_mid = cum + w + nw * 0.5;
                if target <= next_mid {
                    let span = (next_mid - mid).max(f64::EPSILON);
                    let frac = ((target - mid) / span).clamp(0.0, 1.0);
                    return (m + frac * (nm - m))
                        .round()
                        .clamp(0.0, f64::from(u32::MAX)) as u32;
                }
            } else {
                return merged[i].0;
            }
            cum += w;
        }
        merged.last().map_or(0, |&(m, _)| m)
    }

    /// Compress a collection of digests back into a single 8-centroid digest
    /// (used when pre-materializing Datacenter / Region scopes).
    pub fn merge_into<'a>(digests: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut pts: Vec<(u32, u64)> = Vec::with_capacity(64);
        let mut total_weight: u64 = 0;
        for d in digests {
            for i in 0..Self::CAP {
                let w = u64::from(d.weights[i]);
                if w > 0 {
                    pts.push((d.means[i], w));
                    total_weight += w;
                }
            }
        }
        if total_weight == 0 {
            return Self::default();
        }
        pts.sort_unstable_by_key(|&(mean, _)| mean);
        let mut out = Self::default();
        if pts.len() <= Self::CAP {
            for (i, (m, w)) in pts.into_iter().enumerate() {
                out.means[i] = m;
                out.weights[i] = w.min(u64::from(u32::MAX)) as u32;
            }
            return out;
        }
        // Greedy equal-mass bucketing into 8 centroids.
        let target_per_bin = (total_weight as f64) / (Self::CAP as f64);
        let mut bin = 0usize;
        let mut bin_sum = 0u128;
        let mut bin_w = 0u64;
        for (m, w) in pts {
            if bin + 1 < Self::CAP
                && bin_w > 0
                && (bin_w as f64) + (w as f64) * 0.5 > target_per_bin
            {
                out.means[bin] = (bin_sum / u128::from(bin_w)).min(u128::from(u32::MAX)) as u32;
                out.weights[bin] = bin_w.min(u64::from(u32::MAX)) as u32;
                bin += 1;
                bin_sum = 0;
                bin_w = 0;
            }
            bin_sum += u128::from(m) * u128::from(w);
            bin_w += w;
        }
        if bin_w > 0 {
            out.means[bin] = (bin_sum / u128::from(bin_w)).min(u128::from(u32::MAX)) as u32;
            out.weights[bin] = bin_w.min(u64::from(u32::MAX)) as u32;
        }
        out
    }

    #[inline]
    pub fn encode(&self, out: &mut [u8]) {
        for i in 0..Self::CAP {
            let off = i * 4;
            out[off..off + 4].copy_from_slice(&self.means[i].to_le_bytes());
            out[32 + off..32 + off + 4].copy_from_slice(&self.weights[i].to_le_bytes());
        }
    }

    #[inline]
    pub fn decode(b: &[u8]) -> Self {
        let mut d = Self::default();
        for i in 0..Self::CAP {
            let off = i * 4;
            d.means[i] = u32::from_le_bytes(b[off..off + 4].try_into().unwrap());
            d.weights[i] = u32::from_le_bytes(b[32 + off..32 + off + 4].try_into().unwrap());
        }
        d
    }
}

/// Encoded confidence band matching ClickHouse `item_quality_score.confidence_band`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ConfidenceCode {
    #[default]
    Unknown = 0,
    High = 1,
    Medium = 2,
    Low = 3,
    Unusable = 4,
}

impl ConfidenceCode {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::High,
            2 => Self::Medium,
            3 => Self::Low,
            4 => Self::Unusable,
            _ => Self::Unknown,
        }
    }

    #[inline]
    pub const fn to_api(self) -> ConfidenceBand {
        match self {
            Self::High => ConfidenceBand::High,
            Self::Medium => ConfidenceBand::Medium,
            Self::Low => ConfidenceBand::Low,
            Self::Unusable => ConfidenceBand::Unusable,
            Self::Unknown => ConfidenceBand::Unknown,
        }
    }
}

/// Precomputed cleaned window stats + embedded quality score for one
/// `(item_key, world_id)` tuple (**72 bytes**), sorted by `(item_key, world_id)`.
///
/// Serves `deep_scan_batch` via O(log N) binary search on `mmap` with **zero**
/// join to a separate quality table!
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ItemStatsRecord {
    pub item_key: PackedItemKey,
    pub world_id: u16,
    pub quality_score: u8,
    pub confidence_band: ConfidenceCode,
    pub sample_size: u32,
    pub cleaned_sample_size: u32,
    pub excluded_count: u32,
    pub vwap: u32,
    pub p10: u32,
    pub p25: u32,
    pub p50: u32,
    pub p75: u32,
    pub p90: u32,
    pub median_abs_deviation: u32,
    pub unique_buyers: u32,
    pub launder_suspicion_pct: f32,
    pub unit_volume: u64,
    pub gil_volume: u64,
}

impl ItemStatsRecord {
    #[inline]
    pub const fn key_u64(item_key: PackedItemKey, world_id: u16) -> u64 {
        ((item_key.0 as u64) << 16) | (world_id as u64)
    }

    #[inline]
    pub fn decode_key(b: &[u8]) -> u64 {
        let item_key = u32::from_le_bytes(b[0..4].try_into().unwrap());
        let world_id = u16::from_le_bytes(b[4..6].try_into().unwrap());
        Self::key_u64(PackedItemKey(item_key), world_id)
    }
}

impl FixedRecord for ItemStatsRecord {
    const SIZE: usize = 72;
    const SCHEMA_TAG: [u8; 4] = *b"ISTA";

    fn encode(&self, out: &mut [u8]) {
        out[0..4].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[4..6].copy_from_slice(&self.world_id.to_le_bytes());
        out[6] = self.quality_score;
        out[7] = self.confidence_band as u8;
        out[8..12].copy_from_slice(&self.sample_size.to_le_bytes());
        out[12..16].copy_from_slice(&self.cleaned_sample_size.to_le_bytes());
        out[16..20].copy_from_slice(&self.excluded_count.to_le_bytes());
        out[20..24].copy_from_slice(&self.vwap.to_le_bytes());
        out[24..28].copy_from_slice(&self.p10.to_le_bytes());
        out[28..32].copy_from_slice(&self.p25.to_le_bytes());
        out[32..36].copy_from_slice(&self.p50.to_le_bytes());
        out[36..40].copy_from_slice(&self.p75.to_le_bytes());
        out[40..44].copy_from_slice(&self.p90.to_le_bytes());
        out[44..48].copy_from_slice(&self.median_abs_deviation.to_le_bytes());
        out[48..52].copy_from_slice(&self.unique_buyers.to_le_bytes());
        out[52..56].copy_from_slice(&self.launder_suspicion_pct.to_le_bytes());
        out[56..64].copy_from_slice(&self.unit_volume.to_le_bytes());
        out[64..72].copy_from_slice(&self.gil_volume.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            item_key: PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())),
            world_id: u16::from_le_bytes(b[4..6].try_into().unwrap()),
            quality_score: b[6],
            confidence_band: ConfidenceCode::from_u8(b[7]),
            sample_size: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            cleaned_sample_size: u32::from_le_bytes(b[12..16].try_into().unwrap()),
            excluded_count: u32::from_le_bytes(b[16..20].try_into().unwrap()),
            vwap: u32::from_le_bytes(b[20..24].try_into().unwrap()),
            p10: u32::from_le_bytes(b[24..28].try_into().unwrap()),
            p25: u32::from_le_bytes(b[28..32].try_into().unwrap()),
            p50: u32::from_le_bytes(b[32..36].try_into().unwrap()),
            p75: u32::from_le_bytes(b[36..40].try_into().unwrap()),
            p90: u32::from_le_bytes(b[40..44].try_into().unwrap()),
            median_abs_deviation: u32::from_le_bytes(b[44..48].try_into().unwrap()),
            unique_buyers: u32::from_le_bytes(b[48..52].try_into().unwrap()),
            launder_suspicion_pct: f32::from_le_bytes(b[52..56].try_into().unwrap()),
            unit_volume: u64::from_le_bytes(b[56..64].try_into().unwrap()),
            gil_volume: u64::from_le_bytes(b[64..72].try_into().unwrap()),
        }
    }
}

/// World-first whole-market sale stats record (**112 bytes**), sorted by
/// `(world_id, item_key)`.
///
/// Serves `bulk_sale_stats` as a single contiguous slice read per world (or
/// pre-materialized DC/Region scope ID!) with mergeable [`CompactDigest8`]
/// quantiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SaleStatsRecord {
    pub world_id: u16,
    pub confidence_band: ConfidenceCode,
    pub quality_score: u8,
    pub item_key: PackedItemKey,
    pub min_price: u32,
    pub median_price: u32,
    pub last_sold_unix: u32,
    pub sale_count: u32,
    pub price_sum: u64,
    pub units_sold: u64,
    pub gil_volume: u64,
    pub digest: CompactDigest8,
}

impl SaleStatsRecord {
    #[inline]
    pub const fn key_u64(world_id: u16, item_key: PackedItemKey) -> u64 {
        ((world_id as u64) << 32) | (item_key.0 as u64)
    }

    #[inline]
    pub fn decode_world_id(b: &[u8]) -> u16 {
        u16::from_le_bytes(b[0..2].try_into().unwrap())
    }

    #[inline]
    pub fn decode_item_key_u32(b: &[u8]) -> u32 {
        u32::from_le_bytes(b[4..8].try_into().unwrap())
    }
}

impl FixedRecord for SaleStatsRecord {
    const SIZE: usize = 112;
    const SCHEMA_TAG: [u8; 4] = *b"SSTA";

    fn encode(&self, out: &mut [u8]) {
        out[0..2].copy_from_slice(&self.world_id.to_le_bytes());
        out[2] = self.confidence_band as u8;
        out[3] = self.quality_score;
        out[4..8].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[8..12].copy_from_slice(&self.min_price.to_le_bytes());
        out[12..16].copy_from_slice(&self.median_price.to_le_bytes());
        out[16..20].copy_from_slice(&self.last_sold_unix.to_le_bytes());
        out[20..24].copy_from_slice(&self.sale_count.to_le_bytes());
        out[24..32].copy_from_slice(&self.price_sum.to_le_bytes());
        out[32..40].copy_from_slice(&self.units_sold.to_le_bytes());
        out[40..48].copy_from_slice(&self.gil_volume.to_le_bytes());
        self.digest.encode(&mut out[48..112]);
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            world_id: u16::from_le_bytes(b[0..2].try_into().unwrap()),
            confidence_band: ConfidenceCode::from_u8(b[2]),
            quality_score: b[3],
            item_key: PackedItemKey(u32::from_le_bytes(b[4..8].try_into().unwrap())),
            min_price: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            median_price: u32::from_le_bytes(b[12..16].try_into().unwrap()),
            last_sold_unix: u32::from_le_bytes(b[16..20].try_into().unwrap()),
            sale_count: u32::from_le_bytes(b[20..24].try_into().unwrap()),
            price_sum: u64::from_le_bytes(b[24..32].try_into().unwrap()),
            units_sold: u64::from_le_bytes(b[32..40].try_into().unwrap()),
            gil_volume: u64::from_le_bytes(b[40..48].try_into().unwrap()),
            digest: CompactDigest8::decode(&b[48..112]),
        }
    }
}

/// World-first compact quality score record (**8 bytes**), sorted by
/// `(world_id, item_key)`.
///
/// Serves `bulk_confidence` in <0.3 ms (vs ClickHouse's 54 ms / 32B-row full scan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QualityScoreRecord {
    pub world_id: u16,
    pub quality_score: u8,
    pub confidence_band: ConfidenceCode,
    pub item_key: PackedItemKey,
}

impl QualityScoreRecord {
    #[inline]
    pub fn decode_world_id(b: &[u8]) -> u16 {
        u16::from_le_bytes(b[0..2].try_into().unwrap())
    }
}

impl FixedRecord for QualityScoreRecord {
    const SIZE: usize = 8;
    const SCHEMA_TAG: [u8; 4] = *b"QUAL";

    fn encode(&self, out: &mut [u8]) {
        out[0..2].copy_from_slice(&self.world_id.to_le_bytes());
        out[2] = self.quality_score;
        out[3] = self.confidence_band as u8;
        out[4..8].copy_from_slice(&self.item_key.0.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            world_id: u16::from_le_bytes(b[0..2].try_into().unwrap()),
            quality_score: b[2],
            confidence_band: ConfidenceCode::from_u8(b[3]),
            item_key: PackedItemKey(u32::from_le_bytes(b[4..8].try_into().unwrap())),
        }
    }
}

/// One daily OHLCV + quartile summary bar for `(item_key, world_id, day)`
/// (**60 bytes**), grouped by item id so a single item's
/// multi-year chart across any world set is one contiguous `mmap` slice!
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DailyBarRecord {
    pub item_key: PackedItemKey,
    /// Days since Unix epoch (`sold_date / 86_400`, fits until year 2149).
    pub day: u16,
    pub world_id: u16,
    pub open: u32,
    pub high: u32,
    pub low: u32,
    pub close: u32,
    pub p25: u32,
    pub p50: u32,
    pub p75: u32,
    pub units: u32,
    pub sales: u32,
    pub gil: u64,
    /// Earliest/latest sale unix second within the day (for accurate open/close
    /// tie-breaking when merging multiple worlds into a DC/Region series).
    pub first_ts: u32,
    pub last_ts: u32,
}

impl DailyBarRecord {
    #[inline]
    pub fn decode_item_id(b: &[u8]) -> i32 {
        PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())).item_id()
    }
}

impl FixedRecord for DailyBarRecord {
    const SIZE: usize = 60;
    const SCHEMA_TAG: [u8; 4] = *b"DBAR";

    fn encode(&self, out: &mut [u8]) {
        out[0..4].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[4..6].copy_from_slice(&self.day.to_le_bytes());
        out[6..8].copy_from_slice(&self.world_id.to_le_bytes());
        out[8..12].copy_from_slice(&self.open.to_le_bytes());
        out[12..16].copy_from_slice(&self.high.to_le_bytes());
        out[16..20].copy_from_slice(&self.low.to_le_bytes());
        out[20..24].copy_from_slice(&self.close.to_le_bytes());
        out[24..28].copy_from_slice(&self.p25.to_le_bytes());
        out[28..32].copy_from_slice(&self.p50.to_le_bytes());
        out[32..36].copy_from_slice(&self.p75.to_le_bytes());
        out[36..40].copy_from_slice(&self.units.to_le_bytes());
        out[40..44].copy_from_slice(&self.sales.to_le_bytes());
        out[44..52].copy_from_slice(&self.gil.to_le_bytes());
        out[52..56].copy_from_slice(&self.first_ts.to_le_bytes());
        out[56..60].copy_from_slice(&self.last_ts.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            item_key: PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())),
            day: u16::from_le_bytes(b[4..6].try_into().unwrap()),
            world_id: u16::from_le_bytes(b[6..8].try_into().unwrap()),
            open: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            high: u32::from_le_bytes(b[12..16].try_into().unwrap()),
            low: u32::from_le_bytes(b[16..20].try_into().unwrap()),
            close: u32::from_le_bytes(b[20..24].try_into().unwrap()),
            p25: u32::from_le_bytes(b[24..28].try_into().unwrap()),
            p50: u32::from_le_bytes(b[28..32].try_into().unwrap()),
            p75: u32::from_le_bytes(b[32..36].try_into().unwrap()),
            units: u32::from_le_bytes(b[36..40].try_into().unwrap()),
            sales: u32::from_le_bytes(b[40..44].try_into().unwrap()),
            gil: u64::from_le_bytes(b[44..52].try_into().unwrap()),
            first_ts: u32::from_le_bytes(b[52..56].try_into().unwrap()),
            last_ts: u32::from_le_bytes(b[56..60].try_into().unwrap()),
        }
    }
}

/// World-first alive listing stats record (**100 bytes**), sorted by
/// `(world_id, item_key)` — refreshed directly from Postgres `active_listing`
/// (~11.6M rows) instead of replaying 353M+ `listing_events`!
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListingAliveRecord {
    pub world_id: u16,
    pub _pad: u16,
    pub item_key: PackedItemKey,
    pub alive_count: u32,
    pub distinct_retainers: u32,
    pub oldest_reviewed_at: u32,
    pub floor_alive: u32,
    pub alive_units: u64,
    pub median_age_secs: u32,
    pub age_digest: CompactDigest8,
}

impl ListingAliveRecord {
    #[inline]
    pub fn decode_world_id(b: &[u8]) -> u16 {
        u16::from_le_bytes(b[0..2].try_into().unwrap())
    }

    #[inline]
    pub fn decode_item_key_u32(b: &[u8]) -> u32 {
        u32::from_le_bytes(b[4..8].try_into().unwrap())
    }

    #[inline]
    pub fn decode_alive_count(b: &[u8]) -> u32 {
        u32::from_le_bytes(b[8..12].try_into().unwrap())
    }
}

impl FixedRecord for ListingAliveRecord {
    const SIZE: usize = 100;
    const SCHEMA_TAG: [u8; 4] = *b"ALIV";

    fn encode(&self, out: &mut [u8]) {
        out[0..2].copy_from_slice(&self.world_id.to_le_bytes());
        out[2..4].copy_from_slice(&0u16.to_le_bytes());
        out[4..8].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[8..12].copy_from_slice(&self.alive_count.to_le_bytes());
        out[12..16].copy_from_slice(&self.distinct_retainers.to_le_bytes());
        out[16..20].copy_from_slice(&self.oldest_reviewed_at.to_le_bytes());
        out[20..24].copy_from_slice(&self.floor_alive.to_le_bytes());
        out[24..32].copy_from_slice(&self.alive_units.to_le_bytes());
        out[32..36].copy_from_slice(&self.median_age_secs.to_le_bytes());
        self.age_digest.encode(&mut out[36..100]);
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            world_id: u16::from_le_bytes(b[0..2].try_into().unwrap()),
            _pad: 0,
            item_key: PackedItemKey(u32::from_le_bytes(b[4..8].try_into().unwrap())),
            alive_count: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            distinct_retainers: u32::from_le_bytes(b[12..16].try_into().unwrap()),
            oldest_reviewed_at: u32::from_le_bytes(b[16..20].try_into().unwrap()),
            floor_alive: u32::from_le_bytes(b[20..24].try_into().unwrap()),
            alive_units: u64::from_le_bytes(b[24..32].try_into().unwrap()),
            median_age_secs: u32::from_le_bytes(b[32..36].try_into().unwrap()),
            age_digest: CompactDigest8::decode(&b[36..100]),
        }
    }
}

/// Compact floor transition record (**16 bytes**), sorted by
/// `(item_key, world_id, event_time)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FloorChangeRecord {
    pub item_key: PackedItemKey,
    pub world_id: u16,
    pub reason: u8,
    pub _pad: u8,
    pub event_time: u32,
    pub price_per_unit: u32,
}

impl FloorChangeRecord {
    #[inline]
    pub const fn sort_key(&self) -> (u32, u16, u32, u32) {
        (
            self.item_key.0,
            self.world_id,
            self.event_time,
            self.price_per_unit,
        )
    }

    #[inline]
    pub fn decode_item_id(b: &[u8]) -> i32 {
        PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())).item_id()
    }
}

impl FixedRecord for FloorChangeRecord {
    const SIZE: usize = 16;
    const SCHEMA_TAG: [u8; 4] = *b"FLRC";

    fn encode(&self, out: &mut [u8]) {
        out[0..4].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[4..6].copy_from_slice(&self.world_id.to_le_bytes());
        out[6] = self.reason;
        out[7] = 0;
        out[8..12].copy_from_slice(&self.event_time.to_le_bytes());
        out[12..16].copy_from_slice(&self.price_per_unit.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            item_key: PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())),
            world_id: u16::from_le_bytes(b[4..6].try_into().unwrap()),
            reason: b[6],
            _pad: 0,
            event_time: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            price_per_unit: u32::from_le_bytes(b[12..16].try_into().unwrap()),
        }
    }
}

/// Pre-paired same-listing price-drop event (**24 bytes**), sorted by
/// `(item_key, world_id, event_time)`.
///
/// Pairing reprices once on compaction eliminates ClickHouse's 72k-run/72h
/// `UNION ALL + DISTINCT + WINDOW(PARTITION BY listing_id)` query completely!
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UndercutRecord {
    pub item_key: PackedItemKey,
    pub world_id: u16,
    pub _pad: u16,
    pub event_time: u32,
    pub retainer_id: i32,
    pub prev_price: u32,
    pub price: u32,
}

impl UndercutRecord {
    #[inline]
    pub const fn sort_key(&self) -> (u32, u16, u32, i32) {
        (
            self.item_key.0,
            self.world_id,
            self.event_time,
            self.retainer_id,
        )
    }

    #[inline]
    pub fn decode_item_id(b: &[u8]) -> i32 {
        PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())).item_id()
    }
}

impl FixedRecord for UndercutRecord {
    const SIZE: usize = 24;
    const SCHEMA_TAG: [u8; 4] = *b"UCUT";

    fn encode(&self, out: &mut [u8]) {
        out[0..4].copy_from_slice(&self.item_key.0.to_le_bytes());
        out[4..6].copy_from_slice(&self.world_id.to_le_bytes());
        out[6..8].copy_from_slice(&0u16.to_le_bytes());
        out[8..12].copy_from_slice(&self.event_time.to_le_bytes());
        out[12..16].copy_from_slice(&self.retainer_id.to_le_bytes());
        out[16..20].copy_from_slice(&self.prev_price.to_le_bytes());
        out[20..24].copy_from_slice(&self.price.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Self {
        Self {
            item_key: PackedItemKey(u32::from_le_bytes(b[0..4].try_into().unwrap())),
            world_id: u16::from_le_bytes(b[4..6].try_into().unwrap()),
            _pad: 0,
            event_time: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            retainer_id: i32::from_le_bytes(b[12..16].try_into().unwrap()),
            prev_price: u32::from_le_bytes(b[16..20].try_into().unwrap()),
            price: u32::from_le_bytes(b[20..24].try_into().unwrap()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_item_key_preserves_order_and_roundtrips() {
        let a = PackedItemKey::new(100, false);
        let b = PackedItemKey::new(100, true);
        let c = PackedItemKey::new(101, false);
        assert!(a < b && b < c);
        assert_eq!((a.item_id(), a.hq()), (100, false));
        assert_eq!((b.item_id(), b.hq()), (100, true));
    }

    #[test]
    fn all_fixed_records_roundtrip() {
        let sale = SaleRecord {
            item_key: PackedItemKey::new(39727, true),
            world_id: 73,
            quantity: 99,
            sold_date: 1_734_000_000,
            price_per_item: 2500,
            buying_character_id: 42_000,
            pg_id: -123_456,
        };
        let mut buf = [0u8; 128];
        sale.encode(&mut buf[..SaleRecord::SIZE]);
        assert_eq!(SaleRecord::decode(&buf[..SaleRecord::SIZE]), sale);

        let stats = ItemStatsRecord {
            item_key: PackedItemKey::new(5057, false),
            world_id: 40,
            quality_score: 88,
            confidence_band: ConfidenceCode::High,
            sample_size: 100,
            cleaned_sample_size: 95,
            excluded_count: 5,
            vwap: 1200,
            p10: 1000,
            p25: 1100,
            p50: 1200,
            p75: 1300,
            p90: 1450,
            median_abs_deviation: 80,
            unique_buyers: 44,
            launder_suspicion_pct: 0.05,
            unit_volume: 5000,
            gil_volume: 6_000_000,
        };
        stats.encode(&mut buf[..ItemStatsRecord::SIZE]);
        assert_eq!(
            ItemStatsRecord::decode(&buf[..ItemStatsRecord::SIZE]),
            stats
        );

        let digest = CompactDigest8::from_sorted(&(1..=1000u32).collect::<Vec<_>>());
        let med = CompactDigest8::merge_quantile([&digest], 0.5);
        assert!((med as i32 - 500).abs() <= 5, "median was {med}");

        let ss = SaleStatsRecord {
            world_id: 73,
            confidence_band: ConfidenceCode::Medium,
            quality_score: 65,
            item_key: PackedItemKey::new(44100, true),
            min_price: 500,
            median_price: 900,
            last_sold_unix: 1_734_000_123,
            sale_count: 150,
            price_sum: 135_000,
            units_sold: 400,
            gil_volume: 360_000,
            digest,
        };
        ss.encode(&mut buf[..SaleStatsRecord::SIZE]);
        assert_eq!(SaleStatsRecord::decode(&buf[..SaleStatsRecord::SIZE]), ss);

        let bar = DailyBarRecord {
            item_key: PackedItemKey::new(44100, false),
            day: 20_500,
            world_id: 73,
            open: 100,
            high: 150,
            low: 90,
            close: 120,
            p25: 105,
            p50: 115,
            p75: 130,
            units: 500,
            sales: 40,
            gil: 58_000,
            first_ts: 1_734_000_001,
            last_ts: 1_734_086_000,
        };
        bar.encode(&mut buf[..DailyBarRecord::SIZE]);
        assert_eq!(DailyBarRecord::decode(&buf[..DailyBarRecord::SIZE]), bar);
    }

    #[test]
    fn compact_digest_merges_skewed_worlds_accurately() {
        // World A: 900 sales around 100..200; World B: 100 sales around 1000..1100.
        // True combined median (500th of 1000) is ~155.
        let a: Vec<u32> = (0..900).map(|i| 100 + (i % 100)).collect();
        let mut a_sorted = a;
        a_sorted.sort_unstable();
        let b: Vec<u32> = (0..100).map(|i| 1000 + i).collect();
        let da = CompactDigest8::from_sorted(&a_sorted);
        let db = CompactDigest8::from_sorted(&b);
        let est = CompactDigest8::merge_quantile([&da, &db], 0.5);
        assert!(
            (est as i32 - 155).abs() <= 10,
            "expected merged median ~155, got {est}"
        );
    }
}
