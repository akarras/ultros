//! The private rollout console shares the web pool. No account, IP, URL,
//! query string or raw cookie value is part of these tables.
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, FromQueryResult, Statement,
    TransactionTrait,
};
use serde::Serialize;

#[derive(Clone)]
pub struct Store(pub DatabaseConnection);

#[derive(FromQueryResult)]
pub struct Control {
    pub revision: i64,
    pub rules: serde_json::Value,
}

#[derive(Serialize, FromQueryResult, Default)]
pub struct Counts {
    pub tool: String,
    pub source: String,
    pub outcome: String,
    pub events: i64,
    pub bytes: i64,
    pub elapsed_us: i64,
}

#[derive(Serialize)]
pub struct Delivery {
    pub id: i64,
    pub outcome: &'static str,
    pub elapsed_us: i64,
}

#[derive(Serialize, FromQueryResult)]
pub struct Arm {
    pub study: String,
    pub arm: String,
    pub assigned: i64,
    pub delivered: i64,
    pub fallbacks: i64,
    pub failed: i64,
    pub observed: i64,
    pub unconfirmed: i64,
    pub median_origin_ms: Option<f64>,
    pub reported: i64,
    pub ready: i64,
    pub timeout: i64,
    pub hidden: i64,
    pub median_ms: Option<f64>,
}

const PG: DbBackend = DbBackend::Postgres;

impl Store {
    pub async fn control(&self) -> Result<Control, DbErr> {
        Control::find_by_statement(Statement::from_string(
            PG,
            "SELECT revision, rules FROM topcoat_control WHERE singleton",
        ))
        .one(&self.0)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("Missing rollout configuration".into()))
    }

    /// Compare and swap, including for emergency stops. Never silently overwrite
    /// another operator's edit or re-enable a rule from an old dashboard tab.
    pub async fn replace(&self, revision: i64, rules: serde_json::Value) -> Result<bool, DbErr> {
        Ok(self
            .0
            .execute_raw(Statement::from_sql_and_values(
                PG,
                "UPDATE topcoat_control SET revision = revision + 1,
                 rules = $2, changed_at = now()
             WHERE singleton AND revision = $1",
                [revision.into(), rules.into()],
            ))
            .await?
            .rows_affected()
            == 1)
    }

    /// A single bounded batch per flush, regardless of request volume.
    /// Repeating `deliveries` is harmless; repeating `counts` adds them twice.
    pub async fn flush(&self, counts: &[Counts], deliveries: &[Delivery]) -> Result<(), DbErr> {
        if counts.is_empty() && deliveries.is_empty() {
            return Ok(());
        }
        let batch = serde_json::to_value(counts).map_err(|e| DbErr::Custom(e.to_string()))?;
        let deliveries =
            serde_json::to_value(deliveries).map_err(|e| DbErr::Custom(e.to_string()))?;
        self.0.execute_raw(Statement::from_sql_and_values(PG,
            "WITH first_visits AS (
                 UPDATE topcoat_exposure AS e SET delivery = d.outcome, delivery_us = d.elapsed_us
                 FROM jsonb_to_recordset($2) AS d(id bigint, outcome text, elapsed_us bigint)
                 WHERE d.id = e.id AND e.delivery IS NULL
             )
             INSERT INTO topcoat_hourly (hour, tool, source, outcome, events, bytes, elapsed_us)
             SELECT date_trunc('hour',now(),'UTC'), tool, source, outcome, events, bytes, elapsed_us
             FROM jsonb_to_recordset($1) AS batch(
                 tool text, source text, outcome text, events bigint, bytes bigint, elapsed_us bigint)
             ORDER BY tool, source, outcome
             ON CONFLICT (hour, tool, source, outcome) DO UPDATE SET
                 events = topcoat_hourly.events + EXCLUDED.events,
                 bytes = topcoat_hourly.bytes + EXCLUDED.bytes,
                 elapsed_us = topcoat_hourly.elapsed_us + EXCLUDED.elapsed_us",
            [batch.into(),deliveries.into()])).await?;
        Ok(())
    }

    pub async fn counts(&self) -> Result<Vec<Counts>, DbErr> {
        Counts::find_by_statement(Statement::from_string(
            PG,
            "SELECT tool, source, outcome, sum(events)::bigint AS events,
                  sum(bytes)::bigint AS bytes, sum(elapsed_us)::bigint AS elapsed_us
             FROM topcoat_hourly
             WHERE hour >= date_trunc('hour',now(),'UTC') - interval '23 hours'
             GROUP BY tool, source, outcome ORDER BY tool, source, outcome",
        ))
        .all(&self.0)
        .await
    }

    /// Only the initial document can enter the primary denominator. Check the
    /// current revision as well, in case a stop raced a replica's policy refresh.
    pub async fn assign(
        &self,
        revision: i64,
        study: &str,
        hash: &[u8; 32],
        arm: &str,
    ) -> Result<Option<i64>, DbErr> {
        // The caller has a short deadline. PostgreSQL can finish a statement
        // even after its future is dropped. Require an explicit commit so an
        // insert still waiting on a lock at cancellation cannot enroll a row.
        let transaction = self.0.begin().await?;
        // Bound the server's lock wait too, so a cancelled request cannot
        // hold a pooled connection indefinitely. The shared row lock permits
        // concurrent assignments but serializes them against operator edits.
        transaction
            .execute_unprepared("SET LOCAL lock_timeout = '250ms'")
            .await?;
        let id = transaction
            .query_one_raw(Statement::from_sql_and_values(
                PG,
                "INSERT INTO topcoat_exposure (study, subject, arm)
             SELECT $1, $2, $3 FROM topcoat_control WHERE singleton AND revision = $4 FOR SHARE
             ON CONFLICT (study, subject) DO NOTHING RETURNING id",
                [
                    study.into(),
                    hash.to_vec().into(),
                    arm.into(),
                    revision.into(),
                ],
            ))
            .await?
            .map(|row| row.try_get("", "id"))
            .transpose()?;
        transaction.commit().await?;
        Ok(id)
    }

    /// No unassigned, duplicate, or late beacon can create or replace a result.
    pub async fn report(
        &self,
        study: &str,
        hash: &[u8; 32],
        result: &str,
        ms: i32,
    ) -> Result<bool, DbErr> {
        Ok(self
            .0
            .execute_raw(Statement::from_sql_and_values(
                PG,
                "UPDATE topcoat_exposure SET result = $3, elapsed_ms = $4
             WHERE study = $1 AND subject = $2 AND result IS NULL
               AND assigned_at > now() - interval '2 minutes'",
                [study.into(), hash.to_vec().into(), result.into(), ms.into()],
            ))
            .await?
            .rows_affected()
            == 1)
    }

    pub async fn arms(&self) -> Result<Vec<Arm>, DbErr> {
        Arm::find_by_statement(Statement::from_string(
            PG,
            "SELECT study, arm, count(*) AS assigned, count(result) AS reported,
                count(*) FILTER (WHERE delivery = 'complete') AS delivered,
                count(*) FILTER (WHERE delivery IN ('fallback','full','locale')) AS fallbacks,
                count(*) FILTER (WHERE delivery IN ('error','http_error','dropped','redirect')) AS failed,
                count(delivery) AS observed,
                count(*) FILTER (WHERE delivery IS NULL AND result IS NULL) AS unconfirmed,
                percentile_cont(0.5) WITHIN GROUP (ORDER BY delivery_us)
                    FILTER (WHERE delivery = 'complete') / 1000.0 AS median_origin_ms,
                count(*) FILTER (WHERE result IN ('price','empty') AND elapsed_ms <= 2000) AS ready,
                count(*) FILTER (WHERE result = 'timeout') AS timeout,
                count(*) FILTER (WHERE result = 'hidden') AS hidden,
                percentile_cont(0.5) WITHIN GROUP (ORDER BY elapsed_ms)
                    FILTER (WHERE result IN ('price','empty')) AS median_ms
             FROM topcoat_exposure
             GROUP BY study, arm ORDER BY study, arm",
        ))
        .all(&self.0)
        .await
    }

    pub async fn prune(&self) -> Result<(), DbErr> {
        // Studies run for at most 28 days. Keep a week to read the final totals.
        self.0
            .execute_unprepared(
                "DELETE FROM topcoat_exposure WHERE assigned_at < now() - interval '35 days';
             DELETE FROM topcoat_hourly WHERE hour < now() - interval '35 days'",
            )
            .await?;
        Ok(())
    }
}
