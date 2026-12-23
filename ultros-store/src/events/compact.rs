//! Merge small sealed deliveries into larger files. A delivery file is sealed
//! at least every 15 minutes, and every one keeps an index in memory and adds a
//! read to each query. Two rounds of 32 leave about a hundred files per year.
//!
//! The merged file names its inputs, so publishing it retires them in the same
//! rename. Every input is removed before another merge can start. Otherwise
//! a leftover file could outlive the only record that it was replaced.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

const FAN_IN: usize = 32;
const TOP: u8 = 2;

pub(super) fn filename(inputs: &[String]) -> String {
    let mut hasher = Sha256::new();
    for name in inputs {
        hasher.update(name.as_bytes());
        hasher.update(b"\n");
    }
    format!("merged-{}.market", crate::hex_digest(&hasher.finalize()))
}

/// Remove retired inputs. A missing file was already removed.
fn discard(dir: &Path, names: &[String]) -> Result<(), StoreError> {
    let mut removed = false;
    for name in names {
        match fs::remove_file(dir.join(name)) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if removed {
        sync_dir(dir)?;
    }
    Ok(())
}

/// Open every live segment, first finishing a merge that was interrupted
/// between its rename and the removal of its inputs. Call under the store's
/// writer lock.
pub(super) fn recover(dir: &Path) -> Result<Vec<Segment>, StoreError> {
    let mut segments = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(segment::SCRATCH))
        {
            fs::remove_file(entry.path())?;
        } else if entry.path().extension().is_some_and(|ext| ext == "market") {
            segments.push(Segment::open(&entry.path())?);
        }
    }
    let mut present = HashSet::new();
    for s in &segments {
        present.insert(s.name()?);
    }
    let mut retired = HashSet::new();
    for s in &segments {
        let Origin::Merged { inputs, .. } = &s.origin else {
            continue;
        };
        if inputs.iter().any(|name| present.contains(name)) {
            // The process may have stopped before checking its own output.
            match s.verify() {
                Ok(_) => {
                    sync_dir(dir)?;
                    discard(dir, inputs)?;
                    retired.extend(inputs.iter().cloned());
                }
                // Nothing was removed yet, so the inputs are still complete.
                Err(error) if inputs.iter().all(|name| present.contains(name)) => {
                    let name = s.name()?;
                    tracing::warn!(%name, ?error, "dropping a damaged merge, keeping its inputs");
                    discard(dir, std::slice::from_ref(&name))?;
                    retired.insert(name);
                }
                Err(e) => return Err(e),
            }
        }
    }
    let mut live = Vec::with_capacity(segments.len());
    for s in segments {
        if !retired.contains(&s.name()?) {
            live.push(s);
        }
    }
    Ok(live)
}

/// The oldest full group on the lowest level. Neighbours in time stay
/// together, so a short window can still skip the older files.
fn select(segments: &[Arc<Segment>], fan_in: usize) -> Option<(u8, Vec<Arc<Segment>>)> {
    (0..TOP).find_map(|level| {
        let mut group: Vec<_> = segments
            .iter()
            .filter(|s| s.level() == Some(level))
            .cloned()
            .collect();
        if group.len() < fan_in {
            return None;
        }
        group.sort_unstable_by(|a, b| (a.last, &a.path).cmp(&(b.last, &b.path)));
        group.truncate(fan_in);
        Some((level + 1, group))
    })
}

/// Order-independent row count and checksum. Compared between the inputs and
/// the finished file, since the inputs are about to be deleted.
#[derive(Default, PartialEq, Eq)]
struct Tally {
    rows: u64,
    sum: u64,
}

impl Tally {
    fn add(&mut self, crc: u32) {
        self.rows += 1;
        self.sum = self.sum.wrapping_add(u64::from(crc));
    }
}

fn merge(
    dir: &Path,
    level: u8,
    group: &[Arc<Segment>],
    stop: &dyn Fn() -> bool,
) -> Result<Option<Segment>, StoreError> {
    let inputs = group
        .iter()
        .map(|s| s.name())
        .collect::<Result<Vec<_>, _>>()?;
    // The inputs are in use, so a file with this name is a failed attempt. One
    // that is left behind would block every later attempt.
    let output = [filename(&inputs)];
    discard(dir, &output)?;
    let merged = write_merged(dir, &dir.join(&output[0]), level, inputs, group, stop);
    if merged.is_err() {
        discard(dir, &output)?;
    }
    merged
}

fn write_merged(
    dir: &Path,
    path: &Path,
    level: u8,
    inputs: Vec<String>,
    group: &[Arc<Segment>],
    stop: &dyn Fn() -> bool,
) -> Result<Option<Segment>, StoreError> {
    let mut builder = Builder::new(dir, Origin::Merged { level, inputs })?;
    let mut sources = group
        .iter()
        .map(|s| s.rows())
        .collect::<Result<Vec<_>, _>>()?;
    let mut heap = BinaryHeap::with_capacity(sources.len());
    let mut expected = Tally::default();
    let mut advance = |i: usize, heap: &mut BinaryHeap<_>| -> Result<(), StoreError> {
        if let Some(next) = sources[i].next() {
            let (row, crc) = next?;
            expected.add(crc);
            heap.push(Reverse((row, i)));
        }
        Ok(())
    };
    for i in 0..group.len() {
        advance(i, &mut heap)?;
    }
    let mut block: Vec<EventRecord> = Vec::with_capacity(segment::MAX_BLOCK);
    while let Some(Reverse((row, i))) = heap.pop() {
        if block.len() == segment::MAX_BLOCK || block.last().is_some_and(|r| r.stream != row.stream)
        {
            if stop() {
                return Ok(None);
            }
            builder.add(&block)?;
            block.clear();
        }
        block.push(row);
        advance(i, &mut heap)?;
    }
    builder.add(&block)?;
    let segment = builder.publish(path)?;
    let mut actual = Tally::default();
    for row in segment.rows()? {
        actual.add(row?.1);
    }
    if actual != expected || expected.rows != group.iter().map(|s| s.row_count()).sum::<u64>() {
        return Err(StoreError::CorruptTable(
            "merged market segment does not match its inputs".into(),
        ));
    }
    Ok(Some(segment))
}

impl UltrosStore {
    /// Merge one full group of sealed deliveries, if there is one. Returns the
    /// number of rows rewritten. `stop` is polled so shutdown need not wait.
    pub fn compact_market(&self, stop: &dyn Fn() -> bool) -> Result<Option<u64>, StoreError> {
        self.compact_groups(FAN_IN, stop)
    }

    pub(super) fn compact_groups(
        &self,
        fan_in: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<u64>, StoreError> {
        let journal = &self.events;
        let _one = journal.compaction.lock().unwrap_or_else(|e| e.into_inner());
        let segments = self.event_snapshot().segments;
        for s in &segments {
            if let Origin::Merged { inputs, .. } = &s.origin {
                discard(&journal.dir, inputs)?;
            }
        }
        let Some((level, group)) = select(&segments, fan_in) else {
            return Ok(None);
        };
        let Some(merged) = merge(&journal.dir, level, &group, stop)? else {
            return Ok(None);
        };
        let rows = merged.row_count();
        {
            let mut state = journal.snapshot.write().unwrap_or_else(|e| e.into_inner());
            state
                .segments
                .retain(|s| !group.iter().any(|old| Arc::ptr_eq(old, s)));
            state.segments.push(Arc::new(merged));
        }
        let names = group
            .iter()
            .map(|s| s.name())
            .collect::<Result<Vec<_>, _>>()?;
        discard(&journal.dir, &names)?;
        Ok(Some(rows))
    }

    /// Sealed files currently on disk, including any imported history.
    pub fn market_segments(&self) -> usize {
        self.event_snapshot().segments.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoreConfig;
    use ultros_api_types::market_event::{ListingAction, ListingSource};

    const RUN: &dyn Fn() -> bool = &|| false;

    fn event(id: i64) -> EventRecord {
        let (at, world, item) = (1000 + id, (id % 3 + 1) as i32, (id * 7 % 40 + 1) as i32);
        let event = if id % 4 == 0 {
            MarketEvent::Floor {
                at,
                world,
                item,
                hq: false,
                price: id as i32,
                reason: 1,
            }
        } else {
            MarketEvent::Listing {
                at,
                world,
                item,
                hq: id % 2 == 0,
                price: 90,
                quantity: 2,
                pg_id: id,
                retainer: -1,
                listing_id: format!("listing-{id}"),
                previous_price: 100,
                previous_quantity: 3,
                reviewed_at: at,
                source: ListingSource::Websocket,
                action: ListingAction::Added,
            }
        };
        EventRecord::new(id, &event).unwrap()
    }

    fn open(root: &Path) -> Arc<UltrosStore> {
        UltrosStore::open(StoreConfig::new(root)).unwrap()
    }

    /// Seal `files` deliveries of 50 rows, continuing after `first`.
    fn deliver(store: &UltrosStore, first: i64, files: i64) {
        for n in 0..files {
            let start = first + n * 50;
            store
                .append_market((start..start + 50).map(event).collect())
                .unwrap();
            store.seal_market().unwrap();
        }
    }

    fn all(snapshot: &EventSnapshot) -> Vec<EventRecord> {
        let mut rows = Vec::new();
        let filter = EventFilter {
            streams: STREAMS,
            worlds: &[1, 2, 3],
            items: 1..=i32::MAX,
            time: 0..i64::MAX,
        };
        snapshot
            .scan(&filter, |row| {
                rows.push(row);
                Ok(())
            })
            .unwrap();
        rows.sort_unstable();
        rows
    }

    fn files(root: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(root.join("events"))
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn compact_all(store: &UltrosStore, fan_in: usize) -> usize {
        std::iter::from_fn(|| store.compact_groups(fan_in, RUN).unwrap()).count()
    }

    #[test]
    fn two_rounds_keep_every_row_and_never_break_a_running_query() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let store = open(dir.path());
        deliver(&store, 1, 11);
        let before = store.event_snapshot();
        let expected = all(&before);
        assert_eq!(expected.len(), 550);
        // Nine files make three merged files, which make one.
        assert_eq!(compact_all(&store, 3), 4);
        assert_eq!(store.market_segments(), 3);
        assert_eq!(files(dir.path()).len(), 3);
        // The earlier view still owns the removed files.
        assert_eq!(all(&before), expected);
        store.append_market(vec![event(5000)])?;
        drop(store);
        let store = open(dir.path());
        let after = store.event_snapshot();
        assert_eq!(after.verify()?, 551);
        assert_eq!(after.delivered_rows(), 551);
        let mut with_tail = expected;
        with_tail.push(event(5000));
        with_tail.sort_unstable();
        assert_eq!(all(&after), with_tail);
        assert!(store.compact_market(RUN)?.is_none());
        Ok(())
    }

    #[test]
    fn an_interrupted_removal_never_counts_a_delivery_twice() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let events = dir.path().join("events");
        let store = open(dir.path());
        deliver(&store, 1, 6);
        let expected = all(&store.event_snapshot());
        let saved: Vec<_> = files(dir.path())
            .into_iter()
            .map(|name| (fs::read(events.join(&name)).unwrap(), name))
            .collect();
        assert_eq!(compact_all(&store, 3), 2);
        let restore = |keep: usize| {
            for (bytes, name) in &saved[..keep] {
                fs::write(events.join(name), bytes).unwrap();
            }
        };
        // Stopped before removing any input, or part way through.
        for keep in [6, 2] {
            restore(keep);
            store.compact_groups(3, RUN)?;
            assert_eq!(files(dir.path()).len(), 2, "leftovers removed while live");
            assert_eq!(all(&store.event_snapshot()), expected);
        }
        drop(store);
        for keep in [6, 2] {
            restore(keep);
            fs::write(events.join(".segment-killed"), b"partial")?;
            let store = open(dir.path());
            assert_eq!(files(dir.path()).len(), 2, "leftovers removed on open");
            assert_eq!(store.event_snapshot().delivered_rows(), 300);
            assert_eq!(all(&store.event_snapshot()), expected);
        }
        // A damaged result is dropped only while all of its inputs exist.
        for name in files(dir.path()) {
            let mut bytes = fs::read(events.join(&name))?;
            bytes[1] ^= 64;
            fs::write(events.join(&name), bytes)?;
        }
        restore(1);
        assert!(UltrosStore::open(StoreConfig::new(dir.path())).is_err());
        assert!(events.join(&saved[0].1).exists(), "a good file was removed");
        restore(6);
        let store = open(dir.path());
        assert_eq!(files(dir.path()).len(), 6);
        assert_eq!(store.event_snapshot().verify()?, 300);
        assert_eq!(all(&store.event_snapshot()), expected);
        Ok(())
    }

    #[test]
    fn damaged_inputs_and_shutdown_leave_the_original_files() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let store = open(dir.path());
        deliver(&store, 1, 3);
        let original = files(dir.path());
        assert!(store.compact_groups(3, &|| true)?.is_none());
        assert_eq!(files(dir.path()), original);
        let path = dir.path().join("events").join(&original[1]);
        let intact = fs::read(&path)?;
        let mut bytes = intact.clone();
        bytes[9] ^= 64;
        fs::write(&path, bytes)?;
        assert!(store.compact_groups(3, RUN).is_err());
        assert_eq!(files(dir.path()), original);
        fs::write(&path, intact)?;
        // A failed attempt that could not be removed must not block the next.
        let mut inputs: Vec<_> = store
            .event_snapshot()
            .segments
            .iter()
            .map(|s| (s.last, s.name().unwrap()))
            .collect();
        inputs.sort();
        let inputs: Vec<_> = inputs.into_iter().map(|(_, name)| name).collect();
        let output = path.with_file_name(filename(&inputs));
        fs::write(&output, b"damaged")?;
        assert_eq!(store.compact_groups(3, RUN)?, Some(150));
        assert_eq!(files(dir.path()), [filename(&inputs)]);
        assert_eq!(store.event_snapshot().verify()?, 150);
        Ok(())
    }
}
