//! `ultros-store-import` — Cold Parquet archive builder, verifier, and rollup
//! seeder for `ultros-store`.
//!
//! Loading a live server (see the native store rollout plan):
//!   history-sql, import-history, install, copy-store, certify-history
//!
//! Moving to a server without ClickHouse:
//!   new-server-sql
//!
//! After restoring a store from a backup older than PostgreSQL:
//!   catch-up-sql
//!
//! Other subcommands:
//!   postgres-sql --year <YYYY>
//!   import-postgres --store-dir <DIR> --year <YYYY> < psql-output
//!   reconcile-postgres --store-dir <DIR> --year <YYYY> < psql-output
//!   export-sql    --year <YYYY>
//!   import-parquet --store-dir <DIR> --year <YYYY> <INPUT.parquet...>
//!   build-rollups --store-dir <DIR> [--now <UNIX>]
//!   verify        --store-dir <DIR>

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ultros_store::archive::{
    import_external_parquet_to_year_archive, postgres, read_manifest, verify_entry,
};
use ultros_store::{SUPPORTED_WINDOWS, StoreConfig, UltrosStore};

fn usage() {
    eprintln!(
        "Load a live server:
  ultros-store-import history-sql --from <YYYY> --through <YYYY> | psql -Xq > history.tsv
  ultros-store-import import-history --store-dir <NEW_DIR> [--zstd-level <1..19>] < history.tsv
  ultros-store-import install --input <PREPARED_DIR> --store-dir <LIVE_DIR> [--wait <SECONDS>]
  ultros-store-import copy-store --store-dir <LIVE_DIR> --output <NEW_DIR> [--wait <SECONDS>]
  ultros-store-import certify-history --store-dir <COPY_DIR> < history.tsv

Prepare the database of a new server without ClickHouse:
  ultros-store-import new-server-sql --store-dir <COPY_DIR> --days <N> | psql -Xq

When the worker refuses a restored store because PostgreSQL is ahead of it:
  ultros-store-import catch-up-sql --store-dir <DIR> | psql -Xq

Everything else:
  ultros-store-import postgres-sql --year <YYYY> | psql -Xq > sales.tsv
  ultros-store-import snapshot-sql --year <YYYY> | psql -Xq > frozen.tsv
  ultros-store-import postgres-live-sql --year <YYYY> | psql -Xq > bound.tsv
  ultros-store-import merge-snapshot --store-dir <DIR> --year <YYYY> < snapshot.tsv
  ultros-store-import reconcile-snapshot --store-dir <DIR> --year <YYYY> < frozen.tsv
  ultros-store-import import-postgres --store-dir <DIR> --year <YYYY> [--zstd-level <1..19>] < sales.tsv
  ultros-store-import reconcile-postgres --store-dir <DIR> --year <YYYY> < sales.tsv
  ultros-store-import export-sql --year <YYYY>
  ultros-store-import import-parquet --store-dir <DIR> --year <YYYY> [--zstd-level <1..19>] <INPUT.parquet...>
  ultros-store-import import-events --store-dir <DIR> --input <EXPORT_DIR>
  ultros-store-import verify-events --store-dir <DIR>
  ultros-store-import export-delta --store-dir <DIR> --boundary <BOUNDARY.json> --output <NEW_DIR>
  ultros-store-import verify-delta --input <DIR>
  ultros-store-import backup --store-dir <DIR> --output <NEW_DIR>
  ultros-store-import verify-backup --input <DIR>
  ultros-store-import restore --input <DIR> --store-dir <NEW_DIR>
  ultros-store-import build-rollups --store-dir <DIR> [--now <UNIX>] [--skip-daily]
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
        "export-sql" | "postgres-sql" | "snapshot-sql" | "postgres-live-sql" => {
            cmd_export_sql(cmd, rest)
        }
        "import-parquet" | "import-postgres" | "reconcile-postgres" | "merge-snapshot"
        | "reconcile-snapshot" => cmd_archive(cmd, rest),
        "history-sql" | "import-history" | "certify-history" => cmd_history(cmd, rest),
        "install" | "copy-store" => cmd_live(cmd, rest),
        "new-server-sql" => cmd_new_server_sql(rest),
        "catch-up-sql" => cmd_catch_up_sql(rest),
        "build-rollups" => cmd_build_rollups(rest),
        "import-events" | "verify-events" => cmd_events(cmd, rest),
        "export-delta" | "verify-delta" => cmd_delta(cmd, rest),
        "backup" | "restore" | "verify-backup" => cmd_backup(cmd, rest),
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

fn cmd_export_sql(cmd: &str, args: &[String]) -> Result<(), String> {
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
    if matches!(cmd, "snapshot-sql" | "postgres-live-sql") {
        print!(
            "{}",
            postgres::snapshot_sql(y, cmd == "postgres-live-sql").map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    if cmd == "postgres-sql" {
        print!("{}", postgres::export_sql(y).map_err(|e| e.to_string())?);
        return Ok(());
    }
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

fn cmd_archive(cmd: &str, args: &[String]) -> Result<(), String> {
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
            "--zstd-level" if !cmd.starts_with("reconcile-") => {
                i += 1;
                zstd_level = args
                    .get(i)
                    .ok_or("--zstd-level requires a value")?
                    .parse::<i32>()
                    .map_err(|e| format!("invalid --zstd-level: {e}"))?;
            }
            path if cmd == "import-parquet" => inputs.push(PathBuf::from(path)),
            other => {
                return Err(format!(
                    "unexpected arg '{other}', expected psql output on stdin"
                ));
            }
        }
        i += 1;
    }
    let dir = store_dir.ok_or("missing --store-dir <DIR>")?;
    let y = year.ok_or("missing --year <YYYY>")?;
    // Every offline publication must observe the live writer lock as well
    // as the per-archive import lock. Snapshot commands acquire it internally.
    let _guard = if matches!(cmd, "import-postgres" | "import-parquet") {
        Some(UltrosStore::open(StoreConfig::new(&dir)).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let archive_dir = dir.join("parquet/sales/archive");
    let t0 = Instant::now();
    let entry = match cmd {
        "merge-snapshot" | "reconcile-snapshot" => {
            let input = std::io::stdin().lock();
            let rows = if cmd == "merge-snapshot" {
                postgres::merge_snapshot(&dir, y, input, zstd_level)
            } else {
                postgres::reconcile_snapshot(&dir, y, input)
            }
            .map_err(|e| e.to_string())?;
            println!("OK {cmd} {y} | {rows} PostgreSQL sales");
            return Ok(());
        }
        "reconcile-postgres" => {
            let rows = postgres::reconcile(&archive_dir, y, std::io::stdin().lock())
                .map_err(|e| e.to_string())?;
            println!("OK {y} | {rows} sales matched PostgreSQL across all eight archive fields");
            return Ok(());
        }
        "import-postgres" => postgres::import(&archive_dir, y, std::io::stdin().lock(), zstd_level),
        _ => import_external_parquet_to_year_archive(&archive_dir, y, &inputs, zstd_level),
    }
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

/// `--name value` pairs, each known and given at most once.
struct Flags<'a>(HashMap<&'a str, &'a str>);

impl<'a> Flags<'a> {
    fn parse(args: &'a [String], known: &[&str]) -> Result<Self, String> {
        let mut flags = HashMap::new();
        for pair in args.chunks(2) {
            let name = pair[0].as_str();
            if !known.contains(&name) {
                return Err(format!("unexpected arg '{name}'"));
            }
            let value = pair.get(1).ok_or(format!("{name} requires a value"))?;
            if flags.insert(name, value.as_str()).is_some() {
                return Err(format!("{name} given twice"));
            }
        }
        Ok(Self(flags))
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        self.0
            .get(name)
            .map(PathBuf::from)
            .ok_or(format!("missing {name} <DIR>"))
    }

    fn number<T: std::str::FromStr>(&self, name: &str, default: Option<T>) -> Result<T, String> {
        match self.0.get(name) {
            Some(value) => value.parse().map_err(|_| format!("invalid {name}")),
            None => default.ok_or(format!("missing {name}")),
        }
    }
}

/// All years of sales from a single psql export.
fn cmd_history(cmd: &str, args: &[String]) -> Result<(), String> {
    if cmd == "history-sql" {
        let flags = Flags::parse(args, &["--from", "--through"])?;
        let sql = postgres::history_sql(
            flags.number("--from", None)?,
            flags.number("--through", None)?,
        )
        .map_err(|e| e.to_string())?;
        print!("{sql}");
        return Ok(());
    }
    let input = std::io::stdin().lock();
    if cmd == "import-history" {
        let flags = Flags::parse(args, &["--store-dir", "--zstd-level"])?;
        let dir = flags.path("--store-dir")?;
        if dir.join("native-sale-store-id").exists() {
            return Err("build in a new directory, then use install".into());
        }
        let level = flags.number("--zstd-level", Some(3))?;
        let store = UltrosStore::open(StoreConfig::new(dir)).map_err(|e| e.to_string())?;
        return postgres::import_history(&store.archive_dir(), input, level, |entry| {
            println!(
                "Archived {}: {} rows, {:.2} MiB, sha256={}",
                entry.filename,
                entry.row_count,
                entry.bytes as f64 / 1_048_576.0,
                entry.sha256
            );
        })
        .map_err(|e| e.to_string());
    }
    let dir = Flags::parse(args, &["--store-dir"])?.path("--store-dir")?;
    let mut failed = 0;
    postgres::certify_history(&dir, input, |year, result| match result {
        Ok(done) => println!(
            "OK {year} | {} sales match, {} still queued",
            done.matched, done.waiting
        ),
        Err(error) => {
            failed += 1;
            println!("FAILED {year} | {error}");
        }
    })
    .map_err(|e| e.to_string())?;
    if failed > 0 {
        return Err(format!("{failed} years were not certified"));
    }
    Ok(())
}

fn cmd_catch_up_sql(args: &[String]) -> Result<(), String> {
    let dir = Flags::parse(args, &["--store-dir"])?.path("--store-dir")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    let out = std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock());
    let gap = postgres::catch_up_sql(&dir, now, out).map_err(|e| e.to_string())?;
    eprintln!(
        "Recorded that market observations from {} to {} (Unix time) are lost",
        gap.from, gap.to
    );
    Ok(())
}

fn cmd_new_server_sql(args: &[String]) -> Result<(), String> {
    let flags = Flags::parse(args, &["--store-dir", "--days"])?;
    let dir = flags.path("--store-dir")?;
    let days: u64 = flags.number("--days", None)?;
    if !(30..=3650).contains(&days) {
        return Err("--days must be between 30 and 3650".into());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let since = u32::try_from(now - days * 86_400).map_err(|e| e.to_string())?;
    let out = std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock());
    let rows = postgres::new_server_sql(&dir, since, out).map_err(|e| e.to_string())?;
    eprintln!("Wrote {rows} sales");
    Ok(())
}

/// Commands that need the worker stopped for a moment. They do what they can
/// before, then wait for it to let go of the store.
fn cmd_live(cmd: &str, args: &[String]) -> Result<(), String> {
    let other = if cmd == "install" {
        "--input"
    } else {
        "--output"
    };
    let flags = Flags::parse(args, &["--store-dir", other, "--wait"])?;
    let (live, other) = (flags.path("--store-dir")?, flags.path(other)?);
    let wait = Duration::from_secs(flags.number("--wait", Some(600))?);
    if cmd == "copy-store" {
        eprintln!("Waiting for the worker to stop.");
        let files =
            ultros_store::backup::link_copy(&live, &other, wait).map_err(|e| e.to_string())?;
        println!("OK copy-store | {files} files");
        return Ok(());
    }
    let prepared = ultros_store::install::prepare(&other, &live).map_err(|e| e.to_string())?;
    if prepared.is_empty() {
        println!("OK install | nothing to do");
        return Ok(());
    }
    eprintln!("All files are good. Stop the worker now, if it is still running.");
    let done = prepared.install(wait).map_err(|e| e.to_string())?;
    println!(
        "OK install | archives {:?}, {} market rows, certified {:?}",
        done.years,
        done.history.unwrap_or(0),
        done.complete
    );
    Ok(())
}

fn cmd_backup(cmd: &str, args: &[String]) -> Result<(), String> {
    use std::path::Path;
    use ultros_store::backup;
    let bytes = match (cmd, args) {
        ("backup", [a, src, b, dest]) if a == "--store-dir" && b == "--output" => {
            backup::backup(Path::new(src), Path::new(dest))
        }
        ("restore", [a, src, b, dest]) if a == "--input" && b == "--store-dir" => {
            backup::restore(Path::new(src), Path::new(dest))
        }
        ("verify-backup", [a, src]) if a == "--input" => backup::verify(Path::new(src)),
        _ => return Err("invalid private backup arguments, see --help".into()),
    }
    .map_err(|e| e.to_string())?;
    println!("OK {cmd} | verified {bytes} bytes");
    Ok(())
}

fn cmd_delta(cmd: &str, args: &[String]) -> Result<(), String> {
    let rows = match (cmd, args) {
        ("verify-delta", [flag, input]) if flag == "--input" => {
            ultros_store::events::verify_delta(std::path::Path::new(input))
        }
        ("export-delta", [a, root, b, boundary, c, output])
            if a == "--store-dir" && b == "--boundary" && c == "--output" =>
        {
            let root = PathBuf::from(root);
            if !root.join("native-sale-store-id").is_file() || !root.join("events").is_dir() {
                return Err("missing bound market store".into());
            }
            UltrosStore::open(StoreConfig::new(root))
                .map_err(|e| e.to_string())?
                .export_delta(std::path::Path::new(boundary), std::path::Path::new(output))
        }
        _ => return Err("invalid delta arguments, see --help".into()),
    }
    .map_err(|e| e.to_string())?;
    println!("Verified {rows} private rollback deliveries");
    Ok(())
}

fn cmd_events(cmd: &str, args: &[String]) -> Result<(), String> {
    let mut root = None;
    let mut input = None;
    for pair in args.chunks(2) {
        match pair {
            [flag, value] if flag == "--store-dir" && root.is_none() => {
                root = Some(PathBuf::from(value))
            }
            [flag, value] if flag == "--input" && cmd == "import-events" && input.is_none() => {
                input = Some(PathBuf::from(value))
            }
            _ => return Err("invalid market history arguments".into()),
        }
    }
    let root = root.ok_or("missing --store-dir <DIR>")?;
    if cmd == "verify-events" && !root.join("events").is_dir() {
        return Err("missing event archive".into());
    }
    let store = UltrosStore::open(StoreConfig::new(root)).map_err(|e| e.to_string())?;
    if cmd == "import-events" {
        let source = input.ok_or("missing --input <EXPORT_DIR>")?;
        let count = store
            .import_market_history(&source)
            .map_err(|e| e.to_string())?;
        println!("Historical rows {count}");
    }
    let snapshot = store.event_snapshot();
    let count = snapshot.verify().map_err(|e| e.to_string())?;
    if count == 0 {
        return Err("empty event archive".into());
    }
    println!(
        "Verified {count} observations, history {:?}, {} recorded gaps",
        snapshot.history,
        snapshot.gaps.len()
    );
    println!("stream,world,rows,first_second,last_second");
    for ((stream, world), span) in snapshot.coverage {
        println!(
            "{stream},{world},{},{},{}",
            span.rows, span.first, span.last
        );
    }
    Ok(())
}

fn cmd_build_rollups(args: &[String]) -> Result<(), String> {
    let mut store_dir: Option<PathBuf> = None;
    let mut now_unix: Option<u32> = None;
    let mut skip_daily = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--store-dir" => {
                i += 1;
                store_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--store-dir requires a path")?,
                ));
            }
            "--skip-daily" => skip_daily = true,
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
    if !skip_daily {
        let t0 = Instant::now();
        let daily_bars = store
            .refresh_daily_bars(&all_files, i64::from(now))
            .map_err(|e| e.to_string())?;
        println!(
            "Built sales_daily ({daily_bars} bars) in {:.2}s",
            t0.elapsed().as_secs_f64()
        );
    }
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
        verify_entry(&archive_dir, entry).map_err(|e| e.to_string())?;
        total_rows += entry.row_count;
        total_bytes += entry.bytes;
        println!(
            "OK {} | {} rows | {:.2} MiB | sha256={}",
            entry.filename,
            entry.row_count,
            entry.bytes as f64 / 1_048_576.0,
            &entry.sha256[..16]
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
