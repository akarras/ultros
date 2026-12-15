use sea_orm_migration::prelude::*;

/// One delivery per committed observation. The PG foreign key prevents
/// unbinding the volume with unapplied evidence, including quarantines.
/// No active_listing or sale_history rows are read or rewritten.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "SET LOCAL lock_timeout = '5s';
             ALTER TABLE native_sale_subscription
                ADD COLUMN clickhouse_sales boolean NOT NULL DEFAULT true,
                ADD COLUMN clickhouse_stop_id bigint,
                ADD COLUMN sales_acknowledged bigint NOT NULL DEFAULT 0,
                ADD COLUMN market_acknowledged bigint NOT NULL DEFAULT 0,
                ADD COLUMN replay_rows bigint NOT NULL DEFAULT 0,
                ADD COLUMN replay_id_sum numeric NOT NULL DEFAULT 0,
                ADD CONSTRAINT native_stop_boundary CHECK (
                    (clickhouse_sales AND clickhouse_stop_id IS NULL AND replay_rows = 0 AND replay_id_sum = 0)
                    OR (NOT clickhouse_sales AND clickhouse_stop_id IS NOT NULL AND clickhouse_stop_id > 0));
             CREATE TABLE native_market_outbox (
                 id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
                 singleton boolean NOT NULL DEFAULT true REFERENCES native_sale_subscription(singleton),
                 payload jsonb NOT NULL,
                 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
                 quarantined_reason text
             ) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000);
             CREATE INDEX native_market_pending ON native_market_outbox (id)
                 WHERE quarantined_reason IS NULL;
             CREATE INDEX native_market_quarantined ON native_market_outbox (id)
                 WHERE quarantined_reason IS NOT NULL;

             -- The regular receipt stream intentionally excludes catch-up sales.
             -- Record every sale independently for rollback while the legacy
             -- sink is paused, even from an older or non-websocket producer.
             CREATE FUNCTION capture_sale_replay() RETURNS trigger
             LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
             BEGIN
                 IF EXISTS (SELECT FROM native_sale_subscription WHERE NOT clickhouse_sales) THEN
                     INSERT INTO native_market_outbox(payload)
                     SELECT jsonb_build_object(
                         'event', 'SaleReplay', 'at', floor(extract(epoch FROM created_at))::bigint,
                         'world', world_id, 'item', item_id, 'hq', hq, 'price', price_per_item,
                         'quantity', quantity, 'pg_id', pg_id, 'buyer_id', buying_character_id,
                         'sold_at', floor(extract(epoch FROM sold_date))::bigint)
                     FROM new_deliveries;
                 END IF;
                 RETURN NULL;
             END $$;
             CREATE TRIGGER capture_sale_replay AFTER INSERT ON native_sale_outbox
                 REFERENCING NEW TABLE AS new_deliveries FOR EACH STATEMENT
                 EXECUTE FUNCTION capture_sale_replay();

             -- Only the single drainer touches these counters, once per
             -- committed acknowledgement. Empty retries do not double count.
             CREATE FUNCTION count_sale_acknowledgements() RETURNS trigger
             LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
             BEGIN
                 UPDATE native_sale_subscription
                 SET sales_acknowledged = sales_acknowledged + batch.rows
                 FROM (SELECT count(*) AS rows FROM delivered) batch
                 WHERE batch.rows > 0;
                 RETURN NULL;
             END $$;
             CREATE TRIGGER count_sale_acknowledgements AFTER DELETE ON native_sale_outbox
                 REFERENCING OLD TABLE AS delivered FOR EACH STATEMENT
                 EXECUTE FUNCTION count_sale_acknowledgements();
             CREATE FUNCTION count_market_acknowledgements() RETURNS trigger
             LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
             BEGIN
                 UPDATE native_sale_subscription
                 SET market_acknowledged = market_acknowledged + batch.rows,
                     replay_rows = replay_rows + CASE WHEN clickhouse_sales THEN 0 ELSE batch.rows END,
                     replay_id_sum = replay_id_sum + CASE WHEN clickhouse_sales THEN 0 ELSE batch.ids END
                 FROM (SELECT count(*) AS rows, sum(id) AS ids FROM delivered) batch
                 WHERE batch.rows > 0;
                 RETURN NULL;
             END $$;
             CREATE TRIGGER count_market_acknowledgements AFTER DELETE ON native_market_outbox
                 REFERENCING OLD TABLE AS delivered FOR EACH STATEMENT
                 EXECUTE FUNCTION count_market_acknowledgements();"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "SET LOCAL lock_timeout = '5s';
             LOCK TABLE native_sale_outbox, native_market_outbox, native_sale_subscription IN ACCESS EXCLUSIVE MODE;
             DO $$ BEGIN
                 IF EXISTS (SELECT FROM native_sale_subscription) OR EXISTS (SELECT FROM native_market_outbox) THEN
                     RAISE EXCEPTION 'Disable native capture and resolve market observations before rollback';
                 END IF;
             END $$;
             DROP TRIGGER count_sale_acknowledgements ON native_sale_outbox;
             DROP FUNCTION count_sale_acknowledgements();
             DROP TRIGGER capture_sale_replay ON native_sale_outbox;
             DROP FUNCTION capture_sale_replay();
             DROP TABLE native_market_outbox;
             DROP FUNCTION count_market_acknowledgements();
             ALTER TABLE native_sale_subscription
                 DROP CONSTRAINT native_stop_boundary,
                 DROP COLUMN clickhouse_stop_id, DROP COLUMN clickhouse_sales,
                 DROP COLUMN sales_acknowledged, DROP COLUMN market_acknowledged, DROP COLUMN replay_rows, DROP COLUMN replay_id_sum;"
        ).await?;
        Ok(())
    }
}
