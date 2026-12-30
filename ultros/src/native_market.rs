//! Delivery of committed listing diffs, websocket receipts and floor changes.
//! A database checkpoint is an exact set of deleted IDs. Neither sequence
//! allocation order nor an observation timestamp implies commit order.
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};
use ultros_db::{UltrosDb, native_market::PendingEvent, native_outbox::BATCH_SIZE};
use ultros_store::{UltrosStore, events::EventRecord};

const IDLE: Duration = Duration::from_millis(500);
const FLUSH: Duration = Duration::from_secs(15 * 60);
const MAX_BUFFERED: usize = 65_536;
const COMPACT: Duration = Duration::from_secs(60);

fn record(row: &PendingEvent) -> Result<EventRecord> {
    // Never include arbitrary JSON (including listing IDs) in error messages.
    let payload = serde_json::from_str(&row.payload)
        .map_err(|_| anyhow::anyhow!("invalid market payload v1"))?;
    Ok(EventRecord::new(row.id, &payload)?)
}

pub(crate) struct Delivery {
    db: UltrosDb,
    store: Arc<UltrosStore>,
    start: i64,
    waiting: Vec<i64>,
    buffered: usize,
    flushed: Instant,
    report: Instant,
    quarantined: bool,
}

impl Delivery {
    /// The sales worker binds the volume first. Recover before advertising any
    /// scope as fresh, including if the analyzer is about to read its baseline.
    pub(crate) async fn recover(db: UltrosDb, store: Arc<UltrosStore>) -> Result<Self> {
        let (start, _) = db
            .analytics_subscription()
            .await?
            .context("missing native market subscription")?;
        let other = store.clone();
        let tail = spawn_blocking(move || other.recover_market()).await??;
        let buffered = tail.len();
        let pending: HashMap<_, _> = tail.into_iter().map(|r| (r.delivery_id(), r)).collect();
        let ids: Vec<_> = pending.keys().copied().collect();
        let mut ack = Vec::new();
        for row in db.native_market_recovery_rows(&ids).await? {
            ensure!(
                pending.get(&row.id) == Some(&record(&row)?),
                "market WAL conflicts with pending delivery {}",
                row.id
            );
            ack.push(row.id);
        }
        ensure!(
            store.event_snapshot().delivered_rows()
                == db.native_market_acknowledged().await? + ack.len() as u64,
            "native market volume does not match acknowledged deliveries, reconcile before restart"
        );
        db.ack_native_market(&ack).await?;
        store.event_progress(start, None);
        Ok(Self {
            db,
            store,
            start,
            waiting: Vec::new(),
            buffered,
            flushed: Instant::now(),
            report: Instant::now(),
            quarantined: true,
        })
    }

    async fn step(&mut self) -> Result<Duration> {
        if !self.waiting.is_empty() {
            self.db.ack_native_market(&self.waiting).await?;
            metrics::counter!("ultros_native_market_delivered_total")
                .increment(self.waiting.len() as u64);
            self.waiting.clear();
            return Ok(Duration::ZERO);
        }
        if self.buffered >= MAX_BUFFERED || self.flushed.elapsed() >= FLUSH {
            let store = self.store.clone();
            spawn_blocking(move || store.seal_market()).await??;
            self.buffered = 0;
            self.flushed = Instant::now();
        }
        if self.report <= Instant::now() {
            let stats = self.db.native_market_backlog().await?;
            metrics::gauge!("ultros_native_market_pending_approx")
                .set(stats.approx_pending_rows as f64);
            metrics::gauge!("ultros_native_market_oldest_seconds").set(stats.oldest_age_seconds);
            metrics::gauge!("ultros_native_market_quarantined").set(stats.quarantined_rows as f64);
            self.quarantined = stats.quarantined_rows != 0;
            self.report = Instant::now() + Duration::from_secs(30);
        }
        let poll_at = Utc::now().timestamp();
        let rows = self.db.native_market_batch().await?;
        if rows.is_empty() {
            self.store
                .event_progress(self.start, (!self.quarantined).then_some(poll_at));
            return Ok(IDLE);
        }
        // Fewer rows than asked for are all that was pending at `poll_at`. On a
        // slow disk every poll finds a few, and the queue never looks empty.
        let complete = rows.len() < BATCH_SIZE;
        let mut records = Vec::with_capacity(rows.len());
        let mut ids = Vec::with_capacity(rows.len());
        for row in rows {
            match record(&row) {
                Ok(r) => {
                    records.push(r);
                    ids.push(row.id);
                }
                Err(error) => {
                    self.quarantined = true;
                    self.store.event_progress(self.start, None);
                    self.db
                        .quarantine_native_market(row.id, &error.to_string())
                        .await?;
                    warn!(id = row.id, %error, "quarantined market observation");
                }
            }
        }
        if !ids.is_empty() {
            let store = self.store.clone();
            spawn_blocking(move || store.append_market(records)).await??;
            self.buffered += ids.len();
            self.waiting = ids;
        }
        if complete {
            self.store
                .event_progress(self.start, (!self.quarantined).then_some(poll_at));
        }
        Ok(Duration::ZERO)
    }

    pub(crate) async fn run(mut self, token: CancellationToken) {
        let mut backoff = IDLE;
        while !token.is_cancelled() {
            let delay = match self.step().await {
                Ok(delay) => {
                    backoff = IDLE;
                    delay
                }
                Err(e) => {
                    self.store.event_progress(self.start, None);
                    metrics::counter!("ultros_native_market_failures_total").increment(1);
                    if e.is::<tokio::task::JoinError>() {
                        error!(error = ?e, "market disk operation panicked, restart through WAL recovery");
                        token.cancel();
                        return;
                    }
                    warn!(error = ?e, ?backoff, "market delivery failed, retaining pending observations");
                    let delay = backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    delay
                }
            };
            if !delay.is_zero() {
                tokio::select! {
                    _ = token.cancelled() => return,
                    _ = tokio::time::sleep(delay) => {}
                }
            }
        }
    }
}

/// Merge sealed deliveries apart from the delivery loop. A large merge must not
/// delay new observations or make the drain look stale. A failure keeps the
/// original files and is retried on the next tick.
pub(crate) async fn compact(store: Arc<UltrosStore>, token: CancellationToken) {
    let mut timer = tokio::time::interval(COMPACT);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = token.cancelled() => return,
            _ = timer.tick() => {}
        }
        loop {
            let (worker, stop) = (store.clone(), token.clone());
            let start = Instant::now();
            let result =
                spawn_blocking(move || worker.compact_market(&|| stop.is_cancelled())).await;
            match result {
                Ok(Ok(Some(rows))) => {
                    metrics::histogram!("ultros_native_market_compact_seconds")
                        .record(start.elapsed().as_secs_f64());
                    metrics::counter!("ultros_native_market_compacted_total").increment(rows);
                }
                Ok(Ok(None)) => break,
                Ok(Err(error)) => {
                    metrics::counter!("ultros_native_market_compact_failures_total").increment(1);
                    warn!(?error, "market segment merge failed, keeping its inputs");
                    break;
                }
                Err(error) => {
                    metrics::counter!("ultros_native_market_compact_failures_total").increment(1);
                    error!(?error, "market segment merge panicked, keeping its inputs");
                    break;
                }
            }
        }
        metrics::gauge!("ultros_native_market_segments").set(store.market_segments() as f64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{ConnectOptions, ConnectionTrait, Database, TransactionTrait};
    use ultros_api_types::market_event::MarketEvent;
    use ultros_store::StoreConfig;
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires a disposable ULTROS_PLUGIN_TEST_DATABASE_URL"]
    async fn native_market_restart_matches_pending_and_detects_lost_segments() -> Result<()> {
        let url = std::env::var("ULTROS_PLUGIN_TEST_DATABASE_URL")?;
        let local = url
            .strip_prefix("postgres://ultros_plugin@127.0.0.1:")
            .and_then(|s| s.split_once("/ultros_plugin_"));
        ensure!(
            local.is_some_and(|(port, db)| port.parse::<u16>().is_ok()
                && !db.is_empty()
                && db.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')),
            "disposable loopback database required"
        );
        let schema = format!("native_market_{}", Uuid::new_v4().simple());
        let admin = Database::connect(url.clone()).await?;
        admin
            .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await?;
        let mut options = ConnectOptions::new(url);
        options
            .max_connections(5)
            .set_schema_search_path(schema.clone());
        let conn = Database::connect(options).await?;
        Migrator::up(&conn, None).await?;
        let db = UltrosDb::from_connection(conn.clone());
        let dir = tempfile::tempdir()?;
        let open = || UltrosStore::open(StoreConfig::new(dir.path()));
        let store = open()?;
        crate::native_sales::prepare(&db, store.clone()).await?;
        let mut delivery = Delivery::recover(db.clone(), store.clone()).await?;
        let earlier = conn.begin().await?;
        earlier.execute_unprepared(r#"INSERT INTO native_market_outbox(payload) VALUES ('{"event":"Anchor","at":11,"world":2}')"#).await?;
        let anchor = MarketEvent::Anchor { at: 12, world: 3 };
        db.enqueue_native_floors(&[anchor]).await?;
        delivery.step().await?;
        assert_eq!(delivery.waiting.len(), 1);
        assert_eq!(db.native_market_acknowledged().await?, 0);
        drop(delivery);
        drop(store);
        // Crash after syncing a frame, before acknowledgement.
        let store = open()?;
        conn.execute_unprepared(
            "UPDATE native_market_outbox SET payload=jsonb_set(payload,'{at}','13')",
        )
        .await?;
        assert!(Delivery::recover(db.clone(), store.clone()).await.is_err());
        conn.execute_unprepared(
            "UPDATE native_market_outbox SET payload=jsonb_set(payload,'{at}','12')",
        )
        .await?;
        let mut delivery = Delivery::recover(db.clone(), store.clone()).await?;
        assert_eq!(db.native_market_acknowledged().await?, 1);
        assert_eq!(store.event_snapshot().drained_at, None);
        earlier.commit().await?;
        delivery.step().await?;
        assert_eq!(delivery.waiting.len(), 1);
        // Everything pending is stored, although the queue was never empty.
        assert!(store.event_snapshot().drained_at.is_some());
        db.ack_native_market(&delivery.waiting).await?;
        delivery.step().await?;
        assert_eq!(db.native_market_acknowledged().await?, 2);
        delivery.flushed -= FLUSH;
        delivery.step().await?;
        assert!(store.event_snapshot().drained_at.is_some());
        assert_eq!(store.event_snapshot().verify()?, 2);
        drop(delivery);
        drop(store);
        let store = open()?;
        let mut delivery = Delivery::recover(db.clone(), store.clone()).await?;
        conn.execute_unprepared("INSERT INTO native_market_outbox(payload) VALUES ('{}')")
            .await?;
        delivery.step().await?;
        assert_eq!(store.event_snapshot().drained_at, None);
        delivery.step().await?;
        assert_eq!(db.native_market_backlog().await?.quarantined_rows, 1);
        assert_eq!(store.event_snapshot().drained_at, None);
        drop(delivery);
        drop(store);
        let segment = std::fs::read_dir(dir.path().join("events"))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .find(|path| path.extension().is_some_and(|s| s == "market"))
            .unwrap();
        std::fs::rename(segment, dir.path().join("missing.backup"))?;
        assert!(Delivery::recover(db, open()?).await.is_err());
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await?;
        Ok(())
    }

    /// Exercise the operator scripts through psql itself. Uses a fresh schema
    /// on the disposable integration server. No ClickHouse server is required.
    #[tokio::test]
    #[ignore = "requires psql and a disposable ULTROS_PLUGIN_TEST_DATABASE_URL"]
    async fn clickhouse_rollback_scripts_reject_wrong_volume_and_requeue_both_sale_sources()
    -> Result<()> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        use universalis::{ItemId, SaleView, WorldId};
        let url = std::env::var("ULTROS_PLUGIN_TEST_DATABASE_URL")?;
        let local = url
            .strip_prefix("postgres://ultros_plugin@127.0.0.1:")
            .and_then(|s| s.split_once("/ultros_plugin_"));
        ensure!(
            local.is_some_and(|(port, db)| port.parse::<u16>().is_ok()
                && !db.is_empty()
                && db.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')),
            "disposable loopback database required"
        );
        let schema = format!("native_replay_{}", Uuid::new_v4().simple());
        let admin = Database::connect(url.clone()).await?;
        admin
            .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await?;
        let mut options = ConnectOptions::new(url.clone());
        options
            .max_connections(5)
            .set_schema_search_path(schema.clone());
        let conn = Database::connect(options).await?;
        Migrator::up(&conn, None).await?;
        conn.execute_unprepared(
            "INSERT INTO region(id,name) VALUES(30001,'NativeRegion');
            INSERT INTO datacenter(id,name,region_id) VALUES(30001,'NativeDC',30001);
            INSERT INTO world(id,name,datacenter_id) VALUES(30001,'NativeWorld',30001);",
        )
        .await?;
        let db = UltrosDb::from_connection(conn.clone());
        let dir = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(dir.path().join("store")))?;
        crate::native_sales::prepare(&db, store.clone()).await?;
        let id = std::fs::read_to_string(store.root_dir().join("native-sale-store-id"))?;
        let stop = include_str!("../../scripts/analytics-stop-clickhouse.sql");
        let boundary = include_str!("../../scripts/analytics-delta-boundary.sql");
        let restore = include_str!("../../scripts/analytics-restore-clickhouse.sql");
        let psql = |cwd: &std::path::Path, script: &str, expected: &str| -> Result<Vec<u8>> {
            let mut child =
                Command::new(std::env::var_os("ULTROS_PSQL").unwrap_or_else(|| "psql".into()))
                    .args([
                        "-XqtA",
                        "--no-password",
                        "-v",
                        "ON_ERROR_STOP=1",
                        "-v",
                        &format!("store_id={expected}"),
                        &url,
                    ])
                    .current_dir(cwd)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;
            writeln!(
                child.stdin.take().unwrap(),
                "SET search_path TO {schema};\n{script}"
            )?;
            let out = child.wait_with_output()?;
            ensure!(
                out.status.success(),
                "psql failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(out.stdout)
        };
        assert!(psql(dir.path(), stop, "wrong").is_err());
        psql(dir.path(), stop, id.trim())?;
        let mut delivery = Delivery::recover(db.clone(), store.clone()).await?;
        let now = Utc::now();
        let view = SaleView {
            hq: true,
            price_per_unit: 80,
            quantity: 2,
            timestamp: (now - chrono::Duration::days(4)).into(),
            on_mannequin: false,
            world_name: None,
            world_id: None,
            buyer_name: "Test".into(),
            total: 160,
        };
        db.update_sales(vec![view.clone()], ItemId(42), WorldId(30001))
            .await?;
        db.update_sales_with_receipt(vec![view], ItemId(43), WorldId(30001), Some(now))
            .await?;
        db.enqueue_native_floors(&[
            MarketEvent::Anchor {
                at: now.timestamp(),
                world: 30001,
            },
            MarketEvent::Floor {
                at: now.timestamp(),
                world: 30001,
                item: 42,
                hq: true,
                price: 20,
                reason: 3,
            },
        ])
        .await?;
        assert!(db.fetch_sale_outbox_batch(10).await?.is_empty());
        assert!(psql(dir.path(), boundary, id.trim()).is_err());
        delivery.step().await?;
        delivery.step().await?;
        assert_eq!(db.native_market_acknowledged().await?, 5);
        let token = CancellationToken::new();
        let worker = tokio::spawn(crate::native_sales::run(
            db.clone(),
            store.clone(),
            token.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(30), async {
            while !db.native_sale_batch().await.unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await?;
        token.cancel();
        worker.await?;
        let file = dir.path().join("boundary.json");
        std::fs::write(&file, psql(dir.path(), boundary, id.trim())?)?;
        let out = dir.path().join("delta");
        assert_eq!(store.export_delta(&file, &out)?, 5);
        let original = std::fs::read(out.join("sales.tsv"))?;
        std::fs::write(out.join("sales.tsv"), b"")?;
        assert!(psql(&out, restore, id.trim()).is_err());
        assert!(!db.analytics_subscription().await?.unwrap().1);
        std::fs::write(out.join("sales.tsv"), original)?;
        assert_eq!(ultros_store::events::verify_delta(&out)?, 5);
        psql(&out, restore, id.trim())?;
        let rows = db.fetch_sale_outbox_batch(10).await?;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.price_per_item == 80 && row.buyer_name == "Test")
        );
        assert!(db.analytics_subscription().await?.unwrap().1);
        assert!(psql(&out, restore, id.trim()).is_err());
        assert_eq!(db.fetch_sale_outbox_batch(10).await?.len(), 2);
        assert!(psql(dir.path(), stop, id.trim()).is_err());
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await?;
        Ok(())
    }
}
