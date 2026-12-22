//! Durable, replaceable cache for expensive whole-scope listing generations.
//! Scope and time are repeated in the payload so a renamed or mixed file
//! can never be taken as positive evidence that a key is absent.
use crate::{StoreError, UltrosStore, live_sales::sync_dir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};
use ultros_api_types::listing_stats::ListingWindowStats;

pub type ListingWindow = BTreeMap<(i32, bool), ListingWindowStats>;
const MAX_BYTES: usize = 64 << 20;
const MAX_ROWS: usize = 200_000;

#[derive(Deserialize, Serialize)]
struct Generation {
    worlds: Vec<i32>,
    days: u16,
    to: i64,
    rows: Vec<((i32, bool), ListingWindowStats)>,
}

fn invalid() -> StoreError {
    StoreError::CorruptTable("invalid listing snapshot".into())
}

impl UltrosStore {
    fn listing_file(&self, worlds: &[i32], days: u16) -> Result<PathBuf, StoreError> {
        if worlds.is_empty()
            || !worlds.windows(2).all(|p| p[0] < p[1])
            || !crate::SUPPORTED_WINDOWS.contains(&days)
        {
            return Err(StoreError::InvalidInput(
                "invalid listing snapshot key".into(),
            ));
        }
        let mut hash = Sha256::new();
        for world in worlds {
            hash.update(world.to_le_bytes());
        }
        Ok(self
            .root_dir()
            .join("serving/listing-snapshots")
            .join(format!(
                "v1-{days}-{}.zst",
                crate::hex_digest(&hash.finalize())
            )))
    }

    pub fn publish_listing_window(
        &self,
        worlds: &[i32],
        days: u16,
        to: i64,
        rows: ListingWindow,
    ) -> Result<(), StoreError> {
        if rows.len() > MAX_ROWS
            || rows.values().any(|r| {
                r.to != to || r.window_days != days || r.from != to - i64::from(days) * 86_400
            })
        {
            return Err(invalid());
        }
        let path = self.listing_file(worlds, days)?;
        let dir = path.parent().ok_or_else(invalid)?;
        fs::create_dir_all(dir)?;
        let generation = Generation {
            worlds: worlds.to_vec(),
            days,
            to,
            rows: rows.into_iter().collect(),
        };
        let bytes = serde_json::to_vec(&generation).map_err(|_| invalid())?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let mut encoder = zstd::stream::write::Encoder::new(file.as_file_mut(), 1)?;
        encoder.include_checksum(true)?;
        encoder.write_all(&bytes)?;
        encoder.finish()?.sync_all()?;
        file.persist(&path).map_err(|e| e.error)?;
        sync_dir(dir)?;
        // Only generated cache files are eligible. No event or sale data
        // lives here. Readers also enforce each window's much shorter TTL.
        for entry in fs::read_dir(dir)?.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|s| s.starts_with("v1-") && s.ends_with(".zst"))
                && entry.path() != path
                && entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| {
                    at.elapsed()
                        .is_ok_and(|age| age > Duration::from_secs(86_400))
                })
            {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    pub fn read_listing_window(
        &self,
        worlds: &[i32],
        days: u16,
        now: i64,
        max_age: i64,
    ) -> Result<Option<(i64, ListingWindow)>, StoreError> {
        let path = self.listing_file(worlds, days)?;
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        zstd::stream::read::Decoder::new(file)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        let generation: Generation = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let to = generation.to;
        if generation.days != days
            || generation.worlds != worlds
            || generation.rows.len() > MAX_ROWS
        {
            return Err(invalid());
        }
        if to < i64::from(days) * 86_400 + 600 || to > now || now.saturating_sub(to) > max_age {
            return Ok(None);
        }
        let mut rows = ListingWindow::new();
        for (key, stats) in generation.rows {
            if stats.to != to
                || stats.window_days != days
                || stats.from != to - i64::from(days) * 86_400
                || rows.insert(key, stats).is_some()
            {
                return Err(invalid());
            }
        }
        Ok(Some((to, rows)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_checks_scope_age_and_interrupted_replacement() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let open = || UltrosStore::open(crate::StoreConfig::new(dir.path()));
        let store = open()?;
        let worlds = &[40, 50];
        let to = 1_000_000;
        let row = ListingWindowStats {
            to,
            from: to - 86_400,
            window_days: 1,
            additions: 9,
            ..Default::default()
        };
        let rows = ListingWindow::from([((7, false), row)]);
        store.publish_listing_window(worlds, 1, to, rows.clone())?;
        assert!(
            store
                .publish_listing_window(worlds, 1, to + 1, rows)
                .is_err()
        );
        drop(store);
        let store = open()?;
        assert_eq!(
            store
                .read_listing_window(worlds, 1, to + 10, 10)?
                .unwrap()
                .1[&(7, false)]
                .additions,
            9
        );
        assert!(store.read_listing_window(worlds, 1, to + 11, 10)?.is_none());
        assert!(store.read_listing_window(worlds, 1, to - 1, 10)?.is_none());
        assert!(store.read_listing_window(&[40], 1, to, 10)?.is_none());
        let path = store.listing_file(worlds, 1)?;
        let mut data = fs::read(&path)?;
        data.pop();
        fs::write(&path, data)?;
        assert!(store.read_listing_window(worlds, 1, to, 10).is_err());
        Ok(())
    }
}
