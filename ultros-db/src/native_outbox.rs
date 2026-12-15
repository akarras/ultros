//! Independent, single-store delivery queue populated by the sale_history trigger.
//! Never advance a cursor. Concurrent transactions can commit in either order.
use anyhow::{Result, ensure};
use chrono::NaiveDateTime;
use sea_orm::{ConnectionTrait, DbBackend, FromQueryResult, Statement, TransactionTrait, Value};

use crate::UltrosDb;

pub const BATCH_SIZE: usize = 1_000;

#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct NativeSaleRow {
    pub id: i64,
    pub pg_id: i32,
    pub sold_date: NaiveDateTime,
    pub item_id: i32,
    pub hq: bool,
    pub world_id: i32,
    pub price_per_item: i32,
    pub quantity: i32,
    pub buying_character_id: i32,
}

#[derive(Debug, FromQueryResult)]
pub struct NativeBacklog {
    pub approx_pending_rows: i64,
    pub oldest_age_seconds: f64,
    pub quarantined_rows: i64,
}

const PENDING: &str = "SELECT id, pg_id, sold_date, item_id, hq, world_id,
    price_per_item, quantity, buying_character_id FROM native_sale_outbox
    WHERE quarantined_reason IS NULL";

pub(crate) fn by_ids<T: Copy + Into<Value>>(prefix: &str, ids: &[T]) -> Statement {
    let params = (1..=ids.len())
        .map(|i| format!("${i}"))
        .collect::<Vec<_>>()
        .join(",");
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!("{prefix} ({params})"),
        ids.iter().copied().map(Into::into),
    )
}

impl UltrosDb {
    /// One durable subscriber per database. A different volume must reconcile
    /// the already acknowledged history before an operator can rebind it.
    pub async fn register_native_sales(&self, store_id: &str) -> Result<()> {
        ensure!(!store_id.is_empty(), "empty native store identity");
        let tx = self.db.begin().await?;
        let subscription = Statement::from_string(
            DbBackend::Postgres,
            "SELECT store_id FROM native_sale_subscription",
        );
        let mut row = tx.query_one_raw(subscription.clone()).await?;
        if row.is_none() {
            // Fence in-flight inserts only on first activation.
            tx.execute_unprepared(
                "SET LOCAL lock_timeout = '5s';
                LOCK TABLE sale_history, active_listing IN SHARE ROW EXCLUSIVE MODE",
            )
            .await?;
            tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "INSERT INTO native_sale_subscription (store_id,started_at) VALUES ($1,clock_timestamp()) ON CONFLICT DO NOTHING",
                [store_id.into()])).await?;
            row = tx.query_one_raw(subscription).await?;
        }
        let owner: String = row
            .ok_or_else(|| anyhow::anyhow!("missing native subscription"))?
            .try_get("", "store_id")?;
        ensure!(
            owner == store_id,
            "native sales are bound to another store, check ULTROS_STORE_DIR and recover the original volume"
        );
        tx.commit().await?;
        Ok(())
    }

    pub async fn native_sale_acknowledged(&self) -> Result<u64> {
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT sales_acknowledged FROM native_sale_subscription",
            ))
            .await?
            .ok_or_else(|| anyhow::anyhow!("missing native subscription"))?;
        Ok(u64::try_from(
            row.try_get::<i64>("", "sales_acknowledged")?,
        )?)
    }

    pub async fn native_sale_batch(&self) -> Result<Vec<NativeSaleRow>> {
        Ok(NativeSaleRow::find_by_statement(Statement::from_string(
            DbBackend::Postgres,
            format!("{PENDING} ORDER BY id LIMIT {BATCH_SIZE}"),
        ))
        .all(&self.db)
        .await?)
    }

    /// Indexed recovery lookup, including signed sale IDs. A missing ID has
    /// already been acknowledged or predates capture.
    pub async fn native_sale_recovery_rows(&self, pg_ids: &[i32]) -> Result<Vec<NativeSaleRow>> {
        let mut rows = Vec::new();
        for chunk in pg_ids.chunks(BATCH_SIZE) {
            rows.extend(
                NativeSaleRow::find_by_statement(by_ids(&format!("{PENDING} AND pg_id IN"), chunk))
                    .all(&self.db)
                    .await?,
            );
        }
        Ok(rows)
    }

    pub async fn ack_native_sales(&self, ids: &[i64]) -> Result<u64> {
        let mut deleted = 0;
        for chunk in ids.chunks(BATCH_SIZE) {
            deleted += self
                .db
                .execute_raw(by_ids(
                    "DELETE FROM native_sale_outbox WHERE quarantined_reason IS NULL AND id IN",
                    chunk,
                ))
                .await?
                .rows_affected();
        }
        Ok(deleted)
    }

    pub async fn quarantine_native_sale(&self, id: i64, reason: &str) -> Result<()> {
        self.db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "UPDATE native_sale_outbox SET quarantined_reason = $2 WHERE id = $1 AND quarantined_reason IS NULL",
            [id.into(), reason.into()])).await?;
        Ok(())
    }

    pub async fn native_sale_backlog(&self) -> Result<NativeBacklog> {
        NativeBacklog::find_by_statement(Statement::from_string(DbBackend::Postgres,
            "SELECT COALESCE((SELECT max(id) - min(id) + 1 FROM native_sale_outbox
                         WHERE quarantined_reason IS NULL), 0) AS approx_pending_rows,
                    GREATEST(0, (SELECT EXTRACT(EPOCH FROM (now() - created_at))
                         FROM native_sale_outbox WHERE quarantined_reason IS NULL
                         ORDER BY id LIMIT 1))::double precision AS oldest_age_seconds,
                    (SELECT count(*) FROM native_sale_outbox WHERE quarantined_reason IS NOT NULL) AS quarantined_rows"))
            .one(&self.db).await?.ok_or_else(|| anyhow::anyhow!("missing native sale backlog"))
    }
}
