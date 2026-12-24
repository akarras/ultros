//! Keeps `sale_history` short once the native store has every sale.
//!
//! A board is one item on one world. Each board keeps
//!
//! - every sale since `complete_since`, in case the store loses its latest
//!   ones, and
//! - its [`NEWEST_SALES`] newest sales however old they are. A page never shows
//!   more, so it needs no other source, whichever worlds it covers.
//!
//! Universalis repeats old sales. One that was removed here would look new, so
//! a board that may have lost sales ignores anything older than what it holds.
use anyhow::Result;
use chrono::NaiveDateTime;
use sea_orm::{ConnectionTrait, DbBackend, FromQueryResult, Statement};

use crate::{
    UltrosDb,
    native_outbox::{BATCH_SIZE, NativeSaleRow, by_ids},
};

/// The most sales any page or lookup may ask of `sale_history` at once.
pub const NEWEST_SALES: u64 = 200;
/// The least that has to stay, so a damaged store can be noticed in time.
pub const MIN_DAYS: u32 = 30;
/// How often old sales are looked for.
const PASS_DAYS: u32 = 7;

/// Selects the time of a board's last guaranteed sale, or no row if the board
/// has fewer. Sales of that same second stay as well.
macro_rules! edge {
    ($world:literal) => {
        concat!(
            "(SELECT sold_date FROM sale_history WHERE sold_item_id = $1 AND world_id = ",
            $world,
            " ORDER BY sold_date DESC OFFSET $2 LIMIT 1)"
        )
    };
}

#[derive(Debug, FromQueryResult)]
pub struct Pass {
    pub complete_since: NaiveDateTime,
    pub after_item: i32,
}

impl UltrosDb {
    /// Starts the next pass or goes on with an interrupted one. `None` if the
    /// last one was recent. The time is committed before anything is deleted,
    /// and never moves back, because removed sales do not return.
    pub async fn begin_sale_trim(&self, days: u32) -> Result<Option<Pass>> {
        anyhow::ensure!(days >= MIN_DAYS, "keep at least {MIN_DAYS} days of sales");
        Ok(Pass::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO sale_retention AS r (complete_since, after_item)
             VALUES ((now() AT TIME ZONE 'UTC') - make_interval(days => $1), 0)
             ON CONFLICT (singleton) DO UPDATE SET
                 complete_since = CASE WHEN r.after_item IS NULL
                     THEN greatest(r.complete_since, excluded.complete_since)
                     ELSE r.complete_since END,
                 pass_started_at = CASE WHEN r.after_item IS NULL
                     THEN now() ELSE r.pass_started_at END,
                 after_item = coalesce(r.after_item, 0)
             WHERE r.after_item IS NOT NULL
                OR r.pass_started_at <= now() - make_interval(days => $2)
             RETURNING complete_since, after_item",
            [(days as i32).into(), (PASS_DAYS as i32).into()],
        ))
        .one(&self.db)
        .await?)
    }

    /// `None` ends the pass.
    pub async fn save_sale_trim(&self, after_item: Option<i32>) -> Result<()> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE sale_retention SET after_item = $1",
                [after_item.into()],
            ))
            .await?;
        Ok(())
    }

    pub async fn next_sold_item(&self, after: i32) -> Result<Option<i32>> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT min(sold_item_id) AS item FROM sale_history WHERE sold_item_id > $1",
                [after.into()],
            ))
            .await?;
        Ok(match row {
            Some(row) => row.try_get("", "item")?,
            None => None,
        })
    }

    /// Up to one batch of an item's sales that no board has to keep. Here
    /// `id` repeats `pg_id`.
    pub async fn old_sales(&self, item: i32, pass: &Pass) -> Result<Vec<NativeSaleRow>> {
        Ok(
            NativeSaleRow::find_by_statement(Statement::from_sql_and_values(
                DbBackend::Postgres,
                concat!(
                "SELECT s.id::bigint AS id, s.id AS pg_id, s.sold_date, s.sold_item_id AS item_id,
                     s.hq, s.world_id, s.price_per_item, s.quantity, s.buying_character_id
                 FROM world w
                 CROSS JOIN LATERAL ",
                edge!("w.id"),
                " edge
                 CROSS JOIN LATERAL (
                     SELECT * FROM sale_history
                     WHERE sold_item_id = $1 AND world_id = w.id
                       AND sold_date < least(edge.sold_date, $3)
                     LIMIT $4
                 ) s
                 WHERE EXISTS (
                     SELECT FROM sale_history
                     WHERE sold_item_id = $1 AND world_id = w.id AND sold_date < $3
                 )
                 LIMIT $4"
            ),
                [
                    item.into(),
                    (NEWEST_SALES as i64 - 1).into(),
                    pass.complete_since.into(),
                    (BATCH_SIZE as i64).into(),
                ],
            ))
            .all(&self.db)
            .await?,
        )
    }

    pub async fn delete_sales(&self, ids: &[i32]) -> Result<u64> {
        let mut deleted = 0;
        for chunk in ids.chunks(BATCH_SIZE) {
            deleted += self
                .db
                .execute_raw(by_ids("DELETE FROM sale_history WHERE id IN", chunk))
                .await?
                .rows_affected();
        }
        Ok(deleted)
    }

    /// `None` while `sale_history` has never been trimmed.
    async fn sales_complete_since(&self) -> Result<Option<NaiveDateTime>> {
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT complete_since FROM sale_retention",
            ))
            .await?;
        Ok(row
            .map(|row| row.try_get("", "complete_since"))
            .transpose()?)
    }

    /// Cuts newest-first sales of several boards where some of them may have
    /// lost theirs. The rest would show quiet worlds only.
    pub(crate) async fn cut_incomplete<T>(
        &self,
        sales: &mut Vec<T>,
        sold: impl Fn(&T) -> NaiveDateTime,
    ) -> Result<()> {
        let safe = NEWEST_SALES as usize;
        if sales.len() > safe
            && self.db.get_database_backend() == DbBackend::Postgres
            && let Some(since) = self.sales_complete_since().await?
        {
            let recent = sales[safe..].partition_point(|sale| sold(sale) >= since);
            sales.truncate(safe + recent);
        }
        Ok(())
    }
}

/// Sales before this time may have been removed from the board. `None` if it
/// has all of its history.
pub(crate) async fn unknown_before(
    db: &impl ConnectionTrait,
    item: i32,
    world: i32,
) -> Result<Option<NaiveDateTime>> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            concat!(
                "SELECT least(r.complete_since, edge.sold_date) AS edge
                 FROM sale_retention r CROSS JOIN LATERAL ",
                edge!("$3"),
                " edge"
            ),
            [item.into(), (NEWEST_SALES as i64 - 1).into(), world.into()],
        ))
        .await?;
    Ok(row.map(|row| row.try_get("", "edge")).transpose()?)
}
