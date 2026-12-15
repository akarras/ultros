//! Cached 30-day median baselines for below-median alerts.
//!
//! The listing path must never wait on analytics, so baselines are fetched
//! ahead of time: every `(item, scope)` some alert references is refreshed on
//! an hourly schedule (the 30-day rollup itself only changes every 6 hours),
//! and a newly referenced key is fetched as soon as its rule appears. Reads
//! are synchronous.
//!
//! A failed fetch keeps the previous values; an entry older than
//! [`MAX_BASELINE_AGE_SECS`] reads as missing, and a missing baseline never
//! fires. So a ClickHouse outage degrades to "alerts use a slightly old
//! median" for a day, then to "below-median alerts pause" — never to alerts
//! fired against no baseline at all.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tracing::warn;
use ultros_api_types::{
    alert::QualityBaselines,
    world_helper::{AnySelector, WorldHelper},
};
use ultros_clickhouse::backend::MarketReads;

/// Cache key: the item and the alert's world scope.
pub type BaselineKey = (i32, AnySelector);

/// How long a baseline stays usable after its last successful fetch.
pub const MAX_BASELINE_AGE_SECS: i64 = 24 * 60 * 60;

/// How often every referenced baseline is refetched.
pub const BASELINE_REFRESH_SECS: u64 = 60 * 60;

/// Keys per fetch call. A region scope expands to ~30 worlds × 2 qualities,
/// so 20 keys keep the generated tuple list well inside ClickHouse's default
/// `max_query_size`, and one failed chunk only costs its own keys.
const KEYS_PER_FETCH: usize = 20;

/// The rollup window the baseline is read from, in days.
const BASELINE_WINDOW_DAYS: u16 = 30;

/// Where baselines come from. The market reader is injected. Tests
/// inject a fake.
#[async_trait]
pub trait BaselineSource: Send + Sync {
    /// Fetch baselines for `keys`. A key absent from a successful result has
    /// no rollup data (no sales in the window) — distinct from an `Err`,
    /// which means the whole call failed and nothing is known.
    async fn fetch(
        &self,
        keys: &[BaselineKey],
    ) -> anyhow::Result<HashMap<BaselineKey, QualityBaselines>>;
}

/// Reads `item_stats_window` exactly like `/api/v1/item_stats` does, so an
/// alert's median is the number the item page's confidence badge shows.
pub struct AnalyticsBaselineSource {
    analytics: Arc<dyn MarketReads>,
    worlds: Arc<WorldHelper>,
}

impl AnalyticsBaselineSource {
    pub fn new(analytics: Arc<dyn MarketReads>, worlds: Arc<WorldHelper>) -> Self {
        Self { analytics, worlds }
    }

    fn world_ids(&self, selector: AnySelector) -> Vec<i32> {
        self.worlds
            .lookup_selector(selector)
            .map(|scope| scope.all_worlds().map(|w| w.id).collect())
            .unwrap_or_default()
    }
}

#[async_trait]
impl BaselineSource for AnalyticsBaselineSource {
    async fn fetch(
        &self,
        keys: &[BaselineKey],
    ) -> anyhow::Result<HashMap<BaselineKey, QualityBaselines>> {
        let scopes: Vec<(BaselineKey, Vec<i32>)> = keys
            .iter()
            .map(|key| (*key, self.world_ids(key.1)))
            .collect();
        let tuples: Vec<(i32, u8, i32)> = scopes
            .iter()
            .flat_map(|((item_id, _), worlds)| {
                worlds
                    .iter()
                    .flat_map(move |w| [(*item_id, 0u8, *w), (*item_id, 1u8, *w)])
            })
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let scans = self
            .analytics
            .deep_scan_batch(BASELINE_WINDOW_DAYS, &tuples)
            .await?;
        let mut out = HashMap::new();
        for (key, worlds) in scopes {
            let in_scope: Vec<_> = scans
                .iter()
                .filter(|s| s.item_id == key.0 && worlds.contains(&s.world_id))
                .cloned()
                .collect();
            if in_scope.is_empty() {
                continue;
            }
            let variants = ultros_clickhouse::queries::aggregate_item_stats_variants(&in_scope);
            out.insert(key, QualityBaselines::from_variants(variants));
        }
        Ok(out)
    }
}

#[derive(Clone, Debug)]
struct Entry {
    baselines: QualityBaselines,
    candidate: Option<QualityBaselines>,
    refresh: Arc<()>,
    fetched_at: DateTime<Utc>,
}

struct Comparison {
    source: Arc<dyn BaselineSource>,
    limit: tokio::sync::Semaphore,
    sample: std::sync::atomic::AtomicUsize,
    rate: usize,
}

/// See the module docs.
pub struct MedianCache {
    comparison: Option<Comparison>,
    source: Arc<dyn BaselineSource>,
    entries: RwLock<HashMap<BaselineKey, Entry>>,
}

impl MedianCache {
    pub fn new(source: Arc<dyn BaselineSource>) -> Self {
        Self {
            source,
            comparison: None,
            entries: RwLock::new(HashMap::new()),
        }
    }

    pub(crate) fn enable_comparison(&mut self, source: Arc<dyn BaselineSource>, rate: u16) {
        self.comparison = (rate > 0).then(|| Comparison {
            source,
            limit: tokio::sync::Semaphore::new(1),
            sample: std::sync::atomic::AtomicUsize::new(0),
            rate: usize::from(rate.min(1000)),
        });
    }

    /// The cached baselines for `key`, or `None` when never fetched or older
    /// than [`MAX_BASELINE_AGE_SECS`] at `now`.
    pub fn get(&self, key: &BaselineKey, now: DateTime<Utc>) -> Option<QualityBaselines> {
        let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
        let entry = entries.get(key)?;
        (now.signed_duration_since(entry.fetched_at).num_seconds() <= MAX_BASELINE_AGE_SECS)
            .then(|| entry.baselines.clone())
    }

    pub(crate) fn pair(
        &self,
        key: &BaselineKey,
        now: DateTime<Utc>,
    ) -> Option<(QualityBaselines, Option<QualityBaselines>)> {
        let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
        let entry = entries.get(key)?;
        if now.signed_duration_since(entry.fetched_at).num_seconds() > MAX_BASELINE_AGE_SECS {
            return None;
        }
        let candidate = self.comparison.as_ref().and_then(|c| {
            let cursor = c
                .sample
                .fetch_add(c.rate, std::sync::atomic::Ordering::Relaxed);
            (cursor % 1000 + c.rate >= 1000)
                .then(|| entry.candidate.clone())
                .flatten()
        });
        Some((entry.baselines.clone(), candidate))
    }

    /// Refetch every key in `keys` and evict keys no longer referenced.
    pub async fn refresh_all(&self, keys: &HashSet<BaselineKey>, now: DateTime<Utc>) {
        {
            let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
            entries.retain(|k, _| keys.contains(k));
        }
        let keys: Vec<BaselineKey> = keys.iter().copied().collect();
        self.fetch_into(&keys, now).await;
    }

    /// Fetch only the keys in `keys` that have never been fetched — used when
    /// rules change, so a new alert has a baseline within seconds instead of
    /// waiting for the next hourly refresh.
    pub async fn fill_missing(&self, keys: &HashSet<BaselineKey>, now: DateTime<Utc>) {
        let missing: Vec<BaselineKey> = {
            let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
            keys.iter()
                .filter(|k| !entries.contains_key(k))
                .copied()
                .collect()
        };
        self.fetch_into(&missing, now).await;
    }

    async fn fetch_into(&self, keys: &[BaselineKey], now: DateTime<Utc>) {
        // Wall clocks can coincide across fill_missing and the scheduled refresh.
        // A late shadow reply must never attach to a different primary generation.
        let refresh = Arc::new(());
        let mut compared = Vec::new();
        for chunk in keys.chunks(KEYS_PER_FETCH) {
            match self.source.fetch(chunk).await {
                Ok(mut fetched) => {
                    let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
                    for key in chunk {
                        // A key the source had no rows for is still a
                        // successful answer ("no sales"): record it empty so
                        // `fill_missing` doesn't re-ask on every rule change.
                        let baselines = fetched.remove(key).unwrap_or_default();
                        if entries.get(key).is_some_and(|old| old.fetched_at > now) {
                            continue;
                        }
                        if self.comparison.is_some() {
                            compared.push(*key);
                        }
                        entries.insert(
                            *key,
                            Entry {
                                baselines,
                                candidate: None,
                                refresh: refresh.clone(),
                                fetched_at: now,
                            },
                        );
                    }
                }
                Err(e) => {
                    warn!(
                        keys = chunk.len(),
                        "below-median baseline fetch failed; keeping previous values: {e:#}"
                    );
                }
            }
        }
        // Called by detached refresh tasks, never by the listing listener.
        // Publish primary entries first. Only pair rows from that same refresh.
        let Some(c) = self.comparison.as_ref() else {
            return;
        };
        let Ok(_permit) = c.limit.try_acquire() else {
            metrics::counter!("ultros_analytics_shadow_alerts_total","status"=>"busy").increment(1);
            return;
        };
        for chunk in compared.chunks(KEYS_PER_FETCH) {
            let Ok(mut candidate) = c.source.fetch(chunk).await else {
                metrics::counter!("ultros_analytics_shadow_alerts_total","status"=>"native_error")
                    .increment(1);
                continue;
            };
            let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
            for key in chunk {
                if let Some(entry) = entries.get_mut(key)
                    && Arc::ptr_eq(&entry.refresh, &refresh)
                {
                    entry.candidate = Some(candidate.remove(key).unwrap_or_default());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use ultros_api_types::{item_stats::ItemStatsVariant, trends::ConfidenceBand};

    /// Answers from a fixed table, or fails every call while `failing`.
    #[derive(Default)]
    struct FakeSource {
        answers: HashMap<BaselineKey, QualityBaselines>,
        failing: Mutex<bool>,
        calls: Mutex<Vec<Vec<BaselineKey>>>,
    }

    #[async_trait]
    impl BaselineSource for FakeSource {
        async fn fetch(
            &self,
            keys: &[BaselineKey],
        ) -> anyhow::Result<HashMap<BaselineKey, QualityBaselines>> {
            self.calls.lock().unwrap().push(keys.to_vec());
            if *self.failing.lock().unwrap() {
                anyhow::bail!("clickhouse down");
            }
            Ok(keys
                .iter()
                .filter_map(|k| self.answers.get(k).map(|b| (*k, b.clone())))
                .collect())
        }
    }

    fn nq(p50: u32) -> QualityBaselines {
        QualityBaselines {
            nq: Some(ItemStatsVariant {
                hq: false,
                sample_size_30d: 40,
                cleaned_sample_size_30d: 40,
                vwap_30d: p50,
                p50_30d: p50,
                confidence_band: ConfidenceBand::High,
                launder_suspicion: 0.0,
            }),
            hq: None,
        }
    }

    const A: BaselineKey = (1, AnySelector::World(100));
    const B: BaselineKey = (2, AnySelector::Datacenter(10));

    fn source_with(answers: &[(BaselineKey, QualityBaselines)]) -> Arc<FakeSource> {
        Arc::new(FakeSource {
            answers: answers.iter().cloned().collect(),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn shadow_generations_never_replace_primary_or_cross_failed_fetches() {
        let primary = source_with(&[(A, nq(200))]);
        let candidate = source_with(&[(A, nq(120)), (B, nq(70))]);
        let mut cache = MedianCache::new(primary.clone());
        cache.enable_comparison(candidate.clone(), 1000);
        let keys = [A, B].into_iter().collect();
        let now = Utc::now();
        cache.refresh_all(&keys, now).await;
        let (served, shadow) = cache.pair(&A, now).unwrap();
        assert_eq!(served.nq.unwrap().p50_30d, 200);
        assert_eq!(shadow.unwrap().nq.unwrap().p50_30d, 120);
        let (served, shadow) = cache.pair(&B, now).unwrap();
        assert!(served.nq.is_none());
        assert_eq!(shadow.unwrap().nq.unwrap().p50_30d, 70);
        *candidate.failing.lock().unwrap() = true;
        cache.refresh_all(&keys, now).await;
        assert!(cache.pair(&A, now).unwrap().1.is_none());
        *primary.failing.lock().unwrap() = true;
        *candidate.failing.lock().unwrap() = false;
        cache.refresh_all(&keys, now).await;
        assert!(cache.pair(&A, now).unwrap().1.is_none());
        assert_eq!(candidate.calls.lock().unwrap().len(), 2);
        assert_eq!(cache.get(&A, now).unwrap().nq.unwrap().p50_30d, 200);
        assert!(
            cache
                .pair(
                    &A,
                    now + chrono::Duration::seconds(MAX_BASELINE_AGE_SECS + 1)
                )
                .is_none()
        );
    }

    #[tokio::test]
    async fn only_alert_decisions_consume_the_sample_budget() {
        let candidate = source_with(&[(A, nq(120))]);
        let mut cache = MedianCache::new(source_with(&[(A, nq(200))]));
        let now = Utc::now();
        cache.enable_comparison(candidate.clone(), 0);
        cache.refresh_all(&[A].into_iter().collect(), now).await;
        assert!(candidate.calls.lock().unwrap().is_empty());
        cache.enable_comparison(candidate, 500);
        cache.refresh_all(&[A].into_iter().collect(), now).await;
        assert!(cache.get(&A, now).is_some());
        assert!(cache.pair(&A, now).unwrap().1.is_none());
        assert!(cache.pair(&A, now).unwrap().1.is_some());
    }

    #[tokio::test]
    async fn refresh_stores_answers_and_marks_empty_keys_fetched() {
        let source = source_with(&[(A, nq(100))]);
        let cache = MedianCache::new(source.clone());
        let now = Utc::now();
        cache.refresh_all(&[A, B].into_iter().collect(), now).await;
        assert_eq!(cache.get(&A, now), Some(nq(100)));
        // B had no rows: known-empty, not missing.
        assert_eq!(cache.get(&B, now), Some(QualityBaselines::default()));
        // …so fill_missing doesn't ask for it again.
        let before = source.calls.lock().unwrap().len();
        cache.fill_missing(&[A, B].into_iter().collect(), now).await;
        assert_eq!(source.calls.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn failed_refresh_keeps_last_good_value_until_it_expires() {
        let source = source_with(&[(A, nq(100))]);
        let cache = MedianCache::new(source.clone());
        let t0 = Utc::now();
        cache.refresh_all(&[A].into_iter().collect(), t0).await;
        *source.failing.lock().unwrap() = true;
        let t1 = t0 + chrono::Duration::hours(2);
        cache.refresh_all(&[A].into_iter().collect(), t1).await;
        assert_eq!(cache.get(&A, t1), Some(nq(100)));
        let expired = t0 + chrono::Duration::seconds(MAX_BASELINE_AGE_SECS + 1);
        assert_eq!(cache.get(&A, expired), None);
    }

    #[tokio::test]
    async fn refresh_evicts_unreferenced_keys() {
        let source = source_with(&[(A, nq(100)), (B, nq(5))]);
        let cache = MedianCache::new(source);
        let now = Utc::now();
        cache.refresh_all(&[A, B].into_iter().collect(), now).await;
        cache.refresh_all(&[A].into_iter().collect(), now).await;
        assert_eq!(cache.get(&B, now), None);
        assert!(cache.get(&A, now).is_some());
    }

    #[tokio::test]
    async fn fill_missing_fetches_only_new_keys() {
        let source = source_with(&[(A, nq(100)), (B, nq(5))]);
        let cache = MedianCache::new(source.clone());
        let now = Utc::now();
        cache.fill_missing(&[A].into_iter().collect(), now).await;
        cache.fill_missing(&[A, B].into_iter().collect(), now).await;
        let calls = source.calls.lock().unwrap();
        assert_eq!(calls.as_slice(), &[vec![A], vec![B]]);
    }
}
