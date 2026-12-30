//! Single-writer PostgreSQL -> native WAL delivery. A batch cannot be
//! compacted until its exact outbox IDs have been acknowledged. This keeps
//! every ambiguous commit recoverable from just the bounded WAL tail.
use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use chrono::Utc;
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use ultros_db::{
    UltrosDb,
    native_outbox::{BATCH_SIZE, NativeSaleRow},
};
use ultros_store::{
    UltrosStore,
    records::{PackedItemKey, SaleRecord},
};
use uuid::Uuid;

#[cfg(test)]
mod tests;

const FLUSH_INTERVAL: Duration = Duration::from_secs(15 * 60);
const MAX_TAIL_ROWS: usize = 65_536;
const IDLE: Duration = Duration::from_secs(1);

pub(crate) fn record(row: &NativeSaleRow) -> Result<SaleRecord> {
    ensure!(row.item_id >= 0, "negative item ID");
    let sold_date =
        u32::try_from(row.sold_date.and_utc().timestamp()).context("invalid sale timestamp")?;
    ensure!(
        sold_date < u32::MAX,
        "sale exceeds exclusive timestamp bound"
    );
    Ok(SaleRecord {
        pg_id: row.pg_id,
        item_key: PackedItemKey::new(row.item_id, row.hq),
        world_id: u16::try_from(row.world_id).context("invalid world ID")?,
        quantity: u16::try_from(row.quantity).context("invalid quantity")?,
        sold_date,
        price_per_item: u32::try_from(row.price_per_item).context("invalid unit price")?,
        buying_character_id: row.buying_character_id,
    })
}

fn store_identity(store: &UltrosStore) -> Result<Uuid> {
    let path = store.root_dir().join("native-sale-store-id");
    if path.try_exists()? {
        return Ok(Uuid::parse_str(std::fs::read_to_string(path)?.trim())?);
    }
    let id = Uuid::new_v4();
    let mut tmp = tempfile::NamedTempFile::new_in(store.root_dir())?;
    writeln!(tmp, "{id}")?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    // recover_live_sales syncs the directory before registration.
    Ok(id)
}

fn now_seconds() -> u32 {
    Utc::now().timestamp().clamp(0, i64::from(u32::MAX)) as u32
}

/// Fail startup on a missing volume, mismatched payload or corrupt WAL.
/// No writers or analytics requests should be started before this completes.
pub(crate) async fn prepare(db: &UltrosDb, store: Arc<UltrosStore>) -> Result<()> {
    let read_store = store.clone();
    let (id, tail) = spawn_blocking(move || -> Result<_> {
        Ok((
            store_identity(&read_store)?,
            read_store.recover_live_sales()?,
        ))
    })
    .await??;
    db.register_native_sales(&id.to_string()).await?;
    let mut recovered = HashMap::with_capacity(tail.len());
    for &sale in &tail {
        if let Some(prev) = recovered.insert(sale.pg_id, sale) {
            ensure!(
                prev == sale,
                "conflicting native WAL records for sale {}",
                sale.pg_id
            );
        }
    }
    let ids: Vec<_> = recovered.keys().copied().collect();
    let pending = db.native_sale_recovery_rows(&ids).await?;
    for row in &pending {
        ensure!(
            recovered.get(&row.pg_id) == Some(&record(row)?),
            "native WAL disagrees with pending sale {}",
            row.pg_id
        );
    }
    let ack: Vec<_> = pending.iter().map(|row| row.id).collect();
    let expected = db.native_sale_acknowledged().await? + ack.len() as u64;
    let (start, _) = db
        .analytics_subscription()
        .await?
        .context("missing sale subscription")?;
    let validation_store = store.clone();
    spawn_blocking(move || validation_store.check_sale_checkpoint(&tail, expected)).await??;
    db.ack_native_sales(&ack).await?;
    let covered_from = spawn_blocking(move || {
        store.rebuild_live_rings(now_seconds())?;
        store.activate_sales(start)
    })
    .await??;
    metrics::gauge!("ultros_native_sales_covered_from_seconds").set(covered_from as f64);
    info!(
        covered_from,
        recovered = recovered.len(),
        acknowledged = ack.len(),
        "native sales recovery complete"
    );
    Ok(())
}

struct Delivery {
    db: UltrosDb,
    store: Arc<UltrosStore>,
    awaiting_ack: Vec<i64>,
    tail_rows: usize,
    last_flush: Instant,
    quarantined: bool,
}

impl Delivery {
    fn new(db: UltrosDb, store: Arc<UltrosStore>) -> Self {
        Self {
            db,
            store,
            awaiting_ack: Vec::new(),
            tail_rows: 0,
            last_flush: Instant::now(),
            quarantined: true,
        }
    }

    /// One cancellable boundary per operation. No transaction or connection
    /// is held while syncing to disk. An uncertain DELETE retries only DELETE.
    async fn step(&mut self) -> Result<Duration> {
        if !self.awaiting_ack.is_empty() {
            self.db.ack_native_sales(&self.awaiting_ack).await?;
            metrics::counter!("ultros_native_sales_delivered_total")
                .increment(self.awaiting_ack.len() as u64);
            self.awaiting_ack.clear();
            return Ok(Duration::ZERO);
        }
        if self.tail_rows >= MAX_TAIL_ROWS || self.last_flush.elapsed() >= FLUSH_INTERVAL {
            let store = self.store.clone();
            spawn_blocking(move || store.flush_live_sales()).await??;
            self.tail_rows = 0;
            self.last_flush = Instant::now();
            return Ok(Duration::ZERO);
        }
        let poll_at = Utc::now().timestamp();
        let rows = self.db.native_sale_batch().await?;
        if rows.is_empty() {
            self.store
                .sales_progress((!self.quarantined).then_some(poll_at));
            return Ok(IDLE);
        }
        // Fewer rows than asked for are all that was pending at `poll_at`. On a
        // slow disk every poll finds a few, and the queue never looks empty.
        let complete = rows.len() < BATCH_SIZE;
        let mut ids = Vec::with_capacity(rows.len());
        let mut sales = Vec::with_capacity(rows.len());
        for row in rows {
            match record(&row) {
                Ok(sale) => {
                    sales.push(sale);
                    ids.push(row.id);
                }
                Err(error) => {
                    self.quarantined = true;
                    self.store.sales_progress(None);
                    self.db
                        .quarantine_native_sale(row.id, &error.to_string())
                        .await?;
                    warn!(id = row.id, %error, "quarantined invalid native sale");
                }
            }
        }
        if !sales.is_empty() {
            let store = self.store.clone();
            spawn_blocking(move || {
                store.append_sales(&sales)?;
                store.evict_expired_sales(now_seconds());
                Ok::<_, ultros_store::StoreError>(())
            })
            .await??;
            self.tail_rows += ids.len();
            self.awaiting_ack = ids;
        }
        if complete {
            self.store
                .sales_progress((!self.quarantined).then_some(poll_at));
        }
        Ok(Duration::ZERO)
    }
}

pub(crate) async fn run(db: UltrosDb, store: Arc<UltrosStore>, token: CancellationToken) {
    let mut delivery = Delivery::new(db, store);
    let mut backoff = IDLE;
    let mut report_at = Instant::now();
    while !token.is_cancelled() {
        if Instant::now() >= report_at {
            report_at = Instant::now() + Duration::from_secs(30);
            delivery.quarantined = true;
            if let Ok(stats) = delivery.db.native_sale_backlog().await {
                delivery.quarantined = stats.quarantined_rows > 0;
                metrics::gauge!("ultros_native_sales_pending_approx")
                    .set(stats.approx_pending_rows as f64);
                metrics::gauge!("ultros_native_sales_oldest_seconds").set(stats.oldest_age_seconds);
                metrics::gauge!("ultros_native_sales_quarantined")
                    .set(stats.quarantined_rows as f64);
            }
        }
        let delay = match delivery.step().await {
            Ok(delay) => {
                backoff = IDLE;
                delay
            }
            Err(error) => {
                delivery.store.sales_progress(None);
                metrics::counter!("ultros_native_sales_failures_total").increment(1);
                if error.is::<tokio::task::JoinError>() {
                    // The append may have finished. Restart through WAL recovery.
                    tracing::error!(?error, "native disk task failed, stopping worker");
                    token.cancel();
                    return;
                }
                warn!(
                    ?error,
                    ?backoff,
                    "native sale delivery failed, retaining batch for retry"
                );
                let delay = backoff;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                delay
            }
        };
        if !delay.is_zero() {
            tokio::select! {
                _ = token.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }
}
