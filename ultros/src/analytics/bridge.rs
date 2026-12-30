//! The analyzer, Discord and alert manager use the same configured reader as
//! the market API. Each writer reconciles its own floors when the board reloads.
use super::*;
use std::collections::HashSet;
use ultros_api_types::market_event::MarketEvent;
use ultros_clickhouse::{
    backend::{AnalyticsResult, ClickHouseFloors, FloorSink, MarketReads},
    floor_history::LatestFloor,
    rows::{FloorAnchorRow, FloorChangeRow},
    writer::Writer,
};
use ultros_store::events::{EventFilter, EventSnapshot, FLOORS};

impl MarketReads for AnalyticsBackend {
    fn alert_comparison(&self) -> Option<(Arc<dyn MarketReads>, u16)> {
        let rate = self.shadow.rate();
        if self.readers.rollups != AnalyticsMode::Shadow || rate == 0 {
            return None;
        }
        let mut candidate = self.clone();
        candidate.readers.rollups = AnalyticsMode::Native;
        Some((Arc::new(candidate), rate))
    }

    fn deep_scan_batch<'a>(
        &'a self,
        days: u16,
        keys: &'a [(i32, u8, i32)],
    ) -> AnalyticsResult<'a, Vec<DeepScan>> {
        Box::pin(AnalyticsBackend::deep_scan_batch(self, days, keys))
    }
    fn sparklines_batch<'a>(
        &'a self,
        keys: &'a [(i32, u8, i32)],
        hours: u16,
    ) -> AnalyticsResult<'a, Vec<SparklineRow>> {
        Box::pin(AnalyticsBackend::sparklines_batch(self, keys, hours))
    }
}

impl AnalyticsBackend {
    pub(crate) fn floor_sinks(
        &self,
        db: &UltrosDb,
        writer: Option<&Writer<FloorChangeRow>>,
    ) -> Vec<Arc<dyn FloorSink>> {
        let mut sinks: Vec<Arc<dyn FloorSink>> = Vec::new();
        if let Some(writer) = writer {
            sinks.push(Arc::new(ClickHouseFloors {
                client: self.ch.clone(),
                writer: writer.clone(),
            }));
        }
        if let Some(store) = &self.store {
            sinks.push(Arc::new(NativeFloors {
                store: store.clone(),
                db: db.clone(),
            }));
        }
        sinks
    }
}

struct NativeFloors {
    store: Arc<UltrosStore>,
    db: UltrosDb,
}

fn floor_worlds(snapshot: &EventSnapshot) -> Vec<u16> {
    snapshot
        .coverage
        .keys()
        .filter_map(|&(s, w)| (s == FLOORS).then_some(w))
        .collect()
}

fn latest(
    store: &UltrosStore,
    snapshot: &EventSnapshot,
    now: i64,
) -> Result<Vec<LatestFloor>, ultros_store::StoreError> {
    let worlds = floor_worlds(snapshot);
    let mut rows = Vec::new();
    // The one-day window's cached start leaves at most two days to read.
    let base = store.floor_base(snapshot, 1, now - 86_400)?;
    let base = base.as_deref();
    // Release each range's temporary latest-value map before reading the next.
    for items in snapshot.item_ranges(&[FLOORS], &worlds, now - 86_400, i64::MAX, base) {
        let mut values = HashMap::new();
        snapshot.scan_floors(base, &worlds, items, i64::MAX, |row| {
            if let MarketEvent::Floor {
                world, item, hq, ..
            } = row.event()?
            {
                let candidate = row.floor_order();
                let current = values.entry((item, hq, world)).or_insert(candidate);
                *current = (*current).max(candidate);
            }
            Ok(())
        })?;
        rows.extend(values.into_iter().map(
            |((item_id, hq, world_id), (.., std::cmp::Reverse(price)))| LatestFloor {
                item_id,
                hq: u8::from(hq),
                world_id,
                price: price as u32,
            },
        ));
    }
    Ok(rows)
}

fn recorded_since(
    snapshot: &EventSnapshot,
    since: i64,
) -> Result<HashSet<(i32, i32, bool)>, ultros_store::StoreError> {
    let worlds = floor_worlds(snapshot);
    let mut keys = HashSet::new();
    let recent = EventFilter {
        streams: &[FLOORS],
        worlds: &worlds,
        items: 0..=i32::MAX,
        time: since..i64::MAX,
    };
    snapshot.scan(&recent, |row| {
        if let MarketEvent::Floor {
            world, item, hq, ..
        } = row.event()?
        {
            keys.insert((world, item, hq));
        }
        Ok(())
    })?;
    Ok(keys)
}

impl FloorSink for NativeFloors {
    fn name(&self) -> &'static str {
        "native"
    }
    fn latest(&self) -> AnalyticsResult<'_, Vec<LatestFloor>> {
        Box::pin(async move {
            // The caller bounds this wait. A partially drained recovery must
            // not certify a world as empty or create a false complete anchor.
            let (snapshot, now) = loop {
                let now = Utc::now().timestamp();
                let snap = self.store.event_snapshot();
                if snap.drained_at.is_some_and(|t| t >= now - 30) {
                    break (snap, now);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            };
            let store = self.store.clone();
            let read = move || {
                latest(&store, &snapshot, now).inspect_err(|_| {
                    let _ = store.discard_floor_bases();
                })
            };
            tokio::task::spawn_blocking(read)
                .await
                .map_err(|e| ClickHouseError::Backfill(e.to_string()))?
                .map_err(AnalyticsBackend::map_store_err)
        })
    }

    fn recorded_since(&self, since: i64) -> AnalyticsResult<'_, HashSet<(i32, i32, bool)>> {
        Box::pin(async move {
            let snapshot = self.store.event_snapshot();
            tokio::task::spawn_blocking(move || recorded_since(&snapshot, since))
                .await
                .map_err(|e| ClickHouseError::Backfill(e.to_string()))?
                .map_err(AnalyticsBackend::map_store_err)
        })
    }

    fn resync(
        &self,
        mut rows: Vec<FloorChangeRow>,
        anchors: Vec<FloorAnchorRow>,
    ) -> AnalyticsResult<'_, ()> {
        Box::pin(async move {
            let mut times = anchors
                .into_iter()
                .map(|r| (r.world_id, r.anchored_at.timestamp()))
                .collect::<BTreeMap<_, _>>();
            // The world, including its optional anchor, commits together.
            // Keep cold-start transaction size proportional to one board.
            rows.sort_unstable_by_key(|r| r.world_id);
            for group in rows.chunk_by(|a, b| a.world_id == b.world_id) {
                let world = group[0].world_id;
                let mut events = Vec::with_capacity(group.len() + 1);
                for r in group {
                    events.push(MarketEvent::Floor {
                        at: r.event_time.timestamp(),
                        world,
                        item: r.item_id,
                        hq: r.hq != 0,
                        price: i32::try_from(r.price_per_unit).map_err(|_| {
                            ClickHouseError::Backfill("unrepresentable floor".into())
                        })?,
                        reason: r.reason as u8,
                    });
                }
                if let Some(at) = times.remove(&world) {
                    events.push(MarketEvent::Anchor { at, world });
                }
                self.db
                    .enqueue_native_floors(&events)
                    .await
                    .map_err(|e| ClickHouseError::Backfill(e.to_string()))?;
            }
            let quiet = times
                .into_iter()
                .map(|(world, at)| MarketEvent::Anchor { at, world })
                .collect::<Vec<_>>();
            if !quiet.is_empty() {
                self.db
                    .enqueue_native_floors(&quiet)
                    .await
                    .map_err(|e| ClickHouseError::Backfill(e.to_string()))?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_store::events::EventRecord;

    fn floor(id: i64, at: i64, item: i32, price: i32) -> EventRecord {
        let event = MarketEvent::Floor {
            at,
            world: 40,
            item,
            hq: false,
            price,
            reason: 1,
        };
        EventRecord::new(id, &event).unwrap()
    }

    /// The restart check compares the board with these. A wrong one here would
    /// be written back as a new floor, or hide one that needs a repair.
    #[test]
    fn a_restart_sees_the_last_floor_of_a_second_and_what_just_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let now = 1_798_503_600;
        store
            .append_market(vec![
                floor(1, now - 11, 1, 0),
                floor(2, now - 11, 1, 350),
                floor(3, now - 900, 2, 70),
            ])
            .unwrap();
        let check = |store: &UltrosStore| {
            let snapshot = store.event_snapshot();
            let mut floors = latest(store, &snapshot, now)
                .unwrap()
                .into_iter()
                .map(|r| (r.item_id, r.price))
                .collect::<Vec<_>>();
            floors.sort_unstable();
            assert_eq!(floors, [(1, 350), (2, 70)]);
            let recent = recorded_since(&snapshot, now - 120).unwrap();
            assert_eq!(recent, HashSet::from([(40, 1, false)]));
        };
        check(&store);
        store.seal_market().unwrap();
        check(&store);
    }
}
