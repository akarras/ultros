//! Replay an imported event sample as consecutive live days, sealed like the
//! market worker does, then compare memory, startup and reads before and
//! after merging the sealed files.
//!
//! market_retention <IMPORTED_STORE> <EMPTY_DIR> [DAYS]
use std::{ops::Range, path::Path, time::Instant};
use ultros_api_types::market_event::MarketEvent;
use ultros_store::{
    StoreConfig, UltrosStore,
    events::{EventFilter, EventRecord, FLOORS, LISTINGS, RECEIPTS, STREAMS},
};

const SEAL_ROWS: usize = 65_536;
const DAY: i64 = 86_400;
const START: i64 = 1_790_000_000;
/// Spread the sample's narrow item range over the marketable item range.
const SPREAD: i32 = 20;

fn anon_mib() -> f64 {
    std::fs::read_to_string("/proc/self/smaps_rollup")
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with("Anonymous:"))?;
            line.split_whitespace().nth(1)?.parse::<f64>().ok()
        })
        .map_or(f64::NAN, |kib| kib / 1024.0)
}

fn relocate(event: &mut MarketEvent, t: i64, salt: i64) {
    match event {
        MarketEvent::Listing { at, item, .. }
        | MarketEvent::Receipt { at, item, .. }
        | MarketEvent::SaleReplay { at, item, .. }
        | MarketEvent::Floor { at, item, .. } => {
            *at = t;
            *item =
                *item % 1750 + 1 + 1750 * (salt.wrapping_mul(2_654_435_761) >> 7) as i32 % SPREAD;
            *item = (*item).max(1);
        }
        MarketEvent::Anchor { at, .. } => *at = t,
    }
}

fn read(store: &UltrosStore, label: &str, streams: &[u8], items: Range<i32>, time: Range<i64>) {
    let snapshot = store.event_snapshot();
    let worlds: Vec<u16> = snapshot
        .coverage
        .keys()
        .filter(|k| k.0 == FLOORS)
        .map(|k| k.1)
        .take(32)
        .collect();
    let filter = EventFilter {
        streams,
        worlds: &worlds,
        items: items.start..=items.end - 1,
        time,
    };
    let mut times = Vec::new();
    let mut rows = 0;
    for _ in 0..3 {
        rows = 0u64;
        let start = Instant::now();
        snapshot
            .scan(&filter, |_| {
                rows += 1;
                Ok(())
            })
            .unwrap();
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(f64::total_cmp);
    println!("  {label}: {:.1} ms median, {rows} rows", times[1]);
}

/// Measure in a new process. Memory freed by the replay would otherwise be
/// reused and hide the size of the indexes.
fn fresh_report(root: &Path, days: i64) {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--report".as_ref(), root.as_os_str()])
        .arg(days.to_string())
        .status()
        .unwrap();
    assert!(status.success());
}

fn report(root: &Path, days: i64) {
    let before = anon_mib();
    let start = Instant::now();
    let store = UltrosStore::open(StoreConfig::new(root)).unwrap();
    println!(
        "  {} files, opened in {:.0} ms, {:.1} MiB of indexes",
        store.market_segments(),
        start.elapsed().as_secs_f64() * 1e3,
        anon_mib() - before
    );
    let end = START + days * DAY;
    read(
        &store,
        "one item, 32 worlds, all floors",
        &[FLOORS],
        500..501,
        0..end,
    );
    read(
        &store,
        "one item, 32 worlds, last day of listings",
        &[LISTINGS],
        500..501,
        end - DAY..end,
    );
    read(
        &store,
        "all items, 32 worlds, last day",
        &[LISTINGS, RECEIPTS, FLOORS],
        1..i32::MAX,
        end - DAY..end,
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (source, dest) = (Path::new(&args[1]), Path::new(&args[2]));
    let days: i64 = args.get(3).map_or(3, |d| d.parse().unwrap());
    if args[1] == "--report" {
        return report(dest, days);
    }
    {
        let store = UltrosStore::open(StoreConfig::new(source)).unwrap();
        let snapshot = store.event_snapshot();
        let worlds: Vec<u16> = (1..u16::MAX).collect();
        let mut sample = Vec::new();
        let filter = EventFilter {
            streams: STREAMS,
            worlds: &worlds,
            items: 0..=i32::MAX,
            time: 0..i64::MAX,
        };
        snapshot
            .scan(&filter, |row| {
                sample.push(row);
                Ok(())
            })
            .unwrap();
        // Interleave streams and worlds, as arrival order does.
        let n = sample.len() as i64;
        let step = 1_000_003 % n;
        let out = UltrosStore::open(StoreConfig::new(dest)).unwrap();
        let start = Instant::now();
        let mut id = 0i64;
        for day in 0..days {
            let mut batch = Vec::with_capacity(SEAL_ROWS);
            for i in 0..n {
                let mut event = sample[(i * step % n) as usize].event().unwrap();
                id += 1;
                relocate(&mut event, START + day * DAY + i * DAY / n, id);
                batch.push(EventRecord::new(id, &event).unwrap());
                if batch.len() == SEAL_ROWS || i + 1 == n {
                    out.append_market(std::mem::take(&mut batch)).unwrap();
                    out.seal_market().unwrap();
                }
            }
        }
        println!(
            "{days} days, {id} events sealed in {:.0} s",
            start.elapsed().as_secs_f64()
        );
    }
    println!("before:");
    fresh_report(dest, days);
    let base = anon_mib();
    let store = UltrosStore::open(StoreConfig::new(dest)).unwrap();
    let start = Instant::now();
    let (mut rounds, mut rows, mut slowest) = (0, 0, 0.0f64);
    loop {
        let t = Instant::now();
        let Some(n) = store.compact_market(&|| false).unwrap() else {
            break;
        };
        rounds += 1;
        rows += n;
        slowest = slowest.max(t.elapsed().as_secs_f64());
    }
    println!(
        "merged {rows} rows in {rounds} rounds, {:.0} s total, slowest {slowest:.1} s, {:.0} MiB above baseline at the end",
        start.elapsed().as_secs_f64(),
        anon_mib() - base
    );
    drop(store);
    println!("after:");
    fresh_report(dest, days);
}
