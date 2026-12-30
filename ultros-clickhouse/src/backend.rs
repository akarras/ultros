//! Interfaces for processes that use analytics from outside the HTTP API.
//! Keep the result types shared while moving individual consumers to the
//! native store. Each writable sink owns its floor baseline independently.
use crate::{
    ClickHouseClient, ClickHouseError,
    floor_history::{self, LatestFloor},
    queries::{self, DeepScan, SparklineRow},
    rows::{FloorAnchorRow, FloorChangeRow},
    writer::{self, Writer},
};
use futures::future::BoxFuture;
use std::{collections::HashSet, time::Duration};

pub type AnalyticsResult<'a, T> = BoxFuture<'a, Result<T, ClickHouseError>>;

pub trait MarketReads: Send + Sync {
    /// Optional read-only comparison source for cached alert baselines. The
    /// caller applies the same rule to each, with only the primary publishing.
    fn alert_comparison(&self) -> Option<(std::sync::Arc<dyn MarketReads>, u16)> {
        None
    }

    fn deep_scan_batch<'a>(
        &'a self,
        days: u16,
        keys: &'a [(i32, u8, i32)],
    ) -> AnalyticsResult<'a, Vec<DeepScan>>;
    fn sparklines_batch<'a>(
        &'a self,
        keys: &'a [(i32, u8, i32)],
        hours: u16,
    ) -> AnalyticsResult<'a, Vec<SparklineRow>>;
}

impl MarketReads for ClickHouseClient {
    fn deep_scan_batch<'a>(
        &'a self,
        days: u16,
        keys: &'a [(i32, u8, i32)],
    ) -> AnalyticsResult<'a, Vec<DeepScan>> {
        Box::pin(queries::deep_scan_batch(self, days, keys))
    }
    fn sparklines_batch<'a>(
        &'a self,
        keys: &'a [(i32, u8, i32)],
        hours: u16,
    ) -> AnalyticsResult<'a, Vec<SparklineRow>> {
        Box::pin(queries::sparklines_batch(self, keys, hours))
    }
}

pub trait FloorSink: Send + Sync {
    fn name(&self) -> &'static str;
    fn latest(&self) -> AnalyticsResult<'_, Vec<LatestFloor>>;
    /// Only sinks relying on the analyzer bus need live notifications.
    /// Transactional sinks already captured the effective change on commit.
    fn observe(&self, _row: &FloorChangeRow) {}
    /// World, item and quality of every floor that this sink recorded with the
    /// board change itself since `since`, in Unix seconds. Such a record is
    /// right, and may be newer than a board that was read around that time. A
    /// sink that depends on the bus cannot promise that, and returns none.
    fn recorded_since(&self, _since: i64) -> AnalyticsResult<'_, HashSet<(i32, i32, bool)>> {
        Box::pin(async { Ok(HashSet::new()) })
    }
    fn resync(
        &self,
        rows: Vec<FloorChangeRow>,
        anchors: Vec<FloorAnchorRow>,
    ) -> AnalyticsResult<'_, ()>;
}

pub struct ClickHouseFloors {
    pub client: ClickHouseClient,
    pub writer: Writer<FloorChangeRow>,
}

impl FloorSink for ClickHouseFloors {
    fn name(&self) -> &'static str {
        "clickhouse"
    }
    fn latest(&self) -> AnalyticsResult<'_, Vec<LatestFloor>> {
        Box::pin(floor_history::latest_floors(&self.client))
    }
    fn observe(&self, row: &FloorChangeRow) {
        self.writer.send(row.clone());
    }

    fn resync(
        &self,
        rows: Vec<FloorChangeRow>,
        anchors: Vec<FloorAnchorRow>,
    ) -> AnalyticsResult<'_, ()> {
        Box::pin(async move {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(600), self.writer.wait_ready()).await,
                Ok(true)
            ) {
                return Err(ClickHouseError::Backfill("floor writer not ready".into()));
            }
            writer::insert_all(&self.client, &rows, 10_000).await?;
            writer::insert_all(&self.client, &anchors, 10_000).await?;
            Ok(())
        })
    }
}
