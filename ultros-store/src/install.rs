//! Bring files that were built or checked elsewhere into the live volume:
//! yearly archives, the market history and sale coverage certificates.
//!
//! [`prepare`] does the slow part, hashing and possibly copying, while the
//! worker still runs. [`Prepared::install`] needs the writer lock, and only
//! links files that were already checked. Every step leaves a valid volume, so
//! an interrupted installation is finished by running it again.
use crate::{
    StoreConfig, StoreError, UltrosStore,
    archive::{ArchiveYearEntry, lock_imports, publish_year, read_manifest, verify_entry},
    archive::{is_valid_archive_filename, upsert_manifest_entry},
    coverage::{self, Evidence},
    events,
    live_sales::sync_dir,
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;

const ARCHIVE: &str = "parquet/sales/archive";
const HISTORY: &str = "history.market";

fn invalid(message: &str) -> StoreError {
    StoreError::InvalidInput(message.into())
}

pub struct Prepared {
    root: PathBuf,
    staging: TempDir,
    years: Vec<ArchiveYearEntry>,
    /// Linked by an installation that stopped before it wrote the manifest.
    unlisted: Vec<ArchiveYearEntry>,
    history: Option<u64>,
    certificates: BTreeMap<i32, Evidence>,
    /// Keeps importers out of the source until the files are in place.
    _source: Arc<UltrosStore>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub years: Vec<i32>,
    /// Rows of an imported market history.
    pub history: Option<u64>,
    /// Years whose sales are now certified as complete.
    pub certified: Vec<i32>,
}

/// The staged file is what gets published, so check that one.
fn stage(source: &Path, staged: &Path) -> Result<(), StoreError> {
    if fs::hard_link(source, staged).is_err() {
        fs::copy(source, staged)?;
        File::options().write(true).open(staged)?.sync_all()?;
    }
    Ok(())
}

/// Check everything in `input` that `root` lacks. The worker may be running.
pub fn prepare(input: &Path, root: &Path) -> Result<Prepared, StoreError> {
    let (input, root) = (input.canonicalize()?, root.canonicalize()?);
    if input == root || !input.join("wal/sales.wal").is_file() {
        return Err(invalid("expected a separate store with prepared files"));
    }
    if !root.join("native-sale-store-id").is_file() {
        return Err(invalid("the target was never used by a worker"));
    }
    let source = UltrosStore::open(StoreConfig::new(&input))?;
    let staging = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(root.join("parquet/sales"))?;
    let archive = root.join(ARCHIVE);
    let live = read_manifest(&archive)?;
    let certified = coverage::certificates(&root)?;

    let (mut years, mut unlisted) = (Vec::new(), Vec::new());
    for entry in source.archive_manifest()?.entries {
        if let Some(present) = live.entries.iter().find(|e| e.year == entry.year) {
            if *present != entry {
                return Err(invalid(&format!(
                    "the volume has a different archive for {}",
                    entry.year
                )));
            }
            continue;
        }
        if certified.contains_key(&entry.year) {
            return Err(invalid(&format!(
                "{} is already certified without this archive",
                entry.year
            )));
        }
        if !is_valid_archive_filename(&entry.filename) {
            return Err(invalid("invalid archive file name"));
        }
        if archive.join(&entry.filename).try_exists()? {
            verify_entry(&archive, &entry)?;
            unlisted.push(entry);
            continue;
        }
        stage(
            &input.join(ARCHIVE).join(&entry.filename),
            &staging.path().join(&entry.filename),
        )?;
        verify_entry(staging.path(), &entry)?;
        years.push(entry);
    }

    let mut history = None;
    let market = input.join(events::HISTORY_FILE);
    if market.try_exists()? {
        let staged = staging.path().join(HISTORY);
        stage(&market, &staged)?;
        history = events::check_history(&staged, &root)?;
    }

    let mut certificates = coverage::certificates(&input)?;
    certificates.retain(|year, proof| certified.get(year) != Some(&*proof));
    Ok(Prepared {
        root,
        staging,
        years,
        unlisted,
        history,
        certificates,
        _source: source,
    })
}

impl Prepared {
    /// Nothing is missing, so the worker need not be stopped.
    pub fn is_empty(&self) -> bool {
        self.years.is_empty()
            && self.unlisted.is_empty()
            && self.history.is_none()
            && self.certificates.is_empty()
    }

    /// Wait for the worker to stop, then publish.
    pub fn install(self, wait: Duration) -> Result<Installed, StoreError> {
        let store = UltrosStore::open_within(StoreConfig::new(&self.root), wait)?;
        let archive = store.archive_dir();
        let mut done = Installed::default();
        {
            let _lock = lock_imports(&archive)?;
            for entry in self.unlisted {
                done.years.push(entry.year);
                upsert_manifest_entry(&archive, entry)?;
            }
            for entry in self.years {
                done.years.push(entry.year);
                publish_year(&archive, self.staging.path(), entry)?;
            }
        }
        done.years.sort_unstable();
        if let Some(rows) = self.history {
            fs::hard_link(
                self.staging.path().join(HISTORY),
                self.root.join(events::HISTORY_FILE),
            )?;
            sync_dir(&self.root.join("events"))?;
            done.history = Some(rows);
        }
        // Last, because each one names the archive it was issued for.
        for (year, proof) in &self.certificates {
            store.adopt_certificate(*year, proof)?;
            done.certified.push(*year);
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        archive::postgres::{certify_history, import_history},
        backup::link_copy,
        records::{PackedItemKey, SaleRecord},
    };
    use std::time::Instant;

    const NOW: Duration = Duration::ZERO;
    const START_2024: u32 = 1_704_067_200;

    fn sale(pg_id: i32, sold_date: u32) -> SaleRecord {
        SaleRecord {
            pg_id,
            item_key: PackedItemKey::new(4, false),
            world_id: 63,
            quantity: 1,
            price_per_item: 100 + pg_id as u32,
            sold_date,
            buying_character_id: 9,
        }
    }

    fn export(queued: &[i32], rows: &[SaleRecord]) -> String {
        let header = "item_id\thq\tworld_id\tsold_date\tpg_id\tprice_per_item\tquantity\tbuying_character_id";
        let mut out = format!("ultros-sales-history-v1 live 2023 2024 {} 0\n", rows.len());
        for id in queued {
            out += &format!("{id}\n");
        }
        out += &format!("{header}\n");
        for s in rows {
            out += &format!(
                "4\t0\t63\t{}\t{}\t{}\t1\t9\n",
                s.sold_date, s.pg_id, s.price_per_item
            );
        }
        out + "ultros-sales-history-v1 complete\n"
    }

    fn open(root: &Path) -> Result<Arc<UltrosStore>, StoreError> {
        UltrosStore::open(StoreConfig::new(root))
    }

    /// The whole path of stage 3: capture is on, history is loaded beside it,
    /// installed, certified from a copy and the certificates brought back.
    #[test]
    fn history_joins_a_live_volume_without_counting_captured_days_twice() -> Result<(), StoreError>
    {
        let tmp = tempfile::tempdir()?;
        let path = |name: &str| tmp.path().join(name);
        let old = [sale(1, START_2024 - 500), sale(2, START_2024 + 500)];
        let captured = sale(3, START_2024 + 86_400);
        let late = sale(4, START_2024 - 400);
        let (live, built, copy) = (path("live"), path("built"), path("copy"));

        let worker = open(&live)?;
        fs::write(live.join("native-sale-store-id"), "live\n")?;
        worker.append_sales(&[captured])?;
        worker.flush_live_sales()?;

        drop(open(&built)?);
        // Taken after capture started, so it has the captured sale as well.
        let all = [old[0], old[1], captured];
        import_history(
            &built.join(ARCHIVE),
            export(&[], &all).as_bytes(),
            1,
            |_| (),
        )?;
        let prepared = prepare(&built, &live)?;
        assert!(!prepared.is_empty());
        // The worker goes on recording until it is stopped.
        worker.append_sales(&[late])?;
        let error = prepared.install(NOW).unwrap_err();
        assert!(matches!(error, StoreError::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock));
        assert!(worker.archive_manifest()?.entries.is_empty());

        let prepared = prepare(&built, &live)?;
        let stopping = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(worker);
        });
        let started = Instant::now();
        let done = prepared.install(Duration::from_secs(30))?;
        assert!(started.elapsed() >= Duration::from_millis(100));
        stopping.join().unwrap();
        assert_eq!(done.years, [2023, 2024]);
        assert!(prepare(&built, &live)?.is_empty(), "nothing left to do");

        assert!(link_copy(&live, &live.join("child"), NOW).is_err());
        link_copy(&live, &copy, NOW)?;
        assert!(link_copy(&live, &copy, NOW).is_err());

        let worker = open(&live)?;
        let (from, to) = (START_2024 - 1000, START_2024 + 200_000);
        let mut everything = vec![old[0], late, old[1], captured];
        everything.sort_by_key(|s| s.sold_date);
        worker.flush_live_sales()?;
        assert_eq!(
            worker.raw_sales(crate::SaleFiles::Live, 4, None, &[63], from, to, 0)?,
            everything
        );
        let (_, _, cells) = worker
            .price_density(crate::SaleFiles::Live, 4, None, &[63], from, to, 3600, 8)?
            .unwrap();
        assert_eq!(cells.iter().map(|c| c.count).sum::<u64>(), 4);
        assert_eq!(worker.activate_sales(i64::from(to))?, i64::from(to));

        // The worker has moved on. The copy still has the late sale in its WAL.
        let next = sale(5, START_2024 + 100_000);
        worker.append_sales(&[next])?;
        worker.flush_live_sales()?;
        let mut years = Vec::new();
        let source = export(&[5], &[old[1], late, captured, old[0], next]);
        certify_history(&copy, source.as_bytes(), |year, result| {
            let result = result.unwrap();
            years.push((year, result.matched, result.waiting));
        })?;
        assert_eq!(years, [(2023, 2, 0), (2024, 2, 1)]);

        drop(worker);
        let done = prepare(&copy, &live)?.install(NOW)?;
        assert_eq!(
            done,
            Installed {
                certified: vec![2023, 2024],
                ..Default::default()
            }
        );
        assert_eq!(open(&live)?.activate_sales(i64::from(to))?, 0);
        Ok(())
    }

    #[test]
    fn a_damaged_or_conflicting_file_leaves_the_volume_alone() -> Result<(), StoreError> {
        let tmp = tempfile::tempdir()?;
        let (live, built) = (tmp.path().join("live"), tmp.path().join("built"));
        drop(open(&live)?);
        drop(open(&built)?);
        let rows = [sale(1, START_2024 - 500), sale(2, START_2024 + 500)];
        let archive = built.join(ARCHIVE);
        import_history(&archive, export(&[], &rows).as_bytes(), 1, |_| ())?;
        assert!(prepare(&built, &live).is_err(), "never had a worker");
        fs::write(live.join("native-sale-store-id"), "live")?;
        assert!(prepare(&live, &live).is_err());
        assert!(prepare(tmp.path(), &live).is_err());

        let file = archive.join("sales-2024.parquet");
        let good = fs::read(&file)?;
        let mut bad = good.clone();
        bad[8] ^= 1;
        fs::write(&file, bad)?;
        assert!(prepare(&built, &live).is_err());
        assert!(read_manifest(&live.join(ARCHIVE))?.entries.is_empty());
        fs::write(&file, &good)?;

        // A crash after the link and before the manifest.
        fs::hard_link(&file, live.join(ARCHIVE).join("sales-2024.parquet"))?;
        assert_eq!(prepare(&built, &live)?.install(NOW)?.years, [2023, 2024]);
        assert_eq!(read_manifest(&live.join(ARCHIVE))?.entries.len(), 2);
        assert!(fs::read_dir(live.join("parquet/sales"))?.all(|e| {
            let name = e.unwrap().file_name();
            !name.to_str().unwrap().starts_with(".install-")
        }));

        // Another edition of a year the volume already has.
        let other = tmp.path().join("other");
        drop(open(&other)?);
        let input = export(&[], &[sale(7, START_2024)]).replace("2023 2024", "2024 2024");
        import_history(&other.join(ARCHIVE), input.as_bytes(), 1, |_| ())?;
        assert!(prepare(&other, &live).is_err());

        // A certificate from an unrelated volume.
        fs::write(other.join("native-sale-store-id"), "other")?;
        fs::remove_dir_all(other.join(ARCHIVE))?;
        let store = open(&other)?;
        store.append_sales(&rows[1..])?;
        store.flush_live_sales()?;
        store.certify_year(2024, 1, Some(0))?;
        drop(store);
        assert!(prepare(&other, &live)?.install(NOW).is_err());
        assert_eq!(
            open(&live)?.activate_sales(i64::from(START_2024))?,
            i64::from(START_2024)
        );
        Ok(())
    }
}
