//! Small in-process TTL cache for `/api/v1/price_series` responses.
//!
//! Values are shared serialized JSON bytes: the endpoint's cost is the
//! ClickHouse scan plus serialization, and caching the string skips both.
//!
//! Deliberately not an LRU. Eviction on overflow clears expired entries first
//! and then drops arbitrary ones — for a cache whose job is absorbing bursts
//! of identical requests, exact recency ordering is not worth the bookkeeping.

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    pub buckets_only: bool,
    pub against: Option<String>,
    pub item_id: i32,
    pub scope: String,
    pub from: i64,
    pub to: i64,
    pub default_from: bool,
    pub default_to: bool,
    pub bucket: i64,
    pub group: &'static str,
    pub hq: &'static str,
    /// Price-bin count — 0 for `price_series` entries, non-zero for
    /// `price_density`, so the two endpoints can share one cache without
    /// key collisions.
    pub bins: u16,
}

pub(crate) type PriceSeriesCache = super::json_cache::JsonCache<CacheKey>;

/// One market worker now serves chart requests from every web replica.
/// Buffer bursts without running more than four concurrent chart queries.
pub(crate) fn chart_cache() -> PriceSeriesCache {
    PriceSeriesCache::with_load_queue(512, 4, 32, "price_charts")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn key(item: i32) -> CacheKey {
        CacheKey {
            buckets_only: false,
            against: None,
            item_id: item,
            scope: "Gilgamesh".to_string(),
            from: 0,
            to: 100,
            default_from: false,
            default_to: false,
            bucket: 3600,
            group: "world",
            hq: "any",
            bins: 0,
        }
    }

    #[tokio::test]
    async fn fifth_chart_waits_and_duplicates_share_the_queued_load() {
        use std::sync::Arc;
        use tokio::sync::Semaphore;

        let cache = chart_cache();
        let ttl = Duration::from_secs(30);
        let gate = Arc::new(Semaphore::new(0));
        let (started, mut running) = tokio::sync::mpsc::unbounded_channel();
        let mut requests = Vec::new();
        for id in 1..=4 {
            let cache = cache.clone();
            let gate = gate.clone();
            let started = started.clone();
            requests.push(tokio::spawn(async move {
                cache
                    .get_or_load(key(id), ttl, move || async move {
                        started.send(id).unwrap();
                        gate.acquire().await.unwrap().forget();
                        Ok(id.to_string())
                    })
                    .await
            }));
        }
        for _ in 0..4 {
            running.recv().await.unwrap();
        }
        let mut fifth = Box::pin(cache.get_or_load(key(5), ttl, move || async move {
            started.send(5).unwrap();
            Ok("5".into())
        }));
        assert!(futures::poll!(&mut fifth).is_pending());
        let mut duplicate =
            Box::pin(cache.get_or_load(key(5), ttl, || async { panic!("duplicate load") }));
        assert!(futures::poll!(&mut duplicate).is_pending());
        tokio::task::yield_now().await;
        assert!(running.try_recv().is_err(), "fifth loader started early");
        gate.add_permits(1);
        assert_eq!(running.recv().await, Some(5));
        assert_eq!(fifth.await.unwrap(), "5");
        assert_eq!(duplicate.await.unwrap(), "5");
        gate.add_permits(3);
        for request in requests {
            request.await.unwrap().unwrap();
        }
    }

    #[test]
    fn returns_a_stored_value_within_ttl() {
        let cache = PriceSeriesCache::new(4);
        cache.insert(key(1), "a".to_string(), Duration::from_secs(60));
        assert_eq!(
            cache.get(&key(1)),
            Some(axum::body::Bytes::from_static(b"a"))
        );
        assert_eq!(cache.get(&key(2)), None);
    }

    #[test]
    fn expired_entries_are_not_returned() {
        let cache = PriceSeriesCache::new(4);
        cache.insert(key(1), "a".to_string(), Duration::from_secs(0));
        assert_eq!(cache.get(&key(1)), None);
    }

    #[test]
    fn insert_past_capacity_evicts_rather_than_growing_forever() {
        let cache = PriceSeriesCache::new(2);
        for i in 0..5 {
            cache.insert(key(i), i.to_string(), Duration::from_secs(60));
        }
        assert!(cache.len() <= 2, "capacity must bound the map");
    }
    #[test]
    fn floor_batches_isolate_quality_cadence_range_scope_and_chart_entries() {
        let cache = PriceSeriesCache::new(16);
        let base = CacheKey {
            group: "floor_window",
            hq: "nq",
            ..key(1)
        };
        let mut variants = vec![base.clone()];
        for index in 0..10 {
            let mut next = base.clone();
            match index {
                0 => next.group = "floor",
                1 => next.hq = "hq",
                2 => next.bucket = 86400,
                3 => next.from = 1,
                4 => next.to = 101,
                5 => next.scope = "Aether".into(),
                6 => next.default_from = true,
                7 => next.default_to = true,
                8 => next.buckets_only = true,
                _ => next.against = Some("Faerie".to_owned()),
            }
            variants.push(next);
        }
        for (i, key) in variants.iter().enumerate() {
            cache.insert(key.clone(), i.to_string(), Duration::from_secs(60));
        }
        for (i, key) in variants.iter().enumerate() {
            assert_eq!(cache.get(key), Some(axum::body::Bytes::from(i.to_string())));
        }
    }
}
