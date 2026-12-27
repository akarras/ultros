//! Production defaults remain unchanged. Require explicit coordination of
//! PostgreSQL enqueueing and worker shutdown. An environment typo should
//! never reactivate the retired client or silently strand a durable queue.
use super::*;
use crate::roles::Roles;
use anyhow::{Context, Result, bail, ensure};
use ultros_db::sale_retention::MIN_DAYS;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Readers {
    pub rollups: AnalyticsMode,
    pub live: AnalyticsMode,
    pub charts: AnalyticsMode,
    pub board: AnalyticsMode,
    pub listings: AnalyticsMode,
    pub floors: AnalyticsMode,
}

impl Readers {
    pub fn all(mode: AnalyticsMode) -> Self {
        Self {
            rollups: mode,
            live: mode,
            charts: mode,
            board: mode,
            listings: mode,
            floors: mode,
        }
    }

    fn values(self) -> [AnalyticsMode; 6] {
        [
            self.rollups,
            self.live,
            self.charts,
            self.board,
            self.listings,
            self.floors,
        ]
    }

    fn parse(default: AnalyticsMode, overrides: &str) -> Result<Self> {
        let mut readers = Self::all(default);
        if overrides.trim().is_empty() {
            return Ok(readers);
        }
        let mut seen = std::collections::HashSet::new();
        for pair in overrides.split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                bail!("expected family=backend in ULTROS_ANALYTICS_READS");
            };
            let key = key.trim();
            ensure!(
                seen.insert(key) && !value.trim().is_empty(),
                "duplicate or empty analytics family {key}"
            );
            let slot = match key {
                "rollups" => &mut readers.rollups,
                "live" => &mut readers.live,
                "charts" => &mut readers.charts,
                "board" => &mut readers.board,
                "listings" => &mut readers.listings,
                "floors" => &mut readers.floors,
                _ => bail!("unknown analytics family {key}"),
            };
            *slot = AnalyticsMode::from_env_value(Some(value))?;
        }
        Ok(readers)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings {
    pub readers: Readers,
    pub native_ingest: bool,
    pub ch_writers: bool,
    pub ch_rollups: bool,
    pub shadow_per_mille: u16,
    /// Days of sales to keep in PostgreSQL, or all of them.
    pub sale_history_days: Option<u32>,
}

fn flag(name: &str, input: Option<String>, default: bool) -> Result<bool> {
    match input
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "" => Ok(default),
        "1" | "yes" | "on" | "true" => Ok(true),
        "0" | "no" | "off" | "false" => Ok(false),
        _ => bail!("invalid boolean {name}"),
    }
}

impl Settings {
    /// Whether anything still reads ClickHouse's copy of the current board. Its
    /// other readers take their board from the native store as well then.
    pub(crate) fn ch_listing_alive(&self) -> bool {
        self.readers.board != AnalyticsMode::Native
    }

    pub(crate) fn from_env(roles: Roles) -> Result<Self> {
        Self::parse(roles, |name| std::env::var(name).ok())
    }

    fn parse(roles: Roles, env: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let mode = AnalyticsMode::from_env_value(env("ULTROS_ANALYTICS_BACKEND").as_deref())?;
        let readers = Readers::parse(mode, &env("ULTROS_ANALYTICS_READS").unwrap_or_default())?;
        let reads_native = readers
            .values()
            .iter()
            .any(|&m| m != AnalyticsMode::ClickHouse);
        let reads_ch = readers.values().iter().any(|&m| m != AnalyticsMode::Native);
        let get = |name, default| flag(name, env(name), default);
        let native_ingest = get("ULTROS_NATIVE_INGEST", reads_native)?;
        let ch_writers = get("ULTROS_CLICKHOUSE_WRITES", true)?;
        let ch_rollups = get("ULTROS_CLICKHOUSE_ROLLUPS", ch_writers)?;
        let shadow_per_mille = env("ULTROS_ANALYTICS_SHADOW_PER_MILLE")
            .map(|v| v.parse::<u16>())
            .transpose()?
            .unwrap_or(10);
        ensure!(
            shadow_per_mille <= 1000,
            "shadow sample must be in 0..=1000"
        );
        let sale_history_days = env("ULTROS_SALE_HISTORY_DAYS")
            .filter(|v| !v.trim().is_empty())
            .map(|v| v.trim().parse::<u32>())
            .transpose()
            .context("invalid ULTROS_SALE_HISTORY_DAYS")?;
        if let Some(days) = sale_history_days {
            ensure!(
                (MIN_DAYS..=3650).contains(&days),
                "ULTROS_SALE_HISTORY_DAYS must be between {MIN_DAYS} and 3650"
            );
        }
        if roles.ingest || roles.market {
            ensure!(
                sale_history_days.is_none() || (native_ingest && !ch_writers),
                "old sales can only leave PostgreSQL once ClickHouse is retired"
            );
            ensure!(
                !native_ingest || (roles.ingest && roles.market),
                "native delivery requires combined ingest and market roles"
            );
            ensure!(
                !reads_native || native_ingest,
                "native and shadow reads require native delivery"
            );
            ensure!(
                !ch_rollups || ch_writers,
                "ClickHouse rollups require its writers"
            );
            ensure!(
                !reads_ch || (ch_writers && ch_rollups),
                "move all read families to native before retiring ClickHouse jobs"
            );
            ensure!(
                native_ingest || ch_writers,
                "at least one durable sale sink is required"
            );
        }
        Ok(Self {
            readers,
            native_ingest,
            ch_writers,
            ch_rollups,
            shadow_per_mille,
            sale_history_days,
        })
    }

    pub(crate) async fn check_delivery(self, db: &UltrosDb) -> Result<()> {
        let subscription = db.analytics_subscription().await?;
        let enabled = subscription.is_none_or(|(_, writes)| writes);
        ensure!(
            enabled == self.ch_writers,
            "ULTROS_CLICKHOUSE_WRITES disagrees with PostgreSQL native_sale_subscription.clickhouse_sales; follow the coordinated cutover or rollback"
        );
        if !self.ch_writers {
            ensure!(
                !db.has_clickhouse_backlog().await?,
                "drain and resolve the entire ClickHouse sales queue before stopping delivery"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings(vars: &[(&str, &str)]) -> Result<Settings> {
        Settings::parse(Roles::all(), |k| {
            vars.iter().find(|v| v.0 == k).map(|v| v.1.to_owned())
        })
    }
    #[test]
    fn cutover_is_explicit_and_independent() -> Result<()> {
        let current = settings(&[])?;
        assert!(current.ch_writers && current.ch_rollups && !current.native_ingest);
        let warm = settings(&[("ULTROS_NATIVE_INGEST", "true")])?;
        assert!(warm.native_ingest && warm.ch_writers && warm.ch_rollups);
        let canary = settings(&[("ULTROS_ANALYTICS_READS", "charts=native,board=shadow")])?;
        assert_eq!(canary.readers.charts, AnalyticsMode::Native);
        assert_eq!(canary.readers.board, AnalyticsMode::Shadow);
        assert_eq!(canary.readers.listings, AnalyticsMode::ClickHouse);
        assert!(canary.native_ingest && canary.ch_writers && canary.ch_rollups);
        assert!(canary.ch_listing_alive(), "still compared with it");
        let board = settings(&[("ULTROS_ANALYTICS_READS", "board=native")])?;
        assert!(board.ch_rollups && !board.ch_listing_alive());
        let reads = ("ULTROS_ANALYTICS_BACKEND", "native");
        let scheduler = settings(&[reads, ("ULTROS_CLICKHOUSE_ROLLUPS", "off")])?;
        assert!(!scheduler.ch_rollups && scheduler.ch_writers);
        let off = ("ULTROS_CLICKHOUSE_WRITES", "off");
        let retired = settings(&[reads, off])?;
        assert!(retired.native_ingest && !retired.ch_rollups && !retired.ch_writers);
        assert!(settings(&[off]).is_err());
        let days = |n| ("ULTROS_SALE_HISTORY_DAYS", n);
        assert_eq!(retired.sale_history_days, None);
        assert_eq!(
            settings(&[reads, off, days("90")])?.sale_history_days,
            Some(90)
        );
        assert_eq!(settings(&[reads, off, days(" ")])?.sale_history_days, None);
        assert!(settings(&[reads, days("90")]).is_err());
        assert!(settings(&[reads, off, days("29")]).is_err());
        assert!(settings(&[reads, off, days("90d")]).is_err());
        assert!(settings(&[reads, off, ("ULTROS_ANALYTICS_READS", "floors=shadow")]).is_err());
        assert!(settings(&[reads, ("ULTROS_NATIVE_INGEST", "off")]).is_err());
        assert!(
            settings(&[("ULTROS_ANALYTICS_READS", "floors=native,floors=clickhouse")]).is_err()
        );
        assert!(settings(&[("ULTROS_ANALYTICS_SHADOW_PER_MILLE", "1001")]).is_err());
        Ok(())
    }
}
