//! ClickHouse client for Ultros analytics.
//!
//! This crate owns:
//! - Schema DDL ([`schema`]) executed at startup via [`ClickHouseClient::migrate`]
//! - Typed row structs ([`rows`]) used by both writers and readers
//! - The dual-write [`writer::Writer`] that mirrors sale events from the event bus
//! - Read-side query helpers ([`queries`]) used by the analyzer
//! - One-shot backfill ([`backfill`]) from Postgres `sale_history`
//! - Scheduled rollup refreshers ([`rollups`])
//!
//! ClickHouse complements rather than replaces Postgres. PG stays the source of
//! truth; CH is the analytical engine. The analyzer's in-RAM `CheapestListings`
//! remains the hot path for snappy tools (Flip Finder, Vendor Resale, Recipe
//! Analyzer, FC Crafting). CH backs the deeper trend/historical math.

pub mod backend;
pub mod backfill;
pub mod floor_history;
pub mod integrity;
pub mod listing_history;
pub mod listing_seed;
pub mod listing_snapshots;
pub mod quality_filter;
pub mod queries;
pub mod rollups;
pub mod rows;
pub mod sale_outbox;
pub mod schema;
pub mod undercut_pressure;
pub mod writer;

pub use quality_filter::ResaleQualityFilter;

use std::sync::Arc;

use clickhouse::Client;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClickHouseError {
    #[error("ClickHouse client error: {0}")]
    Client(#[from] clickhouse::error::Error),
    #[error("Backfill error: {0}")]
    Backfill(String),
    #[error("Listing snapshot unavailable: {0}")]
    SnapshotUnavailable(String),
}

/// A stable, low-cardinality label for *why* a ClickHouse call failed.
///
/// Error reporting groups events by their message, so the message has to name
/// the failure class and nothing else. ClickHouse's own text can't do that job:
/// it embeds live figures that differ on every occurrence —
///
/// ```text
/// Code: 241 ... would use 5.40 GiB ... current RSS: 3.96 GiB, maximum: 5.40 GiB
/// Code: 241 ... would use 5.44 GiB ... current RSS: 4.06 GiB, maximum: 5.40 GiB
/// ```
///
/// Interpolating that into the message would make one incident look like
/// hundreds of unrelated one-off issues, so nothing ever crosses an alert
/// threshold. Report the *kind* and keep the raw text in a structured field,
/// where it stays readable without splintering the group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickHouseErrorKind {
    /// Server-side `Code: 241`: the query wanted more memory than the server's
    /// ceiling allows. Usually a capacity problem (container limit, thread
    /// count, missing spill-to-disk) rather than a bug in the query.
    MemoryLimitExceeded,
    /// The request did not complete in time — either the client gave up, or
    /// the server enforced the query's `max_execution_time` (`Code: 159`).
    Timeout,
    /// The server could not be reached at all.
    Unavailable,
    /// The server refused to return data it could not verify: a compressed
    /// block whose checksum does not match (`Code: 40`), one that will not
    /// decompress (`Code: 271`), or a data part with the wrong file sizes.
    ///
    /// This is the storage or the host failing, not the query. A one-off is
    /// usually a bit flipped in memory while the block was read, and the same
    /// read succeeds on retry; one that repeats on the same block means the
    /// part on disk is damaged. `docs/clickhouse-recovery.md` covers both.
    Corruption,
    /// Anything else — including decode failures, which are the shape a schema
    /// drift between a row struct and the live table takes.
    Other,
}

impl ClickHouseErrorKind {
    /// Snake-case label, stable across releases: it ends up in issue titles and
    /// alert rules, so renaming one silently re-groups every historical issue
    /// that used it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MemoryLimitExceeded => "memory_limit_exceeded",
            Self::Timeout => "timeout",
            Self::Unavailable => "unavailable",
            Self::Corruption => "corruption",
            Self::Other => "other",
        }
    }
}

impl std::fmt::Display for ClickHouseErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ClickHouseError {
    /// Classify this error for reporting. See [`ClickHouseErrorKind`].
    pub fn kind(&self) -> ClickHouseErrorKind {
        match self {
            // Backfill failures wrap a Postgres-side message; there is no
            // ClickHouse status code to read.
            ClickHouseError::Backfill(_) => ClickHouseErrorKind::Other,
            ClickHouseError::SnapshotUnavailable(_) => ClickHouseErrorKind::Unavailable,
            // The *chain*, not just `to_string()`. `clickhouse`'s `Network`
            // variant renders as `"network error: {hyper_util error}"`, and
            // hyper_util's own `Display` is the useless `"client error
            // (Connect)"` — `"tcp connect error"` and `"Connection refused"`
            // live one and two links further down. Classifying on the top
            // link alone sent every ClickHouse-is-down event to `Other`.
            ClickHouseError::Client(e) => classify_client_error(&error_chain_text(e)),
        }
    }
}

/// `error` plus every link of its `source()` chain, joined with `": "`.
///
/// Mirrors how a human reads a `{:?}`-printed error: the useful wording is
/// often several `source()` hops below the variant that got returned.
fn error_chain_text(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    // Bounded so a (pathological) cyclic chain can't spin forever; real chains
    // here are two or three links.
    for _ in 0..8 {
        let Some(current) = source else { break };
        text.push_str(": ");
        text.push_str(&current.to_string());
        source = current.source();
    }
    text
}

/// Match on the rendered text rather than `clickhouse::error::Error`'s variants:
/// the condition most worth distinguishing (`Code: 241`) arrives as an opaque
/// `BadResponse(String)`, so the variant alone cannot tell a capacity problem
/// from a malformed query. Deliberately conservative — an unrecognised error
/// falls through to `Other` rather than being mislabelled, because a wrong label
/// is worse than a vague one when it points an operator at a subsystem.
///
/// `text` is the whole `source()` chain (see [`error_chain_text`]), not one
/// error's `Display` — several of the substrings below only ever appear on a
/// nested cause.
fn classify_client_error(text: &str) -> ClickHouseErrorKind {
    if has_error_code(text, 241) || text.contains("MEMORY_LIMIT_EXCEEDED") {
        ClickHouseErrorKind::MemoryLimitExceeded
    } else if CORRUPTION_ERROR_CODES
        .iter()
        .any(|&(code, name)| has_error_code(text, code) || text.contains(name))
    {
        ClickHouseErrorKind::Corruption
    } else if text.contains("Connection refused")
        || text.contains("tcp connect error")
        || text.contains("dns error")
        // A server that goes away mid-request (restart, OOM kill) reads as a
        // reset, not a refusal — same incident, same operator response.
        || text.contains("Connection reset")
        || text.contains("connection closed before message completed")
    {
        // Checked ahead of the timeout arm: a connect that gave up waiting
        // renders as *both* "tcp connect error" and "timed out", and it is a
        // reachability problem, not a slow query. The transport wording is
        // the more specific signal, so it wins.
        ClickHouseErrorKind::Unavailable
    } else if text.contains("timed out")
        || text.contains("TimedOut")
        // `clickhouse::error::Error::TimedOut`'s own `Display`.
        || text.contains("timeout expired")
        // Server-side `Code: 159`: the query ran past its own
        // `max_execution_time`. ClickHouse words it "Timeout exceeded".
        || has_error_code(text, 159)
        || text.contains("TIMEOUT_EXCEEDED")
    {
        ClickHouseErrorKind::Timeout
    } else {
        ClickHouseErrorKind::Other
    }
}

/// ClickHouse server errors that mean stored data failed verification, by
/// code and name. Shared with [`integrity`], which reads the server's own
/// counters for the same set.
pub(crate) const CORRUPTION_ERROR_CODES: [(u32, &str); 5] = [
    (40, "CHECKSUM_DOESNT_MATCH"),
    (228, "BAD_SIZE_OF_FILE_IN_DATA_PART"),
    (246, "CORRUPTED_DATA"),
    (271, "CANNOT_DECOMPRESS"),
    (740, "POTENTIALLY_BROKEN_DATA_PART"),
];

/// Whether `text` carries ClickHouse server error `Code: {code}`, as a whole
/// number. When the exception arrives mid-stream (headers already sent with a
/// 200) the client keeps only the head of the body, so the message can end
/// right after the digits — `"bad response: Code: 159"`, no trailing `.` and no
/// `TIMEOUT_EXCEEDED` name. The digit check stops `Code: 15` from claiming
/// `Code: 159`.
fn has_error_code(text: &str, code: u32) -> bool {
    let needle = format!("Code: {code}");
    text.match_indices(&needle).any(|(at, _)| {
        !text[at + needle.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    })
}

/// Cheaply-cloneable handle to a configured ClickHouse client.
///
/// The inner `Client` is wrapped in `Arc` so cloning is just a refcount bump —
/// freely pass this around (into `WebState`, into the analyzer, into background
/// tasks).
#[derive(Clone)]
pub struct ClickHouseClient {
    inner: Arc<Client>,
    #[cfg(feature = "rehearsal")]
    as_of: Option<u32>,
    snapshot_queue: Arc<listing_snapshots::Queue>,
}

impl ClickHouseClient {
    /// Wrap an explicitly configured client, including its transport and
    /// endpoint. Keeps callers and tests independent of process environment.
    pub fn from_client(client: Client) -> Self {
        Self {
            inner: Arc::new(client),
            #[cfg(feature = "rehearsal")]
            as_of: None,
            snapshot_queue: Arc::default(),
        }
    }

    /// Construct from environment variables. Reads:
    /// - `CLICKHOUSE_URL` (default `http://localhost:8123`)
    /// - `CLICKHOUSE_DATABASE` (default `ultros`)
    /// - `CLICKHOUSE_USER` (default `ultros`)
    /// - `CLICKHOUSE_PASSWORD` (default empty)
    pub fn from_env() -> Self {
        let url =
            std::env::var("CLICKHOUSE_URL").unwrap_or_else(|_| "http://localhost:8123".to_string());
        let database =
            std::env::var("CLICKHOUSE_DATABASE").unwrap_or_else(|_| "ultros".to_string());
        let user = std::env::var("CLICKHOUSE_USER").unwrap_or_else(|_| "ultros".to_string());
        let password = std::env::var("CLICKHOUSE_PASSWORD").unwrap_or_default();

        let inner = Client::default()
            .with_url(url)
            .with_database(database)
            .with_user(user)
            .with_password(password);
        Self::from_client(inner)
    }

    /// Freeze the SQL clock only on a dedicated, isolated comparison client.
    /// This method is absent from normal server builds.
    #[cfg(feature = "rehearsal")]
    pub fn at_snapshot(mut self, at: u32) -> Self {
        self.as_of = Some(at);
        self
    }

    pub(crate) fn timed_query(&self, sql: &str) -> clickhouse::query::Query {
        #[cfg(feature = "rehearsal")]
        if let Some(at) = self.as_of {
            // A restored source may already contain sales beyond the replay clock.
            // Explicit half-open chart ranges and listing-window bounds stay untouched.
            let mut frozen = sql.replace("now()", &format!("toDateTime({at}, 'UTC')"));
            if sql.trim_start().starts_with("INSERT INTO") && sql.contains("FROM sales FINAL") {
                frozen = frozen.replace(
                    "WHERE sold_date ",
                    &format!("WHERE sold_date <= toDateTime({at}, 'UTC') AND sold_date "),
                );
            }
            return self.inner.query(&frozen);
        }
        self.inner.query(sql)
    }

    /// Access the underlying `clickhouse::Client`. Use for queries/inserts that
    /// don't have a dedicated helper yet.
    pub fn client(&self) -> &Client {
        &self.inner
    }

    /// Apply DDL. Idempotent — safe to run on every startup.
    pub async fn migrate(&self) -> Result<(), ClickHouseError> {
        schema::apply(&self.inner).await
    }
}

#[cfg(test)]
mod error_kind_tests {
    use super::*;

    /// Verbatim from the 2026-08-02 outage, when a 6 GB container cap had
    /// ClickHouse killing roughly half of all row-returning queries. The two
    /// samples differ only in their memory figures — which is precisely why the
    /// message must not carry them, and why both have to land on one kind.
    #[test]
    fn code_241_is_a_memory_limit_whatever_the_figures_say() {
        let a = "bad response: Code: 241. DB::Exception: (total) memory limit exceeded: \
                 would use 5.40 GiB (attempt to allocate chunk of 0.00 B bytes), current RSS: \
                 3.96 GiB, maximum: 5.40 GiB. (MEMORY_LIMIT_EXCEEDED)";
        let b = "bad response: Code: 241. DB::Exception: (total) memory limit exceeded: \
                 would use 5.44 GiB (attempt to allocate chunk of 0.00 B bytes), current RSS: \
                 4.06 GiB, maximum: 5.40 GiB. (MEMORY_LIMIT_EXCEEDED)";
        assert_eq!(
            classify_client_error(a),
            ClickHouseErrorKind::MemoryLimitExceeded
        );
        assert_eq!(
            classify_client_error(a),
            classify_client_error(b),
            "two occurrences of one incident must group together"
        );
    }

    #[test]
    fn transport_failures_are_distinguishable() {
        assert_eq!(
            classify_client_error("error sending request: tcp connect error: Connection refused"),
            ClickHouseErrorKind::Unavailable
        );
        assert_eq!(
            classify_client_error("operation timed out"),
            ClickHouseErrorKind::Timeout
        );
    }

    /// An unrecognised error must degrade to `Other`, never borrow a label that
    /// would send an operator after the wrong subsystem.
    #[test]
    fn unknown_errors_do_not_borrow_a_label() {
        assert_eq!(
            classify_client_error("bad response: Code: 62. DB::Exception: Syntax error"),
            ClickHouseErrorKind::Other
        );
    }

    /// A nested error whose own `Display` hides the interesting part in its
    /// `source`, exactly like `hyper_util`'s connect error does.
    #[derive(Debug)]
    struct Layered {
        text: &'static str,
        source: Option<Box<Layered>>,
    }

    impl std::fmt::Display for Layered {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.text)
        }
    }

    impl std::error::Error for Layered {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.source
                .as_deref()
                .map(|s| s as &(dyn std::error::Error + 'static))
        }
    }

    /// Reproduces the 2026-08-23 outage: ClickHouse was refusing connections
    /// and every failure was labelled `other` instead of `unavailable`.
    ///
    /// `clickhouse::error::Error::Network` renders as
    /// `"network error: client error (Connect)"` — `hyper_util`'s `Display`
    /// and nothing else. `"tcp connect error"` / `"Connection refused"` only
    /// exist further down the `source()` chain, so classifying on
    /// `to_string()` alone can never see them.
    #[test]
    fn connection_refused_is_unavailable_not_other() {
        let inner = Layered {
            text: "tcp connect error: Connection refused (os error 111)",
            source: None,
        };
        let err = ClickHouseError::Client(clickhouse::error::Error::Network(Box::new(Layered {
            text: "client error (Connect)",
            source: Some(Box::new(inner)),
        })));

        assert_eq!(
            err.to_string(),
            "ClickHouse client error: network error: client error (Connect)",
            "the rendered message really does hide the cause — that is the bug"
        );
        assert_eq!(err.kind(), ClickHouseErrorKind::Unavailable);
    }

    /// The same 2026-08-23 outage produced two transport shapes as ClickHouse
    /// went down: connections refused before it died, and in-flight requests
    /// reset as it went. Both are the same operator-visible event.
    #[test]
    fn connection_reset_is_unavailable() {
        let err = ClickHouseError::Client(clickhouse::error::Error::Network(Box::new(Layered {
            text: "client error (SendRequest)",
            source: Some(Box::new(Layered {
                text: "Connection reset by peer (os error 104)",
                source: None,
            })),
        })));
        assert_eq!(err.kind(), ClickHouseErrorKind::Unavailable);
    }

    /// `Error::TimedOut` renders as `"timeout expired"`, which matched neither
    /// of the substrings the classifier looked for.
    #[test]
    fn client_timeout_is_a_timeout() {
        let err = ClickHouseError::Client(clickhouse::error::Error::TimedOut);
        assert_eq!(err.kind(), ClickHouseErrorKind::Timeout);
    }

    /// Verbatim from the 2026-10 `undercut_pressure` / `floor_history` reports:
    /// the server enforcing a query's own `max_execution_time`. ClickHouse
    /// spells it "Timeout exceeded", which matched none of the client-side
    /// wordings, so a slow-query incident was filed as `other`.
    #[test]
    fn server_side_timeout_exceeded_is_a_timeout() {
        assert_eq!(
            classify_client_error(
                "bad response: Code: 159. DB::Exception: Timeout exceeded: elapsed \
                 10358.24619 ms, maximum: 10000 ms. (TIMEOUT_EXCEEDED) (version 25.4.13.22 \
                 (official build))"
            ),
            ClickHouseErrorKind::Timeout
        );
        // The tracker sometimes keeps only the head of the message.
        assert_eq!(
            classify_client_error("bad response: Code: 159. DB::Exception: Timeout exceeded"),
            ClickHouseErrorKind::Timeout
        );
    }

    /// Verbatim from the 2026-10-04 `floor_history` reports that kept landing
    /// on `other` after the fix above: when the timeout fires mid-stream the
    /// body is cut right after the code, so neither `"Code: 159."` nor
    /// `TIMEOUT_EXCEEDED` is in the text.
    #[test]
    fn truncated_code_159_is_a_timeout() {
        assert_eq!(
            classify_client_error("bad response: Code: 159"),
            ClickHouseErrorKind::Timeout
        );
        assert_eq!(
            classify_client_error("bad response: Code: 241"),
            ClickHouseErrorKind::MemoryLimitExceeded
        );
    }

    /// The bare-code match must not swallow a longer code that merely starts
    /// with the same digits.
    #[test]
    fn code_match_is_whole_number() {
        assert_eq!(
            classify_client_error("bad response: Code: 1590"),
            ClickHouseErrorKind::Other
        );
        assert_eq!(
            classify_client_error("bad response: Code: 2410. DB::Exception: x"),
            ClickHouseErrorKind::Other
        );
    }

    /// A connect that gave up waiting is a reachability problem, not a slow
    /// query — the transport wording wins over the generic "timed out".
    #[test]
    fn connect_timeout_is_unavailable() {
        assert_eq!(
            classify_client_error("tcp connect error: connection timed out"),
            ClickHouseErrorKind::Unavailable
        );
    }

    /// Verbatim from the 2026-12-17 production rollup failure: a single bit
    /// flipped while a block of `sales` was being read. It is a storage or
    /// host fault, so it must not hide under `other`.
    #[test]
    fn checksum_mismatch_is_corruption() {
        assert_eq!(
            classify_client_error(
                "bad response: Code: 40. DB::Exception: Checksum doesn't match: corrupted \
                 data. Reference: af514461812119fc1a7aeb2c44f418f3. Actual: \
                 e49c85b4bb0a8aa7a97f1602ff63c512. Size of compressed block: 65803. The \
                 mismatch is caused by single bit flip in data block at byte 17047, bit 6. \
                 This is most likely due to hardware failure. (CHECKSUM_DOESNT_MATCH)"
            ),
            ClickHouseErrorKind::Corruption
        );
        assert_eq!(
            classify_client_error("bad response: Code: 40"),
            ClickHouseErrorKind::Corruption,
            "a mid-stream exception keeps only the head of the body"
        );
        assert_eq!(
            classify_client_error("bad response: Code: 271. DB::Exception: Cannot decompress"),
            ClickHouseErrorKind::Corruption
        );
        assert_eq!(
            classify_client_error("bad response: Code: 400. DB::Exception: x"),
            ClickHouseErrorKind::Other,
            "Code: 40 must match as a whole number"
        );
    }

    /// These labels reach alert rules, so they are API.
    #[test]
    fn labels_are_stable() {
        assert_eq!(
            ClickHouseErrorKind::MemoryLimitExceeded.as_str(),
            "memory_limit_exceeded"
        );
        assert_eq!(ClickHouseErrorKind::Other.as_str(), "other");
        assert_eq!(ClickHouseErrorKind::Corruption.as_str(), "corruption");
    }
}
