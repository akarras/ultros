//! The last floor of every item and world before a midnight. A window needs the
//! floor that was in force when it starts, however old that floor is. Without
//! this file, each window would read every floor change ever stored.
//!
//! It is only a cache. Of the floors a reader sees, the latest counts, so
//! reading one twice does no harm. A sealed file that the cache does not know
//! is therefore read in full, which covers late deliveries and merged files.
use super::*;
use std::sync::MutexGuard;

const DAY: i64 = 86_400;
const DIR: &str = "floors";
/// Files of another version have another prefix, and are removed. Those named
/// `floors-` had lost the order of changes within a second.
const PREFIX: &str = "last-";

pub struct FloorBase {
    before: u32,
    covers: HashSet<String>,
    segment: Segment,
}

impl FloorBase {
    fn open(path: &Path) -> Result<Self, StoreError> {
        let segment = Segment::open(path)?;
        let Origin::Floors { before, covers } = &segment.origin else {
            return Err(invalid("unexpected file in the floor cache"));
        };
        Ok(Self {
            before: *before,
            covers: covers.iter().cloned().collect(),
            segment,
        })
    }

    fn knows(&self, segment: &Segment) -> bool {
        self.covers.contains(&segment.identity())
            || matches!(&segment.origin, Origin::Merged { inputs, .. }
                if inputs.iter().all(|name| self.covers.contains(name)))
    }

    pub(super) fn add_weights(&self, worlds: &[u16], weights: &mut BTreeMap<i32, u64>) {
        self.segment
            .item_weights(&[FLOORS], worlds, 0, i64::MAX, weights);
    }

    /// The imported history is the one file that an operator can replace.
    fn matches(&self, snapshot: &EventSnapshot) -> bool {
        let history: HashSet<_> = snapshot
            .segments
            .iter()
            .filter(|s| s.level().is_none())
            .map(|s| s.identity())
            .collect();
        self.covers
            .iter()
            .filter(|name| name.starts_with(segment::HISTORY))
            .all(|name| history.contains(name))
    }
}

/// One cached file per window length.
#[derive(Default)]
pub(super) struct FloorBases {
    loaded: bool,
    by_days: BTreeMap<u16, Arc<FloorBase>>,
}

impl EventSnapshot {
    fn floor_worlds(&self) -> Vec<u16> {
        self.coverage
            .keys()
            .filter_map(|&(stream, world)| (stream == FLOORS).then_some(world))
            .collect()
    }

    /// Visit the last floor before `base`, and every later one before `to`.
    /// Without a base, visit every floor before `to`.
    pub fn scan_floors(
        &self,
        base: Option<&FloorBase>,
        worlds: &[u16],
        items: RangeInclusive<i32>,
        to: i64,
        mut visit: impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let filter = |from: i64| EventFilter {
            streams: &[FLOORS],
            worlds,
            items: items.clone(),
            time: from..to,
        };
        let Some(base) = base.filter(|b| i64::from(b.before) <= to) else {
            return self.scan(&filter(0), visit);
        };
        let (all, recent) = (filter(0), filter(i64::from(base.before)));
        let all = segment::Selection::new(&all);
        let recent = segment::Selection::new(&recent);
        let mut reader = segment::Reader::new()?;
        base.segment.scan(&all, &mut reader, &mut visit)?;
        for segment in &self.segments {
            let selection = if base.knows(segment) { &recent } else { &all };
            segment.scan(selection, &mut reader, &mut visit)?;
        }
        self.scan_tail(&filter(0), visit)
    }
}

fn build(
    dir: &Path,
    days: u16,
    snapshot: &EventSnapshot,
    seed: Option<&FloorBase>,
    before: u32,
) -> Result<FloorBase, StoreError> {
    let worlds = snapshot.floor_worlds();
    let mut covers: Vec<_> = snapshot.segments.iter().map(|s| s.identity()).collect();
    covers.sort_unstable();
    let mut builder = Builder::new(dir, Origin::Floors { before, covers })?;
    let from = seed.map_or(0, |s| i64::from(s.before));
    let to = i64::from(before);
    for items in snapshot.item_ranges(&[FLOORS], &worlds, from, to, seed) {
        let mut latest = BTreeMap::new();
        snapshot.scan_floors(seed, &worlds, items, to, |row| {
            // Keep the ID. A file that the cache does not know may have
            // another floor of the same second.
            let current = latest.entry((row.key, row.world)).or_insert(row);
            if row.floor_order() > current.floor_order() {
                *current = row;
            }
            Ok(())
        })?;
        let mut rows = latest.into_values();
        loop {
            let block: Vec<_> = rows.by_ref().take(segment::MAX_BLOCK).collect();
            if block.is_empty() {
                break;
            }
            builder.add(&block)?;
        }
    }
    let path = dir.join(format!("{PREFIX}{days}-{before}.market"));
    match fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    builder.publish(&path)?;
    FloorBase::open(&path)
}

impl UltrosStore {
    fn floor_bases(&self) -> Result<(PathBuf, MutexGuard<'_, FloorBases>), StoreError> {
        let dir = self.root_dir().join(DIR);
        let mut bases = self.events.floors.lock().unwrap_or_else(|e| e.into_inner());
        if !bases.loaded {
            fs::create_dir_all(&dir)?;
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                let days = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix(PREFIX)?.split_once('-')?.0.parse().ok());
                let base = days.and_then(|days: u16| {
                    let base = FloorBase::open(&path).ok()?;
                    base.segment.verify().ok()?;
                    Some((days, base))
                });
                match base {
                    Some((days, base)) => {
                        bases.by_days.insert(days, Arc::new(base));
                    }
                    // Unfinished, damaged or from another version. Rebuild it.
                    None => fs::remove_file(&path)?,
                }
            }
            bases.loaded = true;
        }
        Ok((dir, bases))
    }

    /// The floors in force at the last midnight before `from`, for windows of
    /// `days`. Moving forward by a day reads a day of floors. The first call
    /// on a new store reads all of them. `None` if there is no earlier floor.
    pub fn floor_base(
        &self,
        snapshot: &EventSnapshot,
        days: u16,
        from: i64,
    ) -> Result<Option<Arc<FloorBase>>, StoreError> {
        let Ok(before) = u32::try_from(from - from.rem_euclid(DAY)) else {
            return Ok(None);
        };
        if !snapshot
            .coverage
            .iter()
            .any(|(&(stream, _), span)| stream == FLOORS && span.first < before)
        {
            return Ok(None);
        }
        let (dir, mut bases) = self.floor_bases()?;
        bases.by_days.retain(|_, base| base.matches(snapshot));
        if let Some(base) = bases.by_days.get(&days)
            && base.before == before
        {
            return Ok(Some(base.clone()));
        }
        // Any earlier moment will do as a start, whatever window it was for.
        let seed = bases
            .by_days
            .values()
            .filter(|base| base.before <= before)
            .max_by_key(|base| base.before)
            .cloned();
        let base = match build(&dir, days, snapshot, seed.as_deref(), before) {
            // The start may be damaged. The event files have every floor.
            Err(_) if seed.is_some() => {
                bases.by_days.clear();
                build(&dir, days, snapshot, None, before)?
            }
            built => built?,
        };
        let base = Arc::new(base);
        bases.by_days.insert(days, base.clone());
        let live: HashSet<_> = bases.by_days.values().map(|b| &b.segment.path).collect();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if !live.contains(&path) {
                fs::remove_file(path)?;
            }
        }
        Ok(Some(base))
    }

    /// Call when a query that used the cache fails, in case the cache is
    /// damaged. The next window builds a new one from the event files.
    pub fn discard_floor_bases(&self) -> Result<(), StoreError> {
        let (dir, mut bases) = self.floor_bases()?;
        bases.by_days.clear();
        for entry in fs::read_dir(&dir)? {
            fs::remove_file(entry?.path())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoreConfig;

    const ITEMS: RangeInclusive<i32> = 1..=i32::MAX;

    fn floor(id: i64, item: i64, at: i64) -> EventRecord {
        let event = MarketEvent::Floor {
            at,
            world: (id % 3 + 1) as i32,
            item: item as i32,
            hq: id % 2 == 0,
            // Repeated times with different prices exercise the tie rule.
            price: (id * 31 % 17) as i32,
            reason: 1,
        };
        EventRecord::new(id, &event).unwrap()
    }

    type Window = BTreeMap<(i32, bool, i32, i64), (u32, i64, std::cmp::Reverse<i32>)>;

    /// The floor in force at `from`, and every change after it before `to`.
    fn window(
        snapshot: &EventSnapshot,
        base: Option<&FloorBase>,
        worlds: &[u16],
        (from, to): (i64, i64),
    ) -> Window {
        let mut found = Window::new();
        snapshot
            .scan_floors(base, worlds, ITEMS, to, |row| {
                let MarketEvent::Floor {
                    at,
                    world,
                    item,
                    hq,
                    ..
                } = row.event()?
                else {
                    panic!("wrong stream");
                };
                let candidate = row.floor_order();
                let current = found
                    .entry((item, hq, world, at.max(from)))
                    .or_insert(candidate);
                *current = (*current).max(candidate);
                Ok(())
            })
            .unwrap();
        found
    }

    fn files(root: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(root.join(DIR))
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_cached_start_never_changes_a_window() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let open = || UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let mut store = open();
        let mut id = 0;
        let mut compared = 0;
        // Twelve deliveries a day. Every fifth row arrives up to 4 days late.
        // Those are rare items. For a busy one, a newer floor would hide it.
        for part in 0..72i64 {
            let now = 10 * DAY + part * DAY / 12;
            let rows = (0..40)
                .map(|n| {
                    id += 1;
                    let (item, late) = if n % 5 == 0 {
                        (100 + id / 5 % 41, id / 5 % 5 * DAY)
                    } else {
                        (id * 7 % 11 + 1, 0)
                    };
                    floor(id, item, now - late - n % 4 * 600)
                })
                .collect();
            store.append_market(rows)?;
            if part % 4 != 3 {
                store.seal_market()?;
            }
            while store.compact_groups(5, &|| false)?.is_some() {}
            if part % 7 == 6 {
                drop(store);
                store = open();
            }
            for days in [1, 3] {
                let snapshot = store.event_snapshot();
                let range = (now - i64::from(days) * DAY, now + 1);
                let base = store.floor_base(&snapshot, days, range.0)?;
                for worlds in [&[2][..], &[1, 2, 3]] {
                    let expected = window(&snapshot, None, worlds, range);
                    assert_eq!(
                        window(&snapshot, base.as_deref(), worlds, range),
                        expected,
                        "part {part}, {days} days"
                    );
                    compared += usize::from(base.is_some() && !expected.is_empty());
                }
            }
        }
        assert!(compared > 180, "{compared}");
        assert_eq!(files(dir.path()).len(), 2, "older files are removed");
        Ok(())
    }

    /// A board often sells out and gets a new listing within one second. The
    /// cheaper of the two would be the empty board.
    #[test]
    fn the_last_recorded_floor_of_a_second_counts() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(dir.path()))?;
        let at = 10 * DAY - 1;
        let floor = |id, item, price| {
            let event = MarketEvent::Floor {
                at,
                world: 1,
                item,
                hq: false,
                price,
                reason: 1,
            };
            EventRecord::new(id, &event).unwrap()
        };
        // Item 1 ends with a listing, item 2 without. IDs 4 and 5 arrive after
        // the cache was built. One is older than what the cache has.
        store.append_market(vec![floor(2, 1, 350), floor(1, 1, 0), floor(6, 2, 0)])?;
        store.seal_market()?;
        let range = (10 * DAY, 11 * DAY);
        let prices = |store: &UltrosStore| {
            let snapshot = store.event_snapshot();
            let base = store.floor_base(&snapshot, 1, range.0).unwrap().unwrap();
            let cached = window(&snapshot, Some(&base), &[1], range);
            assert_eq!(cached, window(&snapshot, None, &[1], range));
            cached
                .into_values()
                .map(|(_, id, price)| (id, price.0))
                .collect::<Vec<_>>()
        };
        assert_eq!(prices(&store), [(2, 350), (6, 0)]);
        store.append_market(vec![floor(4, 1, 400), floor(5, 2, 20)])?;
        assert_eq!(prices(&store), [(4, 400), (6, 0)]);
        store.seal_market()?;
        assert_eq!(prices(&store), [(4, 400), (6, 0)]);
        Ok(())
    }

    /// The board is read, then a listing changes, then the older board is
    /// recorded. All within the second that the read is stamped with.
    #[test]
    fn a_resync_never_replaces_a_change_of_the_same_second() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(dir.path()))?;
        let at = 10 * DAY - 1;
        let floor = |id, at, item, price, reason| {
            let event = MarketEvent::Floor {
                at,
                world: 1,
                item,
                hq: false,
                price,
                reason,
            };
            EventRecord::new(id, &event).unwrap()
        };
        store.append_market(vec![
            // Cheaper than what was read, and more expensive.
            floor(1, at, 1, 20_005, 1),
            floor(2, at, 2, 500, 2),
            floor(3, at, 1, 21_420, 3),
            floor(4, at, 2, 400, 3),
            // Nothing changed here, and an earlier change was missed.
            floor(5, at - 1, 3, 70, 1),
            floor(6, at, 3, 80, 3),
        ])?;
        let check = || {
            let snapshot = store.event_snapshot();
            let base = store.floor_base(&snapshot, 1, 10 * DAY).unwrap().unwrap();
            let range = (10 * DAY, 11 * DAY);
            for base in [None, Some(&*base)] {
                let floors = window(&snapshot, base, &[1], range);
                let prices = floors.into_values().map(|(.., price)| price.0);
                assert_eq!(prices.collect::<Vec<_>>(), [20_005, 500, 80]);
            }
        };
        check();
        store.seal_market()?;
        check();
        Ok(())
    }

    /// Files from before that rule may have the wrong floor.
    #[test]
    fn a_cache_from_another_version_is_removed() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let open = || UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let store = open();
        store.append_market(vec![floor(1, 1, 5)])?;
        store.seal_market()?;
        store.floor_base(&store.event_snapshot(), 1, DAY)?.unwrap();
        drop(store);
        let current = files(dir.path());
        let path = dir.path().join(DIR).join(&current[0]);
        fs::rename(&path, path.with_file_name("floors-1-86400.market"))?;
        let store = open();
        store.floor_base(&store.event_snapshot(), 1, DAY)?.unwrap();
        assert_eq!(files(dir.path()), current);
        Ok(())
    }

    #[test]
    fn a_damaged_or_unfinished_cache_is_rebuilt() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let open = || UltrosStore::open(StoreConfig::new(dir.path())).unwrap();
        let store = open();
        store.append_market((1..400).map(|i| floor(i, i % 90 + 1, i * 3_600)).collect())?;
        store.seal_market()?;
        let range = (12 * DAY, 13 * DAY);
        let expected = window(&store.event_snapshot(), None, &[1, 2, 3], range);
        let check = |store: &UltrosStore| {
            let snapshot = store.event_snapshot();
            let base = store.floor_base(&snapshot, 1, range.0).unwrap().unwrap();
            assert_eq!(window(&snapshot, Some(&base), &[1, 2, 3], range), expected);
        };
        check(&store);
        let names = files(dir.path());
        assert_eq!(names.len(), 1);
        let path = dir.path().join(DIR).join(&names[0]);
        let intact = fs::read(&path)?;
        store.discard_floor_bases()?;
        assert!(files(dir.path()).is_empty());
        check(&store);
        drop(store);
        let mut damaged = intact.clone();
        damaged[9] ^= 64;
        fs::write(&path, &damaged)?;
        fs::write(path.with_file_name(".segment-killed"), b"partial")?;
        let store = open();
        check(&store);
        assert_eq!(files(dir.path()), names);
        assert_eq!(fs::read(&path)?, intact);
        // Damaged while in use, just before the next day is built from it.
        fs::write(&path, &damaged)?;
        let snapshot = store.event_snapshot();
        let next = (range.0 + DAY, range.1 + DAY);
        let base = store.floor_base(&snapshot, 1, next.0)?;
        assert_eq!(
            window(&snapshot, base.as_deref(), &[1, 2, 3], next),
            window(&snapshot, None, &[1, 2, 3], next)
        );
        assert_eq!(files(dir.path()).len(), 1);
        Ok(())
    }
}
