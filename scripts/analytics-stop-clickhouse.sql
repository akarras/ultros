-- Quiesce ALL writers, drain all queues, then stop the worker before running.
-- psql -Xq -v store_id="$(cat "$store/native-sale-store-id")" -f ...
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout = '5s';
LOCK TABLE sale_history, active_listing, native_sale_outbox, native_market_outbox,
    clickhouse_sale_outbox, native_sale_subscription IN SHARE ROW EXCLUSIVE MODE;
SELECT set_config('ultros.expected_store', :'store_id', true) AS expected \gset
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM native_sale_subscription WHERE clickhouse_sales
                   AND store_id = current_setting('ultros.expected_store')) THEN
        RAISE EXCEPTION 'Expected active dual delivery and the bound native volume';
    END IF;
    IF EXISTS (SELECT FROM clickhouse_sale_outbox)
       OR EXISTS (SELECT FROM native_sale_outbox)
       OR EXISTS (SELECT FROM native_market_outbox) THEN
        RAISE EXCEPTION 'Resolve and drain all pending and quarantined deliveries first';
    END IF;
END $$;
-- Reserve an unused identity while inserts are excluded. No reliance on
-- timestamps, sale IDs, or sequence values observed during concurrent writes.
UPDATE native_sale_subscription SET clickhouse_sales = false,
    clickhouse_stop_id = nextval(pg_get_serial_sequence('native_market_outbox','id'))
RETURNING clickhouse_stop_id;
COMMIT;
