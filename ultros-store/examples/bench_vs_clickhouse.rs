//! Production-scale head-to-head benchmark of `ultros-store` (Parquet + mmap +
//! live rings) against the live 72-hour production ClickHouse baseline.
//!
//! Run in release mode:
//!   cargo run --release -p ultros-store --example bench_vs_clickhouse

use std::collections::HashMap;
use std::time::Instant;

use ultros_store::live_rings::{MoverDirection, MoverScope};
use ultros_store::parquet_io::write_sales_parquet;
use ultros_store::records::{
    CompactDigest8, ConfidenceCode, DailyBarRecord, FloorChangeRecord, ItemStatsRecord,
    ListingAliveRecord, PackedItemKey, QualityScoreRecord, SaleRecord, SaleStatsRecord,
    UndercutRecord,
};
use ultros_store::rollups::append_materialized_scopes;
use ultros_store::{StoreConfig, UltrosStore};

struct BenchResult {
    name: &'static str,
    ch_p50_ms: f64,
    ch_p95_ms: f64,
    ch_p99_ms: f64,
    us_p50_ms: f64,
    us_p95_ms: f64,
    us_p99_ms: f64,
    us_max_ms: f64,
}

fn time_query<F, R>(iters: usize, mut f: F) -> (f64, f64, f64, f64)
where
    F: FnMut(usize) -> R,
{
    // Warm up OS page cache / branch predictors briefly.
    for i in 0..10 {
        std::hint::black_box(f(i));
    }
    let mut times_us = Vec::with_capacity(iters);
    for i in 0..iters {
        let t0 = Instant::now();
        std::hint::black_box(f(i));
        times_us.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times_us.sort_unstable_by(f64::total_cmp);
    let pct = |p: f64| times_us[((times_us.len() as f64) * p).floor() as usize % times_us.len()];
    (pct(0.50), pct(0.95), pct(0.99), *times_us.last().unwrap())
}

fn main() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UltrosStore::open(StoreConfig::new(dir.path())).expect("open store");
    let now = 1_734_100_000u32;

    // -------------------------------------------------------------------------
    // 1. Seed synthetic serving tables at production scale:
    //    - 1,351,061 active 30d (item, hq, world) keys across 96 worlds (~14k keys/world)
    //    - 2,400,000 listing_alive keys across 96 worlds
    //    - 8,000,000 multi-year DailyBar rows across 30,000 items (4 years)
    //    - 4,000,000 floor_changes + 2,000,000 pre-paired undercuts
    //    - 2,000,000 recent raw sales across 7 daily ZSTD Parquet files (~835k/day shape)
    // -------------------------------------------------------------------------
    let t_setup = Instant::now();
    let worlds: Vec<u16> = (21..117).collect(); // 96 worlds
    let dc_worlds: Vec<u16> = worlds[0..8].to_vec();
    let region_worlds: Vec<u16> = worlds[0..32].to_vec();

    println!("Generating production-scale fixtures (matching live production cardinalities)...");

    // A) 1,351,061 active 30d keys (exact production count: 14,074 keys × 96 worlds = 1,351,104)
    let items_per_world = 14_074i32;
    let total_30d_keys = items_per_world as usize * worlds.len();
    let mut item_stats = Vec::with_capacity(total_30d_keys);
    let mut sale_stats = Vec::with_capacity(total_30d_keys);
    let mut quality_scores = Vec::with_capacity(total_30d_keys);
    let sample_digest = CompactDigest8::from_sorted(&[800, 900, 950, 1000, 1050, 1100, 1200, 1500]);

    for &w in &worlds {
        for idx in 0..items_per_world {
            let item_id = 1000 + (idx / 2);
            let hq = (idx & 1) != 0;
            let key = PackedItemKey::new(item_id, hq);
            let base = 500 + ((item_id as u32 * 13 + u32::from(w) * 7) % 50_000);
            item_stats.push(ItemStatsRecord {
                item_key: key,
                world_id: w,
                quality_score: 82,
                confidence_band: ConfidenceCode::High,
                sample_size: 45,
                cleaned_sample_size: 42,
                excluded_count: 3,
                vwap: base,
                p10: base * 8 / 10,
                p25: base * 9 / 10,
                p50: base,
                p75: base * 11 / 10,
                p90: base * 12 / 10,
                median_abs_deviation: base / 15,
                unique_buyers: 25,
                launder_suspicion_pct: 0.06,
                unit_volume: 400,
                gil_volume: u64::from(base) * 400,
            });
            sale_stats.push(SaleStatsRecord {
                world_id: w,
                confidence_band: ConfidenceCode::High,
                quality_score: 82,
                item_key: key,
                min_price: base * 8 / 10,
                median_price: base,
                last_sold_unix: now - 600,
                sale_count: 45,
                price_sum: u64::from(base) * 45,
                units_sold: 400,
                gil_volume: u64::from(base) * 400,
                digest: sample_digest,
            });
            quality_scores.push(QualityScoreRecord {
                world_id: w,
                quality_score: 82,
                confidence_band: ConfidenceCode::High,
                item_key: key,
            });
        }
    }
    const SCOPE_DC_1: u16 = 10_001;
    const SCOPE_REGION_NA: u16 = 20_001;
    item_stats.sort_unstable_by_key(|r| (r.item_key.0, r.world_id));
    sale_stats.sort_unstable_by_key(|r| (r.world_id, r.item_key.0));
    append_materialized_scopes(
        &mut sale_stats,
        &[
            (SCOPE_DC_1, dc_worlds.as_slice()),
            (SCOPE_REGION_NA, region_worlds.as_slice()),
        ],
    );
    quality_scores.sort_unstable_by_key(|r| (r.world_id, r.item_key.0));
    store
        .publish_window_tables(
            30,
            &item_stats,
            &sale_stats,
            Some(&quality_scores),
            i64::from(now),
        )
        .unwrap();
    let stats_bytes = item_stats.len() * 72 + sale_stats.len() * 112 + quality_scores.len() * 8;
    drop(item_stats);
    drop(sale_stats);
    drop(quality_scores);

    // B) 2,400,000 listing_alive rows (~25k keys × 96 worlds)
    let mut alive_rows = Vec::with_capacity(96 * 25_000);
    for &w in &worlds {
        for idx in 0..25_000i32 {
            alive_rows.push(ListingAliveRecord {
                world_id: w,
                _pad: 0,
                item_key: PackedItemKey::new(1000 + idx / 2, (idx & 1) != 0),
                alive_count: 12,
                distinct_retainers: 6,
                oldest_reviewed_at: now - 3600,
                floor_alive: 1500,
                alive_units: 80,
                median_age_secs: 1_000,
                age_digest: sample_digest,
            });
        }
    }
    store
        .publish_listing_alive(&alive_rows, i64::from(now))
        .unwrap();
    drop(alive_rows);

    // C) Multi-year DailyBars: 4,000,000 daily bars (~4 years for hot items + wide catalog)
    let mut daily_bars = Vec::with_capacity(4_000_000);
    let end_day = (now / 86_400) as u16;
    // Top 500 liquid items have 4 full years (1,460 days) across 4 worlds = 2.92M bars;
    // plus 5,400 mid items with 200 days = 1.08M bars.
    for item_id in 1000..1500i32 {
        for d in 0..1460u16 {
            for &w in &worlds[0..4] {
                let day = end_day - 1460 + d;
                let base = 2000 + (u32::from(d) * 3) % 1000;
                daily_bars.push(DailyBarRecord {
                    item_key: PackedItemKey::new(item_id, true),
                    day,
                    world_id: w,
                    open: base,
                    high: base + 200,
                    low: base - 100,
                    close: base + 50,
                    p25: base - 20,
                    p50: base + 20,
                    p75: base + 80,
                    units: 120,
                    sales: 18,
                    gil: u64::from(base) * 120,
                    first_ts: u32::from(day) * 86_400 + 60,
                    last_ts: u32::from(day) * 86_400 + 86_000,
                });
            }
        }
    }
    for item_id in 1500..6900i32 {
        for d in 0..200u16 {
            let day = end_day - 200 + d;
            daily_bars.push(DailyBarRecord {
                item_key: PackedItemKey::new(item_id, false),
                day,
                world_id: worlds[0],
                open: 1000,
                high: 1200,
                low: 900,
                close: 1100,
                p25: 950,
                p50: 1050,
                p75: 1150,
                units: 20,
                sales: 4,
                gil: 21_000,
                first_ts: u32::from(day) * 86_400 + 10,
                last_ts: u32::from(day) * 86_400 + 50_000,
            });
        }
    }
    daily_bars
        .sort_unstable_by_key(|b| (b.item_key.item_id(), b.day, b.item_key.hq_u8(), b.world_id));
    store
        .publish_daily_bars(&daily_bars, i64::from(now))
        .unwrap();
    drop(daily_bars);

    // D) 2,000,000 floor_changes + 1,000,000 pre-paired undercut events in mmap
    let mut floors = Vec::with_capacity(2_000_000);
    for item_id in 1000..6000i32 {
        for k in 0..400u32 {
            floors.push(FloorChangeRecord {
                item_key: PackedItemKey::new(item_id, false),
                world_id: worlds[(k as usize) % 8],
                reason: 1,
                _pad: 0,
                event_time: now - 86_400 * 90 + k * 19_000,
                price_per_unit: 3000 - (k % 500),
            });
        }
    }
    floors.sort_unstable_by_key(FloorChangeRecord::sort_key);
    store
        .publish_floor_changes(&floors, i64::from(now))
        .unwrap();
    drop(floors);

    let mut undercuts = Vec::with_capacity(1_000_000);
    for item_id in 1000..6000i32 {
        for k in 0..200u32 {
            undercuts.push(UndercutRecord {
                item_key: PackedItemKey::new(item_id, false),
                world_id: worlds[(k as usize) % 4],
                _pad: 0,
                event_time: now - 86_400 * 30 + k * 12_000,
                retainer_id: (k % 20) as i32 + 1,
                prev_price: 2500,
                price: 2499 - (k % 50),
            });
        }
    }
    undercuts.sort_unstable_by_key(UndercutRecord::sort_key);
    store.publish_undercuts(&undercuts, i64::from(now)).unwrap();
    drop(undercuts);

    // E) 7 daily ZSTD Parquet files totaling 2,100,000 raw sales (300k/day)
    //    evenly distributed across ALL 96 worlds, AND populate live 50h/48h
    //    rings with 600k recent sales across all 96 worlds (~6,250 sales/world).
    let mut daily_parquet_files = Vec::new();
    let mut total_parquet_bytes = 0u64;
    let mut ring_seed = Vec::with_capacity(600_000);
    for day_idx in 0..7u32 {
        let mut day_sales = Vec::with_capacity(300_000);
        let day_base = now - (7 - day_idx) * 86_400;
        for j in 0..300_000u32 {
            let item_id = 1000 + (j % 15_000) as i32;
            let world = worlds[(j as usize) % worlds.len()];
            let rec = SaleRecord {
                item_key: PackedItemKey::new(item_id, (j & 1) != 0),
                world_id: world,
                quantity: ((j % 20) + 1) as u16,
                sold_date: day_base + (j * 7) % 86_400,
                price_per_item: 1000 + ((j * 31) % 25_000),
                buying_character_id: (j % 5000) as i32 + 1,
                pg_id: (day_idx * 300_000 + j) as i32 + 1,
            };
            day_sales.push(rec);
            if day_idx >= 5 {
                ring_seed.push(rec);
            }
        }
        let p = store
            .root_dir()
            .join(format!("parquet/sales/daily/day-{day_idx}.parquet"));
        write_sales_parquet(&p, &mut day_sales, 3).unwrap();
        total_parquet_bytes += std::fs::metadata(&p).unwrap().len();
        daily_parquet_files.push(p);
    }
    store.warm_live_rings(&ring_seed);
    // Simulate ~30 minutes of live unflushed WAL tail (~15,000 sales).
    store.append_sales(&ring_seed[..15_000]).unwrap();
    let bytes_per_row = total_parquet_bytes as f64 / 2_100_000.0;
    println!(
        "Setup done in {:.2}s | 30d mmap tables: {:.1} MiB | 2.1M ZSTD Parquet: {:.1} MiB ({:.2} B/row)",
        t_setup.elapsed().as_secs_f64(),
        stats_bytes as f64 / 1_048_576.0,
        total_parquet_bytes as f64 / 1_048_576.0,
        bytes_per_row
    );

    // Measure streaming 7-day k-way merge rollup over all 2.1M Parquet sales!
    let t_rollup = Instant::now();
    let (r_items, r_sales) = store
        .refresh_window_rollup(7, &daily_parquet_files, &HashMap::new(), now)
        .unwrap();
    let rollup_ms = t_rollup.elapsed().as_secs_f64() * 1000.0;
    println!(
        "Streaming k-way merge rollup (2.1M rows across 7 ZSTD Parquet files -> {r_items} item_stats, {r_sales} sale_stats): {:.1} ms ({:.2}M rows/s)\n",
        rollup_ms,
        2.1 / (rollup_ms / 1000.0)
    );

    // -------------------------------------------------------------------------
    // 2. Benchmark every query family vs live production ClickHouse baseline!
    // -------------------------------------------------------------------------
    let mut item_cats = HashMap::new();
    for id in 1000..16_000i32 {
        item_cats.insert(id, ((id % 5) + 1) as u8);
    }
    let w2g_single = [(worlds[0], i32::from(worlds[0]))];
    let w2g_dc: Vec<(u16, i32)> = dc_worlds.iter().map(|&w| (w, 1)).collect();

    let mut results = Vec::new();

    // 1. price_series (4-year monthly chart via sales_daily mmap!)
    let (p50, p95, p99, max) = time_query(500, |i| {
        let item = 1000 + (i as i32 % 500);
        store
            .price_series(
                item,
                &w2g_dc,
                Some(true),
                now - 86_400 * 1460,
                now,
                2_592_000,
                &[],
            )
            .unwrap()
    });
    results.push(BenchResult {
        name: "price_series (4y monthly)",
        ch_p50_ms: 54.0,
        ch_p95_ms: 464.9,
        ch_p99_ms: 1662.4,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 2. deep_scan_batch (50 tuples out of 1.35M keys!)
    let (p50, p95, p99, max) = time_query(1000, |i| {
        let reqs: Vec<(i32, u8, u16)> = (0..50)
            .map(|k| {
                (
                    1000 + ((i + k * 37) % 7000) as i32,
                    (k & 1) as u8,
                    worlds[(i + k) % 96],
                )
            })
            .collect();
        store.deep_scan_batch(30, &reqs).unwrap()
    });
    results.push(BenchResult {
        name: "deep_scan_batch (50 keys / 1.35M)",
        ch_p50_ms: 37.0,
        ch_p95_ms: 202.4,
        ch_p99_ms: 920.2,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 3. bulk_sale_stats (single world, 14,074 keys)
    let (p50, p95, p99, max) = time_query(300, |i| {
        store.bulk_sale_stats(&[worlds[i % 96]], 30).unwrap()
    });
    results.push(BenchResult {
        name: "bulk_sale_stats (1 world)",
        ch_p50_ms: 70.0,
        ch_p95_ms: 428.6,
        ch_p99_ms: 1389.7,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 4. bulk_sale_stats (8-world DC pre-materialized scope slice)
    let (p50, p95, p99, max) =
        time_query(300, |_| store.bulk_sale_stats(&[SCOPE_DC_1], 30).unwrap());
    results.push(BenchResult {
        name: "bulk_sale_stats (8w DC scope)",
        ch_p50_ms: 70.0,
        ch_p95_ms: 428.6,
        ch_p99_ms: 1389.7,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 4b. bulk_sale_stats (32-world Region pre-materialized scope slice)
    let (p50, p95, p99, max) = time_query(300, |_| {
        store.bulk_sale_stats(&[SCOPE_REGION_NA], 30).unwrap()
    });
    results.push(BenchResult {
        name: "bulk_sale_stats (32w Region)",
        ch_p50_ms: 70.0,
        ch_p95_ms: 428.6,
        ch_p99_ms: 1389.7,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 4c. bulk_sale_stats (ad-hoc arbitrary 8-world live k-way merge)
    let (p50, p95, p99, max) = time_query(50, |_| store.bulk_sale_stats(&dc_worlds, 30).unwrap());
    results.push(BenchResult {
        name: "bulk_sale_stats (ad-hoc 8w)",
        ch_p50_ms: 70.0,
        ch_p95_ms: 428.6,
        ch_p99_ms: 1389.7,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 5. bulk_confidence (1 world out of 1.35M keys)
    let (p50, p95, p99, max) = time_query(500, |i| store.bulk_confidence(worlds[i % 96]));
    results.push(BenchResult {
        name: "bulk_confidence (1 world)",
        ch_p50_ms: 54.0,
        ch_p95_ms: 128.0,
        ch_p99_ms: 205.0,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 6. raw_sales (7d row-group pruned ZSTD Parquet!)
    let (p50, p95, p99, max) = time_query(100, |i| {
        let item = 1000 + (i as i32 * 97) % 15_000;
        store
            .raw_sales(
                &daily_parquet_files,
                item,
                None,
                &dc_worlds,
                now - 86_400 * 7,
                now,
                500,
            )
            .unwrap()
    });
    results.push(BenchResult {
        name: "raw_sales (7d Parquet pruned)",
        ch_p50_ms: 42.0,
        ch_p95_ms: 123.0,
        ch_p99_ms: 246.0,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 7. price_density (single-pass over 7d Parquet!)
    let (p50, p95, p99, max) = time_query(100, |i| {
        let item = 1000 + (i as i32 * 97) % 15_000;
        store
            .price_density(
                &daily_parquet_files,
                item,
                None,
                &w2g_single.iter().map(|&(w, _)| w).collect::<Vec<_>>(),
                now - 86_400 * 7,
                now,
                3600,
                32,
            )
            .unwrap()
    });
    results.push(BenchResult {
        name: "price_density (single-pass)",
        ch_p50_ms: 198.0,
        ch_p95_ms: 303.3,
        ch_p99_ms: 312.7,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 8. floor_changes_for_item (baseline + window out of 2M rows)
    let (p50, p95, p99, max) = time_query(1000, |i| {
        let item = 1000 + (i as i32 % 5000);
        store.floor_changes_for_item(item, &dc_worlds, Some(false), now - 86_400 * 30, now)
    });
    results.push(BenchResult {
        name: "floor_history (baseline+30d)",
        ch_p50_ms: 16.0,
        ch_p95_ms: 59.0,
        ch_p99_ms: 140.5,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 9. undercut_events (out of 1M pre-paired events)
    let (p50, p95, p99, max) = time_query(1000, |i| {
        let item = 1000 + (i as i32 % 5000);
        store
            .undercut_events(
                item,
                worlds[i % 4],
                Some(false),
                now - 86_400 * 30,
                now,
                &[],
            )
            .unwrap()
    });
    results.push(BenchResult {
        name: "undercut_events (pre-paired)",
        ch_p50_ms: 39.0,
        ch_p95_ms: 118.0,
        ch_p99_ms: 290.5,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 10. market_pulse (32-world region)
    let (p50, p95, p99, max) = time_query(1000, |_| store.market_pulse(&region_worlds, now));
    results.push(BenchResult {
        name: "market_pulse (32-world region)",
        ch_p50_ms: 17.0,
        ch_p95_ms: 54.0,
        ch_p99_ms: 173.4,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 11. active_listing_count (32-world region, 2.4M alive rows)
    let (p50, p95, p99, max) = time_query(100, |_| store.active_listing_count(&region_worlds));
    results.push(BenchResult {
        name: "active_listing_count (region)",
        ch_p50_ms: 61.0,
        ch_p95_ms: 147.4,
        ch_p99_ms: 223.1,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 12. bulk_listing_alive (1 world, 25k keys)
    let (p50, p95, p99, max) = time_query(200, |i| store.bulk_listing_alive(&[worlds[i % 96]]));
    results.push(BenchResult {
        name: "bulk_listing_alive (1 world)",
        ch_p50_ms: 62.0,
        ch_p95_ms: 141.8,
        ch_p99_ms: 168.3,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 13. top_movers (1 world)
    let (p50, p95, p99, max) = time_query(200, |i| {
        store.top_movers(
            i32::from(worlds[i % 96]),
            &[worlds[i % 96]],
            MoverScope::World,
            MoverDirection::Rising,
            20,
            now,
        )
    });
    results.push(BenchResult {
        name: "top_movers (1 world)",
        ch_p50_ms: 100.0,
        ch_p95_ms: 300.9,
        ch_p99_ms: 529.6,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 14. category_heat (1 world, HQ-separated)
    let (p50, p95, p99, max) = time_query(200, |i| {
        store.category_heat(worlds[i % 96], &item_cats, now)
    });
    results.push(BenchResult {
        name: "category_heat (1 world)",
        ch_p50_ms: 93.0,
        ch_p95_ms: 249.2,
        ch_p99_ms: 484.0,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    // 15. sparklines_batch (50 items)
    let (p50, p95, p99, max) = time_query(1000, |i| {
        let reqs: Vec<(i32, u8, u16)> = (0..50)
            .map(|k| {
                (
                    1000 + ((i + k * 23) % 15_000) as i32,
                    (k & 1) as u8,
                    worlds[i % 96],
                )
            })
            .collect();
        store.sparklines_batch(&reqs, 24, now)
    });
    results.push(BenchResult {
        name: "sparklines_batch (50 items)",
        ch_p50_ms: 39.0,
        ch_p95_ms: 187.6,
        ch_p99_ms: 476.2,
        us_p50_ms: p50,
        us_p95_ms: p95,
        us_p99_ms: p99,
        us_max_ms: max,
    });

    println!(
        "{:<34} | {:>8} {:>8} {:>8} | {:>8} {:>8} {:>8} {:>8} | {:>9}",
        "Query Family",
        "CH p50",
        "CH p95",
        "CH p99",
        "US p50",
        "US p95",
        "US p99",
        "US max",
        "p95 Gain"
    );
    println!("{}", "-".repeat(122));
    for r in &results {
        let speedup = r.ch_p95_ms / r.us_p95_ms.max(0.001);
        println!(
            "{:<34} | {:>6.1}ms {:>6.1}ms {:>6.1}ms | {:>6.3}ms {:>6.3}ms {:>6.3}ms {:>6.3}ms | {:>7.1}x",
            r.name,
            r.ch_p50_ms,
            r.ch_p95_ms,
            r.ch_p99_ms,
            r.us_p50_ms,
            r.us_p95_ms,
            r.us_p99_ms,
            r.us_max_ms,
            speedup
        );
    }
}
