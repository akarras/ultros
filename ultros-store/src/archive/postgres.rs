//! Offline PostgreSQL sales projection. Read one repeatable-read psql export,
//! sort on the importer host, then publish or compare an immutable UTC year.
use std::cmp::Ordering;
use std::fs;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::Datelike;

mod backfill;
mod catch_up;
mod history;
mod new_server;
pub(crate) use backfill::finish_install;
pub use backfill::{merge_snapshot, reconcile_snapshot};
pub use catch_up::catch_up_sql;
pub use history::{Certified, certify_history, history_sql, import_history};
pub use new_server::{NEWEST_SALES, new_server_sql};

use super::{
    ArchiveYearEntry, begin_import, compact_year_archive, external_sales, invalid_sale,
    publish_year, read_manifest, refuse_archived, verify_entry, year_bounds,
};
use crate::StoreError;
use crate::parquet_io::{
    DEFAULT_ROW_GROUP_ROWS, KWaySaleMerge, write_presorted_sales_parquet,
    write_sales_parquet_stream,
};
use crate::records::{PackedItemKey, SaleRecord};

// 24 MiB of sale records per sort. Limit simultaneous Parquet readers even
// when a year spans thousands of runs. Database execution needs no ORDER BY.
const RUN_ROWS: usize = 1 << 20;
const FAN_IN: usize = 32;
const HEADER: &str =
    "item_id\thq\tworld_id\tsold_date\tpg_id\tprice_per_item\tquantity\tbuying_character_id";

fn closed_year(year: i32) -> Result<(u32, u32), StoreError> {
    if year >= chrono::Utc::now().year() {
        return Err(StoreError::InvalidInput(
            "expected a closed UTC year".into(),
        ));
    }
    year_bounds(year)
}

/// Generate a psql script for an offline restore or read replica. psql does
/// not reliably expose COPY's row count via ROW_COUNT. Count independently
/// in the same snapshot and emit a completion marker only after COMMIT.
pub fn export_sql(year: i32) -> Result<String, StoreError> {
    closed_year(year)?;
    snapshot_sql(year, false)
}

/// Stops a full export from a database whose old sales were removed. The table
/// is missing in databases from before that was possible.
const REFUSE_TRIMMED: &str = r"DO $$ BEGIN
    IF to_regclass('sale_retention') IS NOT NULL THEN
        IF EXISTS (SELECT FROM sale_retention) THEN
            RAISE EXCEPTION 'PostgreSQL no longer has every sale. The native store does.';
        END IF;
    END IF;
END $$;";

/// A live snapshot omits the exact sales still queued in the same MVCC
/// snapshot. A later delivery (even if it races the export) supplies these.
/// Every other post-activation sale was already synced by the bound store.
///
/// A full snapshot also reports how far back it speaks for: no sale exists
/// between `covers_from` and the start of the year. It is 0 for the oldest
/// year. Without it, nothing could show that older years are empty rather than
/// not loaded yet, and a chart of all history would never be served.
pub fn snapshot_sql(year: i32, live: bool) -> Result<String, StoreError> {
    year_bounds(year)?;
    let start = format!("TIMESTAMP '{year}-01-01'");
    let end = format!("TIMESTAMP '{}-01-01'", year + 1);
    let exclude = if live {
        " AND NOT EXISTS (SELECT FROM native_sale_outbox pending WHERE pending.pg_id = sale_history.id)"
    } else {
        ""
    };
    let predicate = format!("sold_date >= {start} AND sold_date < {end}{exclude}");
    let whole = if live { "" } else { REFUSE_TRIMMED };
    let (totals, marker, covers) = if live {
        (
            format!(
                "SELECT store_id AS owner FROM native_sale_subscription \\gset\n\
                 SELECT count(*) AS source_rows FROM sale_history WHERE {predicate} \\gset"
            ),
            "ultros-sales-live-v1 :owner",
            "",
        )
    } else {
        // No index leads with the sale time, so each statement reads the whole
        // table. Get both numbers from one.
        (
            format!(
                "SELECT count(*) FILTER (WHERE sold_date >= {start}) AS source_rows, \
                 greatest(floor(extract(epoch FROM max(sold_date) FILTER (WHERE sold_date < {start})))::bigint + 1, 0) \
                 AS covers_from FROM sale_history WHERE sold_date < {end} \\gset"
            ),
            "ultros-sales-v2",
            " :covers_from",
        )
    };
    Ok(format!(
        r"\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'UTC';
{whole}
{totals}
COPY (
    SELECT sold_item_id AS item_id, hq::integer AS hq, world_id,
           floor(extract(epoch FROM sold_date))::bigint AS sold_date,
           id AS pg_id, price_per_item, quantity, buying_character_id
    FROM sale_history WHERE {predicate}
) TO STDOUT WITH (FORMAT csv, HEADER true, DELIMITER E'\t');
COMMIT;
\echo {marker} {year} :source_rows{covers} complete
"
    ))
}

fn parse_sale(line: &str) -> Result<SaleRecord, StoreError> {
    fn field<T: FromStr>(
        fields: &mut std::str::Split<'_, char>,
        name: &str,
    ) -> Result<T, StoreError> {
        fields
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid_sale(name))
    }

    // The projection contains only integers. Reject nulls, overflow and
    // unexpected columns rather than silently clamping a source sale.
    let mut fields = line.split('\t');
    let item_id: i32 = field(&mut fields, "item_id")?;
    if item_id < 0 {
        return Err(invalid_sale("item_id"));
    }
    let hq = match field::<u8>(&mut fields, "hq")? {
        0 => false,
        1 => true,
        _ => return Err(invalid_sale("hq")),
    };
    let sale = SaleRecord {
        item_key: PackedItemKey::new(item_id, hq),
        world_id: field(&mut fields, "world_id")?,
        sold_date: field(&mut fields, "sold_date")?,
        pg_id: field(&mut fields, "pg_id")?,
        price_per_item: field(&mut fields, "price_per_item")?,
        quantity: field(&mut fields, "quantity")?,
        buying_character_id: field(&mut fields, "buying_character_id")?,
    };
    if fields.next().is_some() {
        return Err(StoreError::InvalidInput("extra sale columns".into()));
    }
    Ok(sale)
}

struct Source {
    runs: Vec<PathBuf>,
    rows: u64,
    covers_from: Option<u32>,
}

/// What a complete export says about itself.
struct Export {
    rows: u64,
    covers_from: Option<u32>,
}

impl Source {
    // The store's normal merge collapses repeated keys. On a PostgreSQL
    // primary-key snapshot any such collapse must fail the whole operation.
    fn check_count(&self, actual: u64) -> Result<(), StoreError> {
        if actual != self.rows {
            return Err(StoreError::InvalidInput(format!(
                "duplicate or lost sale keys: {} PostgreSQL rows became {actual}",
                self.rows
            )));
        }
        Ok(())
    }
}

/// Check the completion marker. Returns the coverage it reports, which live
/// exports and files written by `ultros-sales-v1` scripts do not have.
fn completed(
    marker: &str,
    year: i32,
    rows: u64,
    owner: Option<&str>,
    year_start: u32,
) -> Option<Option<u32>> {
    if let Some(id) = owner {
        return (marker == format!("ultros-sales-live-v1 {id} {year} {rows} complete"))
            .then_some(None);
    }
    if marker == format!("ultros-sales-v1 {year} {rows} complete") {
        return Some(None);
    }
    let from = marker
        .strip_prefix(&format!("ultros-sales-v2 {year} {rows} "))?
        .strip_suffix(" complete")?
        .parse()
        .ok()?;
    (from <= year_start).then_some(Some(from))
}

fn read_export(
    mut input: impl BufRead,
    year: i32,
    owner: Option<&str>,
    mut visit: impl FnMut(SaleRecord) -> Result<(), StoreError>,
) -> Result<Export, StoreError> {
    let (lo, hi) = year_bounds(year)?;
    let mut line = String::new();
    let mut rows = 0u64;
    let invalid = |reason: &str| StoreError::InvalidInput(format!("PostgreSQL export: {reason}"));
    if input.by_ref().take(160).read_line(&mut line)? == 0
        || line.trim_end_matches(['\r', '\n']) != HEADER
    {
        return Err(invalid("incorrect header"));
    }
    loop {
        line.clear();
        let len = input.by_ref().take(160).read_line(&mut line)?;
        if len == 0 || len >= 160 {
            return Err(invalid("missing completion marker or oversized row"));
        }
        let row = line.trim_end_matches(['\r', '\n']);
        let done = row.starts_with("ultros-sales");
        if done {
            let covers_from = completed(row, year, rows, owner, lo)
                .ok_or_else(|| invalid("incorrect year, count or coverage"))?;
            if !input.fill_buf()?.is_empty() {
                return Err(invalid("trailing input"));
            }
            if rows == 0 {
                return Err(invalid("empty year"));
            }
            return Ok(Export { rows, covers_from });
        } else {
            let sale = parse_sale(row)
                .map_err(|e| StoreError::InvalidInput(format!("row {}: {e}", rows + 1)))?;
            if !(lo..hi).contains(&sale.sold_date) {
                return Err(invalid("sale outside requested UTC year"));
            }
            rows += 1;
            visit(sale)?;
        }
    }
}

fn spill(
    dir: &Path,
    runs: &mut Vec<PathBuf>,
    chunk: &mut Vec<SaleRecord>,
) -> Result<(), StoreError> {
    if !chunk.is_empty() {
        chunk.sort_unstable_by_key(SaleRecord::sort_key);
        let path = dir.join(format!("run-{}.parquet", runs.len()));
        write_presorted_sales_parquet(&path, chunk, 1, DEFAULT_ROW_GROUP_ROWS)?;
        runs.push(path);
        chunk.clear();
    }
    Ok(())
}

fn stage(
    input: impl BufRead,
    year: i32,
    dir: &Path,
    run_rows: usize,
    fan_in: usize,
) -> Result<Source, StoreError> {
    let mut runs = Vec::new();
    let mut chunk = Vec::with_capacity(run_rows);
    let export = read_export(input, year, None, |sale| {
        chunk.push(sale);
        if chunk.len() == run_rows {
            spill(dir, &mut runs, &mut chunk)?;
        }
        Ok(())
    })?;
    spill(dir, &mut runs, &mut chunk)?;
    Ok(Source {
        covers_from: export.covers_from,
        ..merge_runs(dir, runs, export.rows, fan_in)?
    })
}

fn merge_runs(
    dir: &Path,
    mut runs: Vec<PathBuf>,
    rows: u64,
    fan_in: usize,
) -> Result<Source, StoreError> {
    let mut pass = 0;
    while runs.len() > fan_in {
        let mut next = Vec::new();
        for (index, group) in runs.chunks(fan_in).enumerate() {
            let path = dir.join(format!("merge-{pass}-{index}.parquet"));
            let mut merge = KWaySaleMerge::open(group, Vec::new(), 0, u32::MAX)?.reject_conflicts();
            let iter = std::iter::from_fn(|| merge.next_record().transpose());
            write_sales_parquet_stream(&path, iter, 1, DEFAULT_ROW_GROUP_ROWS)?;
            drop(merge);
            for old in group {
                fs::remove_file(old)?;
            }
            next.push(path);
        }
        runs = next;
        pass += 1;
    }
    Ok(Source {
        runs,
        rows,
        covers_from: None,
    })
}

/// Import the output of [export_sql] without depending on a ClickHouse export.
pub fn import(
    dir: &Path,
    year: i32,
    input: impl BufRead,
    zstd_level: i32,
) -> Result<ArchiveYearEntry, StoreError> {
    closed_year(year)?;
    let _lock = begin_import(dir, year)?;
    let scratch = tempfile::tempdir_in(dir)?;
    let source = stage(input, year, scratch.path(), RUN_ROWS, FAN_IN)?;
    let entry = compact_year_archive(scratch.path(), year, &source.runs, zstd_level)?;
    source.check_count(entry.row_count)?;
    publish_year(dir, scratch.path(), entry)
}

/// Compare a fresh PostgreSQL export to a manifest-listed year, including
/// archives built from ClickHouse. Never print buyer IDs or raw source rows.
pub fn reconcile(dir: &Path, year: i32, input: impl BufRead) -> Result<u64, StoreError> {
    let (lo, hi) = closed_year(year)?;
    let manifest = read_manifest(dir)?;
    let mut entries = manifest.entries.iter().filter(|entry| entry.year == year);
    let entry = entries
        .next()
        .ok_or_else(|| StoreError::InvalidInput(format!("no archive for {year}")))?;
    if entries.next().is_some() {
        return Err(StoreError::CorruptTable(format!(
            "multiple entries for {year}"
        )));
    }
    let path = verify_entry(dir, entry)?;
    let scratch = tempfile::tempdir_in(dir)?;
    let source = stage(input, year, scratch.path(), RUN_ROWS, FAN_IN)?;
    let mut pg = KWaySaleMerge::open(&source.runs, Vec::new(), lo, hi)?;
    let archive = external_sales(&path)?;
    compare(year, &source, &mut pg, archive, Some(entry.row_count), &[])
}

/// `queued` holds the sorted IDs of sales that are still on their way, which
/// the archive may lack. One that it does have must agree like any other.
fn compare(
    year: i32,
    source: &Source,
    pg: &mut KWaySaleMerge,
    mut archive: impl Iterator<Item = Result<SaleRecord, StoreError>>,
    stored_count: Option<u64>,
    queued: &[i32],
) -> Result<u64, StoreError> {
    let mut expected = pg.next_record()?;
    let mut actual = archive.next().transpose()?;
    let (mut matched, mut missing, mut extra, mut changed) = (0u64, 0u64, 0u64, 0u64);
    let mut waiting = 0u64;
    let mut first = None;
    while expected.is_some() || actual.is_some() {
        let ordering = match (expected, actual) {
            (Some(a), Some(b)) => a.sort_key().cmp(&b.sort_key()),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };
        if ordering == Ordering::Less
            && expected.is_some_and(|s| queued.binary_search(&s.pg_id).is_ok())
        {
            waiting += 1;
            expected = pg.next_record()?;
            continue;
        }
        match ordering {
            Ordering::Less => missing += 1,
            Ordering::Greater => extra += 1,
            Ordering::Equal if expected != actual => changed += 1,
            Ordering::Equal => matched += 1,
        }
        if first.is_none() && expected != actual {
            first = if ordering == Ordering::Greater {
                actual
            } else {
                expected
            };
        }
        if ordering != Ordering::Greater {
            expected = pg.next_record()?;
        }
        if ordering != Ordering::Less {
            actual = archive.next().transpose()?;
        }
    }
    source.check_count(matched + missing + changed + waiting)?;
    if stored_count.is_some_and(|count| matched + extra + changed != count) {
        return Err(StoreError::CorruptTable(
            "decoded archive row count mismatch".into(),
        ));
    }
    if let Some(sale) = first {
        return Err(StoreError::InvalidInput(format!(
            "archive mismatch for {year} (missing={missing}, extra={extra}, changed={changed}). First difference at world={} item={} hq={} sold_date={}",
            sale.world_id,
            sale.item_key.item_id(),
            sale.item_key.hq(),
            sale.sold_date,
        )));
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1\t0\t63\t1704067200\t2147483647\t100\t3\t847329";
    const B: &str = "1\t0\t63\t1704067200\t-2147483648\t200\t2\t781346";
    const C: &str = "7\t1\t64\t1735689599\t5\t50\t1\t774981";

    fn stream(rows: &[&str]) -> String {
        format!(
            "{HEADER}\n{}ultros-sales-v2 2024 {} 0 complete\n",
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
            rows.len()
        )
    }

    #[test]
    fn export_counts_and_copies_the_same_closed_window() {
        let sql = export_sql(2024).unwrap();
        assert!(sql.contains("REPEATABLE READ READ ONLY"));
        let (start, end) = ("TIMESTAMP '2024-01-01'", "TIMESTAMP '2025-01-01'");
        assert!(sql.contains(&format!(
            "count(*) FILTER (WHERE sold_date >= {start}) AS source_rows"
        )));
        assert!(sql.contains(&format!("FROM sale_history WHERE sold_date < {end} \\gset")));
        assert!(sql.contains(&format!(
            "FROM sale_history WHERE sold_date >= {start} AND sold_date < {end}\n)"
        )));
        assert!(sql.contains("floor(extract(epoch FROM sold_date))"));
        assert!(
            sql.contains("COMMIT;\n\\echo ultros-sales-v2 2024 :source_rows :covers_from complete")
        );
        assert_eq!(sql.matches("FROM sale_history").count(), 2, "one scan each");
        assert!(!sql.contains("ORDER BY"));
        assert!(export_sql(chrono::Utc::now().year()).is_err());
        assert!(export_sql(1969).is_err());
    }

    #[test]
    fn import_sorts_and_keeps_signed_ids_in_the_same_second() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let input = stream(&[C, A, B]).replace('\n', "\r\n");
        let entry = import(path, 2024, input.as_bytes(), 1).unwrap();
        assert_eq!(entry.row_count, 3);
        let file = verify_entry(path, &entry).unwrap();
        let rows = external_sales(&file)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows, [B, A, C].map(|s| parse_sale(s).unwrap()));
        let fresh = stream(&[B, C, A]);
        assert_eq!(reconcile(path, 2024, fresh.as_bytes()).unwrap(), 3);
        assert!(import(path, 2024, fresh.as_bytes(), 1).is_err());
        verify_entry(path, &entry).unwrap();
        assert_eq!(read_manifest(path).unwrap().entries, [entry]);
    }

    #[test]
    fn only_a_full_export_reports_how_far_back_it_covers() {
        let start = year_bounds(2024).unwrap().0;
        let read = |marker: &str| completed(marker, 2024, 7, None, start);
        assert_eq!(read("ultros-sales-v2 2024 7 0 complete"), Some(Some(0)));
        assert_eq!(
            read(&format!("ultros-sales-v2 2024 7 {start} complete")),
            Some(Some(start))
        );
        assert_eq!(
            read(&format!("ultros-sales-v2 2024 7 {} complete", start + 1)),
            None
        );
        assert_eq!(read("ultros-sales-v2 2024 7 -1 complete"), None);
        assert_eq!(read("ultros-sales-v2 2024 7 complete"), None);
        assert_eq!(read("ultros-sales-v1 2024 7 complete"), Some(None));
        let live = "ultros-sales-live-v1 store 2024 7 complete";
        assert_eq!(read(live), None);
        assert_eq!(completed(live, 2024, 7, Some("store"), start), Some(None));
    }

    #[test]
    fn incomplete_or_invalid_exports_never_publish_a_year() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let valid = stream(&[A]);
        for bad in [
            String::new(),
            stream(&[]),
            format!("{HEADER}\n{A}\n"),
            valid.replace("2024 1 0 complete", "2024 2 0 complete"),
            valid.replace("2024 1 0 complete", "2023 1 0 complete"),
            format!("{valid}unexpected line\n"),
            valid.replace("1704067200", "1704067199"),
            valid.replace("1704067200", "1735689600"),
            valid.replace("\t3\t", "\t65536\t"),
            valid.replace("\t0\t", "\t2\t"),
            valid.replace("\t100\t", "\t-1\t"),
            valid.replace("\t100\t", "\t\t"),
            valid.replace("847329", "847329\t99"),
            valid.replace("item_id", "unexpected"),
            stream(&[A, A]),
        ] {
            assert!(import(path, 2024, bad.as_bytes(), 1).is_err());
            assert!(!path.join("sales-2024.parquet").exists());
            assert!(!path.join("manifest.json").exists());
        }
        import(path, 2024, valid.as_bytes(), 1).unwrap();
    }

    #[test]
    fn bounded_merge_reports_a_duplicate_even_across_runs() {
        let dir = tempfile::tempdir().unwrap();
        let input = stream(&[C, B, A, C, B, A]);
        let source = stage(input.as_bytes(), 2024, dir.path(), 1, 2).unwrap();
        assert!(source.runs.len() <= 2);
        let merged = compact_year_archive(dir.path(), 2024, &source.runs, 1).unwrap();
        assert_eq!(merged.row_count, 3);
        assert!(source.check_count(merged.row_count).is_err());
    }

    #[test]
    fn equal_counts_can_hide_substitutions_and_payload_differences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let entry = import(path, 2024, stream(&[A, C]).as_bytes(), 1).unwrap();
        for changed in [
            C.replace("\t50\t", "\t51\t"),
            C.replace("\t1\t774981", "\t4\t774981"),
            C.replace("774981", "916727"),
        ] {
            let err = reconcile(path, 2024, stream(&[B, &changed]).as_bytes())
                .unwrap_err()
                .to_string();
            assert!(err.contains("missing=1, extra=1, changed=1"), "{err}");
            assert!(!err.contains("774981") && !err.contains("916727"));
        }
        let err = reconcile(path, 2024, stream(&[A, B, C]).as_bytes()).unwrap_err();
        assert!(err.to_string().contains("missing=1, extra=0, changed=0"));
        let err = reconcile(path, 2024, stream(&[A]).as_bytes()).unwrap_err();
        assert!(err.to_string().contains("missing=0, extra=1, changed=0"));
        verify_entry(path, &entry).unwrap();
    }

    #[test]
    fn compares_archives_from_the_parquet_importer_without_replacing_them() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw.parquet");
        let rows = [B, A, C].map(|line| parse_sale(line).unwrap());
        write_presorted_sales_parquet(&raw, &rows, 1, 2).unwrap();
        let path = dir.path().join("archive");
        let entry = crate::archive::import_external_parquet_to_year_archive(&path, 2024, &[raw], 1)
            .unwrap();
        assert_eq!(
            reconcile(&path, 2024, stream(&[A, C, B]).as_bytes()).unwrap(),
            3
        );
        assert!(import(&path, 2024, stream(&[A]).as_bytes(), 1).is_err());
        verify_entry(&path, &entry).unwrap();
    }

    #[test]
    fn archive_reconciliation_checks_the_manifest_and_existing_import_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let lock = begin_import(path, 2023).unwrap();
        let input = stream(&[C, B, A]);
        assert!(import(path, 2024, input.as_bytes(), 1).is_err());
        drop(lock);
        let entry = import(path, 2024, input.as_bytes(), 1).unwrap();
        let file = path.join(entry.filename);
        let mut bytes = fs::read(&file).unwrap();
        bytes[5] ^= 1;
        fs::write(&file, bytes).unwrap();
        let err = reconcile(path, 2024, input.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("sha256 mismatch"));
    }
}
