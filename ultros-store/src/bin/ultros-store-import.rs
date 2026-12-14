//! `ultros-store-import` — Cold Parquet archive builder, verifier, and rollup
//! seeder for `ultros-store`.
//!
//! Subcommands:
//!   export-sql    --year <YYYY>
//!   import-parquet --store-dir <DIR> --year <YYYY> <INPUT.parquet...>
//!   build-rollups --store-dir <DIR> [--now <UNIX>]
//!   verify        --store-dir <DIR>

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use ultros_store::archive::{import_external_parquet_to_year_archive, read_manifest, sha256_file};
use ultros_store::{SUPPORTED_WINDOWS, StoreConfig, UltrosStore};

fn usage() {
    eprintln!(
        "Usage:
  ultros-store-import export-sql --year <YYYY>
  ultros-store-import import-parquet --store-dir <DIR> --year <YYYY> [--zstd-level <1..19>] <INPUT.parquet...>
  ultros-store-import build-rollups --store-dir <DIR> [--now <UNIX>]
  ultros-store-import verify --store-dir <DIR>"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        usage();
        return ExitCode::FAILURE;
    };
    let rest = &args[1..];
    let res = match cmd {
        "export-sql" => cmd_export_sql(rest),
        "import-parquet" => cmd_import_parquet(rest),
        "build-rollups" => cmd_build_rollups(rest),
        "verify" => cmd_verify(rest),
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        other => Err(format!("unknown subcommand '{other}'")),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_export_sql(args: &[String]) -> Result<(), String> {
    let mut year: Option<i32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--year" => {
                i += 1;
                year = Some(
                    args.get(i)
                        .ok_or("--year requires a value")?
                        .parse::<i32>()
                        .map_err(|e| format!("invalid --year: {e}"))?,
                );
            }
            other => return Err(format!("unexpected arg '{other}'")),
        }
        i += 1;
    }
    let y = year.ok_or("missing --year <YYYY>")?;
    if !(1970..=2105).contains(&y) {
        return Err("export requires a complete year in the ClickHouse DateTime range".into());
    }
    println!(
        "-- 1. Export year {y} deduplicated from ClickHouse into raw Parquet:
SELECT
    item_id,
    hq,
    world_id,
    toUnixTimestamp(sold_date) AS sold_date,
    pg_id,
    price_per_item,
    quantity,
    buying_character_id
FROM ultros.sales FINAL
WHERE sold_date >= toDateTime('{y}-01-01 00:00:00', 'UTC')
  AND sold_date <  toDateTime('{next}-01-01 00:00:00', 'UTC')
ORDER BY item_id, hq, world_id, sold_date, pg_id
INTO OUTFILE 'raw-sales-{y}.parquet'
SETTINGS output_format_parquet_compression_method = 'zstd'
FORMAT Parquet;

-- 2. Verify exact row count against PostgreSQL sale_history:
SELECT count(*) FROM sale_history
WHERE sold_date >= TIMESTAMP '{y}-01-01 00:00:00'
  AND sold_date <  TIMESTAMP '{next}-01-01 00:00:00';

-- 3. Canonicalize into ZSTD + DELTA_BINARY_PACKED + 1,024-row Page-Index archive + manifest.json:
-- ultros-store-import import-parquet --store-dir data/ultros-store --year {y} raw-sales-{y}.parquet",
        next = y + 1
    );
    Ok(())
}

fn cmd_import_parquet(args: &[String]) -> Result<(), String> {
    let mut store_dir: Option<PathBuf> = None;
    let mut year: Option<i32> = None;
    let mut zstd_level: i32 = 3;
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--store-dir" => {
                i += 1;
                store_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--store-dir requires a path")?,
                ));
            }
            "--year" => {
                i += 1;
                year = Some(
                    args.get(i)
                        .ok_or("--year requires a value")?
                        .parse::<i32>()
                        .map_err(|e| format!("invalid --year: {e}"))?,
                );
            }
            "--zstd-level" => {
                i += 1;
                zstd_level = args
                    .get(i)
                    .ok_or("--zstd-level requires a value")?
                    .parse::<i32>()
                    .map_err(|e| format!("invalid --zstd-level: {e}"))?;
            }
            path => inputs.push(PathBuf::from(path)),
        }
        i += 1;
    }
    let dir = store_dir.ok_or("missing --store-dir <DIR>")?;
    let y = year.ok_or("missing --year <YYYY>")?;
    if inputs.is_empty() {
        return Err("provide at least one input .parquet path".into());
    }
    let archive_dir = dir.join("parquet/sales/archive");
    let t0 = Instant::now();
    let entry = import_external_parquet_to_year_archive(&archive_dir, y, &inputs, zstd_level)
        .map_err(|e| e.to_string())?;
    let bpr = if entry.row_count > 0 {
        entry.bytes as f64 / entry.row_count as f64
    } else {
        0.0
    };
    println!(
        "Archived {} in {:.2}s: {} rows, {:.2} MiB ({:.2} B/row), sha256={}",
        entry.filename,
        t0.elapsed().as_secs_f64(),
        entry.row_count,
        entry.bytes as f64 / 1_048_576.0,
        bpr,
        entry.sha256
    );
    Ok(())
}

fn cmd_build_rollups(args: &[String]) -> Result<(), String> {
    let mut store_dir: Option<PathBuf> = None;
    let mut now_unix: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--store-dir" => {
                i += 1;
                store_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--store-dir requires a path")?,
                ));
            }
            "--now" => {
                i += 1;
                now_unix = Some(
                    args.get(i)
                        .ok_or("--now requires a unix timestamp")?
                        .parse::<u32>()
                        .map_err(|e| format!("invalid --now: {e}"))?,
                );
            }
            other => return Err(format!("unexpected arg '{other}'")),
        }
        i += 1;
    }
    let dir = store_dir.ok_or("missing --store-dir <DIR>")?;
    let now = now_unix.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .min(u64::from(u32::MAX)) as u32
    });
    let store = UltrosStore::open(StoreConfig::new(&dir)).map_err(|e| e.to_string())?;
    let all_files = store.all_sales_parquet_files().map_err(|e| e.to_string())?;
    if all_files.is_empty() {
        return Err(format!(
            "no sales Parquet files found under {}",
            dir.display()
        ));
    }
    let t0 = Instant::now();
    let daily_bars = store
        .refresh_daily_bars(&all_files, i64::from(now))
        .map_err(|e| e.to_string())?;
    println!(
        "Built sales_daily ({daily_bars} bars) in {:.2}s",
        t0.elapsed().as_secs_f64()
    );
    let vendor_prices: HashMap<i32, u32> = HashMap::new();
    for window_days in SUPPORTED_WINDOWS {
        let tw = Instant::now();
        let (items, sales) = store
            .refresh_window_rollup(window_days, &all_files, &vendor_prices, now)
            .map_err(|e| e.to_string())?;
        println!(
            "Built {window_days}d window ({items} item_stats, {sales} sale_stats) in {:.2}s",
            tw.elapsed().as_secs_f64()
        );
    }
    Ok(())
}

fn cmd_verify(args: &[String]) -> Result<(), String> {
    let mut store_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--store-dir" => {
                i += 1;
                store_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--store-dir requires a path")?,
                ));
            }
            other => return Err(format!("unexpected arg '{other}'")),
        }
        i += 1;
    }
    let dir = store_dir.ok_or("missing --store-dir <DIR>")?;
    let archive_dir = dir.join("parquet/sales/archive");
    let manifest = read_manifest(&archive_dir).map_err(|e| e.to_string())?;
    if manifest.entries.is_empty() {
        return Err("no archived years found in manifest.json".into());
    }
    let mut total_rows = 0u64;
    let mut total_bytes = 0u64;
    for entry in &manifest.entries {
        if entry.filename != format!("sales-{}.parquet", entry.year)
            || !ultros_store::archive::is_valid_archive_filename(&entry.filename)
            || entry.row_count == 0
        {
            return Err(format!("invalid archive entry for {}", entry.year));
        }
        let path = archive_dir.join(&entry.filename);
        let actual_bytes = std::fs::metadata(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len();
        if actual_bytes != entry.bytes {
            return Err(format!(
                "{}: size mismatch (manifest {} != actual {actual_bytes})",
                entry.filename, entry.bytes
            ));
        }
        let actual_sha = sha256_file(&path).map_err(|e| e.to_string())?;
        if actual_sha != entry.sha256 {
            return Err(format!(
                "{}: sha256 mismatch (manifest {} != actual {actual_sha})",
                entry.filename, entry.sha256
            ));
        }
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let builder = ParquetRecordBatchReaderBuilder::try_new(file).map_err(|e| e.to_string())?;
        let actual_rows: u64 = builder
            .metadata()
            .row_groups()
            .iter()
            .map(|rg| rg.num_rows() as u64)
            .sum();
        if actual_rows != entry.row_count {
            return Err(format!(
                "{}: row count mismatch (manifest {} != actual {actual_rows})",
                entry.filename, entry.row_count
            ));
        }
        total_rows += actual_rows;
        total_bytes += actual_bytes;
        println!(
            "OK {} | {} rows | {:.2} MiB | sha256={}",
            entry.filename,
            actual_rows,
            actual_bytes as f64 / 1_048_576.0,
            &actual_sha[..16]
        );
    }
    println!(
        "Verified {} archive file(s): {} total rows, {:.2} MiB",
        manifest.entries.len(),
        total_rows,
        total_bytes as f64 / 1_048_576.0
    );
    Ok(())
}
