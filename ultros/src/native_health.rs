//! Reports native capture that has stopped keeping up.
//!
//! A stalled queue grows inside PostgreSQL where nobody looks, and a full disk
//! stops both stores. ERROR events reach the error tracker, so this works
//! without Prometheus or an alert manager. It asks PostgreSQL and not the
//! delivery tasks, so it also notices a stuck task, and capture that was left
//! on after the worker stopped delivering.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};
use ultros_db::{UltrosDb, native_outbox::NativeBacklog};

const INTERVAL: Duration = Duration::from_secs(60);
/// Delivery normally takes about a second.
const STALLED_SECONDS: f64 = 5.0 * 60.0;
const FREE_PERCENT: u64 = 5;
const REPEAT: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Problem {
    SalesStalled,
    MarketStalled,
    Quarantined,
    DiskLow,
}

#[derive(Clone, Copy)]
struct Disk {
    free: u64,
    total: u64,
}

impl Disk {
    fn of(dir: &Path) -> std::io::Result<Self> {
        let stats = fs4::statvfs(dir)?;
        Ok(Self {
            free: stats.available_space(),
            total: stats.total_space(),
        })
    }
}

fn problems(sales: &NativeBacklog, market: &NativeBacklog, disk: Option<Disk>) -> Vec<Problem> {
    let low = disk.is_some_and(|d| d.free < d.total / 100 * FREE_PERCENT);
    [
        (
            sales.oldest_age_seconds > STALLED_SECONDS,
            Problem::SalesStalled,
        ),
        (
            market.oldest_age_seconds > STALLED_SECONDS,
            Problem::MarketStalled,
        ),
        (
            sales.quarantined_rows + market.quarantined_rows > 0,
            Problem::Quarantined,
        ),
        (low, Problem::DiskLow),
    ]
    .into_iter()
    .filter_map(|(found, problem)| found.then_some(problem))
    .collect()
}

/// One report per problem, repeated while it lasts. A queue that is still
/// catching up after a restart looks stalled once, so wait for a second look.
#[derive(Default)]
struct Reports(BTreeMap<Problem, Option<Instant>>);

impl Reports {
    fn due(&mut self, found: &[Problem], now: Instant) -> Vec<Problem> {
        self.0.retain(|problem, _| found.contains(problem));
        let mut due = Vec::new();
        for &problem in found {
            match self.0.get(&problem) {
                None => {
                    self.0.insert(problem, None);
                }
                Some(Some(last)) if now.duration_since(*last) < REPEAT => {}
                Some(_) => {
                    self.0.insert(problem, Some(now));
                    due.push(problem);
                }
            }
        }
        due
    }
}

/// `store` is the native store's directory if this worker delivers to one.
pub(crate) async fn run(db: UltrosDb, store: Option<PathBuf>, token: CancellationToken) {
    let mut reports = Reports::default();
    loop {
        if let Err(error) = check(&db, store.as_deref(), &mut reports).await {
            warn!(?error, "could not check native capture");
        }
        tokio::select! {
            _ = token.cancelled() => return,
            _ = tokio::time::sleep(INTERVAL) => {}
        }
    }
}

async fn check(db: &UltrosDb, store: Option<&Path>, reports: &mut Reports) -> Result<()> {
    if db.analytics_subscription().await?.is_none() {
        return Ok(());
    }
    let sales = db.native_sale_backlog().await?;
    let market = db.native_market_backlog().await?;
    let disk = store.map(Disk::of).transpose()?;
    if let Some(disk) = disk {
        metrics::gauge!("ultros_native_disk_free_bytes").set(disk.free as f64);
        metrics::gauge!("ultros_native_disk_total_bytes").set(disk.total as f64);
    }
    let found = problems(&sales, &market, disk);
    // Fixed messages, so the tracker keeps one issue for each.
    for problem in reports.due(&found, Instant::now()) {
        match problem {
            Problem::SalesStalled => error!(
                oldest_seconds = sales.oldest_age_seconds as i64,
                pending = sales.approx_pending_rows,
                delivering = store.is_some(),
                "Native sale delivery is stalled and its queue is growing in PostgreSQL"
            ),
            Problem::MarketStalled => error!(
                oldest_seconds = market.oldest_age_seconds as i64,
                pending = market.approx_pending_rows,
                delivering = store.is_some(),
                "Native market delivery is stalled and its queue is growing in PostgreSQL"
            ),
            Problem::Quarantined => error!(
                sales = sales.quarantined_rows,
                market = market.quarantined_rows,
                "Native delivery set rows aside that it could not store"
            ),
            Problem::DiskLow => error!(
                free_bytes = disk.map(|d| d.free),
                "The disk with the native store is nearly full"
            ),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backlog(oldest_age_seconds: f64, quarantined_rows: i64) -> NativeBacklog {
        NativeBacklog {
            approx_pending_rows: 3,
            oldest_age_seconds,
            quarantined_rows,
        }
    }

    #[test]
    fn healthy_queues_and_disks_are_quiet() {
        let disk = |free| Some(Disk { free, total: 1_000 });
        let (idle, stalled) = (backlog(2.0, 0), backlog(301.0, 0));
        assert!(problems(&idle, &idle, disk(51)).is_empty());
        assert!(problems(&idle, &idle, None).is_empty());
        assert_eq!(
            problems(&stalled, &stalled, disk(49)),
            [
                Problem::SalesStalled,
                Problem::MarketStalled,
                Problem::DiskLow
            ]
        );
        assert_eq!(
            problems(&idle, &backlog(0.0, 1), None),
            [Problem::Quarantined]
        );
    }

    #[test]
    fn a_problem_is_reported_once_it_lasts_and_again_after_a_recovery() {
        let mut reports = Reports::default();
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let stalled = [Problem::SalesStalled];
        assert!(reports.due(&stalled, at(0)).is_empty(), "first look");
        assert_eq!(reports.due(&stalled, at(1)), stalled);
        assert!(reports.due(&stalled, at(2)).is_empty(), "already reported");
        assert_eq!(reports.due(&stalled, at(361)), stalled, "still going on");
        assert!(reports.due(&[], at(362)).is_empty());
        assert!(reports.due(&stalled, at(363)).is_empty());
        assert_eq!(reports.due(&stalled, at(364)), stalled, "a new incident");
    }

    #[test]
    fn free_space_is_read_from_the_store_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let disk = Disk::of(dir.path())?;
        assert!(disk.free <= disk.total && disk.total > 0);
        // Windows answers for the volume, whether or not the directory exists.
        #[cfg(unix)]
        assert!(Disk::of(&dir.path().join("missing")).is_err());
        Ok(())
    }
}
