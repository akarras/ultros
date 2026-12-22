//! Finished work kept in memory between requests. Ranking a whole market
//! takes far longer than reading it, and most visitors ask for the same few
//! views. A shelf runs each calculation once, hands the result to everyone
//! waiting, and refreshes an ageing one after it has already been served.
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::{
    collections::HashMap,
    future::Future,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(20);
/// After a failed refresh keep serving the old value for a moment instead of
/// repeating an expensive scan on every request.
const RETRY: Duration = Duration::from_secs(10);

type Pending<V> = Shared<BoxFuture<'static, Option<Arc<V>>>>;

struct Entry<V> {
    value: Arc<V>,
    cost: usize,
    stored: Instant,
    used: Instant,
    refresh_after: Instant,
}

struct State<V> {
    entries: HashMap<String, Entry<V>>,
    pending: HashMap<String, Pending<V>>,
}

pub(super) struct Shelf<V> {
    fresh: Duration,
    stale: Duration,
    /// Approximate bytes. The least recently used entries leave first.
    budget: usize,
    state: Mutex<State<V>>,
}

impl<V: Send + Sync + 'static> Shelf<V> {
    pub fn new(fresh: Duration, stale: Duration, budget: usize) -> Self {
        Self {
            fresh,
            stale: stale.max(fresh),
            budget,
            state: Mutex::new(State {
                entries: HashMap::new(),
                pending: HashMap::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<V>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `load` returns the value and its approximate size, or `None` when the
    /// calculation failed. Failures are never stored.
    pub async fn get<F, Fut>(&'static self, key: String, load: F) -> Option<Arc<V>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Option<(V, usize)>> + Send + 'static,
    {
        let pending = {
            let mut state = self.lock();
            let now = Instant::now();
            let kept = state
                .entries
                .get_mut(&key)
                .filter(|entry| now.duration_since(entry.stored) < self.stale)
                .map(|entry| {
                    entry.used = now;
                    (entry.value.clone(), entry.refresh_after <= now)
                });
            match (kept, state.pending.get(&key)) {
                (Some((value, false)), _) | (Some((value, true)), Some(_)) => return Some(value),
                (None, Some(pending)) => pending.clone(),
                (kept, None) => {
                    let pending = self.start(key.clone(), load);
                    state.pending.insert(key, pending.clone());
                    if let Some((value, _)) = kept {
                        return Some(value);
                    }
                    pending
                }
            }
        };
        pending.await
    }

    /// Run on its own task. A visitor who navigates away must not cancel the
    /// scan for the others, or for their own Back button.
    fn start<F, Fut>(&'static self, key: String, load: F) -> Pending<V>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Option<(V, usize)>> + Send + 'static,
    {
        let task = tokio::spawn(async move {
            let work = AssertUnwindSafe(async { load().await }).catch_unwind();
            let loaded = match tokio::time::timeout(TIMEOUT, work).await {
                Ok(Ok(loaded)) => loaded,
                Ok(Err(_)) => {
                    tracing::error!("market view calculation panicked");
                    None
                }
                Err(_) => {
                    tracing::warn!("market view calculation timed out");
                    None
                }
            };
            let mut state = self.lock();
            state.pending.remove(&key);
            let now = Instant::now();
            let Some((value, cost)) = loaded else {
                if let Some(entry) = state.entries.get_mut(&key) {
                    entry.refresh_after = now + RETRY;
                }
                return None;
            };
            let value = Arc::new(value);
            state.entries.insert(
                key,
                Entry {
                    value: value.clone(),
                    cost,
                    stored: now,
                    used: now,
                    refresh_after: now + self.fresh,
                },
            );
            self.trim(&mut state, now);
            Some(value)
        });
        async move { task.await.ok().flatten() }.boxed().shared()
    }

    fn trim(&self, state: &mut State<V>, now: Instant) {
        state
            .entries
            .retain(|_, entry| now.duration_since(entry.stored) < self.stale);
        let mut total: usize = state.entries.values().map(|e| e.cost).sum();
        while total > self.budget {
            let Some(oldest) = state
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(entry) = state.entries.remove(&oldest) {
                total -= entry.cost;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn shelf(fresh: u64, stale: u64, budget: usize) -> &'static Shelf<usize> {
        Box::leak(Box::new(Shelf::new(
            Duration::from_millis(fresh),
            Duration::from_millis(stale),
            budget,
        )))
    }

    #[tokio::test]
    async fn simultaneous_visitors_share_one_calculation() {
        let shelf = shelf(60_000, 60_000, 100);
        let runs = Arc::new(AtomicUsize::new(0));
        let visits = (0..8).map(|_| {
            let runs = runs.clone();
            shelf.get("a".into(), move || async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Some((runs.fetch_add(1, Ordering::SeqCst) + 1, 1))
            })
        });
        for value in futures::future::join_all(visits).await {
            assert_eq!(value.as_deref(), Some(&1));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_ageing_view_is_served_at_once_and_then_replaced() {
        let shelf = shelf(0, 60_000, 100);
        assert_eq!(
            shelf.get("a".into(), || async { Some((1, 1)) }).await,
            Some(Arc::new(1))
        );
        let old = shelf.get("a".into(), || async { Some((2, 1)) }).await;
        assert_eq!(old, Some(Arc::new(1)));
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(*shelf.lock().entries["a"].value, 2);
    }

    #[tokio::test]
    async fn failures_are_not_kept_and_do_not_drop_a_good_view() {
        let shelf = shelf(0, 60_000, 100);
        assert_eq!(shelf.get("a".into(), || async { None }).await, None);
        assert_eq!(
            shelf.get("a".into(), || async { panic!("boom") }).await,
            None
        );
        shelf.get("a".into(), || async { Some((7, 1)) }).await;
        shelf.get("a".into(), || async { None }).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        let kept = shelf.get("a".into(), || async { Some((9, 1)) }).await;
        assert_eq!(kept, Some(Arc::new(7)));
        assert!(shelf.lock().pending.is_empty(), "backs off before a retry");
    }

    #[tokio::test]
    async fn the_least_recently_used_view_leaves_first() {
        let shelf = shelf(60_000, 60_000, 20);
        for (key, n) in [("a", 1), ("b", 2)] {
            shelf
                .get(key.into(), move || async move { Some((n, 10)) })
                .await;
        }
        shelf.get("a".into(), || async { None }).await;
        shelf.get("c".into(), || async { Some((3, 10)) }).await;
        let state = shelf.lock();
        assert!(state.entries.contains_key("a") && state.entries.contains_key("c"));
        assert!(!state.entries.contains_key("b"));
    }
}
