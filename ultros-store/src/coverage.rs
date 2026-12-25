//! Readiness is earned by an exact comparison at a quiescent boundary and
//! continued durable delivery. A new/unreconciled store can ingest immediately
//! without advertising a complete pre-registration history.
use super::{
    StoreError, UltrosStore,
    archive::{ArchiveManifest, ArchiveYearEntry, year_bounds},
    live_sales::sync_dir,
};
use crate::records::{FixedRecord, SaleRecord};
use chrono::{Datelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::RwLock,
};

#[derive(Default)]
pub(super) struct SalesStatus {
    status: RwLock<(Option<i64>, Option<i64>)>,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) struct Evidence {
    owner: String,
    year: i32,
    count: u64,
    archive: Option<ArchiveYearEntry>,
    daily: BTreeSet<String>,
    /// PostgreSQL held no sale from this time to the start of the year.
    /// Absent when the source did not say.
    #[serde(default)]
    covers_from: Option<u32>,
}

#[derive(Serialize, Deserialize, Default)]
struct Checkpoint {
    deliveries: u64,
    last_batch: String,
    days: BTreeSet<u32>,
}

fn invalid(message: &str) -> StoreError {
    StoreError::CorruptTable(message.into())
}

fn certificate(root: &Path, year: i32) -> PathBuf {
    root.join(format!("parquet/sales/reconciled-{year}.json"))
}

fn daily_names(store: &UltrosStore) -> Result<BTreeSet<String>, StoreError> {
    Ok(store
        .list_daily_sales_parquet()?
        .iter()
        .filter_map(|p| p.file_name()?.to_str().map(ToOwned::to_owned))
        .collect())
}

impl Evidence {
    fn load(path: &Path) -> Result<Self, StoreError> {
        serde_json::from_reader(fs::File::open(path)?)
            .map_err(|_| invalid("invalid sale coverage certificate"))
    }

    /// Every file that was compared must still be part of the volume. Returns
    /// the time from which the certificate covers it.
    fn check(
        &self,
        year: i32,
        store: &UltrosStore,
        archive: &ArchiveManifest,
        daily: &BTreeSet<String>,
    ) -> Result<u32, StoreError> {
        let root = store.root_dir();
        let entry = archive.entries.iter().find(|e| e.year == year);
        if self.year != year
            || self.count == 0
            || self.owner != fs::read_to_string(root.join("native-sale-store-id"))?.trim()
            || self.archive.as_ref() != entry
            || !self.daily.is_subset(daily)
        {
            return Err(invalid("sale coverage does not match the volume"));
        }
        if let Some(e) = entry
            && fs::metadata(store.archive_dir().join(&e.filename))?.len() != e.bytes
        {
            return Err(invalid("invalid certified archive size"));
        }
        let (start, _) = year_bounds(year)?;
        let covered = self.covers_from.unwrap_or(start);
        if covered > start {
            return Err(invalid("invalid sale coverage certificate"));
        }
        Ok(covered)
    }
}

/// The certificates a volume holds, by year.
pub(crate) fn certificates(root: &Path) -> Result<BTreeMap<i32, Evidence>, StoreError> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(root.join("parquet/sales"))? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(year) = name
            .to_str()
            .and_then(|n| n.strip_prefix("reconciled-")?.strip_suffix(".json"))
        {
            let year = year
                .parse()
                .map_err(|_| invalid("invalid sale coverage certificate"))?;
            found.insert(year, Evidence::load(&entry.path())?);
        }
    }
    Ok(found)
}

pub(crate) fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .ok_or_else(|| invalid("missing proof directory"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, value).map_err(std::io::Error::other)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    sync_dir(dir)
}

fn identity(rows: &[SaleRecord]) -> String {
    let mut hash = Sha256::new();
    let mut bytes = [0u8; SaleRecord::SIZE];
    for row in rows {
        row.encode(&mut bytes);
        hash.update(bytes);
    }
    crate::hex_digest(&hash.finalize())
}

fn checkpoint(root: &Path) -> Result<Checkpoint, StoreError> {
    let path = root.join("wal/sales-checkpoint.json");
    if path.try_exists()? {
        serde_json::from_reader(fs::File::open(path)?)
            .map_err(|_| invalid("invalid sale delivery checkpoint"))
    } else {
        Ok(Checkpoint::default())
    }
}

impl UltrosStore {
    /// Persist the acknowledged total before truncating the WAL. A crash on
    /// either side of reset is distinguished by the digest of the exact batch.
    pub(super) fn commit_sale_checkpoint(&self, rows: &[SaleRecord]) -> Result<(), StoreError> {
        let root = self.root_dir();
        if !root.join("native-sale-store-id").try_exists()? || rows.is_empty() {
            return Ok(());
        }
        let mut mark = checkpoint(root)?;
        let digest = identity(rows);
        if digest != mark.last_batch {
            mark.deliveries = mark
                .deliveries
                .checked_add(rows.len() as u64)
                .ok_or_else(|| invalid("sale checkpoint overflow"))?;
            mark.last_batch = digest;
            mark.days.extend(rows.iter().map(|r| r.sold_date / 86400));
            save(&root.join("wal/sales-checkpoint.json"), &mark)?;
        }
        sync_dir(&root.join("wal"))
    }

    /// How many deliveries the volume holds, with those of the recovered WAL.
    pub(crate) fn delivered_sales(&self, tail: &[SaleRecord]) -> Result<u64, StoreError> {
        let mark = checkpoint(self.root_dir())?;
        if tail.is_empty() || identity(tail) == mark.last_batch {
            return Ok(mark.deliveries);
        }
        mark.deliveries
            .checked_add(tail.len() as u64)
            .ok_or_else(|| invalid("sale checkpoint overflow"))
    }

    /// Called under the worker lease before any acknowledgement or WAL flush.
    pub fn check_sale_checkpoint(
        &self,
        tail: &[SaleRecord],
        expected: u64,
    ) -> Result<(), StoreError> {
        let mark = checkpoint(self.root_dir())?;
        if self.delivered_sales(tail)? != expected {
            return Err(invalid(
                "sales volume disagrees with PostgreSQL acknowledgements. \
                 If it was restored from a backup, use ultros-store-import catch-up-sql",
            ));
        }
        let daily = self.root_dir().join("parquet/sales/daily");
        for day in mark.days {
            let date = chrono::DateTime::from_timestamp(i64::from(day) * 86400, 0)
                .ok_or_else(|| invalid("invalid delivery date"))?;
            if !daily
                .join(format!("{}.parquet", date.format("%Y-%m-%d")))
                .is_file()
            {
                return Err(invalid("missing acknowledged sale partition"));
            }
        }
        Ok(())
    }

    /// A successful full comparison includes archive, late sales and the WAL.
    /// Unbound offline archives cannot grant readiness to a future worker.
    pub(crate) fn certify_year(
        &self,
        year: i32,
        count: u64,
        covers_from: Option<u32>,
    ) -> Result<(), StoreError> {
        let id = self.root_dir().join("native-sale-store-id");
        if !id.try_exists()? {
            return Ok(());
        }
        let owner = fs::read_to_string(id)?.trim().to_owned();
        let archive = self
            .archive_manifest()?
            .entries
            .into_iter()
            .find(|e| e.year == year);
        let prefix = format!("{year}-");
        let daily = self
            .list_daily_sales_parquet()?
            .iter()
            .filter_map(|p| p.file_name()?.to_str())
            .filter(|name| name.starts_with(&prefix))
            .map(ToOwned::to_owned)
            .collect();
        let evidence = Evidence {
            owner,
            year,
            count,
            archive,
            daily,
            covers_from,
        };
        save(&certificate(self.root_dir(), year), &evidence)
    }

    /// Accept a certificate issued for a copy of this volume. The worker has
    /// only added sales since then, and those come with their own delivery.
    pub(crate) fn adopt_certificate(&self, year: i32, proof: &Evidence) -> Result<(), StoreError> {
        proof.check(year, self, &self.archive_manifest()?, &daily_names(self)?)?;
        save(&certificate(self.root_dir(), year), proof)
    }

    /// Track only a contiguous interval ending with subscription activation.
    /// Missing years leave older queries unavailable, unless a certificate says
    /// that PostgreSQL had nothing there either. Removed certified files and
    /// changed archive editions require explicit reconciliation.
    pub fn activate_sales(&self, started: i64) -> Result<i64, StoreError> {
        let first = chrono::DateTime::<Utc>::from_timestamp(started, 0)
            .filter(|_| started >= 0)
            .ok_or_else(|| invalid("invalid sale activation time"))?;
        let root = self.root_dir();
        let mut from = started;
        let archive = self.archive_manifest()?;
        let daily = daily_names(self)?;
        let mut year = first.year();
        loop {
            let path = certificate(root, year);
            if !path.try_exists()? {
                break;
            }
            let covered = Evidence::load(&path)?.check(year, self, &archive, &daily)?;
            from = i64::from(covered);
            // Continue with the year of the sale just before this interval.
            let Some(previous) = covered.checked_sub(1) else {
                break;
            };
            year = chrono::DateTime::<Utc>::from_timestamp(i64::from(previous), 0)
                .ok_or_else(|| invalid("invalid sale coverage certificate"))?
                .year();
        }
        *self
            .sales_status
            .status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = (Some(from), None);
        Ok(from)
    }

    pub fn sales_progress(&self, drained_at: Option<i64>) {
        self.sales_status
            .status
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .1 = drained_at;
    }

    pub fn sales_ready(&self, from: i64, now: i64) -> bool {
        let (covered, drain) = *self
            .sales_status
            .status
            .read()
            .unwrap_or_else(|e| e.into_inner());
        covered.is_some_and(|start| start <= from)
            && drain
                .is_some_and(|at| (now.saturating_sub(60)..=now.saturating_add(5)).contains(&at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StoreConfig, records::PackedItemKey};

    #[test]
    fn restart_on_either_side_of_wal_reset_counts_each_delivery_once() -> Result<(), StoreError> {
        let root = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(root.path()))?;
        fs::write(root.path().join("native-sale-store-id"), "test")?;
        let row = SaleRecord {
            pg_id: -22,
            item_key: PackedItemKey::new(1, true),
            world_id: 3,
            quantity: 2,
            price_per_item: 123,
            sold_date: 1_704_067_200,
            buying_character_id: -1,
        };
        store.append_sales(&[row])?;
        store.check_sale_checkpoint(&[row], 1)?;
        assert!(store.check_sale_checkpoint(&[row], 2).is_err());
        store.flush_live_sales()?;
        store.check_sale_checkpoint(&[], 1)?;
        store.check_sale_checkpoint(&[row], 1)?;
        store.commit_sale_checkpoint(&[row])?;
        store.check_sale_checkpoint(&[], 1)?;
        let start = 1_704_067_300;
        assert_eq!(store.activate_sales(start)?, start);
        store.sales_progress(Some(start));
        assert!(!store.sales_ready(start - 1, start));
        store.certify_year(2024, 1, None)?;
        assert_eq!(store.activate_sales(start)?, i64::from(row.sold_date));
        assert!(!store.sales_ready(start, start));
        store.sales_progress(Some(start));
        assert!(store.sales_ready(start - 5, start));
        assert!(!store.sales_ready(start - 5, start + 61));
        fs::remove_file(&store.list_daily_sales_parquet()?[0])?;
        assert!(store.activate_sales(start).is_err());
        assert!(store.check_sale_checkpoint(&[], 1).is_err());
        Ok(())
    }

    /// PostgreSQL has sales in 2024 and 2021 only.
    #[test]
    fn years_without_sales_are_covered_once_a_certificate_says_so() -> Result<(), StoreError> {
        let root = tempfile::tempdir()?;
        let store = UltrosStore::open(StoreConfig::new(root.path()))?;
        fs::write(root.path().join("native-sale-store-id"), "test")?;
        let now = 1_704_067_300;
        let (year_2024, _) = year_bounds(2024)?;
        let last_of_2021 = year_bounds(2022)?.0 - 500;

        store.certify_year(2024, 1, Some(last_of_2021 + 1))?;
        assert_eq!(store.activate_sales(now)?, i64::from(last_of_2021 + 1));

        store.certify_year(2021, 1, Some(0))?;
        assert_eq!(store.activate_sales(now)?, 0);
        store.sales_progress(Some(now));
        assert!(store.sales_ready(0, now));

        // An older certificate cannot stand in for a missing one.
        store.certify_year(2024, 1, None)?;
        assert_eq!(store.activate_sales(now)?, i64::from(year_2024));
        assert!(!store.sales_ready(0, now));

        store.certify_year(2024, 1, Some(year_2024 + 1))?;
        assert!(store.activate_sales(now).is_err());
        Ok(())
    }
}
