use sea_orm_migration::prelude::*;

/// Capture is dormant until an ingest + market worker registers its store.
/// The statement trigger also covers writers running an older binary. No
/// historical scan, backfill, or index build on sale_history is needed.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "SET LOCAL lock_timeout = '5s';
             CREATE TABLE native_sale_subscription (
                 singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                 store_id text NOT NULL CHECK (store_id <> ''),
                 started_at timestamptz NOT NULL DEFAULT now()
             );
             CREATE TABLE native_sale_outbox (
                 id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
                 pg_id integer NOT NULL UNIQUE,
                 sold_date timestamp NOT NULL,
                 item_id integer NOT NULL,
                 hq boolean NOT NULL,
                 world_id integer NOT NULL,
                 price_per_item integer NOT NULL,
                 quantity integer NOT NULL,
                 buying_character_id integer NOT NULL,
                 created_at timestamptz NOT NULL DEFAULT now(),
                 quarantined_reason text
             ) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000);
             CREATE INDEX native_sale_pending ON native_sale_outbox (id)
                 WHERE quarantined_reason IS NULL;
             CREATE INDEX native_sale_quarantined ON native_sale_outbox (id)
                 WHERE quarantined_reason IS NOT NULL;
             CREATE FUNCTION capture_native_sales() RETURNS trigger
             LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
             BEGIN
                 IF EXISTS (SELECT FROM native_sale_subscription) THEN
                     INSERT INTO native_sale_outbox
                         (pg_id, sold_date, item_id, hq, world_id, price_per_item, quantity, buying_character_id)
                     SELECT id, sold_date, sold_item_id, hq, world_id, price_per_item, quantity, buying_character_id
                     FROM new_sales;
                 END IF;
                 RETURN NULL;
             END $$;
             CREATE TRIGGER capture_native_sales AFTER INSERT ON sale_history
                 REFERENCING NEW TABLE AS new_sales FOR EACH STATEMENT
                 EXECUTE FUNCTION capture_native_sales();"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Lock out capture before checking the queue. Never drop unsent or
        // quarantined sales, even when a down migration was requested.
        manager.get_connection().execute_unprepared(
            "SET LOCAL lock_timeout = '5s';
             LOCK TABLE sale_history IN SHARE ROW EXCLUSIVE MODE;
             LOCK TABLE native_sale_subscription, native_sale_outbox IN ACCESS EXCLUSIVE MODE;
             DO $$ BEGIN
                 IF EXISTS (SELECT FROM native_sale_subscription) OR EXISTS (SELECT FROM native_sale_outbox) THEN
                     RAISE EXCEPTION 'Disable native sale capture and resolve the entire outbox before rollback';
                 END IF;
             END $$;
             DROP TRIGGER capture_native_sales ON sale_history;
             DROP FUNCTION capture_native_sales();
             DROP TABLE native_sale_outbox, native_sale_subscription;"
        ).await?;
        Ok(())
    }
}
