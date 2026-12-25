//! Brings a store that was restored from a backup up to date. PostgreSQL went
//! on without it, so the worker refuses the store: deliveries that PostgreSQL
//! counted are missing from it.
//!
//! The sales are still in `sale_history`. They are queued once more, and their
//! number has to match the count. Listing and floor changes were nowhere else.
//! That time is recorded as a gap, so nothing claims to know it.
use super::new_server::store_id;
use super::*;
use crate::{StoreConfig, UltrosStore, events::MarketGap};
use std::collections::HashSet;
use std::io::Write;

/// Sales are numbered as they arrive, so the missing ones have numbers after
/// those in the store. Look this much further back, because the store may have
/// been days behind when it was backed up.
const MARGIN: i32 = 10_000_000;
/// The numbers go around. Older than this, "after" no longer means anything.
const AHEAD: i32 = 1 << 30;
/// Deliveries can overtake each other a little.
const GAP_MARGIN: i64 = 3_600;

/// The number from which to compare, taken from the last sale in the store.
fn first_number(files: &[PathBuf], wal: &[SaleRecord]) -> Result<i32, StoreError> {
    let mut last = wal.iter().map(|s| s.sold_date).max();
    for file in files {
        last = last.max(Some(crate::parquet_io::sale_time_bounds(file)?.1));
    }
    let last = last.ok_or_else(|| StoreError::InvalidInput("the store has no sales".into()))?;
    let end = last.saturating_add(1);
    let mut sales = KWaySaleMerge::open(files, wal.to_vec(), last, end)?.reject_conflicts();
    let sale = sales
        .next_record()?
        .ok_or_else(|| StoreError::CorruptTable("missing last sale".into()))?;
    Ok(sale.pg_id.wrapping_sub(MARGIN))
}

/// Writes a psql script and records the gap in the store. Nothing else may have
/// the store open.
///
/// The script changes nothing unless the numbers add up, and can be repeated.
pub fn catch_up_sql(root: &Path, now: i64, mut out: impl Write) -> Result<MarketGap, StoreError> {
    let id = store_id(root)?;
    let store = UltrosStore::open(StoreConfig::new(root))?;
    let wal = store.recover_live_sales()?;
    let sales = store.delivered_sales(&wal)?;
    let events = store.recover_market()?;
    let snapshot = store.event_snapshot();
    let last = snapshot.coverage.values().map(|s| i64::from(s.last)).max();
    let gap = MarketGap {
        world: None,
        stream: None,
        from: last.map_or(0, |at| (at - GAP_MARGIN).max(0)),
        to: now,
    };

    let files = store.all_sales_parquet_files()?;
    let first = first_number(&files, &wal)?;
    let unsettled: HashSet<i32> = wal.iter().map(|s| s.pg_id).collect();
    let mut stored = KWaySaleMerge::open(&files, wal, 0, u32::MAX)?.reject_conflicts();
    write!(
        out,
        r"\set ON_ERROR_STOP on
BEGIN;
LOCK TABLE sale_history, native_sale_outbox, native_market_outbox IN SHARE ROW EXCLUSIVE MODE;
SELECT last_value AS newest FROM sale_history_id_seq \gset
CREATE TEMPORARY TABLE stored_sale (id integer PRIMARY KEY) ON COMMIT DROP;
COPY stored_sale FROM STDIN;
"
    )?;
    while let Some(sale) = stored.next_record()? {
        if (1..AHEAD).contains(&sale.pg_id.wrapping_sub(first)) || unsettled.contains(&sale.pg_id) {
            writeln!(out, "{}", sale.pg_id)?;
        }
    }
    write!(
        out,
        r"\.
CREATE TEMPORARY TABLE stored_event (id bigint PRIMARY KEY) ON COMMIT DROP;
COPY stored_event FROM STDIN;
"
    )?;
    for event in events {
        writeln!(out, "{}", event.delivery_id())?;
    }
    // Before the script can end and the worker can start.
    store.record_market_gap(gap.clone())?;
    // A delivery that PostgreSQL still has queued is not counted yet. The
    // worker settles it when it starts, if the store already has it.
    write!(
        out,
        r"\.
ANALYZE stored_sale;
CREATE TEMPORARY TABLE missing_sale ON COMMIT DROP AS
SELECT * FROM sale_history sale
WHERE (({first} <= :newest AND id > {first} AND id <= :newest)
    OR ({first} > :newest AND (id > {first} OR id <= :newest)))
    AND NOT EXISTS (SELECT FROM stored_sale WHERE id = sale.id)
    AND NOT EXISTS (SELECT FROM native_sale_outbox WHERE pg_id = sale.id);
DO $$
DECLARE
    counted native_sale_subscription;
    sales bigint;
    events bigint;
    missing bigint;
    kept bigint;
BEGIN
    SELECT * INTO counted FROM native_sale_subscription;
    IF counted.store_id IS DISTINCT FROM '{id}' THEN
        RAISE EXCEPTION 'This database belongs to another store';
    END IF;
    SELECT {sales} - count(*) INTO sales
    FROM native_sale_outbox queued JOIN stored_sale ON stored_sale.id = queued.pg_id;
    SELECT {events} - count(*) INTO events
    FROM native_market_outbox queued JOIN stored_event USING (id);
    missing := counted.sales_acknowledged - sales;
    IF missing < 0 OR counted.market_acknowledged < events THEN
        RAISE EXCEPTION 'The store is ahead of this database. Restore both from the same backup.';
    END IF;
    SELECT count(*) INTO kept FROM missing_sale;
    IF kept > missing THEN
        RAISE EXCEPTION 'The store lacks % sales, but only % were ever delivered to it. Load its history first.', kept, missing;
    END IF;
    IF kept < missing THEN
        RAISE WARNING '% sales are neither in the store nor in PostgreSQL', missing - kept;
    END IF;
    INSERT INTO native_sale_outbox
        (pg_id, sold_date, item_id, hq, world_id, price_per_item, quantity, buying_character_id)
    SELECT id, sold_date, sold_item_id, hq, world_id, price_per_item, quantity, buying_character_id
    FROM missing_sale ORDER BY sold_date, id;
    UPDATE native_sale_subscription
    SET sales_acknowledged = sales, market_acknowledged = events;
    RAISE NOTICE 'Queued % sales again. % market observations are lost.',
        kept, counted.market_acknowledged - events;
END $$;
COMMIT;
",
        events = snapshot.delivered_rows(),
    )?;
    out.flush()?;
    Ok(gap)
}
