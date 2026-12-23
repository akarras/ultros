//! Time an "all history" price chart, the largest read a page can request,
//! against a full-size store. Prints process memory after each step.
//!
//! chart_history <STORE> <NOW> <top|middle|ITEM_ID>
use std::{collections::HashMap, path::Path, time::Instant};
use ultros_store::{SaleFiles, StoreConfig, UltrosStore};

const DAY: u32 = 86_400;

fn memory(field: &str) -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with(field))?;
            line.split_whitespace().nth(1)?.parse::<f64>().ok()
        })
        .map_or(f64::NAN, |kib| kib / 1024.0)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let now: u32 = args[2].parse().unwrap();
    let store = UltrosStore::open(StoreConfig::new(Path::new(&args[1]))).unwrap();
    store.activate_sales(1).unwrap();
    store.sales_progress(Some(i64::from(now)));
    // Rank items, and each item's worlds, by sales in the last day.
    let mut items = HashMap::<i32, u64>::new();
    let mut worlds = HashMap::<(i32, u16), u64>::new();
    let mut sales = store.sales_for_window(now - DAY, now).unwrap();
    while let Some(sale) = sales.next_record().unwrap() {
        *items.entry(sale.item_key.item_id()).or_default() += 1;
        *worlds
            .entry((sale.item_key.item_id(), sale.world_id))
            .or_default() += 1;
    }
    let mut ranked: Vec<_> = items.into_iter().map(|(id, n)| (n, id)).collect();
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    let item = match args[3].as_str() {
        "top" => ranked[0].1,
        "middle" => ranked[ranked.len() / 2].1,
        id => id.parse().unwrap(),
    };
    let mut worlds: Vec<_> = worlds
        .into_iter()
        .filter(|((id, _), _)| *id == item)
        .map(|((_, world), n)| (n, world))
        .collect();
    worlds.sort_unstable_by(|a, b| b.cmp(a));
    println!("item {item}, {:.0} MiB before", memory("RssAnon:"));
    let start = Instant::now();
    store.warm_sale_footers().unwrap();
    println!("  footers {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
    for count in [1, 32] {
        let group: Vec<(u16, i32)> = worlds.iter().take(count).map(|w| (w.1, 1)).collect();
        // The web server asks for 30-day bars, then narrows once it knows the
        // span the data covers. Then the same page again, from the cache.
        // The last one is the common 90-day chart of daily bars.
        for (label, days, history) in [
            ("cold", 30, 365 * 12),
            ("narrow", 7, 365 * 12),
            ("warm", 7, 365 * 12),
            ("quarter", 1, 90),
        ] {
            let start = Instant::now();
            let bars = store
                .price_series(
                    item,
                    &group,
                    None,
                    now - history * DAY,
                    now,
                    days * DAY,
                    SaleFiles::Live,
                )
                .unwrap();
            println!(
                "  {count:2} worlds {label:7} {:8.1} ms  {:4} bars from {:9} sales  peak {:.0} MiB resident",
                start.elapsed().as_secs_f64() * 1e3,
                bars.len(),
                bars.iter().map(|b| b.sales).sum::<u64>(),
                memory("VmHWM:"),
            );
        }
    }
}
