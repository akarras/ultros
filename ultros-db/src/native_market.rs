//! Transactional capture of the observations that a current board or sale
//! cannot reconstruct. All writers consult the same durable subscription,
//! including manual refreshes in web-only replicas.
use crate::{
    UltrosDb,
    listings::{ListingChange, ListingChangeKind},
    native_outbox::{BATCH_SIZE, NativeBacklog, by_ids},
};
use anyhow::{Result, ensure};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, FromQueryResult, Statement};
use ultros_api_types::{
    SaleHistory, UnknownCharacter,
    market_event::{ListingAction, ListingSource, MarketEvent},
};

#[derive(FromQueryResult)]
pub struct PendingEvent {
    pub id: i64,
    pub payload: String,
}

const PENDING: &str = "SELECT id, payload::text AS payload
    FROM native_market_outbox WHERE quarantined_reason IS NULL";

async fn enqueue(tx: &DatabaseTransaction, events: &[MarketEvent]) -> Result<usize> {
    let mut written = 0;
    for batch in events.chunks(BATCH_SIZE) {
        let result = tx
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO native_market_outbox (payload)
             SELECT observation FROM jsonb_array_elements($1::jsonb) observation
             WHERE EXISTS (SELECT FROM native_sale_subscription)",
                [serde_json::to_string(batch)?.into()],
            ))
            .await?;
        written += result.rows_affected() as usize;
    }
    Ok(written)
}

/// The board lock covers the existing rows and the changes that actually
/// reached INSERT/DELETE RETURNING. Ignore the in-memory bus and its loss
/// semantics. A full board reconciliation is one transition per quality.
pub(crate) struct BoardPrices(Vec<(i64, bool, i32)>);

impl BoardPrices {
    pub fn capture<T>(rows: &[(crate::entity::active_listing::Model, T)]) -> Self {
        Self(
            rows.iter()
                .map(|(r, _)| (r.id, r.hq, r.price_per_unit))
                .collect(),
        )
    }

    fn transitions(&self, changes: &[ListingChange], out: &mut Vec<MarketEvent>) {
        let Some(first) = changes.first() else {
            return;
        };
        let touched = changes
            .iter()
            .map(|c| c.row.id)
            .collect::<std::collections::HashSet<_>>();
        for hq in [false, true] {
            let board = self.0.iter().filter(|r| r.1 == hq);
            let before = board.clone().map(|r| r.2).min();
            let after = board
                .filter(|r| !touched.contains(&r.0))
                .map(|r| r.2)
                .chain(
                    changes
                        .iter()
                        .filter(|c| c.row.hq == hq && c.kind != ListingChangeKind::Removed)
                        .map(|c| c.row.price_per_unit),
                )
                .min();
            if before != after {
                out.push(MarketEvent::Floor {
                    at: first.observed_at.timestamp(),
                    world: first.row.world_id,
                    item: first.row.item_id,
                    hq,
                    price: after.unwrap_or_default(),
                    reason: if before.is_none() || after.is_some_and(|p| Some(p) < before) {
                        1
                    } else {
                        2
                    },
                });
            }
        }
    }
}

pub(crate) async fn listings(
    tx: &DatabaseTransaction,
    changes: &[ListingChange],
    source: ListingSource,
    before: BoardPrices,
) -> Result<()> {
    let mut observations = changes
        .iter()
        .map(|change| {
            let row = &change.row;
            MarketEvent::Listing {
                at: change.observed_at.timestamp(),
                world: row.world_id,
                item: row.item_id,
                hq: row.hq,
                price: row.price_per_unit,
                quantity: row.quantity,
                action: match change.kind {
                    ListingChangeKind::Added => ListingAction::Added,
                    ListingChangeKind::Updated => ListingAction::Updated,
                    ListingChangeKind::Removed => ListingAction::Removed,
                },
                source,
                listing_id: row.listing_id.clone().unwrap_or_default(),
                pg_id: row.id,
                retainer: row.retainer_id,
                previous_price: change.prev_price_per_unit.unwrap_or(0),
                previous_quantity: change.prev_quantity.unwrap_or(0),
                reviewed_at: row.timestamp.and_utc().timestamp(),
            }
        })
        .collect::<Vec<_>>();
    before.transitions(changes, &mut observations);
    enqueue(tx, &observations).await?;
    Ok(())
}

pub(crate) async fn receipts(
    tx: &DatabaseTransaction,
    sales: &[(SaleHistory, UnknownCharacter)],
    at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let observations = sales
        .iter()
        .map(|(sale, _)| MarketEvent::Receipt {
            at: at.timestamp(),
            world: sale.world_id,
            item: sale.sold_item_id,
            hq: sale.hq,
            price: sale.price_per_item,
            quantity: sale.quantity,
            pg_id: sale.id,
            sold_at: sale.sold_date.and_utc().timestamp(),
        })
        .collect::<Vec<_>>();
    enqueue(tx, &observations).await?;
    Ok(())
}

impl UltrosDb {
    /// An anchor must never commit if any earlier floor in this resync failed.
    pub async fn enqueue_native_floors(&self, events: &[MarketEvent]) -> Result<()> {
        use sea_orm::TransactionTrait;
        ensure!(
            events
                .iter()
                .all(|e| matches!(e, MarketEvent::Floor { .. } | MarketEvent::Anchor { .. })),
            "expected floor observations or anchors"
        );
        let tx = self.db.begin().await?;
        ensure!(
            enqueue(&tx, events).await? == events.len(),
            "missing native subscription"
        );
        tx.commit().await?;
        Ok(())
    }

    pub async fn native_market_batch(&self) -> Result<Vec<PendingEvent>> {
        Ok(PendingEvent::find_by_statement(Statement::from_string(
            DbBackend::Postgres,
            format!("{PENDING} ORDER BY id LIMIT {BATCH_SIZE}"),
        ))
        .all(&self.db)
        .await?)
    }

    pub async fn native_market_recovery_rows(&self, ids: &[i64]) -> Result<Vec<PendingEvent>> {
        let mut rows = Vec::new();
        for chunk in ids.chunks(BATCH_SIZE) {
            rows.extend(
                PendingEvent::find_by_statement(by_ids(&format!("{PENDING} AND id IN"), chunk))
                    .all(&self.db)
                    .await?,
            );
        }
        Ok(rows)
    }

    pub async fn ack_native_market(&self, ids: &[i64]) -> Result<()> {
        for chunk in ids.chunks(BATCH_SIZE) {
            self.db
                .execute_raw(by_ids(
                    "DELETE FROM native_market_outbox WHERE quarantined_reason IS NULL AND id IN",
                    chunk,
                ))
                .await?;
        }
        Ok(())
    }

    pub async fn quarantine_native_market(&self, id: i64, reason: &str) -> Result<()> {
        self.db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "UPDATE native_market_outbox SET quarantined_reason = $2 WHERE id = $1 AND quarantined_reason IS NULL",
            [id.into(), reason.into()])).await?;
        Ok(())
    }

    pub async fn native_market_backlog(&self) -> Result<NativeBacklog> {
        NativeBacklog::find_by_statement(Statement::from_string(DbBackend::Postgres,
            "SELECT COALESCE((SELECT max(id) - min(id) + 1 FROM native_market_outbox
                       WHERE quarantined_reason IS NULL), 0) AS approx_pending_rows,
                    GREATEST(0, (SELECT EXTRACT(EPOCH FROM (now() - created_at))
                       FROM native_market_outbox WHERE quarantined_reason IS NULL
                       ORDER BY id LIMIT 1))::double precision AS oldest_age_seconds,
                    (SELECT count(*) FROM native_market_outbox WHERE quarantined_reason IS NOT NULL) AS quarantined_rows"))
            .one(&self.db).await?.ok_or_else(|| anyhow::anyhow!("missing market backlog"))
    }

    pub async fn native_market_acknowledged(&self) -> Result<u64> {
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT market_acknowledged FROM native_sale_subscription",
            ))
            .await?
            .ok_or_else(|| anyhow::anyhow!("missing native subscription"))?;
        Ok(u64::try_from(
            row.try_get::<i64>("", "market_acknowledged")?,
        )?)
    }

    /// An unset subscription preserves the existing ClickHouse writer.
    pub async fn analytics_subscription(&self) -> Result<Option<(i64, bool)>> {
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT ceil(extract(epoch from started_at))::bigint AS start_second,
             clickhouse_sales FROM native_sale_subscription",
            ))
            .await?;
        row.map(|r| {
            Ok((
                r.try_get("", "start_second")?,
                r.try_get("", "clickhouse_sales")?,
            ))
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_db::{disposable_plugin_database, listing, seed_market};
    use chrono::Utc;
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{ConnectOptions, Database};
    use universalis::{ItemId, SaleView, WorldId};

    #[tokio::test]
    #[ignore = "requires a disposable ULTROS_PLUGIN_TEST_DATABASE_URL"]
    async fn native_market_captures_exact_board_changes_and_real_receipts() -> Result<()> {
        let url = std::env::var("ULTROS_PLUGIN_TEST_DATABASE_URL")?;
        ensure!(
            disposable_plugin_database(&url),
            "requires a loopback test database"
        );
        let schema = format!("event_trial_{}", Utc::now().timestamp_micros());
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
        seed_market(&db).await;
        let world = WorldId(30001);
        let item = ItemId(9010);
        let a = listing("A", 100);
        db.add_listings(vec![a.clone()], item, world).await?;
        assert!(db.native_market_batch().await?.is_empty());
        db.register_native_sales("test-events").await?;
        // Force a queue failure. Neither row nor revision should have changed.
        let token = db.capture_listing_board(world, item).await?;
        conn.execute_unprepared(
            "ALTER TABLE native_market_outbox ADD CONSTRAINT fail_insert CHECK (false)",
        )
        .await?;
        assert!(
            db.remove_listings(vec![a.clone()], item, world)
                .await
                .is_err()
        );
        conn.execute_unprepared("ALTER TABLE native_market_outbox DROP CONSTRAINT fail_insert")
            .await?;
        let b = listing("A", 90);
        db.update_listings(vec![b.clone()], item, world, token)
            .await?;
        let token = db.capture_listing_board(world, item).await?;
        db.update_listings_from(vec![], item, world, token, ListingSource::Manual)
            .await?;
        db.add_listings(vec![b.clone()], item, world).await?;
        db.remove_listings(vec![b.clone()], item, world).await?;
        db.remove_listings(vec![b], item, world).await?;
        let now = Utc::now();
        let view = SaleView {
            hq: false,
            price_per_unit: 80,
            quantity: 1,
            timestamp: now.into(),
            on_mannequin: false,
            world_name: None,
            world_id: None,
            buyer_name: "Receipt".into(),
            total: 80,
        };
        db.update_sales(vec![view.clone()], ItemId(9011), world)
            .await?;
        assert_eq!(db.fetch_sale_outbox_batch(10).await?.len(), 1);
        conn.execute_unprepared(
            "UPDATE native_sale_subscription SET clickhouse_sales=false,
                clickhouse_stop_id=nextval(pg_get_serial_sequence('native_market_outbox','id'))",
        )
        .await?;
        let received = now - chrono::Duration::seconds(35);
        for at in [received, now] {
            db.update_sales_with_receipt(vec![view.clone()], item, world, Some(at))
                .await?;
        }
        assert_eq!(db.fetch_sale_outbox_batch(10).await?.len(), 1);
        assert_eq!(db.native_sale_batch().await?.len(), 2);
        let rows = db.native_market_batch().await?;
        let events = rows
            .iter()
            .map(|row| serde_json::from_str::<MarketEvent>(&row.payload))
            .collect::<Result<Vec<_>, _>>()?;
        assert!(matches!(events.as_slice(), [
            MarketEvent::Listing { action: ListingAction::Updated, source: ListingSource::Catchup, previous_price:100, price:90,.. },
            MarketEvent::Floor { price: 90, reason:1, .. },
            MarketEvent::Listing { action: ListingAction::Removed, source: ListingSource::Manual, .. },
            MarketEvent::Floor { price: 0, reason:2, .. },
            MarketEvent::Listing { action: ListingAction::Added, source: ListingSource::Websocket, .. },
            MarketEvent::Floor { price: 90, reason:1, .. },
            MarketEvent::Listing { action: ListingAction::Removed, source: ListingSource::Websocket, .. },
            MarketEvent::Floor { price: 0, reason:2, .. },
            MarketEvent::SaleReplay { price: 80, .. },
            MarketEvent::Receipt { at,.. }
        ] if *at == received.timestamp()));
        assert!(
            conn.execute_unprepared("DELETE FROM native_sale_subscription")
                .await
                .is_err()
        );
        db.quarantine_native_market(rows[0].id, "test").await?;
        let ids = rows.iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(db.native_market_recovery_rows(&ids).await?.len(), 9);
        db.ack_native_market(&ids).await?;
        db.ack_native_market(&ids).await?;
        assert_eq!(db.native_market_acknowledged().await?, 9);
        assert_eq!(db.native_market_backlog().await?.quarantined_rows, 1);
        assert!(db.native_market_batch().await?.is_empty());
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await?;
        Ok(())
    }
}
