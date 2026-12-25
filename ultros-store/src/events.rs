//! Private event history. An immutable imported snapshot and small sealed
//! delivery files share a block index. New deliveries are visible immediately
//! after their checksummed WAL frame is durable. There is no high-water cursor.
mod compact;
mod delta;
pub use delta::verify_delta;
mod floors;
pub use floors::FloorBase;
mod import;
pub(crate) use import::{HISTORY_FILE, check_history};
mod record;
mod segment;

use crate::{
    StoreError, UltrosStore,
    live_sales::sync_dir,
    records::FixedRecord,
    wal::{WalWriter, replay_wal},
};
use segment::{Builder, Origin, Segment};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    ops::{Range, RangeInclusive},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};
use ultros_api_types::market_event::MarketEvent;

pub use record::{EventRecord, ListingRow};

pub const LISTINGS: u8 = 1;
pub const RECEIPTS: u8 = 2;
pub const FLOORS: u8 = 3;
pub const ANCHORS: u8 = 4;
const SALE_REPLAY: u8 = 5;
/// Historical streams. Post-cutover sale replay is deliberately live-only.
pub const STREAMS: &[u8] = &[LISTINGS, RECEIPTS, FLOORS, ANCHORS];

fn invalid(message: &str) -> StoreError {
    StoreError::InvalidInput(message.to_owned())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub first: u32,
    pub last: u32,
    pub rows: u64,
}

impl Span {
    fn add(&mut self, first: u32, last: u32, rows: u64) {
        self.first = if self.rows == 0 {
            first
        } else {
            self.first.min(first)
        };
        self.last = self.last.max(last);
        self.rows += rows;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarketGap {
    pub world: Option<u16>,
    pub stream: Option<u8>,
    pub from: i64,
    pub to: i64,
}

#[derive(Clone)]
pub struct EventSnapshot {
    segments: Vec<Arc<Segment>>,
    tail: Vec<Arc<[EventRecord]>>,
    pub coverage: BTreeMap<(u8, u16), Span>,
    pub history: Option<Range<i64>>,
    pub gaps: Arc<[MarketGap]>,
    pub capture_start: Option<i64>,
    pub drained_at: Option<i64>,
}

pub struct EventFilter<'a> {
    pub streams: &'a [u8],
    pub worlds: &'a [u16],
    pub items: RangeInclusive<i32>,
    pub time: Range<i64>,
}

impl EventSnapshot {
    /// Compare against the committed PostgreSQL acknowledgement count on
    /// every restart, including for a restored volume with the correct UUID.
    pub fn delivered_rows(&self) -> u64 {
        self.segments
            .iter()
            .filter(|s| s.level().is_some())
            .map(|s| s.row_count())
            .sum::<u64>()
            + self.tail.iter().map(|r| r.len() as u64).sum::<u64>()
    }

    /// Partition at item boundaries, never between worlds of the same item.
    /// Block counts are estimates. The reducer enforces its hard limit too.
    pub fn item_ranges(
        &self,
        streams: &[u8],
        worlds: &[u16],
        from: i64,
        to: i64,
        base: Option<&FloorBase>,
    ) -> Vec<RangeInclusive<i32>> {
        let mut weights = BTreeMap::new();
        if let Some(base) = base {
            base.add_weights(worlds, &mut weights);
        }
        for segment in &self.segments {
            segment.item_weights(streams, worlds, from, to, &mut weights);
        }
        let mut ranges = Vec::new();
        let (mut start, mut count) = (0, 0u64);
        for (id, rows) in weights {
            if id > start && count > 0 && count + rows > 300_000 {
                ranges.push(start..=id - 1);
                start = id;
                count = 0;
            }
            count += rows;
        }
        ranges.push(start..=i32::MAX);
        ranges
    }

    pub fn scan(
        &self,
        filter: &EventFilter<'_>,
        mut visit: impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let mut reader = segment::Reader::new()?;
        let selection = segment::Selection::new(filter);
        for segment in &self.segments {
            segment.scan(&selection, &mut reader, &mut visit)?;
        }
        self.scan_tail(filter, visit)
    }

    fn scan_tail(
        &self,
        filter: &EventFilter<'_>,
        mut visit: impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        for row in self.tail.iter().flat_map(|b| b.iter()) {
            if filter.streams.contains(&row.stream)
                && filter.worlds.contains(&row.world)
                && filter.time.contains(&i64::from(row.at))
                && filter.items.contains(&row.key.item_id())
            {
                visit(*row)?;
            }
        }
        Ok(())
    }

    /// Refuse missing scopes, explicit incidents and uncovered intervals
    /// between the historical export and activation. A quiet covered world
    /// need not receive a new sale every minute. The drainer's last empty
    /// poll provides the live freshness signal independently of event times.
    pub fn require(
        &self,
        streams: &[u8],
        worlds: &[u16],
        window: Range<i64>,
        tolerance: i64,
    ) -> Result<(), StoreError> {
        if window.is_empty() || worlds.is_empty() || tolerance < 0 {
            return Err(invalid("invalid market history scope"));
        }
        for &world in worlds {
            for &stream in streams {
                if self.gaps.iter().any(|g| {
                    g.world.is_none_or(|w| w == world)
                        && g.stream
                            .is_none_or(|s| s == stream || (stream == ANCHORS && s == FLOORS))
                        && g.from < window.end
                        && window.start < g.to
                }) {
                    return Err(invalid("market history has a recorded gap"));
                }
                let mut through = window.start;
                if let Some(history) = &self.history
                    && history.start <= window.start
                    && window.start < history.end
                    && self
                        .coverage
                        .get(&(stream, world))
                        .is_some_and(|s| i64::from(s.first) <= window.start)
                {
                    through = history.end;
                }
                if through >= window.end {
                    continue;
                }
                if let (Some(start), Some(drain)) = (self.capture_start, self.drained_at)
                    && start <= through
                    && drain >= window.end.saturating_sub(tolerance)
                    && self.coverage.contains_key(&(ANCHORS, world))
                {
                    continue;
                }
                return Err(invalid(
                    "market history is incomplete or stale for the requested world",
                ));
            }
        }
        Ok(())
    }

    /// Where the longest covered part of `window` begins. It always reaches the
    /// end of the window.
    ///
    /// A chart can start later than asked and say so. A statistic over a fixed
    /// window cannot, and must use [`Self::require`] instead.
    pub fn covered_from(
        &self,
        streams: &[u8],
        worlds: &[u16],
        window: Range<i64>,
        tolerance: i64,
    ) -> Result<i64, StoreError> {
        // Coverage can only begin at one of these times.
        let mut starts = vec![window.start];
        starts.extend(self.capture_start);
        starts.extend(self.gaps.iter().map(|gap| gap.to));
        if let Some(history) = &self.history {
            starts.push(history.start);
            starts.extend(
                self.coverage
                    .iter()
                    .filter(|((stream, world), _)| {
                        streams.contains(stream) && worlds.contains(world)
                    })
                    .map(|(_, span)| i64::from(span.first)),
            );
        }
        starts.retain(|start| window.contains(start));
        starts.sort_unstable();
        starts.dedup();
        let mut refused = invalid("invalid market history scope");
        for start in starts {
            match self.require(streams, worlds, start..window.end, tolerance) {
                Ok(()) => return Ok(start),
                Err(error) => refused = error,
            }
        }
        Err(refused)
    }

    /// Re-read every compressed block, check its checksum, index and row count.
    pub fn verify(&self) -> Result<u64, StoreError> {
        let mut count = self.tail.iter().map(|r| r.len() as u64).sum::<u64>();
        for segment in &self.segments {
            count += segment.verify()?;
        }
        if count != self.coverage.values().map(|s| s.rows).sum::<u64>() {
            return Err(invalid("market segment row count mismatch"));
        }
        Ok(count)
    }

    fn add_tail(&mut self, batch: Arc<[EventRecord]>) {
        for row in batch.iter() {
            self.coverage
                .entry((row.stream, row.world))
                .or_default()
                .add(row.at, row.at, 1);
        }
        self.tail.push(batch);
    }
}

struct Writer {
    wal: WalWriter<EventRecord>,
    ids: HashSet<i64>,
    flushing: bool,
}

pub(crate) struct Journal {
    dir: PathBuf,
    writer: Mutex<Writer>,
    snapshot: RwLock<EventSnapshot>,
    /// One merge at a time. Delivery and queries never wait for it.
    compaction: Mutex<()>,
    floors: Mutex<floors::FloorBases>,
}

fn identity(rows: &[EventRecord]) -> String {
    let mut hasher = Sha256::new();
    let mut buf = [0; EventRecord::SIZE];
    for row in rows {
        row.encode(&mut buf);
        hasher.update(buf);
    }
    crate::hex_digest(&hasher.finalize())
}

impl Journal {
    pub fn open(root: &Path) -> Result<Self, StoreError> {
        let dir = root.join("events");
        fs::create_dir_all(&dir)?;
        let wal_path = root.join("wal/market.wal");
        let recovered = replay_wal::<EventRecord>(&wal_path)?;
        let mut wal = WalWriter::open(&wal_path)?;
        let gap_path = dir.join("gaps.json");
        let gaps: Vec<MarketGap> = if gap_path.try_exists()? {
            serde_json::from_reader(fs::File::open(gap_path)?)
                .map_err(|_| invalid("invalid market gaps.json"))?
        } else {
            Vec::new()
        };
        if gaps
            .iter()
            .any(|g| g.from >= g.to || g.stream.is_some_and(|s| !STREAMS.contains(&s)))
        {
            return Err(invalid("invalid market gap interval"));
        }
        let mut snapshot = EventSnapshot {
            segments: Vec::new(),
            tail: Vec::new(),
            coverage: BTreeMap::new(),
            history: None,
            gaps: gaps.into(),
            capture_start: None,
            drained_at: None,
        };
        let digest = (!recovered.is_empty()).then(|| identity(&recovered));
        let mut sealed = false;
        for segment in compact::recover(&dir)? {
            let path = segment.path.clone();
            match &segment.origin {
                Origin::History { start, end, .. } => {
                    if *start >= *end
                        || snapshot.history.is_some()
                        || path != dir.join("history.market")
                    {
                        return Err(invalid("invalid or duplicate historical market segment"));
                    }
                    snapshot.history = Some(i64::from(*start)..i64::from(*end));
                }
                Origin::Delta { digest: key } => {
                    if path != dir.join(format!("delta-{key}.market")) {
                        return Err(invalid("unexpected market delta path"));
                    }
                    if Some(key) == digest.as_ref() {
                        // A crash between the atomic install and WAL reset.
                        // Only fully acknowledged deliveries can be sealed.
                        if segment.verify()? != recovered.len() as u64 {
                            return Err(invalid("incomplete sealed market WAL"));
                        }
                        sealed = true;
                    }
                }
                Origin::Floors { .. } => return Err(invalid("floor cache among market files")),
                Origin::Merged { inputs, .. } => {
                    if path != dir.join(compact::filename(inputs)) {
                        return Err(invalid("unexpected merged market path"));
                    }
                }
            }
            segment.coverage(&mut snapshot.coverage);
            snapshot.segments.push(Arc::new(segment));
        }
        let mut ids = HashSet::new();
        if sealed {
            sync_dir(&dir)?;
            wal.reset()?;
        } else if !recovered.is_empty() {
            for r in &recovered {
                if r.delivery_id() <= 0
                    || !ids.insert(r.delivery_id())
                    || EventRecord::new(r.delivery_id(), &r.event()?)? != *r
                {
                    return Err(invalid("invalid or duplicate market WAL entry"));
                }
            }
            snapshot.add_tail(recovered.into());
        }
        Ok(Self {
            dir,
            writer: Mutex::new(Writer {
                wal,
                ids,
                flushing: false,
            }),
            snapshot: RwLock::new(snapshot),
            compaction: Mutex::default(),
            floors: Mutex::default(),
        })
    }
}

impl UltrosStore {
    pub fn event_snapshot(&self) -> EventSnapshot {
        self.events
            .snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// A time that nothing here speaks for. Recording it again with the same
    /// start only moves its end.
    pub fn record_market_gap(&self, gap: MarketGap) -> Result<(), StoreError> {
        if gap.from >= gap.to {
            return Err(invalid("invalid market gap interval"));
        }
        let mut state = self
            .events
            .snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let mut gaps = state.gaps.to_vec();
        gaps.retain(|g| (g.world, g.stream, g.from) != (gap.world, gap.stream, gap.from));
        gaps.push(gap);
        crate::coverage::save(&self.events.dir.join("gaps.json"), &gaps)?;
        state.gaps = gaps.into();
        Ok(())
    }

    pub fn event_progress(&self, start: i64, drained: Option<i64>) {
        let mut state = self
            .events
            .snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner());
        state.capture_start = Some(start);
        state.drained_at = drained;
    }

    pub fn recover_market(&self) -> Result<Vec<EventRecord>, StoreError> {
        let writer = self.events.writer.lock().unwrap_or_else(|e| e.into_inner());
        writer.wal.sync()?;
        for path in [
            self.root_dir().join("wal"),
            self.events.dir.clone(),
            self.root_dir().to_owned(),
        ] {
            sync_dir(&path)?;
        }
        let state = self
            .events
            .snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner());
        Ok(state
            .tail
            .iter()
            .flat_map(|batch| batch.iter().copied())
            .collect())
    }

    /// Append an unacknowledged batch once. Retry an uncertain acknowledgement
    /// separately, or run recovery to settle it before resuming.
    pub fn append_market(&self, batch: Vec<EventRecord>) -> Result<(), StoreError> {
        if batch.is_empty() {
            return Ok(());
        }
        let mut writer = self.events.writer.lock().unwrap_or_else(|e| e.into_inner());
        if writer.flushing {
            return Err(invalid("finish pending market flush first"));
        }
        let mut new = HashSet::with_capacity(batch.len());
        for row in &batch {
            let id = row.delivery_id();
            if id <= 0 || writer.ids.contains(&id) || !new.insert(id) {
                return Err(invalid("duplicate or invalid market delivery ID"));
            }
        }
        writer.wal.append_batch(&batch, true)?;
        writer.ids.extend(new);
        self.events
            .snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_tail(batch.into());
        Ok(())
    }

    /// Call only when every record in the WAL has been acknowledged by PG.
    pub fn seal_market(&self) -> Result<(), StoreError> {
        let mut writer = self.events.writer.lock().unwrap_or_else(|e| e.into_inner());
        if writer.ids.is_empty() {
            return Ok(());
        }
        writer.flushing = true;
        let mut rows: Vec<_> = self
            .event_snapshot()
            .tail
            .iter()
            .flat_map(|b| b.iter().copied())
            .collect();
        let digest = identity(&rows);
        rows.sort_unstable();
        let path = self.events.dir.join(format!("delta-{digest}.market"));
        let origin = Origin::Delta { digest };
        // The WAL is the only other copy of these rows. Read the file back
        // before giving that up, and replace a damaged one on the next call.
        let check = |segment: &Segment| -> Result<(), StoreError> {
            if segment.origin != origin || segment.verify()? != rows.len() as u64 {
                return Err(invalid("sealed market segment does not match its WAL"));
            }
            Ok(())
        };
        let existing = path
            .try_exists()?
            .then(|| Segment::open(&path).and_then(|s| check(&s).map(|()| s)));
        let segment = match existing {
            Some(Ok(segment)) => {
                sync_dir(&self.events.dir)?;
                segment
            }
            damaged => {
                if let Some(Err(error)) = damaged {
                    tracing::warn!(?error, "replacing a damaged market segment from the WAL");
                    fs::remove_file(&path)?;
                }
                let mut builder = Builder::new(&self.events.dir, origin.clone())?;
                builder.add(&rows)?;
                let segment = builder.publish(&path)?;
                check(&segment)?;
                segment
            }
        };
        writer.wal.reset()?;
        let mut state = self
            .events
            .snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner());
        state.segments.push(Arc::new(segment));
        state.tail.clear();
        writer.ids.clear();
        writer.flushing = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoreConfig;
    use ultros_api_types::market_event::{ListingAction, ListingSource};

    fn listing(at: i64, id: i64, name: &str) -> MarketEvent {
        MarketEvent::Listing {
            at,
            world: 12,
            item: 88,
            hq: true,
            price: 90,
            quantity: 2,
            pg_id: id,
            retainer: -1,
            listing_id: name.into(),
            previous_price: 100,
            previous_quantity: 3,
            reviewed_at: at - 1,
            source: ListingSource::Manual,
            action: ListingAction::Updated,
        }
    }

    #[test]
    fn listing_identity_preserves_long_historical_keys_without_truncation() -> Result<(), StoreError>
    {
        for id in ["a".repeat(70), "é".repeat(64)] {
            let original = listing(90, 1, &id);
            let record = EventRecord::new(5, &original)?;
            let mut bytes = vec![0; EventRecord::SIZE];
            record.encode(&mut bytes);
            assert_eq!(EventRecord::decode(&bytes).event()?, original);
        }
        assert!(EventRecord::new(6, &listing(90, 2, &"é".repeat(65))).is_err());
        Ok(())
    }

    #[test]
    fn sync_replay_seal_and_crash_between_publish_and_reset() -> Result<(), StoreError> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let open = || UltrosStore::open(StoreConfig::new(root));
        let store = open()?;
        let source = [
            listing(90, i64::MIN, "000AB"),
            listing(90, i64::MAX, ""),
            MarketEvent::Anchor { at: 55, world: 12 },
            MarketEvent::Receipt {
                at: 90,
                world: 12,
                item: 88,
                hq: false,
                price: 1,
                quantity: 999,
                pg_id: -88,
                sold_at: 88,
            },
            MarketEvent::Floor {
                at: 55,
                world: 12,
                item: 88,
                hq: true,
                price: 0,
                reason: 3,
            },
        ];
        let rows: Vec<_> = source
            .iter()
            .enumerate()
            .map(|(i, event)| EventRecord::new(50 - i as i64, event))
            .collect::<Result<_, _>>()?;
        assert!(EventRecord::new(1, &listing(100, 1, &"a".repeat(129))).is_err());
        assert!(EventRecord::new(1, &listing(-1, 1, "a")).is_err());
        store.append_market(rows[..3].to_vec())?;
        store.append_market(rows[3..].to_vec())?;
        assert!(store.append_market(vec![rows[1]]).is_err());
        let wal = root.join("wal/market.wal");
        let intact = fs::read(&wal)?;
        drop(store);
        let store = open()?;
        assert_eq!(store.recover_market()?, rows);
        for (row, payload) in rows.iter().zip(&source) {
            assert_eq!(row.event()?, *payload);
        }
        let prior = store.event_snapshot();
        store.seal_market()?;
        let after = store.event_snapshot();
        assert_eq!(prior.verify()?, 5);
        assert_eq!(after.verify()?, 5);
        assert!(store.recover_market()?.is_empty());
        drop(store);
        // Emulate an OS crash before the old tail's truncation was durable.
        fs::write(&wal, intact)?;
        let store = open()?;
        assert!(store.recover_market()?.is_empty());
        let snap = store.event_snapshot();
        assert_eq!(snap.verify()?, 5);
        let filter = EventFilter {
            streams: &[LISTINGS],
            worlds: &[12],
            items: 88..=88,
            time: 90..91,
        };
        let mut matches = Vec::new();
        snap.scan(&filter, |row| {
            matches.push(row.event()?);
            Ok(())
        })?;
        assert_eq!(matches, source[..2]);
        let file = &snap.segments[0].path;
        let mut bytes = fs::read(file)?;
        bytes[1] ^= 1;
        fs::write(file, bytes)?;
        assert!(snap.verify().is_err());
        Ok(())
    }

    /// The WAL must stay until the sealed file has been read back.
    #[test]
    fn a_damaged_sealed_file_is_replaced_from_the_wal() -> Result<(), StoreError> {
        let rows = vec![
            EventRecord::new(1, &listing(90, 1, "a"))?,
            EventRecord::new(2, &listing(91, 2, "b"))?,
        ];
        let open = |dir: &Path| UltrosStore::open(StoreConfig::new(dir));
        let first = tempfile::tempdir()?;
        let store = open(first.path())?;
        store.append_market(rows.clone())?;
        store.seal_market()?;
        let path = store.event_snapshot().segments[0].path.clone();
        let intact = fs::read(&path)?;
        // One flipped bit in the rows, one in the index and a torn file.
        for (at, skip) in [(1, 0), (intact.len() - 40, 0), (0, 9)] {
            let mut bytes = intact[skip..].to_vec();
            bytes[at] ^= 64;
            let dir = tempfile::tempdir()?;
            let target = dir.path().join("events").join(path.file_name().unwrap());
            let store = open(dir.path())?;
            store.append_market(rows.clone())?;
            fs::write(&target, bytes)?;
            store.seal_market()?;
            assert_eq!(fs::read(&target)?, intact);
            assert_eq!(store.event_snapshot().verify()?, 2);
            drop(store);
            assert_eq!(open(dir.path())?.event_snapshot().verify()?, 2);
        }
        Ok(())
    }

    #[test]
    fn require_coverage_for_each_stream_and_world_with_a_fresh_drain() -> Result<(), StoreError> {
        let temp = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(temp.path()))?;
        let mut state = store.event_snapshot();
        state.history = Some(0..200);
        state.coverage.insert(
            (LISTINGS, 12),
            Span {
                first: 50,
                last: 155,
                rows: 2,
            },
        );
        state.coverage.insert(
            (ANCHORS, 12),
            Span {
                first: 50,
                last: 155,
                rows: 2,
            },
        );
        assert!(state.require(&[LISTINGS], &[12, 13], 100..150, 10).is_err());
        assert!(state.require(&[LISTINGS], &[12], 1..150, 10).is_err());
        assert!(
            state
                .require(&[LISTINGS, RECEIPTS], &[12], 100..150, 10)
                .is_err()
        );
        state.require(&[LISTINGS], &[12], 50..200, 10)?;
        state.capture_start = Some(210);
        state.drained_at = Some(250);
        assert!(state.require(&[LISTINGS], &[12], 100..250, 10).is_err());
        state.capture_start = Some(200);
        assert!(state.require(&[LISTINGS], &[12], 100..261, 10).is_err());
        state.require(&[LISTINGS], &[12], 100..260, 10)?;
        state.gaps = vec![MarketGap {
            world: Some(12),
            stream: Some(LISTINGS),
            from: 160,
            to: 185,
        }]
        .into();
        assert!(state.require(&[LISTINGS], &[12], 100..250, 10).is_err());
        state.require(&[LISTINGS], &[12], 185..250, 10)?;
        Ok(())
    }

    #[test]
    fn a_chart_starts_at_the_first_covered_time_and_stays_covered() -> Result<(), StoreError> {
        let temp = tempfile::tempdir()?;
        let mut state = UltrosStore::open(StoreConfig::new(temp.path()))?.event_snapshot();
        let from = |state: &EventSnapshot, worlds: &[u16], window: Range<i64>| {
            state.covered_from(&[LISTINGS, ANCHORS], worlds, window, 10)
        };
        let span = |first| Span {
            first,
            last: 155,
            rows: 2,
        };
        // Capture alone, as on the first day in production.
        state.coverage.insert((ANCHORS, 12), span(203));
        state.capture_start = Some(200);
        state.drained_at = Some(250);
        assert_eq!(from(&state, &[12], 0..250)?, 200);
        assert_eq!(from(&state, &[12], 220..250)?, 220);
        assert!(from(&state, &[12, 13], 0..250).is_err());
        assert!(from(&state, &[12], 0..300).is_err(), "delivery is stale");

        // Imported history starts where its last stream does.
        state.history = Some(0..200);
        state.coverage.insert((ANCHORS, 12), span(50));
        state.coverage.insert((LISTINGS, 12), span(70));
        assert_eq!(from(&state, &[12], 0..250)?, 70);
        state.capture_start = Some(210);
        assert_eq!(from(&state, &[12], 0..250)?, 210);
        state.capture_start = Some(200);
        state.gaps = vec![MarketGap {
            world: None,
            stream: Some(FLOORS),
            from: 100,
            to: 120,
        }]
        .into();
        assert_eq!(from(&state, &[12], 0..250)?, 120);
        assert_eq!(from(&state, &[12], 0..90)?, 70);
        Ok(())
    }

    /// Skipping blocks by item, world or time must never change an answer.
    /// Item 88 fills several blocks, so some hold only a few of its worlds.
    #[test]
    fn every_filter_matches_a_plain_scan() -> Result<(), StoreError> {
        let temp = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(temp.path()))?;
        let mut all = Vec::new();
        for part in 0..3 {
            let rows = (1..12_000i64)
                .map(|i| {
                    let n = i.wrapping_mul(2_654_435_761) >> 5;
                    let at = 1000 * part + n % 1500 + 1;
                    let mut event = listing(at, i, "001");
                    let MarketEvent::Listing {
                        world, item, hq, ..
                    } = &mut event
                    else {
                        unreachable!()
                    };
                    *world = (n % 23 + 1) as i32;
                    *item = if i % 3 == 0 { (n % 400 + 1) as i32 } else { 88 };
                    *hq = n % 5 == 0;
                    if i % 4 == 0 {
                        event = MarketEvent::Floor {
                            at,
                            world: *world,
                            item: *item,
                            hq: *hq,
                            price: 5,
                            reason: 1,
                        };
                    }
                    EventRecord::new(part * 20_000 + i, &event)
                })
                .collect::<Result<Vec<_>, _>>()?;
            all.extend(rows.iter().copied());
            store.append_market(rows)?;
            if part < 2 {
                store.seal_market()?;
            }
        }
        let snapshot = store.event_snapshot();
        assert_eq!(snapshot.verify()?, all.len() as u64);
        let everywhere: Vec<u16> = (1..=23).collect();
        for streams in [&[LISTINGS][..], &[FLOORS], STREAMS] {
            for worlds in [&[7][..], &[1, 23], &[99], &everywhere] {
                for items in [1..=i32::MAX, 88..=88, 87..=89, 200..=260, 401..=500] {
                    for time in [0..i64::MAX, 1200..1300, 2600..9999] {
                        let filter = EventFilter {
                            streams,
                            worlds,
                            items: items.clone(),
                            time: time.clone(),
                        };
                        let mut expected: Vec<_> = all
                            .iter()
                            .filter(|r| {
                                streams.contains(&r.stream)
                                    && worlds.contains(&r.world)
                                    && items.contains(&r.key.item_id())
                                    && time.contains(&i64::from(r.at))
                            })
                            .copied()
                            .collect();
                        let mut found = Vec::new();
                        snapshot.scan(&filter, |row| {
                            found.push(row);
                            Ok(())
                        })?;
                        expected.sort_unstable();
                        found.sort_unstable();
                        assert_eq!(found, expected, "{worlds:?} {items:?} {time:?}");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn block_pruning_preserves_overlapping_shards_and_large_item_groups() -> Result<(), StoreError>
    {
        let temp = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(temp.path()))?;
        let rows = (1..12_000)
            .map(|i| EventRecord::new(i, &listing(100 + i, i, "001")))
            .collect::<Result<Vec<_>, _>>()?;
        store.append_market(rows)?;
        store.seal_market()?;
        let snapshot = store.event_snapshot();
        let mut found = 0;
        snapshot.scan(
            &EventFilter {
                streams: STREAMS,
                worlds: &[12],
                items: 88..=88,
                time: 4150..8500,
            },
            |_| {
                found += 1;
                Ok(())
            },
        )?;
        assert_eq!(found, 4350);
        Ok(())
    }
}
