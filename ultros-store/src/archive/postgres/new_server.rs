//! Prepares the database of a new server that runs without ClickHouse. It comes
//! from a dump that left `sale_history` empty, taken together with the store.
//!
//! The table gets what the worker would have left in it: every sale since
//! `since`, and the newest [`NEWEST_SALES`] of each item on each world however
//! old they are.
use super::*;
use crate::{StoreConfig, UltrosStore};
use std::collections::BTreeMap;
use std::io::Write;

/// The same number as `ultros_db::sale_retention::NEWEST_SALES`.
pub const NEWEST_SALES: usize = 200;

/// One item on one world. Sales come in by quality and then time, so the
/// newest are only known at the end of the item.
#[derive(Default)]
struct Board {
    recent: usize,
    old: Vec<SaleRecord>,
}

impl Board {
    /// Keeps the `newest` sales, and any other from the second of the last one.
    /// PostgreSQL treats a repeated sale from that second as one it still has.
    fn cut(&mut self, newest: usize) {
        if newest == 0 {
            self.old.clear();
        } else if self.old.len() > newest {
            self.old
                .sort_unstable_by_key(|s| std::cmp::Reverse((s.sold_date, s.pg_id)));
            let last = self.old[newest - 1].sold_date;
            self.old.retain(|s| s.sold_date >= last);
        }
    }
}

struct Writer<W> {
    out: W,
    rows: u64,
}

impl<W: Write> Writer<W> {
    fn sale(&mut self, s: &SaleRecord) -> Result<(), StoreError> {
        let at = chrono::DateTime::from_timestamp(i64::from(s.sold_date), 0)
            .ok_or_else(|| invalid_sale("sold_date"))?;
        writeln!(
            self.out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            s.pg_id,
            s.item_key.item_id(),
            if s.item_key.hq() { 't' } else { 'f' },
            s.world_id,
            at.format("%Y-%m-%d %H:%M:%S"),
            s.price_per_item,
            s.quantity,
            s.buying_character_id
        )?;
        self.rows += 1;
        Ok(())
    }

    fn item(&mut self, boards: &mut BTreeMap<u16, Board>) -> Result<(), StoreError> {
        for mut board in std::mem::take(boards).into_values() {
            board.cut(NEWEST_SALES.saturating_sub(board.recent));
            for sale in &board.old {
                self.sale(sale)?;
            }
        }
        Ok(())
    }
}

/// The identity that PostgreSQL knows a store by, safe to put in a script.
pub(super) fn store_id(root: &Path) -> Result<String, StoreError> {
    let id = fs::read_to_string(root.join("native-sale-store-id"))
        .map_err(|_| StoreError::InvalidInput("not a bound store".into()))?;
    let id = id.trim();
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(StoreError::InvalidInput("invalid store identity".into()));
    }
    Ok(id.to_owned())
}

/// Writes a psql script and returns its number of sales. `root` must be a
/// store that nothing else has open and that has every sale.
///
/// The script works before or after the indexes and triggers are restored.
/// Unlike `analytics-stop-clickhouse.sql` it accepts queued deliveries, because
/// no ClickHouse here will ever need to catch up.
pub fn new_server_sql(root: &Path, since: u32, out: impl Write) -> Result<u64, StoreError> {
    let id = store_id(root)?;
    let store = UltrosStore::open(StoreConfig::new(root))?;
    let wal = store.recover_live_sales()?;
    if store.activate_sales(i64::from(since))? != 0 {
        return Err(StoreError::InvalidInput(
            "the store is not certified back to the first sale".into(),
        ));
    }
    let files = store.all_sales_parquet_files()?;
    let mut sales = KWaySaleMerge::open(&files, wal, 0, u32::MAX)?.reject_conflicts();
    let mut out = Writer { out, rows: 0 };
    // The queue has the sales that the store did not have yet. They leave it
    // for the store, but never come back to this table by themselves.
    //
    // DISABLE TRIGGER USER stops capture, which would queue every row.
    let start = chrono::DateTime::from_timestamp(i64::from(since), 0)
        .ok_or_else(|| StoreError::InvalidInput("invalid start".into()))?;
    write!(
        out.out,
        r"\set ON_ERROR_STOP on
BEGIN;
LOCK TABLE sale_history IN ACCESS EXCLUSIVE MODE;
DO $$ BEGIN
    IF EXISTS (SELECT FROM sale_history) OR EXISTS (SELECT FROM sale_retention) THEN
        RAISE EXCEPTION 'sale_history is not empty';
    END IF;
    IF NOT EXISTS (SELECT FROM native_sale_subscription WHERE store_id = '{id}') THEN
        RAISE EXCEPTION 'This database belongs to another store';
    END IF;
END $$;
ALTER TABLE sale_history DISABLE TRIGGER USER;
COPY sale_history (id, sold_item_id, hq, world_id, sold_date, price_per_item, quantity, buying_character_id) FROM STDIN;
"
    )?;
    let mut item = None;
    let mut boards = BTreeMap::<u16, Board>::new();
    while let Some(sale) = sales.next_record()? {
        if item != Some(sale.item_key.item_id()) {
            out.item(&mut boards)?;
            item = Some(sale.item_key.item_id());
        }
        let board = boards.entry(sale.world_id).or_default();
        if sale.sold_date >= since {
            board.recent += 1;
            out.sale(&sale)?;
        } else {
            board.old.push(sale);
            if board.old.len() >= 20 * NEWEST_SALES {
                board.cut(NEWEST_SALES);
            }
        }
    }
    out.item(&mut boards)?;
    let Writer { mut out, rows } = out;
    write!(
        out,
        r"\.
INSERT INTO sale_history (id, sold_item_id, hq, world_id, sold_date, price_per_item, quantity, buying_character_id)
SELECT pg_id, item_id, hq, world_id, sold_date, price_per_item, quantity, buying_character_id
FROM native_sale_outbox queued
WHERE NOT EXISTS (SELECT FROM sale_history WHERE id = queued.pg_id);
ALTER TABLE sale_history ENABLE TRIGGER USER;
INSERT INTO sale_retention (complete_since) VALUES ('{}');
DELETE FROM clickhouse_sale_outbox;
UPDATE native_sale_subscription SET clickhouse_sales = false,
    clickhouse_stop_id = nextval(pg_get_serial_sequence('native_market_outbox', 'id'))
WHERE clickhouse_sales;
COMMIT;
ANALYZE sale_history;
\echo Loaded {rows} sales
",
        start.format("%Y-%m-%d %H:%M:%S")
    )?;
    out.flush()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINCE: u32 = 1_760_000_000;

    fn sale(pg_id: i32, item: i32, hq: bool, world: u16, sold_date: u32) -> SaleRecord {
        SaleRecord {
            pg_id,
            item_key: PackedItemKey::new(item, hq),
            world_id: world,
            quantity: 2,
            sold_date,
            price_per_item: 100,
            buying_character_id: 7,
        }
    }

    fn script(sales: &[SaleRecord], covers_from: u32) -> Result<(u64, String), StoreError> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("native-sale-store-id"), "test")?;
        {
            let store = UltrosStore::open(StoreConfig::new(root.path()))?;
            store.append_sales(sales)?;
            store.flush_live_sales()?;
            let year = chrono::DateTime::from_timestamp(i64::from(SINCE), 0)
                .unwrap()
                .year();
            store.certify_year(year, sales.len() as u64, Some(covers_from))?;
        }
        let mut out = Vec::new();
        let rows = new_server_sql(root.path(), SINCE, &mut out)?;
        Ok((rows, String::from_utf8(out).unwrap()))
    }

    fn ids(script: &str) -> Vec<i32> {
        let mut ids: Vec<_> = script
            .lines()
            .skip_while(|l| !l.starts_with("COPY"))
            .skip(1)
            .take_while(|l| *l != "\\.")
            .map(|l| l.split('\t').next().unwrap().parse().unwrap())
            .collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn boards_keep_recent_sales_and_their_newest() -> Result<(), StoreError> {
        let mut sales = Vec::new();
        // A quiet board across both qualities. Sale 1 is the oldest.
        for n in 1..=300 {
            sales.push(sale(n, 5, n % 2 == 0, 40, SINCE - 1_000 + n as u32));
        }
        // Three share the second of the 200th newest, which is sale 101.
        sales.push(sale(901, 5, true, 40, SINCE - 1_000 + 101));
        sales.push(sale(902, 5, false, 40, SINCE - 1_000 + 101));
        // Another world and another item have too few to lose any.
        sales.push(sale(1_001, 5, false, 41, 86_400));
        sales.push(sale(1_002, 6, false, 40, 86_400));
        // A busy board has enough recent ones, so its old sale goes.
        for n in 0..250 {
            sales.push(sale(2_000 + n, 7, false, 40, SINCE + n as u32));
        }
        sales.push(sale(1_999, 7, true, 40, SINCE - 1));

        let (rows, script) = script(&sales, 0)?;
        let expected: Vec<i32> = (101..=300)
            .chain([901, 902, 1_001, 1_002])
            .chain(2_000..2_250)
            .collect();
        assert_eq!(ids(&script), expected);
        assert_eq!(rows, expected.len() as u64);
        assert!(script.contains("\n1002\t6\tf\t40\t1970-01-02 00:00:00\t100\t2\t7\n"));
        assert!(script.contains("VALUES ('2025-10-09 08:53:20')"));
        Ok(())
    }

    #[test]
    fn a_store_without_its_whole_history_is_refused() -> Result<(), StoreError> {
        let sales = [sale(1, 5, false, 40, SINCE)];
        assert!(script(&sales, 0).is_ok());
        assert!(script(&sales, 1_500_000_000).is_err());
        Ok(())
    }
}
