//! Compare Universalis upload summaries with committed state. This worker has
//! no repair queue, HTTP client, event producers or marker-writing path.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{self, Instant};
use ultros_db::{UltrosDb, listings::BoardSummary};
use universalis::{
    ItemId, WorldId,
    websocket::{
        SocketRx,
        event_types::{ItemUpdate, WSMessage},
    },
};

type Board = (WorldId, ItemId);
const SETTLE: Duration = Duration::from_secs(1);
const RECHECK: Duration = Duration::from_secs(5);
const MAX_AGE: Duration = Duration::from_secs(30);
const MAX_PENDING: usize = 4096;
const BATCH_SIZE: usize = 100;

#[derive(Default)]
pub struct ItemObserver {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pending: HashMap<Board, Pending>,
    // Only admitted delta tasks have guards, bounded by the ingest limit.
    writers: HashMap<Board, usize>,
    generation: u64,
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    hint: ItemUpdate,
    generation: u64,
    received: Instant,
    due: Instant,
    recheck: bool,
}

fn has_listings(hint: &ItemUpdate) -> bool {
    hint.listings_count.is_some()
        && hint.units_for_sale.is_some()
        && hint.min_price.is_some()
        && hint.min_price_nq.is_some()
        && hint.min_price_hq.is_some()
}

fn mismatches(hint: &ItemUpdate, row: &BoardSummary) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if has_listings(hint) {
        for (name, expected, actual) in [
            ("listings_count", hint.listings_count, row.listings_count),
            ("units_for_sale", hint.units_for_sale, row.units_for_sale),
            ("min_price", hint.min_price, i64::from(row.min_price)),
            (
                "min_price_nq",
                hint.min_price_nq,
                i64::from(row.min_price_nq),
            ),
            (
                "min_price_hq",
                hint.min_price_hq,
                i64::from(row.min_price_hq),
            ),
        ] {
            if expected.map(i64::from) != Some(actual) {
                fields.push(name);
            }
        }
    }
    // A newer local sale satisfies this lower bound. The upload need not
    // contain the latest sale we already received through another channel.
    if hint.last_sale_time > row.last_sale.map(|date| date.and_utc().timestamp()) {
        fields.push("last_sale_time");
    }
    fields
}

fn skipped(reason: &'static str, count: usize) {
    metrics::counter!("ultros_item_update_skipped_total", "reason" => reason)
        .increment(count as u64);
}

impl State {
    fn observe(&mut self, mut hint: ItemUpdate, now: Instant) {
        let listings = has_listings(&hint);
        let shape = match (listings, hint.last_sale_time.is_some()) {
            (true, true) => "both",
            (true, false) => "listings",
            (false, true) => "sale",
            (false, false) => "none",
        };
        metrics::counter!("ultros_item_update_received_total", "summary" => shape).increment(1);
        if !listings && hint.last_sale_time.is_none() {
            return;
        }
        let key = (hint.world, hint.item);
        if let Some(old) = self.pending.get(&key) {
            // Listings and sale history may be sent separately, out of order.
            // Never combine individual listing fields across uploads.
            let last_sale = hint.last_sale_time.max(old.hint.last_sale_time);
            if !listings
                || (has_listings(&old.hint) && hint.last_upload_time < old.hint.last_upload_time)
            {
                hint = old.hint;
            }
            hint.last_sale_time = last_sale;
            skipped("coalesced", 1);
            if hint == old.hint {
                return;
            }
        } else if self.pending.len() >= MAX_PENDING {
            skipped("capacity", 1);
            return;
        }
        self.generation += 1;
        self.pending.insert(
            key,
            Pending {
                hint,
                generation: self.generation,
                received: now,
                due: now + SETTLE,
                recheck: false,
            },
        );
    }

    fn ready(&mut self, now: Instant) -> HashMap<Board, u64> {
        let before = self.pending.len();
        self.pending
            .retain(|_, p| now.duration_since(p.received) < MAX_AGE);
        if before != self.pending.len() {
            skipped("expired", before - self.pending.len());
        }
        metrics::gauge!("ultros_item_update_pending").set(self.pending.len() as f64);
        self.pending
            .iter()
            .filter(|(key, p)| p.due <= now && !self.writers.contains_key(key))
            .take(BATCH_SIZE)
            .map(|(&key, p)| (key, p.generation))
            .collect()
    }

    fn finish(&mut self, key: Board, generation: u64, row: Option<&BoardSummary>, now: Instant) {
        // A delta, replacement hint or disconnection during the SELECT
        // invalidates its result. Leave any newer work alone.
        let Some(p) = self
            .pending
            .get_mut(&key)
            .filter(|p| p.generation == generation)
        else {
            return;
        };
        let Some(row) = row else {
            self.pending.remove(&key);
            skipped("read_failed", 1);
            return;
        };
        let fields = mismatches(&p.hint, row);
        let phase = if p.recheck { "recheck" } else { "initial" };
        let result = if fields.is_empty() {
            "match"
        } else {
            "mismatch"
        };
        metrics::counter!("ultros_item_update_checks_total", "phase" => phase, "result" => result)
            .increment(1);
        for &field in &fields {
            metrics::counter!("ultros_item_update_mismatches_total", "phase" => phase, "field" => field).increment(1);
        }
        if !fields.is_empty() && !p.recheck {
            p.recheck = true;
            p.due = now + RECHECK;
            return;
        }
        if !fields.is_empty() {
            tracing::debug!(?fields, expected = ?p.hint, actual = ?row, "item summary still differs after recheck");
        }
        self.pending.remove(&key);
    }
}

type AdmittedDelta = (WSMessage, Option<DeltaGuard>);

/// Only real deltas enter the ordered write pipeline, even if an unsolicited
/// summary arrives when observation is disabled.
pub fn admit(
    observer: Option<&Arc<ItemObserver>>,
    msg: SocketRx,
) -> Option<(Board, AdmittedDelta)> {
    match msg {
        SocketRx::Event(Ok(WSMessage::ItemUpdate(hint))) => {
            if let Some(observer) = observer {
                observer.observe(hint);
            }
        }
        SocketRx::Event(Ok(event)) => {
            let key = (WorldId::from(&event), ItemId::from(&event));
            let guard = observer.map(|o| o.begin_delta(key));
            return Some((key, (event, guard)));
        }
        SocketRx::Disconnected | SocketRx::Event(Err(_)) => {
            if let SocketRx::Event(Err(error)) = msg {
                tracing::error!(?error, "Error decoding websocket event");
            }
            if let Some(observer) = observer {
                observer.reset();
            }
        }
    }
    None
}

/// Counts a delta from admission (even while waiting for its predecessor)
/// through commit/publication, including errors and task cancellation.
pub struct DeltaGuard {
    observer: Arc<ItemObserver>,
    key: Board,
}

impl Drop for DeltaGuard {
    fn drop(&mut self) {
        let mut state = self.observer.state.lock().unwrap();
        let count = state.writers.get_mut(&self.key).unwrap();
        *count -= 1;
        if *count == 0 {
            state.writers.remove(&self.key);
            if let Some(p) = state.pending.get_mut(&self.key) {
                p.due = p.due.max(Instant::now() + SETTLE);
            }
        }
    }
}

impl ItemObserver {
    fn observe(&self, hint: ItemUpdate) {
        self.state.lock().unwrap().observe(hint, Instant::now());
    }

    fn reset(&self) {
        let mut state = self.state.lock().unwrap();
        skipped("gap", state.pending.len());
        state.pending.clear();
    }

    fn begin_delta(self: &Arc<Self>, key: Board) -> DeltaGuard {
        let mut state = self.state.lock().unwrap();
        *state.writers.entry(key).or_default() += 1;
        // A remove can be published by itself long after an upload. Never
        // attribute a later change to drift against that old summary.
        if state
            .pending
            .get(&key)
            .is_some_and(|p| p.received.elapsed() >= SETTLE)
        {
            state.pending.remove(&key);
            skipped("superseded", 1);
        }
        DeltaGuard {
            observer: self.clone(),
            key,
        }
    }

    /// One cancellable, serial read loop. Never hold the queue lock across
    /// an await or spawn a task per observation.
    pub async fn run(&self, db: &UltrosDb) {
        let mut interval = time::interval(Duration::from_millis(250));
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let mut batch = self.state.lock().unwrap().ready(Instant::now());
            if batch.is_empty() {
                continue;
            }
            let keys: Vec<_> = batch.keys().copied().collect();
            let start = Instant::now();
            let result =
                time::timeout(Duration::from_secs(3), db.market_board_summaries(&keys)).await;
            metrics::histogram!("ultros_item_update_read_seconds").record(start.elapsed());
            let rows = match result {
                Ok(Ok(rows)) => rows,
                Ok(Err(error)) => {
                    tracing::warn!(?error, "item observation read failed");
                    Vec::new()
                }
                Err(_) => {
                    tracing::warn!("item observation read timed out");
                    Vec::new()
                }
            };
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            for row in rows {
                let key = (WorldId(row.world_id), ItemId(row.item_id));
                if let Some(generation) = batch.remove(&key) {
                    state.finish(key, generation, Some(&row), now);
                }
            }
            for (key, generation) in batch {
                state.finish(key, generation, None, now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Board = (WorldId(99), ItemId(5355));

    fn hint() -> ItemUpdate {
        ItemUpdate {
            world: KEY.0,
            item: KEY.1,
            last_upload_time: 1_797_317_977_208,
            listings_count: Some(8),
            units_for_sale: Some(67),
            min_price: Some(140),
            min_price_nq: Some(140),
            min_price_hq: Some(0),
            last_sale_time: Some(1_797_268_465),
        }
    }

    fn row() -> BoardSummary {
        BoardSummary {
            world_id: KEY.0.0,
            item_id: KEY.1.0,
            listings_count: 8,
            units_for_sale: 67,
            min_price: 140,
            min_price_nq: 140,
            min_price_hq: 0,
            last_sale: Some(
                chrono::DateTime::from_timestamp(1_797_268_465, 0)
                    .unwrap()
                    .naive_utc(),
            ),
        }
    }

    #[test]
    fn extra_stacks_above_the_floor_and_missing_sales_are_visible() {
        let mut db = row();
        assert!(mismatches(&hint(), &db).is_empty());
        db.listings_count = 11;
        db.units_for_sale = 73;
        assert_eq!(
            mismatches(&hint(), &db),
            ["listings_count", "units_for_sale"]
        );
        let mut db = row();
        db.min_price_hq = 200;
        db.last_sale = None;
        assert_eq!(mismatches(&hint(), &db), ["min_price_hq", "last_sale_time"]);
        let mut db = row();
        db.last_sale = db.last_sale.map(|date| date + chrono::Duration::seconds(1));
        assert!(mismatches(&hint(), &db).is_empty());
    }

    #[test]
    fn missing_listing_summary_is_unknown_and_explicit_empty_is_checked() {
        let mut partial = hint();
        partial.listings_count = None;
        partial.units_for_sale = None;
        partial.min_price = None;
        partial.min_price_hq = None;
        partial.min_price_nq = None;
        assert!(mismatches(&partial, &row()).is_empty());
        let mut empty = hint();
        empty.listings_count = Some(0);
        empty.units_for_sale = Some(0);
        empty.min_price = Some(0);
        empty.min_price_nq = Some(0);
        empty.last_sale_time = None;
        assert!(mismatches(&empty, &BoardSummary::default()).is_empty());
        assert_eq!(
            mismatches(&empty, &row()),
            [
                "listings_count",
                "units_for_sale",
                "min_price",
                "min_price_nq"
            ]
        );
        let mut state = State::default();
        let now = Instant::now();
        // Sale-only and listing-only messages in either order.
        partial.last_upload_time += 1;
        for pair in [[partial, empty], [empty, partial]] {
            state.pending.clear();
            for h in pair {
                state.observe(h, now);
            }
            let combined = state.pending[&KEY].hint;
            assert_eq!(combined.last_sale_time, partial.last_sale_time);
            assert_eq!(combined.listings_count, Some(0));
        }
        state.observe(
            ItemUpdate {
                last_upload_time: 1,
                ..hint()
            },
            now,
        );
        assert_eq!(state.pending[&KEY].hint.listings_count, Some(0));
    }

    #[tokio::test(start_paused = true)]
    async fn only_deltas_reach_the_writer_in_either_mode() {
        use universalis::websocket::event_types::EventChannel;

        for observer in [None, Some(Arc::new(ItemObserver::default()))] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(3);
            for event in [
                WSMessage::ListingsRemove {
                    world: KEY.0,
                    item: KEY.1,
                    listings: vec![],
                },
                WSMessage::ItemUpdate(hint()),
                WSMessage::ListingsAdd {
                    world: KEY.0,
                    item: KEY.1,
                    listings: vec![],
                },
            ] {
                tx.try_send(SocketRx::Event(Ok(event))).unwrap();
            }
            drop(tx);
            let (written, mut writes) = tokio::sync::mpsc::unbounded_channel();
            crate::bounded::run_ordered_filtered(
                &mut rx,
                std::num::NonZeroUsize::new(2).unwrap(),
                tokio_util::sync::CancellationToken::new(),
                |msg| admit(observer.as_ref(), msg),
                |(event, guard)| {
                    let written = written.clone();
                    let observing = observer.is_some();
                    async move {
                        assert_eq!(guard.is_some(), observing);
                        let channel = EventChannel::from(&event);
                        if channel == EventChannel::ListingsRemove {
                            time::sleep(SETTLE).await;
                        }
                        written.send(channel).unwrap();
                        drop(guard);
                    }
                },
            )
            .await;
            assert_eq!(writes.try_recv().unwrap(), EventChannel::ListingsRemove);
            assert_eq!(writes.try_recv().unwrap(), EventChannel::ListingsAdd);
            assert!(writes.try_recv().is_err());
            if let Some(observer) = observer {
                let state = observer.state.lock().unwrap();
                assert_eq!(state.pending[&KEY].hint, hint());
                assert!(state.writers.is_empty());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn remove_summary_add_waits_for_all_admitted_writes_and_a_quiet_period() {
        let observer = Arc::new(ItemObserver::default());
        let remove = observer.begin_delta(KEY);
        let summary = || SocketRx::Event(Ok(WSMessage::ItemUpdate(hint())));
        assert!(admit(None, summary()).is_none());
        assert!(admit(Some(&observer), summary()).is_none());
        let add = observer.begin_delta(KEY);
        let ready = || observer.state.lock().unwrap().ready(Instant::now());
        time::advance(SETTLE).await;
        drop(remove);
        assert!(ready().is_empty());
        drop(add);
        assert!(ready().is_empty());
        time::advance(SETTLE).await;
        let first = ready()[&KEY];
        // A later standalone removal supersedes even an in-progress read.
        let _late = observer.begin_delta(KEY);
        assert!(observer.state.lock().unwrap().pending.is_empty());
        observer.observe(hint());
        let mut state = observer.state.lock().unwrap();
        state.finish(KEY, first, Some(&row()), Instant::now());
        assert_ne!(state.pending[&KEY].generation, first);
    }

    #[test]
    fn a_mismatch_gets_one_delayed_recheck_and_gaps_clear_the_queue() {
        let observer = Arc::new(ItemObserver::default());
        let now = Instant::now();
        for recheck in [row(), BoardSummary::default()] {
            let mut state = observer.state.lock().unwrap();
            state.observe(hint(), now);
            let generation = state.ready(now + SETTLE)[&KEY];
            state.finish(
                KEY,
                generation,
                Some(&BoardSummary::default()),
                now + SETTLE,
            );
            assert!(state.pending[&KEY].recheck);
            assert!(state.ready(now + SETTLE).is_empty());
            let due = now + SETTLE + RECHECK;
            assert_eq!(state.ready(due)[&KEY], generation);
            state.finish(KEY, generation, Some(&recheck), due);
            assert!(state.pending.is_empty());
        }
        observer.observe(hint());
        assert!(admit(Some(&observer), SocketRx::Disconnected).is_none());
        assert!(observer.state.lock().unwrap().pending.is_empty());
    }

    #[test]
    fn overload_expiry_and_failed_reads_never_accumulate_work() {
        let now = Instant::now();
        let mut state = State::default();
        for id in 0..=MAX_PENDING {
            state.observe(
                ItemUpdate {
                    item: ItemId(id as i32),
                    ..hint()
                },
                now,
            );
        }
        assert_eq!(state.pending.len(), MAX_PENDING);
        let batch = state.ready(now + SETTLE);
        assert_eq!(batch.len(), BATCH_SIZE);
        for (key, generation) in batch {
            state.finish(key, generation, None, now + SETTLE);
        }
        assert_eq!(state.pending.len(), MAX_PENDING - BATCH_SIZE);
        assert!(state.ready(now + MAX_AGE).is_empty());
        assert!(state.pending.is_empty());
    }
}
