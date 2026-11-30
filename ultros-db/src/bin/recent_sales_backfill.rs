//! Bounded operator maintenance. See docs/recent-sales-projection.md.

use sea_orm::{ConnectOptions, Database};
use std::{collections::BTreeSet, process::ExitCode, time::Duration};
use ultros_db::{
    UltrosDb,
    recent_sales::{BackfillStep, SeedOptions},
};

const USAGE: &str = "recent_sales_backfill [--status | --single-pass [--work-mem-mb N] [--parallel-workers N] [--verify-sample N] | --max-boards N --statement-timeout-ms N]
Requires DATABASE_URL and the recent-sales migration; deploy all new sale writers before backfilling.
--single-pass seeds the whole projection with one parallel scan of sale_history (use this for the
initial seed). Defaults: 256 MiB work_mem, 4 parallel workers, 300 verified boards.
Without it, runs bounded per-board attempts (for small repairs): 1000 boards, 10000 ms per statement.
See docs/recent-sales-projection.md.";

#[derive(Debug, PartialEq)]
enum Mode {
    Status,
    SinglePass,
    Boards,
}

#[derive(Debug)]
struct Options {
    mode: Mode,
    max_boards: u32,
    timeout: Duration,
    seed: SeedOptions,
}

fn number<T: std::str::FromStr + PartialOrd>(
    value: Option<String>,
    range: std::ops::RangeInclusive<T>,
    error: &'static str,
) -> Result<T, &'static str> {
    value
        .and_then(|v| v.parse::<T>().ok())
        .filter(|n| range.contains(n))
        .ok_or(error)
}

fn parse(args: impl Iterator<Item = String>) -> Result<Options, &'static str> {
    let mut options = Options {
        mode: Mode::Boards,
        max_boards: 1000,
        timeout: Duration::from_secs(10),
        seed: SeedOptions::default(),
    };
    let mut seen = BTreeSet::new();
    let (mut board_flags, mut seed_flags) = (false, false);
    let mut args = args;
    while let Some(arg) = args.next() {
        if !seen.insert(arg.clone()) {
            return Err("duplicate option");
        }
        match arg.as_str() {
            "--status" => options.mode = Mode::Status,
            "--single-pass" => options.mode = Mode::SinglePass,
            "--max-boards" => {
                board_flags = true;
                options.max_boards =
                    number(args.next(), 1..=1_000_000, "max-boards must be 1..=1000000")?;
            }
            "--statement-timeout-ms" => {
                board_flags = true;
                let millis = number::<u64>(
                    args.next(),
                    1..=300_000,
                    "statement-timeout-ms must be 1..=300000",
                )?;
                options.timeout = Duration::from_millis(millis);
            }
            "--work-mem-mb" => {
                seed_flags = true;
                options.seed.work_mem_mb =
                    number(args.next(), 1..=4096, "work-mem-mb must be 1..=4096")?;
            }
            "--parallel-workers" => {
                seed_flags = true;
                options.seed.parallel_workers =
                    number(args.next(), 0..=64, "parallel-workers must be 0..=64")?;
            }
            "--verify-sample" => {
                seed_flags = true;
                options.seed.verify_sample =
                    number(args.next(), 0..=100_000, "verify-sample must be 0..=100000")?;
            }
            _ => return Err("unknown option; use --help"),
        }
    }
    if seen.contains("--status") && seen.len() > 1 {
        return Err("--status cannot be combined with other options");
    }
    if options.mode == Mode::SinglePass && board_flags {
        return Err("--single-pass does not take per-board options");
    }
    if options.mode != Mode::SinglePass && seed_flags {
        return Err("seed options require --single-pass");
    }
    Ok(options)
}

async fn run() -> Result<(), String> {
    let options = parse(std::env::args().skip(1)).map_err(str::to_owned)?;
    // No dotenv loading, migrations, app initialization, or game-world ingest.
    let url = std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is required")?;
    let mut connection = ConnectOptions::new(url);
    connection
        .max_connections(1)
        .min_connections(0)
        // The single pass holds one statement for the whole ranking scan.
        .acquire_timeout(Duration::from_secs(30))
        .sqlx_logging(false);
    let connection = Database::connect(connection)
        .await
        .map_err(|_| "database connection failed")?;
    let db = UltrosDb::from_connection(connection);
    match options.mode {
        Mode::Status => {}
        Mode::SinglePass => {
            // Print only messages this crate wrote (counts, world ids); a raw
            // database error stays in the PostgreSQL log, as for the board path.
            let outcome = db
                .seed_recent_sales_single_pass(options.seed)
                .await
                .map_err(|error| {
                    let ours = error.downcast_ref::<sea_orm::DbErr>().is_none();
                    if ours {
                        format!("single-pass seed stopped: {error}; rerun to resume")
                    } else {
                        "single-pass seed failed; check PostgreSQL logs and rerun".to_owned()
                    }
                })?;
            println!(
                "{}",
                serde_json::to_string(&outcome).map_err(|_| "cannot serialize outcome")?
            );
        }
        Mode::Boards => {
            for _ in 0..options.max_boards {
                let step = db.backfill_recent_sales_step(options.timeout).await.map_err(|_| {
                    "backfill step failed; check PostgreSQL logs and rerun to resume committed progress"
                })?;
                println!(
                    "{}",
                    serde_json::to_string(&step).map_err(|_| "cannot serialize progress")?
                );
                if step == BackfillStep::Complete {
                    break;
                }
            }
        }
    }
    let status = db
        .recent_sales_backfill_status()
        .await
        .map_err(|_| "cannot read backfill state; apply the migration first")?;
    println!(
        "{}",
        serde_json::to_string(&status).map_err(|_| "cannot serialize status")?
    );
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--help" || arg == "-h")
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("{}", serde_json::json!({"error":error}));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> impl Iterator<Item = String> {
        values.iter().map(|value| (*value).to_string())
    }
    #[test]
    fn maintenance_always_has_finite_validated_bounds() {
        let defaults = parse(args(&[])).unwrap();
        assert_eq!(defaults.mode, Mode::Boards);
        assert_eq!(defaults.max_boards, 1000);
        assert_eq!(defaults.timeout, Duration::from_secs(10));
        assert_eq!(parse(args(&["--status"])).unwrap().mode, Mode::Status);
        let explicit = parse(args(&["--max-boards", "1", "--statement-timeout-ms", "5"])).unwrap();
        assert_eq!(explicit.max_boards, 1);
        assert_eq!(explicit.timeout, Duration::from_millis(5));
        for invalid in [
            vec!["--max-boards", "0"],
            vec!["--max-boards", "1000001"],
            vec!["--max-boards", "-1"],
            vec!["--max-boards"],
            vec!["--statement-timeout-ms", "0"],
            vec!["--statement-timeout-ms", "300001"],
            vec!["--statement-timeout-ms", "nope"],
            vec!["--status", "--max-boards", "2"],
            vec!["--status", "--status"],
            vec!["--unknown"],
        ] {
            assert!(parse(args(&invalid)).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn single_pass_options_are_validated_and_exclusive() {
        let seed = parse(args(&["--single-pass"])).unwrap();
        assert_eq!(seed.mode, Mode::SinglePass);
        assert_eq!(seed.seed.work_mem_mb, 256);
        assert_eq!(seed.seed.parallel_workers, 4);
        assert_eq!(seed.seed.verify_sample, 300);
        let tuned = parse(args(&[
            "--single-pass",
            "--work-mem-mb",
            "512",
            "--parallel-workers",
            "6",
            "--verify-sample",
            "0",
        ]))
        .unwrap();
        assert_eq!(tuned.seed.work_mem_mb, 512);
        assert_eq!(tuned.seed.parallel_workers, 6);
        assert_eq!(tuned.seed.verify_sample, 0);
        for invalid in [
            vec!["--single-pass", "--max-boards", "5"],
            vec!["--single-pass", "--statement-timeout-ms", "5"],
            vec!["--work-mem-mb", "64"],
            vec!["--status", "--single-pass"],
            vec!["--single-pass", "--work-mem-mb", "0"],
            vec!["--single-pass", "--work-mem-mb", "4097"],
            vec!["--single-pass", "--parallel-workers", "65"],
            vec!["--single-pass", "--single-pass"],
        ] {
            assert!(parse(args(&invalid)).is_err(), "{invalid:?}");
        }
    }
}
