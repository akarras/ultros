//! Bounded, read-only comparisons. Hold the permit through native work and
//! comparison, including blocking I/O. There is no backlog and no request
//! waits for a candidate. Metrics contain only static family/outcome names.
use super::*;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_ROWS: usize = 100_000;

#[derive(Clone)]
pub(super) struct Sampler {
    rate: u16,
    slots: Arc<Semaphore>,
}

impl Sampler {
    pub fn rate(&self) -> u16 {
        self.rate
    }

    pub fn new(rate: u16) -> Self {
        Self {
            rate,
            slots: Arc::new(Semaphore::new(1)),
        }
    }

    pub fn sample<T: Parity>(
        &self,
        query: &'static str,
        primary: &Result<T, ClickHouseError>,
    ) -> Option<Sample<T>> {
        if self.rate == 0
            || (self.rate < 1000
                && getrandom::u64().map_or(true, |r| r % 1000 >= u64::from(self.rate)))
        {
            return None;
        }
        let Ok(value) = primary else {
            report(query, "primary_error");
            return None;
        };
        let Ok(slot) = self.slots.clone().try_acquire_owned() else {
            report(query, "busy");
            return None;
        };
        if value.weight() > MAX_ROWS {
            report(query, "oversize");
            return None;
        }
        Some(Sample {
            query,
            primary: value.clone(),
            _slot: slot,
        })
    }
}

pub(super) struct Sample<T> {
    query: &'static str,
    primary: T,
    _slot: OwnedSemaphorePermit,
}

fn report(query: &'static str, status: &'static str) {
    metrics::counter!("ultros_analytics_shadow_diff_total","query"=>query,"status"=>status)
        .increment(1);
}

impl<T: Parity> Sample<T> {
    pub fn blocking(self, f: impl FnOnce() -> Result<T, ClickHouseError> + Send + 'static) {
        tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            self.finish(f(), start.elapsed());
        });
    }

    pub fn run(
        self,
        f: impl std::future::Future<Output = Result<T, ClickHouseError>> + Send + 'static,
    ) {
        tokio::spawn(async move {
            let start = Instant::now();
            let result = f.await;
            let elapsed = start.elapsed();
            tokio::task::spawn_blocking(move || self.finish(result, elapsed));
        });
    }

    fn finish(self, candidate: Result<T, ClickHouseError>, elapsed: Duration) {
        let query = self.query;
        record_shadow_latency("native", query, elapsed);
        let Ok(other) = candidate else {
            report(query, "native_error");
            return;
        };
        if other.weight() > MAX_ROWS {
            report(query, "oversize");
            return;
        }
        let diff = self.primary.compare(other);
        if diff == Diff::default() {
            report(query, "match");
        }
        for (flag, name) in [
            (diff.count, "count_mismatch"),
            (diff.key, "key_mismatch"),
            (diff.value, "value_mismatch"),
            (diff.confidence, "confidence_mismatch"),
            (diff.rank, "rank_mismatch"),
            (diff.cutoff, "cutoff_mismatch"),
            (diff.approximate, "within_quantile_tolerance"),
            (diff.quantile, "quantile_mismatch"),
        ] {
            if flag {
                report(query, name);
            }
        }
        metrics::histogram!("ultros_analytics_shadow_max_quantile_error","query"=>query)
            .record(diff.max_error as f64);
    }
}

#[cfg_attr(all(test, feature = "native-rehearsal"), derive(serde::Serialize))]
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Diff {
    count: bool,
    key: bool,
    value: bool,
    confidence: bool,
    rank: bool,
    cutoff: bool,
    approximate: bool,
    quantile: bool,
    max_error: u64,
}

impl Diff {
    /// Only estimated quantiles may differ. One unit or 1% of the primary,
    /// whichever is larger. Never match a missing/zero value to a positive one.
    fn estimate(&mut self, a: impl Into<i64>, b: impl Into<i64>) {
        let (a, b) = (a.into(), b.into());
        if a == b {
            return;
        }
        let error = a.abs_diff(b);
        self.max_error = self.max_error.max(error);
        if a > 0 && b > 0 && error <= (a as u64 / 100).max(1) {
            self.approximate = true;
        } else {
            self.quantile = true;
        }
    }
}

pub(super) trait Parity: Clone + Send + 'static {
    fn weight(&self) -> usize;
    fn compare(self, other: Self) -> Diff;
}

trait Row: Clone + Send + PartialEq + 'static {
    type Key: Ord;
    const RANKED: bool = false;
    fn key(&self) -> Self::Key;
    fn weight(&self) -> usize {
        1
    }
    fn estimates(&mut self, _other: &Self, _diff: &mut Diff) {}
}

impl<T: Row> Parity for Vec<T> {
    fn weight(&self) -> usize {
        self.iter().map(Row::weight).sum()
    }
    fn compare(mut self, mut other: Self) -> Diff {
        let mut diff = Diff {
            count: self.len() != other.len(),
            rank: T::RANKED && self.iter().map(Row::key).ne(other.iter().map(Row::key)),
            ..Default::default()
        };
        self.sort_unstable_by_key(Row::key);
        other.sort_unstable_by_key(Row::key);
        // Merge in key order so a missing row cannot shift later comparisons.
        let mut a = self.iter_mut().peekable();
        let mut b = other.iter().peekable();
        while let (Some(left), Some(right)) = (a.peek(), b.peek()) {
            match left.key().cmp(&right.key()) {
                std::cmp::Ordering::Less => {
                    diff.key = true;
                    a.next();
                }
                std::cmp::Ordering::Greater => {
                    diff.key = true;
                    b.next();
                }
                std::cmp::Ordering::Equal => {
                    let (left, right) = (a.next().unwrap(), b.next().unwrap());
                    left.estimates(right, &mut diff);
                    diff.value |= left != right;
                }
            }
        }
        diff.key |= a.next().is_some() || b.next().is_some();
        diff
    }
}

macro_rules! estimates {
    ($left:ident,$right:ident,$diff:ident,$($field:ident),+) => {$(
        $diff.estimate($left.$field,$right.$field);
        $left.$field=$right.$field;
    )+};
}

// quantileExact and median absolute deviation use the same rank on both
// engines. Reserve the numeric tolerance exclusively for t-digest aggregates.
macro_rules! exact_quantiles {
    ($left:ident,$right:ident,$diff:ident,$($field:ident),+) => {$(
        if $left.$field != $right.$field {
            $diff.quantile = true;
            $diff.max_error = $diff.max_error.max(u64::from($left.$field.abs_diff($right.$field)));
        }
    )+};
}

impl Row for DeepScan {
    type Key = (i32, u8, i32, u16);
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq, self.world_id, self.window_days)
    }
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        d.confidence |= self.confidence_band_raw != b.confidence_band_raw
            || self.quality_score != b.quality_score;
        exact_quantiles!(self, b, d, p10, p25, p50, p75, p90, median_abs_deviation);
    }
}
impl Row for BulkSaleStatsRow {
    type Key = (i32, u8);
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq)
    }
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        estimates!(self, b, d, median_price);
    }
}
impl Row for FlipQuality {
    type Key = (i32, u8);
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq)
    }
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        d.confidence |= self.confidence_band_raw != b.confidence_band_raw;
    }
}
impl Row for BulkConfidenceRow {
    type Key = (i32, u8);
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq)
    }
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        d.confidence |= self.confidence_band_raw != b.confidence_band_raw;
    }
}
impl Row for BulkListingAliveRow {
    type Key = (i32, u8);
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq)
    }
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        estimates!(self, b, d, median_age_secs);
    }
}
impl Row for PriceSeriesRow {
    type Key = (i32, DateTime<Utc>);
    fn key(&self) -> Self::Key {
        (self.series_id, self.bucket)
    }
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        exact_quantiles!(self, b, d, p25, p50, p75);
    }
}
impl Row for RawSaleRow {
    // The endpoint omits sale IDs. Compare the complete multiset, including
    // multiple identical sales by different buyers at the same second.
    type Key = (DateTime<Utc>, i32, u8, u32, u16);
    fn key(&self) -> Self::Key {
        (
            self.sold_date,
            self.world_id,
            self.hq,
            self.price_per_item,
            self.quantity,
        )
    }
}
impl Row for PriceDensityRow {
    type Key = (DateTime<Utc>, u16);
    fn key(&self) -> Self::Key {
        (self.bucket, self.price_bin)
    }
}
impl Row for MoverRow {
    type Key = (i32, u8, i32);
    const RANKED: bool = true;
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq, self.world_id)
    }
    // ClickHouse multiplies the average price of each hour, in whole gil, with
    // the units sold. The store adds up what was paid.
    fn estimates(&mut self, b: &Self, d: &mut Diff) {
        d.estimate(self.gil_volume_24h as i64, b.gil_volume_24h as i64);
        self.gil_volume_24h = b.gil_volume_24h;
    }
}
impl Row for SparklineRow {
    type Key = (i32, u8, i32);
    fn key(&self) -> Self::Key {
        (self.item_id, self.hq, self.world_id)
    }
    fn weight(&self) -> usize {
        1 + self.points.len()
    }
}
impl Row for CategoryHeatRow {
    type Key = u8;
    fn key(&self) -> Self::Key {
        self.category_id
    }
}

impl Parity for Option<(u32, f64, Vec<PriceDensityRow>)> {
    fn weight(&self) -> usize {
        self.as_ref().map_or(0, |(_, _, v)| v.len())
    }
    fn compare(self, other: Self) -> Diff {
        match (self, other) {
            (None, None) => Diff::default(),
            (Some((lo, w, a)), Some((other_lo, other_w, b))) => {
                let mut d = a.compare(b);
                d.value |= lo != other_lo || w != other_w;
                d
            }
            _ => Diff {
                key: true,
                ..Default::default()
            },
        }
    }
}

impl Parity
    for (
        i64,
        BTreeMap<(i32, bool), ListingWindowStats>,
        HashMap<(i32, bool), Option<u64>>,
    )
{
    fn weight(&self) -> usize {
        self.1.len() + self.2.len()
    }
    fn compare(self, other: Self) -> Diff {
        if self.0 != other.0 {
            return Diff {
                cutoff: true,
                ..Default::default()
            };
        }
        Diff {
            count: self.1.len() != other.1.len() || self.2.len() != other.2.len(),
            key: self.1.keys().ne(other.1.keys())
                || self.2.len() != other.2.len()
                || self.2.keys().any(|k| !other.2.contains_key(k)),
            value: self.1 != other.1 || self.2 != other.2,
            ..Default::default()
        }
    }
}
impl Parity for FloorHistoryBatch {
    fn weight(&self) -> usize {
        self.series
            .iter()
            .map(|s| 1 + s.history.points.len() + s.unknown_timestamps.len())
            .sum()
    }
    fn compare(mut self, mut other: Self) -> Diff {
        self.series.sort_unstable_by_key(|r| (r.item_id, r.hq));
        other.series.sort_unstable_by_key(|r| (r.item_id, r.hq));
        Diff {
            value: self != other,
            count: self.series.len() != other.series.len(),
            key: self
                .series
                .iter()
                .map(|r| (r.item_id, r.hq))
                .ne(other.series.iter().map(|r| (r.item_id, r.hq))),
            ..Default::default()
        }
    }
}

macro_rules! exact {
    ($ty:ty, $input:ident, $weight:expr) => {
        impl Parity for $ty {
            fn weight(&self) -> usize {
                let $input = self;
                $weight
            }
            fn compare(self, other: Self) -> Diff {
                Diff {
                    value: self != other,
                    count: self.weight() != other.weight(),
                    ..Default::default()
                }
            }
        }
    };
}
exact!(ActiveListingCount, _value, 1);
exact!(MarketPulse, _value, 1);
exact!(FloorHistory, v, v.points.len());
exact!(FloorAnchors, v, v.len());
exact!(UndercutPressure, v, v.buckets.len() + v.wars.len());

#[cfg(test)]
mod tests {
    use super::*;

    fn candle(id: i32) -> PriceSeriesRow {
        PriceSeriesRow {
            series_id: id,
            bucket: DateTime::from_timestamp(1000, 0).unwrap(),
            open: 80,
            close: 120,
            low: 70,
            high: 130,
            units: 10,
            gil: 1000,
            sales: 4,
            p25: 95,
            p50: 100,
            p75: 110,
        }
    }

    #[test]
    fn stable_keys_exact_ohlc_and_exact_quantiles() {
        let primary = vec![candle(1), candle(2)];
        let mut other = vec![candle(2), candle(1)];
        assert_eq!(primary.clone().compare(other.clone()), Diff::default());
        other[1].p50 += 1;
        let d = primary.clone().compare(other.clone());
        assert!(!d.approximate && d.quantile && d.value);
        other[1].p50 += 1;
        other[0].high += 1;
        let d = primary.clone().compare(other.clone());
        assert!(d.value && d.quantile && d.max_error == 2);
        other[1].series_id = 3;
        assert!(primary.compare(other).key);
        assert!(Some((0, 1.0, vec![])).compare(None).key);
        let mut d = Diff::default();
        d.estimate(1000, 1010);
        assert!(d.approximate && !d.quantile);
        d.estimate(0, 1);
        assert!(d.quantile);
    }

    #[test]
    fn movers_may_differ_in_rounded_gil_only() {
        let row = MoverRow {
            item_id: 1,
            hq: 0,
            world_id: 40,
            price_now: 1500,
            pct_change_24h: 50.0,
            volume_24h: 60,
            gil_volume_24h: 75_000,
        };
        let rounded = MoverRow {
            gil_volume_24h: 74_998,
            ..row.clone()
        };
        let d = vec![rounded].compare(vec![row.clone()]);
        assert!(d.approximate && !d.quantile && !d.value);
        let wrong = MoverRow {
            volume_24h: 61,
            ..row.clone()
        };
        assert!(vec![wrong].compare(vec![row]).value);
    }

    #[test]
    fn sample_budget_is_shared_and_nonblocking() {
        let sampler = Sampler::new(1000);
        let rows = Ok(vec![candle(1)]);
        assert!(Sampler::new(0).sample("test", &rows).is_none());
        let guard = sampler.sample("test", &rows).unwrap();
        assert!(sampler.clone().sample("test", &rows).is_none());
        drop(guard);
        assert!(sampler.sample("test", &rows).is_some());
    }
}
