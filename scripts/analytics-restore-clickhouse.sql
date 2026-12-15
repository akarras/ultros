-- Only after verifying the private delta, restoring the pre-stop ClickHouse
-- snapshot and importing its four market files into that isolated copy once.
-- Run with psql -Xq -f ... from the verified delta directory, producers OFF.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout = '5s';
CREATE TEMP TABLE replay_manifest (body jsonb) ON COMMIT DROP;
\copy replay_manifest FROM 'manifest.json'
CREATE TEMP TABLE replay_sales (
    pg_id integer PRIMARY KEY, item_id integer NOT NULL, hq boolean NOT NULL,
    world_id integer NOT NULL, sold_at bigint NOT NULL, price integer NOT NULL,
    quantity integer NOT NULL, buyer_id integer NOT NULL
) ON COMMIT DROP;
\copy replay_sales FROM 'sales.tsv'
ANALYZE replay_sales;
LOCK TABLE sale_history, active_listing, native_sale_outbox, native_market_outbox,
    clickhouse_sale_outbox, native_sale_subscription IN SHARE ROW EXCLUSIVE MODE;
DO $$
DECLARE manifest jsonb;
        projected bigint;
BEGIN
    SELECT body INTO STRICT manifest FROM replay_manifest;
    IF NOT EXISTS (
        SELECT FROM native_sale_subscription WHERE NOT clickhouse_sales
            AND manifest->>'format' = 'ultros-replay-v1'
            AND store_id = manifest->'boundary'->>'store_id'
            AND clickhouse_stop_id = (manifest->'boundary'->>'stop_id')::bigint
            AND replay_rows = (manifest->'boundary'->>'replay_rows')::bigint
            AND replay_id_sum = (manifest->'boundary'->>'id_sum')::numeric
            AND market_acknowledged = (manifest->'boundary'->>'acknowledged')::bigint
    ) OR EXISTS (SELECT FROM clickhouse_sale_outbox)
      OR EXISTS (SELECT FROM native_sale_outbox)
      OR EXISTS (SELECT FROM native_market_outbox) THEN
        RAISE EXCEPTION 'Stale or wrong delta, delivery active, or queues nonempty';
    END IF;
    -- Look up only the captured IDs, verifying every projected column. Use
    -- the original PostgreSQL timestamp and buyer, as the normal writer does.
    INSERT INTO clickhouse_sale_outbox
        (pg_id,sold_date,item_id,hq,world_id,price_per_item,quantity,buying_character_id,buyer_name)
    SELECT s.id, s.sold_date, s.sold_item_id, s.hq, s.world_id, s.price_per_item,
           s.quantity, s.buying_character_id, b.name
    FROM replay_sales r
    JOIN sale_history s ON s.id = r.pg_id AND s.sold_item_id = r.item_id AND s.hq = r.hq
        AND s.world_id = r.world_id AND floor(extract(epoch FROM s.sold_date)) = r.sold_at
        AND s.price_per_item = r.price AND s.quantity = r.quantity
        AND s.buying_character_id = r.buyer_id
    JOIN unknown_final_fantasy_character b ON b.id = s.buying_character_id;
    GET DIAGNOSTICS projected = ROW_COUNT;
    IF projected IS DISTINCT FROM (manifest->'files'->'sales.tsv'->>'rows')::bigint
       OR projected <> (SELECT count(*) FROM replay_sales) THEN
        RAISE EXCEPTION 'Sale replay does not reconcile with PostgreSQL';
    END IF;
    UPDATE native_sale_subscription SET clickhouse_sales = true, clickhouse_stop_id = NULL,
        replay_rows = 0, replay_id_sum = 0;
END $$;
COMMIT;
