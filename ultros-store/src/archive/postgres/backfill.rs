//! Seed a mutable year without racing delivery. The importer holds the live
//! writer lock, never deletes from the queue and never resets the WAL.
//! Every changed day is built and verified before publishing an install plan.
//! Opening the store finishes an interrupted publication under that same lock.
use super::*;
use crate::archive::sha256_file;
use crate::records::FixedRecord;
use crate::{StoreConfig, UltrosStore, live_sales::sync_dir};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};

const PENDING: &str = "parquet/sales/pending-backfill";

#[derive(Serialize, Deserialize)]
struct Day {
    day: u32,
    sha256: String,
    rows: u64,
}

fn filename(day: u32) -> Result<String, StoreError> {
    let at = chrono::DateTime::from_timestamp(i64::from(day) * 86_400, 0)
        .filter(|_| day <= u32::MAX / 86_400)
        .ok_or_else(|| StoreError::CorruptTable("invalid backfill day".into()))?;
    Ok(format!("{}.parquet", at.format("%Y-%m-%d")))
}

/// No database access is needed to recover. The published plan names all
/// target files and commits to their bytes before the first rename.
pub(crate) fn finish_install(root: &Path) -> Result<(), StoreError> {
    let pending = root.join(PENDING);
    if !pending.try_exists()? {
        return Ok(());
    }
    let daily = root.join("parquet/sales/daily");
    let plan: Vec<Day> = serde_json::from_reader(File::open(pending.join("days.json"))?)
        .map_err(|e| StoreError::CorruptTable(format!("backfill plan: {e}")))?;
    if plan.is_empty() || plan.len() > 366 || plan.windows(2).any(|pair| pair[0].day >= pair[1].day)
    {
        return Err(StoreError::CorruptTable("invalid backfill plan".into()));
    }
    for part in &plan {
        let name = filename(part.day)?;
        let src = pending.join(&name);
        let dest = daily.join(&name);
        let staged = src.try_exists()?;
        if part.rows == 0 || sha256_file(if staged { &src } else { &dest })? != part.sha256 {
            return Err(StoreError::CorruptTable(format!(
                "damaged backfill file {name}"
            )));
        }
        if staged {
            fs::rename(src, dest)?;
        }
    }
    sync_dir(&daily)?;
    sync_dir(&pending)?;
    // Retire the marker atomically. An interruption before cleanup only
    // leaves a scratch directory, never an empty pending plan.
    let parent = root.join("parquet/sales");
    let completed = tempfile::tempdir_in(&parent)?;
    fs::rename(&pending, completed.path().join("done"))?;
    sync_dir(&parent)?;
    Ok(())
}

struct Spool {
    writer: BufWriter<File>,
    rows: u64,
}

fn day_runs(file: File, rows: u64, dir: &Path) -> Result<Source, StoreError> {
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut buf = [0u8; SaleRecord::SIZE];
    let mut chunk = Vec::with_capacity(RUN_ROWS.min(rows as usize));
    let mut runs = Vec::new();
    for _ in 0..rows {
        reader.read_exact(&mut buf)?;
        chunk.push(SaleRecord::decode(&buf));
        if chunk.len() == RUN_ROWS {
            spill(dir, &mut runs, &mut chunk)?;
        }
    }
    spill(dir, &mut runs, &mut chunk)?;
    merge_runs(dir, runs, rows, FAN_IN)
}

/// An unregistered store accepts only an offline snapshot. A registered
/// volume requires the matching subscription token from postgres-live-sql.
/// Repeated imports collapse exact overlaps and reject changed payloads.
pub fn merge_snapshot(
    root: &Path,
    year: i32,
    input: impl BufRead,
    level: i32,
) -> Result<u64, StoreError> {
    let store = UltrosStore::open(StoreConfig::new(root))?;
    let wal = store.recover_live_sales()?;
    if store
        .archive_dir()
        .join(format!("sales-{year}.parquet"))
        .try_exists()?
    {
        return Err(StoreError::InvalidInput(
            "cannot backfill an archived year into live days".into(),
        ));
    }
    let identity = root.join("native-sale-store-id");
    let owner = identity
        .try_exists()?
        .then(|| fs::read_to_string(identity))
        .transpose()?;
    let parent = root.join("parquet/sales");
    let daily = parent.join("daily");
    let staging = tempfile::tempdir_in(&parent)?;
    let scratch = tempfile::tempdir_in(&parent)?;
    let mut days = BTreeMap::new();
    let export = read_export(input, year, owner.as_deref().map(str::trim), |sale| {
        let day = sale.sold_date / 86_400;
        let spool = match days.entry(day) {
            std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
            std::collections::btree_map::Entry::Vacant(v) => {
                let file = File::options()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .open(scratch.path().join(day.to_string()))?;
                v.insert(Spool {
                    writer: BufWriter::with_capacity(64 * 1024, file),
                    rows: 0,
                })
            }
        };
        let mut buf = [0; SaleRecord::SIZE];
        sale.encode(&mut buf);
        spool.writer.write_all(&buf)?;
        spool.rows += 1;
        Ok(())
    })?;
    let mut plan = Vec::new();
    for (day, spool) in days {
        use std::io::Seek;
        let dir = tempfile::tempdir_in(scratch.path())?;
        let mut file = spool.writer.into_inner().map_err(|e| e.into_error())?;
        file.rewind()?;
        let source = day_runs(file, spool.rows, dir.path())?;
        fs::remove_file(scratch.path().join(day.to_string()))?;
        let name = filename(day)?;
        let old = daily.join(&name);
        let dest = staging.path().join(&name);
        let snapshot = if old.try_exists()? {
            dir.path().join("source.parquet")
        } else {
            dest.clone()
        };
        let mut merge =
            KWaySaleMerge::open(&source.runs, Vec::new(), 0, u32::MAX)?.reject_conflicts();
        let iter = std::iter::from_fn(|| merge.next_record().transpose());
        let mut rows = write_sales_parquet_stream(&snapshot, iter, level, DEFAULT_ROW_GROUP_ROWS)?;
        source.check_count(rows)?;
        if snapshot != dest {
            let mut combined =
                KWaySaleMerge::open(&[old, snapshot], Vec::new(), 0, u32::MAX)?.reject_conflicts();
            rows = write_sales_parquet_stream(
                &dest,
                std::iter::from_fn(|| combined.next_record().transpose()),
                level,
                DEFAULT_ROW_GROUP_ROWS,
            )?;
        }
        // The WAL is still the proof for an ambiguous acknowledgement. It
        // must remain intact until the delivery worker has settled its IDs.
        let tail: Vec<_> = wal
            .iter()
            .filter(|s| s.sold_date / 86_400 == day)
            .copied()
            .collect();
        if !tail.is_empty() {
            let mut verify = KWaySaleMerge::open(std::slice::from_ref(&dest), tail, 0, u32::MAX)?
                .reject_conflicts();
            while verify.next_record()?.is_some() {}
        }
        plan.push(Day {
            day,
            sha256: sha256_file(&dest)?,
            rows,
        });
    }
    let file = File::create(staging.path().join("days.json"))?;
    serde_json::to_writer(&file, &plan).map_err(|e| StoreError::InvalidInput(e.to_string()))?;
    file.sync_all()?;
    drop(file);
    sync_dir(staging.path())?;
    fs::rename(staging.path(), root.join(PENDING))?;
    sync_dir(&parent)?;
    finish_install(root)?;
    Ok(export.rows)
}

/// Compare a full frozen snapshot, including deliveries, to archive + daily
/// partitions + WAL. Quiesce writers and drain the queue for an exact cutoff.
pub fn reconcile_snapshot(root: &Path, year: i32, input: impl BufRead) -> Result<u64, StoreError> {
    let store = UltrosStore::open(StoreConfig::new(root))?;
    let (lo, hi) = year_bounds(year)?;
    let scratch = tempfile::tempdir_in(root)?;
    let source = stage(input, year, scratch.path(), RUN_ROWS, FAN_IN)?;
    let mut pg = KWaySaleMerge::open(&source.runs, Vec::new(), lo, hi)?.reject_conflicts();
    let mut actual = KWaySaleMerge::open(
        &store.all_sales_parquet_files()?,
        store.recover_live_sales()?,
        lo,
        hi,
    )?
    .reject_conflicts();
    let matched = compare(
        year,
        &source,
        &mut pg,
        std::iter::from_fn(|| actual.next_record().transpose()),
        None,
        &[],
    )?;
    store.certify_year(year, matched, source.covers_from)?;
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parquet_io::write_sales_parquet;
    use crate::records::PackedItemKey;

    const A: &str = "1\t0\t63\t1704067200\t2147483647\t100\t3\t847329";
    const B: &str = "1\t0\t63\t1704153600\t-2147483648\t200\t2\t781346";

    fn snapshot(rows: &[&str], owner: Option<&str>) -> std::io::Cursor<Vec<u8>> {
        let marker = owner.map_or("ultros-sales-v1".to_string(), |o| {
            format!("ultros-sales-live-v1 {o}")
        });
        let body = format!(
            "{}\n{}\n{marker} 2024 {} complete\n",
            super::super::HEADER,
            rows.join("\n"),
            rows.len()
        );
        std::io::Cursor::new(body.into_bytes())
    }

    #[test]
    fn repeatable_overlaps_leave_the_wal_and_both_utc_days_intact() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        merge_snapshot(root, 2024, snapshot(&[B, A], None), 1)?;
        merge_snapshot(root, 2024, snapshot(&[A, B], None), 1)?;
        assert_eq!(reconcile_snapshot(root, 2024, snapshot(&[A, B], None))?, 2);
        let wal_sale = super::super::parse_sale(A)?;
        {
            let store = UltrosStore::open(StoreConfig::new(root))?;
            assert_eq!(store.list_daily_sales_parquet()?.len(), 2);
            store.append_sales(&[wal_sale])?;
        }
        fs::write(root.join("native-sale-store-id"), "trial\n")?;
        assert!(merge_snapshot(root, 2024, snapshot(&[A], None), 1).is_err());
        assert!(merge_snapshot(root, 2024, snapshot(&[A], Some("other")), 1).is_err());
        merge_snapshot(root, 2024, snapshot(&[B], Some("trial")), 1)?;
        assert_eq!(reconcile_snapshot(root, 2024, snapshot(&[A, B], None))?, 2);
        let store = UltrosStore::open(StoreConfig::new(root))?;
        assert_eq!(store.recover_live_sales()?, [wal_sale]);
        store.rebuild_live_rings(wal_sale.sold_date + 60)?;
        assert_eq!(
            store
                .market_pulse(&[63], wal_sale.sold_date + 60)
                .sales_today,
            1
        );
        Ok(())
    }

    #[test]
    fn changed_or_duplicate_input_never_publishes_part_of_a_snapshot() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        merge_snapshot(root, 2024, snapshot(&[B], None), 1)?;
        let changed = B.replace("\t200\t", "\t300\t");
        for rows in [[A, changed.as_str()], [A, A]] {
            assert!(merge_snapshot(root, 2024, snapshot(&rows, None), 1).is_err());
            assert!(!root.join("parquet/sales/daily/2024-01-01.parquet").exists());
            assert_eq!(reconcile_snapshot(root, 2024, snapshot(&[B], None))?, 1);
        }
        let store = UltrosStore::open(StoreConfig::new(root))?;
        assert!(merge_snapshot(root, 2024, snapshot(&[A], None), 1).is_err());
        drop(store);
        Ok(())
    }

    #[test]
    fn interrupted_install_verifies_both_renamed_and_staged_days_before_serving()
    -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let pending = root.join(PENDING);
        let daily = root.join("parquet/sales/daily");
        fs::create_dir_all(&pending)?;
        fs::create_dir_all(&daily)?;
        let mut plan = Vec::new();
        for (day, location) in [(1, &daily), (2, &pending)] {
            let path = location.join(filename(day)?);
            let mut sale = [SaleRecord {
                sold_date: day * 86400,
                pg_id: day as i32,
                item_key: PackedItemKey::new(1, false),
                ..Default::default()
            }];
            write_sales_parquet(&path, &mut sale, 1)?;
            plan.push(Day {
                day,
                rows: 1,
                sha256: sha256_file(&path)?,
            });
        }
        let first = plan[0].sha256.clone();
        plan[0].sha256 = "bad".into();
        fs::write(
            pending.join("days.json"),
            serde_json::to_vec(&plan).unwrap(),
        )?;
        assert!(UltrosStore::open(StoreConfig::new(root)).is_err());
        plan[0].sha256 = first;
        fs::write(
            pending.join("days.json"),
            serde_json::to_vec(&plan).unwrap(),
        )?;
        let store = UltrosStore::open(StoreConfig::new(root))?;
        assert_eq!(store.list_daily_sales_parquet()?.len(), 2);
        assert!(!pending.exists());
        Ok(())
    }
}
