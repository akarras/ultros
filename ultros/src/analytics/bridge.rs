//! The analyzer, Discord and alert manager use the same configured reader as
//! the market API. Each writer reconciles its own floors when the board reloads.
use super::*;
use ultros_api_types::market_event::MarketEvent;
use ultros_clickhouse::{
    backend::{AnalyticsResult, ClickHouseFloors, FloorSink, MarketReads},
    floor_history::LatestFloor,
    rows::{FloorAnchorRow, FloorChangeRow},
    writer::Writer,
};
use ultros_store::events::{EventSnapshot, FLOORS};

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

fn latest(
    store: &UltrosStore,
    snapshot: &EventSnapshot,
    now: i64,
) -> Result<Vec<LatestFloor>, ultros_store::StoreError> {
    let worlds = snapshot
        .coverage
        .keys()
        .filter_map(|&(s, w)| (s == FLOORS).then_some(w))
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    // The one-day window's cached start leaves at most two days to read.
    let base = store.floor_base(snapshot, 1, now - 86_400)?;
    let base = base.as_deref();
    // Release each range's temporary latest-value map before reading the next.
    for items in snapshot.item_ranges(&[FLOORS], &worlds, now - 86_400, i64::MAX, base) {
        let mut values = HashMap::new();
        snapshot.scan_floors(base, &worlds, items, i64::MAX, |row| {
            if let MarketEvent::Floor {
                at,
                world,
                item,
                hq,
                price,
                ..
            } = row.event()?
            {
                let candidate = (at, std::cmp::Reverse(price));
                let current = values.entry((item, hq, world)).or_insert(candidate);
                *current = (*current).max(candidate);
            }
            Ok(())
        })?;
        rows.extend(values.into_iter().map(
            |((item_id, hq, world_id), (_, std::cmp::Reverse(price)))| LatestFloor {
                item_id,
                hq: u8::from(hq),
                world_id,
                price: price as u32,
            },
        ));
    }
    Ok(rows)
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
