-- With all producers and the worker stopped and the outboxes drained:
-- psql -XqtA -f scripts/analytics-delta-boundary.sql > boundary.json
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout = '5s';
LOCK TABLE sale_history, active_listing, native_sale_outbox, native_market_outbox,
    clickhouse_sale_outbox, native_sale_subscription IN SHARE ROW EXCLUSIVE MODE;
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM native_sale_subscription WHERE NOT clickhouse_sales)
       OR EXISTS (SELECT FROM clickhouse_sale_outbox)
       OR EXISTS (SELECT FROM native_sale_outbox)
       OR EXISTS (SELECT FROM native_market_outbox) THEN
        RAISE EXCEPTION 'Expected retired ClickHouse writes and empty queues including quarantines';
    END IF;
END $$;
SELECT json_build_object('store_id', store_id, 'stop_id', clickhouse_stop_id,
    'acknowledged', market_acknowledged, 'replay_rows', replay_rows,
    'id_sum', replay_id_sum::text) FROM native_sale_subscription;
COMMIT;
