//! Offline private backups. Exclude serving caches and scratch files. Copy
//! under both writer locks, publish only after verifying every destination
//! digest, and restore into a fresh root. A cloned volume still has to pass
//! the PostgreSQL recovery handshake before it can take over delivery.
use crate::{StoreConfig, StoreError, UltrosStore, archive, live_sales::sync_dir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

const MANIFEST: &str = "native-backup-v1.json";
const ROOT: &str = "native-sale-store-id";
const ARCHIVE: &str = "parquet/sales/archive";
const DAILY: &str = "parquet/sales/daily";
const DIRS: &[&str] = &["", "wal", "events", "parquet/sales", ARCHIVE, DAILY];

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    bytes: u64,
    sha256: String,
}

type Inventory = BTreeMap<String, Entry>;

fn invalid(message: &str) -> StoreError {
    StoreError::InvalidInput(message.into())
}

fn durable(dir: &str, name: &str) -> bool {
    match dir {
        "" => name == ROOT,
        "wal" => matches!(name, "sales.wal" | "market.wal" | "sales-checkpoint.json"),
        "events" => name.ends_with(".market") || name == "gaps.json",
        "parquet/sales" => name.starts_with("reconciled-") && name.ends_with(".json"),
        ARCHIVE => name == "manifest.json" || name.ends_with(".parquet"),
        DAILY => name.ends_with(".parquet"),
        _ => false,
    }
}

// Always discover paths from the filesystem. Never treat metadata in a
// backup manifest as a list of paths to read or write.
fn paths(root: &Path) -> Result<BTreeMap<String, PathBuf>, StoreError> {
    let mut paths = BTreeMap::new();
    for &dir in DIRS {
        let path = root.join(dir);
        if !path.try_exists()? {
            continue;
        }
        if !path.canonicalize()?.starts_with(root) || path.is_symlink() {
            return Err(invalid("unsafe backup directory"));
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| invalid("non-UTF8 backup path"))?;
            if !durable(dir, &name) {
                continue;
            }
            if !entry.file_type()?.is_file() || name.contains(['\\', ':']) {
                return Err(invalid("invalid or linked backup file"));
            }
            let key = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            paths.insert(key, entry.path());
        }
    }
    if !paths.contains_key("wal/sales.wal") || !paths.contains_key("wal/market.wal") {
        return Err(invalid("backup missing journals"));
    }
    Ok(paths)
}

fn read_manifest(root: &Path) -> Result<Inventory, StoreError> {
    let path = root.join(MANIFEST);
    if path.is_symlink() {
        return Err(invalid("linked backup manifest"));
    }
    serde_json::from_reader(File::open(path)?)
        .map_err(|_| invalid("invalid native backup manifest"))
}

fn verify_archive(root: &Path, inventory: &Inventory) -> Result<(), StoreError> {
    let manifest = archive::read_manifest(&root.join(ARCHIVE))?;
    let prefix = format!("{ARCHIVE}/");
    let archived = inventory
        .keys()
        .filter(|k| k.starts_with(&prefix) && k.ends_with(".parquet"))
        .count();
    let mut seen = std::collections::BTreeSet::new();
    for entry in &manifest.entries {
        if !seen.insert(entry.year)
            || entry.filename != format!("sales-{}.parquet", entry.year)
            || !archive::is_valid_archive_filename(&entry.filename)
            || entry.row_count == 0
            || inventory
                .get(&format!("{ARCHIVE}/{}", entry.filename))
                .is_none_or(|file| file.bytes != entry.bytes || file.sha256 != entry.sha256)
        {
            return Err(invalid("backup disagrees with the sales archive manifest"));
        }
    }
    if seen.len() != archived {
        return Err(invalid("unlisted sale archive in backup"));
    }
    Ok(())
}

pub fn verify(root: &Path) -> Result<u64, StoreError> {
    let root = root.canonicalize()?;
    let expected = read_manifest(&root)?;
    let files = paths(&root)?;
    if files.keys().ne(expected.keys()) {
        return Err(invalid("backup file set changed"));
    }
    let mut total = 0;
    for (key, path) in files {
        let entry = &expected[&key];
        if fs::metadata(&path)?.len() != entry.bytes || archive::sha256_file(&path)? != entry.sha256
        {
            return Err(StoreError::CorruptTable(format!(
                "backup digest mismatch in {key}"
            )));
        }
        total += entry.bytes;
    }
    verify_archive(&root, &expected)?;
    Ok(total)
}

/// A private directory next to `output`, renamed into place when complete.
fn fresh_output(source: &Path, output: &Path) -> Result<(PathBuf, TempDir), StoreError> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if parent.starts_with(source) || output.try_exists()? {
        return Err(invalid("use a fresh destination outside the source"));
    }
    let staging = tempfile::Builder::new()
        .prefix(".native-copy-")
        .tempdir_in(&parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staging.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok((parent, staging))
}

fn publish(dest: &Path, output: &Path, parent: &Path) -> Result<(), StoreError> {
    for dir in DIRS.iter().rev().copied().chain(["parquet", ""]) {
        if dest.join(dir).is_dir() {
            sync_dir(&dest.join(dir))?;
        }
    }
    if output.try_exists()? {
        return Err(invalid("destination was created concurrently"));
    }
    fs::rename(dest, output)?;
    sync_dir(parent)
}

fn copy(source: &Path, output: &Path, restore: bool) -> Result<u64, StoreError> {
    let (parent, staging) = fresh_output(source, output)?;
    let dest = staging.path();
    let mut inventory = Inventory::new();
    let mut buf = vec![0u8; 1024 * 1024];
    for (name, path) in paths(source)? {
        let mut input = File::open(path)?;
        let target = dest.join(&name);
        fs::create_dir_all(target.parent().unwrap())?;
        let mut out = File::create_new(target)?;
        let mut hash = Sha256::new();
        let mut bytes = 0;
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            bytes += n as u64;
        }
        out.sync_all()?;
        inventory.insert(
            name,
            Entry {
                bytes,
                sha256: crate::hex_digest(&hash.finalize()),
            },
        );
    }
    if restore && inventory != read_manifest(source)? {
        return Err(invalid("incomplete or changed backup, restore refused"));
    }
    let marker = dest.join(MANIFEST);
    let mut file = File::create_new(&marker)?;
    serde_json::to_writer_pretty(&mut file, &inventory).map_err(std::io::Error::other)?;
    file.sync_all()?;
    drop(file);
    let total = verify(dest)?;
    if restore {
        fs::remove_file(&marker)?;
    }
    publish(dest, output, &parent)?;
    Ok(total)
}

pub fn backup(root: &Path, output: &Path) -> Result<u64, StoreError> {
    let root = root.canonicalize()?;
    if root.join(MANIFEST).try_exists()?
        || !root.join("wal/sales.wal").is_file()
        || !root.join("wal/market.wal").is_file()
    {
        return Err(invalid("expected an initialized, writable native store"));
    }
    let store = UltrosStore::open(StoreConfig::new(&root))?;
    let _lock = archive::lock_imports(&store.archive_dir())?;
    store.event_snapshot().verify()?;
    copy(&root, output, false)
}

/// A second volume in a moment, for work that is too long to stop the worker
/// for. Published data files are replaced and never changed, so a hard link is
/// a copy. Journals and metadata grow or change in place and are copied.
///
/// It shares disk blocks with the original, so it is not a backup. It carries
/// the same identity, and goes stale as soon as the worker starts again.
pub fn link_copy(root: &Path, output: &Path, wait: Duration) -> Result<usize, StoreError> {
    let root = root.canonicalize()?;
    if root.join(MANIFEST).try_exists()? || !root.join(ROOT).is_file() {
        return Err(invalid("expected the volume of a worker with capture on"));
    }
    let (parent, staging) = fresh_output(&root, output)?;
    let store = UltrosStore::open_within(StoreConfig::new(&root), wait)?;
    let _lock = archive::lock_imports(&store.archive_dir())?;
    let files = paths(&root)?;
    for (name, path) in &files {
        let target = staging.path().join(name);
        fs::create_dir_all(target.parent().unwrap())?;
        if name.ends_with(".parquet") || name.ends_with(".market") {
            fs::hard_link(path, target).map_err(|err| {
                StoreError::InvalidInput(format!(
                    "cannot link {name}, put the copy on the store's filesystem and mount: {err}"
                ))
            })?;
        } else {
            fs::copy(path, target)?;
        }
    }
    publish(staging.path(), output, &parent)?;
    Ok(files.len())
}

pub fn restore(backup: &Path, output: &Path) -> Result<u64, StoreError> {
    let root = backup.canonicalize()?;
    read_manifest(&root)?;
    copy(&root, output, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        events::EventRecord,
        records::{PackedItemKey, SaleRecord},
    };
    use ultros_api_types::market_event::MarketEvent;

    #[test]
    fn private_backup_requires_exclusion_and_refuses_incomplete_restores() -> Result<(), StoreError>
    {
        let tmp = tempfile::tempdir()?;
        let live = tmp.path().join("live");
        let cold = tmp.path().join("backup");
        let restored = tmp.path().join("restored");
        let store = UltrosStore::open(StoreConfig::new(&live))?;
        fs::write(live.join(ROOT), "volume")?;
        let row = SaleRecord {
            pg_id: -20,
            item_key: PackedItemKey::new(2, true),
            world_id: 5,
            quantity: 2,
            price_per_item: 80,
            sold_date: 1704067200,
            buying_character_id: 2,
        };
        store.append_sales(&[row])?;
        store.flush_live_sales()?;
        store.append_market(vec![EventRecord::new(
            20,
            &MarketEvent::Anchor { at: 11, world: 5 },
        )?])?;
        fs::write(live.join("serving/ignore"), b"derived")?;
        assert!(backup(&live, &cold).is_err());
        drop(store);
        assert!(backup(&live, &live.join("child")).is_err());
        let bytes = backup(&live, &cold)?;
        assert_eq!(verify(&cold)?, bytes);
        assert_eq!(restore(&cold, &restored)?, bytes);
        assert!(restore(&cold, &restored).is_err());
        assert!(!restored.join("serving/ignore").exists());
        let store = UltrosStore::open(StoreConfig::new(&restored))?;
        assert_eq!(store.event_snapshot().verify()?, 1);
        store.check_sale_checkpoint(&[], 1)?;
        assert_eq!(fs::read_to_string(restored.join(ROOT))?, "volume");
        fs::write(cold.join("wal/market.wal"), b"corrupt")?;
        assert!(verify(&cold).is_err());
        let missing = tmp.path().join("rejected");
        assert!(restore(&cold, &missing).is_err());
        assert!(!missing.exists());
        Ok(())
    }
}
