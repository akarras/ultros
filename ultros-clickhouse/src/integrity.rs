//! A periodic look at ClickHouse's own record of corrupted data.
//!
//! ClickHouse checks a checksum on every compressed block it reads and refuses
//! a block that fails (`Code: 40`). A client query that hits one gets an error
//! and the failure is visible. A **background merge** that hits one is not: the
//! merge is abandoned, the server picks the same parts again a few seconds
//! later, and the cycle repeats forever. Nothing reaches a client, so nothing
//! reaches the error tracker.
//!
//! That is not hypothetical. In December 2026 one damaged block in an old
//! `listing_alive` part failed roughly 20,000 merges a day for at least two
//! weeks before anyone looked. Each attempt read and decompressed the
//! neighbouring parts before giving up, so the server spent about one core's
//! worth of merge time on work it threw away, and the table kept piling up
//! snapshots it could not merge.
//!
//! [`check`] samples two system tables on the rollup leader:
//!
//! - `system.errors` — the server's cumulative counters for the corruption
//!   codes in [`crate::CORRUPTION_ERROR_CODES`]. These count every rejected
//!   block, whether a client read or a merge hit it.
//! - `system.part_log` — merges and mutations that failed since the previous
//!   sample, per table, with the source part every failed attempt shared. When
//!   one part is in all of them, that part is almost certainly the damaged one.
//!
//! [`IntegrityMonitor`] turns those samples into a short list of
//! [`Finding`]s, rate-limited so a merge failing every few seconds files one
//! issue every few hours rather than one per attempt. `docs/clickhouse-recovery.md`
//! is the runbook for what to do about each finding.

use std::collections::{BTreeMap, BTreeSet};

use clickhouse::Row;
use serde::Deserialize;

use crate::{CORRUPTION_ERROR_CODES, ClickHouseClient, ClickHouseError};

/// How often the rollup scheduler runs [`check`].
pub const INTEGRITY_CHECK_SECS: u64 = 5 * 60;

/// How far back the first sample after startup looks for failed merges.
const FIRST_SAMPLE_LOOKBACK_SECS: u32 = 60 * 60;

/// Re-report a table whose merges keep failing at most this often, unless the
/// suspect part changes.
const MERGE_REPORT_INTERVAL_SECS: u32 = 6 * 60 * 60;

/// Report corrupted reads outside merges at most this often.
const READ_REPORT_INTERVAL_SECS: u32 = 60 * 60;

/// At most this many `(table, error)` groups per sample. A server with more
/// distinct failing tables than this has a bigger problem than the list.
const MAX_FAILING_GROUPS: usize = 50;

/// One `(table, error)` group of background merges or mutations that failed
/// inside the sampled window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailingMerge {
    pub table: String,
    /// ClickHouse's error-code name, e.g. `CHECKSUM_DOESNT_MATCH`.
    pub error: String,
    pub failures: u64,
    /// Source parts present in **every** failed attempt. A single entry names
    /// the part to check first; several mean the attempts all spanned the same
    /// range, and `CHECK TABLE ... PART` on each tells them apart.
    pub suspect_parts: Vec<String>,
    /// The newest failure's exception text.
    pub last_exception: String,
}

impl FailingMerge {
    /// Whether the merges are failing because stored data failed
    /// verification, as opposed to, say, a memory limit.
    pub fn is_corruption(&self) -> bool {
        CORRUPTION_ERROR_CODES
            .iter()
            .any(|&(_, name)| name == self.error)
    }
}

/// One reading of the server's integrity signals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegritySample {
    /// Unix seconds on the server when the sample was taken. The next sample's
    /// merge window starts here, so the two clocks never need to agree.
    pub server_now: u32,
    /// Sum of the corruption counters in `system.errors` since the server
    /// last started.
    pub corruption_errors: u64,
    /// The most recent corruption error's message, or empty.
    pub last_corruption_message: String,
    /// `None` when the server has no `system.part_log` (it is created on the
    /// first logged part event, and an operator can disable it).
    pub failing_merges: Option<Vec<FailingMerge>>,
}

/// Something an operator should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// Background merges on `merge.table` failed `merge.failures` times in the
    /// window, all with `merge.error`.
    MergesFailing(FailingMerge),
    /// The server rejected `new_errors` corrupted blocks that the failed merges
    /// in the same window do not account for: client reads, inserts that read,
    /// or merges on another database.
    CorruptedReads { new_errors: u64, sample: String },
}

#[derive(Debug, Default)]
struct TableReport {
    at: u32,
    suspect_parts: Vec<String>,
}

/// Turns successive [`IntegritySample`]s into rate-limited [`Finding`]s.
///
/// Pure state: it never talks to ClickHouse, so the reporting policy is
/// testable without a server. [`check`] is the I/O wrapper.
#[derive(Debug, Default)]
pub struct IntegrityMonitor {
    since: Option<u32>,
    last_total: Option<u64>,
    merge_reports: BTreeMap<(String, String), TableReport>,
    last_read_report: Option<u32>,
    /// Label pairs whose failed-merge gauge is currently non-zero.
    gauged: BTreeSet<(String, String)>,
}

impl IntegrityMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Server time the next sample's merge window should start from, or `None`
    /// for the first sample.
    pub fn since(&self) -> Option<u32> {
        self.since
    }

    /// Fold in a sample and return what to report now.
    pub fn observe(&mut self, sample: &IntegritySample) -> Vec<Finding> {
        let mut findings = Vec::new();
        let now = sample.server_now;
        let merges = sample.failing_merges.as_deref().unwrap_or_default();

        let mut explained = 0u64;
        for merge in merges {
            if merge.is_corruption() {
                explained = explained.saturating_add(merge.failures);
            }
            let key = (merge.table.clone(), merge.error.clone());
            let due = match self.merge_reports.get(&key) {
                None => true,
                Some(previous) => {
                    previous.suspect_parts != merge.suspect_parts
                        || now.saturating_sub(previous.at) >= MERGE_REPORT_INTERVAL_SECS
                }
            };
            if due {
                self.merge_reports.insert(
                    key,
                    TableReport {
                        at: now,
                        suspect_parts: merge.suspect_parts.clone(),
                    },
                );
                findings.push(Finding::MergesFailing(merge.clone()));
            }
        }
        // A table whose merges recovered starts a fresh incident next time.
        if sample.failing_merges.is_some() {
            self.merge_reports.retain(|(table, error), _| {
                merges
                    .iter()
                    .any(|m| &m.table == table && &m.error == error)
            });
        }

        // The counters reset when the server restarts; everything since then
        // is new.
        let new_errors = match self.last_total {
            Some(last) if sample.corruption_errors >= last => sample.corruption_errors - last,
            Some(_) => sample.corruption_errors,
            // The first sample has no baseline: its count covers the whole
            // server uptime, most of which this process never saw.
            None => 0,
        };
        let unexplained = new_errors.saturating_sub(explained);
        if unexplained > 0 {
            let due = self
                .last_read_report
                .is_none_or(|at| now.saturating_sub(at) >= READ_REPORT_INTERVAL_SECS);
            if due {
                self.last_read_report = Some(now);
                findings.push(Finding::CorruptedReads {
                    new_errors: unexplained,
                    sample: sample.last_corruption_message.clone(),
                });
            }
        }

        self.last_total = Some(sample.corruption_errors);
        self.since = Some(now);
        findings
    }

    /// Publish the sample as metrics: the server's cumulative corruption count
    /// and the failed merges per table in the latest window. Label pairs that
    /// stopped failing drop back to zero rather than freezing at their last
    /// value.
    fn record_metrics(&mut self, sample: &IntegritySample) {
        metrics::gauge!("ultros_clickhouse_corruption_errors").set(sample.corruption_errors as f64);
        let Some(merges) = &sample.failing_merges else {
            return;
        };
        let mut current = BTreeSet::new();
        for merge in merges {
            metrics::gauge!(
                "ultros_clickhouse_failed_merges",
                "table" => merge.table.clone(),
                "error" => merge.error.clone(),
            )
            .set(merge.failures as f64);
            current.insert((merge.table.clone(), merge.error.clone()));
        }
        for (table, error) in self.gauged.difference(&current) {
            metrics::gauge!(
                "ultros_clickhouse_failed_merges",
                "table" => table.clone(),
                "error" => error.clone(),
            )
            .set(0.0);
        }
        self.gauged = current;
    }
}

#[derive(Row, Deserialize)]
struct ErrorTotals {
    server_now: u32,
    total: u64,
    last_message: String,
}

/// Aliases differ from the columns they read: ClickHouse resolves a
/// same-scope alias ahead of the column, so `toString(…) AS error` would turn
/// `WHERE error != 0` into a string-to-number comparison.
#[derive(Row, Deserialize)]
struct FailedMergeRow {
    table_name: String,
    error_name: String,
    failures: u64,
    suspect_parts: Vec<String>,
    last_exception: String,
}

fn error_totals_sql() -> String {
    let names = CORRUPTION_ERROR_CODES
        .iter()
        .map(|(_, name)| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT
             toUInt32(toUnixTimestamp(now())) AS server_now,
             toUInt64(sum(value)) AS total,
             argMax(last_error_message, last_error_time) AS last_message
         FROM system.errors
         WHERE name IN ({names})"
    )
}

/// Failed background merges and mutations in this database since `since`,
/// grouped by table and error. `groupArrayIntersect` keeps the source parts
/// every failed attempt shared.
fn failed_merges_sql(since: u32) -> String {
    format!(
        "SELECT
             toString(table) AS table_name,
             toString(errorCodeToName(error)) AS error_name,
             count() AS failures,
             groupArrayIntersect(merged_from) AS suspect_parts,
             argMax(exception, event_time) AS last_exception
         FROM system.part_log
         WHERE database = currentDatabase()
           AND error != 0
           AND event_type IN ('MergeParts', 'MutatePart')
           AND event_time > toDateTime({since})
         GROUP BY table, error
         ORDER BY failures DESC
         LIMIT {MAX_FAILING_GROUPS}"
    )
}

fn is_missing_part_log(error: &ClickHouseError) -> bool {
    let text = error.to_string();
    text.contains("UNKNOWN_TABLE") && text.contains("part_log")
}

/// Read one [`IntegritySample`]. `since` is the previous sample's
/// [`IntegritySample::server_now`]; the first sample looks back an hour.
pub async fn sample(
    ch: &ClickHouseClient,
    since: Option<u32>,
) -> Result<IntegritySample, ClickHouseError> {
    let totals: ErrorTotals = ch.timed_query(&error_totals_sql()).fetch_one().await?;
    let since =
        since.unwrap_or_else(|| totals.server_now.saturating_sub(FIRST_SAMPLE_LOOKBACK_SECS));
    let failing_merges = match ch
        .timed_query(&failed_merges_sql(since))
        .fetch_all::<FailedMergeRow>()
        .await
    {
        Ok(rows) => Some(
            rows.into_iter()
                .map(|row| {
                    let mut suspect_parts = row.suspect_parts;
                    suspect_parts.sort();
                    FailingMerge {
                        table: row.table_name,
                        error: row.error_name,
                        failures: row.failures,
                        suspect_parts,
                        last_exception: row.last_exception,
                    }
                })
                .collect(),
        ),
        Err(error) => {
            let error = ClickHouseError::from(error);
            if is_missing_part_log(&error) {
                None
            } else {
                return Err(error);
            }
        }
    };
    Ok(IntegritySample {
        server_now: totals.server_now,
        corruption_errors: totals.total,
        last_corruption_message: totals.last_message,
        failing_merges,
    })
}

/// Take a sample, publish its metrics, and log whatever `monitor` says is due.
///
/// Corruption findings go out at `error!`, which the error tracker captures,
/// with a fixed message per finding kind so every occurrence of an incident
/// groups into one issue. Merges failing for any other reason (a memory limit,
/// too many parts) log at `warn!`.
pub async fn check(ch: &ClickHouseClient, monitor: &mut IntegrityMonitor) {
    let sample = match sample(ch, monitor.since()).await {
        Ok(sample) => sample,
        Err(error) => {
            tracing::warn!(?error, "ClickHouse integrity check failed");
            return;
        }
    };
    monitor.record_metrics(&sample);
    for finding in monitor.observe(&sample) {
        match finding {
            Finding::MergesFailing(merge) if merge.is_corruption() => tracing::error!(
                table = %merge.table,
                error_code = %merge.error,
                failures = merge.failures,
                suspect_parts = ?merge.suspect_parts,
                exception = %merge.last_exception,
                "ClickHouse background merges keep failing on corrupted data"
            ),
            Finding::MergesFailing(merge) => tracing::warn!(
                table = %merge.table,
                error_code = %merge.error,
                failures = merge.failures,
                suspect_parts = ?merge.suspect_parts,
                exception = %merge.last_exception,
                "ClickHouse background merges keep failing"
            ),
            Finding::CorruptedReads { new_errors, sample } => tracing::error!(
                new_errors,
                exception = %sample,
                "ClickHouse rejected corrupted data outside background merges"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corrupt_merge(table: &str, failures: u64, parts: &[&str]) -> FailingMerge {
        FailingMerge {
            table: table.into(),
            error: "CHECKSUM_DOESNT_MATCH".into(),
            failures,
            suspect_parts: parts.iter().map(|p| p.to_string()).collect(),
            last_exception: "Code: 40. DB::Exception: Checksum doesn't match".into(),
        }
    }

    fn sample(now: u32, total: u64, merges: Vec<FailingMerge>) -> IntegritySample {
        IntegritySample {
            server_now: now,
            corruption_errors: total,
            last_corruption_message: "single bit flip in data block at byte 6415, bit 6".into(),
            failing_merges: Some(merges),
        }
    }

    /// The December 2026 incident: one part failing every merge, around 50
    /// attempts per five-minute window, on a server that had already counted
    /// 185,000 of them before this process started.
    #[test]
    fn a_wedged_merge_is_reported_once_per_interval_not_once_per_attempt() {
        let mut monitor = IntegrityMonitor::new();
        let wedged = || corrupt_merge("listing_alive", 50, &["all_11070_11070_1"]);

        let first = monitor.observe(&sample(1_000_000, 185_000, vec![wedged()]));
        assert_eq!(first, vec![Finding::MergesFailing(wedged())]);
        assert_eq!(monitor.since(), Some(1_000_000));

        // Every later window's new errors are the merges themselves, so there
        // is no separate corrupted-read finding, and the merge stays quiet
        // until the interval passes.
        let mut now = 1_000_000;
        let mut total = 185_000;
        while now + 300 < 1_000_000 + MERGE_REPORT_INTERVAL_SECS {
            now += 300;
            total += 50;
            assert!(
                monitor
                    .observe(&sample(now, total, vec![wedged()]))
                    .is_empty()
            );
        }
        now += 300;
        total += 50;
        assert_eq!(
            monitor.observe(&sample(now, total, vec![wedged()])),
            vec![Finding::MergesFailing(wedged())]
        );
    }

    /// A different suspect part is a different incident and is worth hearing
    /// about straight away.
    #[test]
    fn a_new_suspect_part_reports_immediately() {
        let mut monitor = IntegrityMonitor::new();
        monitor.observe(&sample(100, 0, vec![corrupt_merge("t", 5, &["p1"])]));
        let moved = corrupt_merge("t", 5, &["p2"]);
        assert_eq!(
            monitor.observe(&sample(400, 5, vec![moved.clone()])),
            vec![Finding::MergesFailing(moved)]
        );
    }

    /// Once the bad part is gone the merges succeed; a later failure on the
    /// same table is a fresh incident rather than a continuation.
    #[test]
    fn a_recovered_table_reports_again_on_the_next_failure() {
        let mut monitor = IntegrityMonitor::new();
        let failing = corrupt_merge("t", 5, &["p1"]);
        monitor.observe(&sample(100, 0, vec![failing.clone()]));
        assert!(monitor.observe(&sample(400, 0, vec![])).is_empty());
        assert_eq!(
            monitor.observe(&sample(700, 5, vec![failing.clone()])),
            vec![Finding::MergesFailing(failing)]
        );
    }

    /// A one-off flip during a read (the 2026-12-17 `sales` read in the 90-day
    /// rollup) shows up only in the counters. It is reported, at most hourly.
    #[test]
    fn corrupted_reads_beyond_the_merges_are_reported_hourly() {
        let mut monitor = IntegrityMonitor::new();
        assert!(
            monitor.observe(&sample(0, 7, vec![])).is_empty(),
            "the first sample only sets the baseline"
        );
        let found = monitor.observe(&sample(300, 8, vec![]));
        assert_eq!(
            found,
            vec![Finding::CorruptedReads {
                new_errors: 1,
                sample: "single bit flip in data block at byte 6415, bit 6".into(),
            }]
        );
        assert!(monitor.observe(&sample(600, 9, vec![])).is_empty());
        assert_eq!(
            monitor.observe(&sample(300 + READ_REPORT_INTERVAL_SECS, 10, vec![])),
            vec![Finding::CorruptedReads {
                new_errors: 1,
                sample: "single bit flip in data block at byte 6415, bit 6".into(),
            }]
        );
    }

    /// New errors beyond the failed merges' own count are reads, even while a
    /// merge is wedged.
    #[test]
    fn reads_are_separated_from_merge_failures() {
        let mut monitor = IntegrityMonitor::new();
        let wedged = corrupt_merge("t", 50, &["p"]);
        monitor.observe(&sample(0, 1_000, vec![wedged.clone()]));
        let found = monitor.observe(&sample(300, 1_053, vec![wedged]));
        assert_eq!(
            found,
            vec![Finding::CorruptedReads {
                new_errors: 3,
                sample: "single bit flip in data block at byte 6415, bit 6".into(),
            }]
        );
    }

    /// A server restart resets `system.errors`; counts since the restart are
    /// new, never a huge wrapped subtraction.
    #[test]
    fn a_server_restart_resets_the_baseline() {
        let mut monitor = IntegrityMonitor::new();
        monitor.observe(&sample(0, 500, vec![]));
        assert_eq!(
            monitor.observe(&sample(300, 2, vec![])),
            vec![Finding::CorruptedReads {
                new_errors: 2,
                sample: "single bit flip in data block at byte 6415, bit 6".into(),
            }]
        );
    }

    /// Merges failing on a memory limit are worth a warning but are not
    /// corruption, and do not explain corrupted-read counts.
    #[test]
    fn non_corruption_merge_failures_are_flagged_as_such() {
        let mut monitor = IntegrityMonitor::new();
        let memory = FailingMerge {
            error: "MEMORY_LIMIT_EXCEEDED".into(),
            ..corrupt_merge("t", 4, &[])
        };
        assert!(!memory.is_corruption());
        monitor.observe(&sample(0, 0, vec![]));
        let found = monitor.observe(&sample(300, 2, vec![memory.clone()]));
        assert_eq!(
            found,
            vec![
                Finding::MergesFailing(memory),
                Finding::CorruptedReads {
                    new_errors: 2,
                    sample: "single bit flip in data block at byte 6415, bit 6".into(),
                },
            ]
        );
    }

    /// Without `system.part_log` the monitor still watches the counters and
    /// does not forget the incidents it has already reported.
    #[test]
    fn a_missing_part_log_keeps_counter_checks_running() {
        let mut monitor = IntegrityMonitor::new();
        let failing = corrupt_merge("t", 5, &["p1"]);
        monitor.observe(&sample(0, 0, vec![failing.clone()]));
        let blind = IntegritySample {
            failing_merges: None,
            ..sample(300, 6, vec![])
        };
        assert_eq!(
            monitor.observe(&blind),
            vec![Finding::CorruptedReads {
                new_errors: 6,
                sample: "single bit flip in data block at byte 6415, bit 6".into(),
            }]
        );
        assert!(
            monitor.observe(&sample(600, 11, vec![failing])).is_empty(),
            "the open incident was not reset by the blind sample"
        );
    }

    #[test]
    fn queries_cover_the_shared_corruption_codes() {
        let totals = error_totals_sql();
        for (_, name) in CORRUPTION_ERROR_CODES {
            assert!(totals.contains(&format!("'{name}'")), "{name}");
        }
        let merges = failed_merges_sql(42);
        assert!(merges.contains("event_time > toDateTime(42)"));
        assert!(merges.contains("database = currentDatabase()"));
        assert!(merges.contains("groupArrayIntersect(merged_from)"));
        // No alias may shadow a column the query filters or groups on.
        assert!(!merges.contains("AS table\n") && !merges.contains("AS error\n"));
    }
}
