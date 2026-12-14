//! Immutable, generation-numbered memory-mapped serving tables (`.ustore`).
//!
//! File layout:
//! - Bytes `0..64`: fixed header (`ULTSTR01` magic, 4-byte schema tag, u32 record
//!   size, u64 record count, i64 computed_at_unix, u32 payload CRC32, reserved).
//! - Bytes `64..`: tightly packed little-endian [`FixedRecord`] entries.
//!
//! Tables are written to a temporary file, fsynced, and renamed to an immutable
//! generation path (`<name>.<gen>.ustore`). Readers hold an `Arc<MmapTable<T>>`
//! loaded from an `ArcSwapOption`, so swaps never block readers and work
//! identically on Linux and Windows.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arc_swap::ArcSwapOption;
use crc32fast::Hasher;
use memmap2::Mmap;

use crate::StoreError;
use crate::records::FixedRecord;

pub const HEADER_SIZE: usize = 64;
const MAGIC: &[u8; 8] = b"ULTSTR01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableHeader {
    pub schema_tag: [u8; 4],
    pub record_size: u32,
    pub record_count: u64,
    pub computed_at_unix: i64,
    pub payload_crc32: u32,
}

impl TableHeader {
    fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut h = [0u8; HEADER_SIZE];
        h[0..8].copy_from_slice(MAGIC);
        h[8..12].copy_from_slice(&self.schema_tag);
        h[12..16].copy_from_slice(&self.record_size.to_le_bytes());
        h[16..24].copy_from_slice(&self.record_count.to_le_bytes());
        h[24..32].copy_from_slice(&self.computed_at_unix.to_le_bytes());
        h[32..36].copy_from_slice(&self.payload_crc32.to_le_bytes());
        h
    }

    fn decode(h: &[u8]) -> Result<Self, StoreError> {
        if h.len() < HEADER_SIZE || &h[0..8] != MAGIC {
            return Err(StoreError::CorruptTable("invalid magic header".into()));
        }
        Ok(Self {
            schema_tag: h[8..12].try_into().unwrap(),
            record_size: u32::from_le_bytes(h[12..16].try_into().unwrap()),
            record_count: u64::from_le_bytes(h[16..24].try_into().unwrap()),
            computed_at_unix: i64::from_le_bytes(h[24..32].try_into().unwrap()),
            payload_crc32: u32::from_le_bytes(h[32..36].try_into().unwrap()),
        })
    }
}

/// Read-only memory-mapped fixed-record table.
pub struct MmapTable<T: FixedRecord> {
    mmap: Mmap,
    header: TableHeader,
    path: PathBuf,
    _marker: PhantomData<T>,
}

impl<T: FixedRecord> MmapTable<T> {
    /// Write `records` to a temporary file, fsync, and atomically publish at
    /// `path`.
    pub fn write_atomic(
        path: &Path,
        records: &[T],
        computed_at_unix: i64,
    ) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_extension("ustore.tmp");
        let mut hasher = Hasher::new();
        {
            let file = File::create(&tmp_path)?;
            let mut w = BufWriter::with_capacity(256 * 1024, file);
            // Placeholder header; rewritten after streaming payload CRC.
            w.write_all(&[0u8; HEADER_SIZE])?;
            let mut rec_buf = vec![0u8; T::SIZE];
            for r in records {
                r.encode(&mut rec_buf);
                hasher.update(&rec_buf);
                w.write_all(&rec_buf)?;
            }
            w.flush()?;
            let mut file = w.into_inner().map_err(|e| e.into_error())?;
            let header = TableHeader {
                schema_tag: T::SCHEMA_TAG,
                record_size: T::SIZE as u32,
                record_count: records.len() as u64,
                computed_at_unix,
                payload_crc32: hasher.finalize(),
            };
            use std::io::{Seek, SeekFrom};
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&header.encode())?;
            file.sync_all()?;
        }
        fs::rename(&tmp_path, path)?;
        Self::open(path, false)
    }

    /// Stream-write records from an iterator without holding the full slice in
    /// RAM.
    pub fn write_stream_atomic(
        path: &Path,
        iter: impl IntoIterator<Item = Result<T, StoreError>>,
        computed_at_unix: i64,
    ) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_extension("ustore.tmp");
        let mut hasher = Hasher::new();
        let mut count: u64 = 0;
        {
            let file = File::create(&tmp_path)?;
            let mut w = BufWriter::with_capacity(256 * 1024, file);
            w.write_all(&[0u8; HEADER_SIZE])?;
            let mut rec_buf = vec![0u8; T::SIZE];
            for r in iter {
                r?.encode(&mut rec_buf);
                hasher.update(&rec_buf);
                w.write_all(&rec_buf)?;
                count += 1;
            }
            w.flush()?;
            let mut file = w.into_inner().map_err(|e| e.into_error())?;
            let header = TableHeader {
                schema_tag: T::SCHEMA_TAG,
                record_size: T::SIZE as u32,
                record_count: count,
                computed_at_unix,
                payload_crc32: hasher.finalize(),
            };
            use std::io::{Seek, SeekFrom};
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&header.encode())?;
            file.sync_all()?;
        }
        fs::rename(&tmp_path, path)?;
        Self::open(path, false)
    }

    /// Open an existing `.ustore` file and validate its header and exact byte
    /// length (optionally verifying full payload CRC32).
    pub fn open(path: &Path, verify_crc: bool) -> Result<Self, StoreError> {
        let file = File::open(path)?;
        // SAFETY: `.ustore` files are immutable once renamed into place; old
        // generations are never truncated or overwritten while mapped.
        let mmap = unsafe { Mmap::map(&file)? };
        if mmap.len() < HEADER_SIZE {
            return Err(StoreError::CorruptTable(format!(
                "{}: truncated header ({} bytes)",
                path.display(),
                mmap.len()
            )));
        }
        let header = TableHeader::decode(&mmap[..HEADER_SIZE])?;
        if header.schema_tag != T::SCHEMA_TAG {
            return Err(StoreError::CorruptTable(format!(
                "{}: schema tag mismatch (expected {:?}, got {:?})",
                path.display(),
                T::SCHEMA_TAG,
                header.schema_tag
            )));
        }
        if header.record_size as usize != T::SIZE {
            return Err(StoreError::CorruptTable(format!(
                "{}: record size mismatch (expected {}, got {})",
                path.display(),
                T::SIZE,
                header.record_size
            )));
        }
        let expected_len = HEADER_SIZE
            .checked_add(
                usize::try_from(header.record_count)
                    .ok()
                    .and_then(|c| c.checked_mul(T::SIZE))
                    .ok_or_else(|| StoreError::CorruptTable("record count overflow".into()))?,
            )
            .ok_or_else(|| StoreError::CorruptTable("file length overflow".into()))?;
        if mmap.len() != expected_len {
            return Err(StoreError::CorruptTable(format!(
                "{}: size mismatch (expected {expected_len}, got {})",
                path.display(),
                mmap.len()
            )));
        }
        if verify_crc {
            let actual = crc32fast::hash(&mmap[HEADER_SIZE..]);
            if actual != header.payload_crc32 {
                return Err(StoreError::CorruptTable(format!(
                    "{}: CRC32 mismatch (expected {:#x}, got {:#x})",
                    path.display(),
                    header.payload_crc32,
                    actual
                )));
            }
        }
        Ok(Self {
            mmap,
            header,
            path: path.to_path_buf(),
            _marker: PhantomData,
        })
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.header.record_count as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn computed_at_unix(&self) -> i64 {
        self.header.computed_at_unix
    }

    #[inline]
    pub fn file_bytes(&self) -> usize {
        self.mmap.len()
    }

    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[inline]
    pub fn raw_record(&self, idx: usize) -> &[u8] {
        let start = HEADER_SIZE + idx * T::SIZE;
        &self.mmap[start..start + T::SIZE]
    }

    #[inline]
    pub fn get(&self, idx: usize) -> T {
        T::decode(self.raw_record(idx))
    }

    /// Lower-bound partition point: smallest index `i` in `0..=len` where
    /// `pred(raw_record(i))` is `false`.
    #[inline]
    pub fn partition_point<F>(&self, mut pred: F) -> usize
    where
        F: FnMut(&[u8]) -> bool,
    {
        let mut lo = 0usize;
        let mut hi = self.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pred(self.raw_record(mid)) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// Exact binary search by key extractor `key_fn`.
    #[inline]
    pub fn binary_search_by_key<K: Ord, F>(&self, target: K, mut key_fn: F) -> Option<T>
    where
        F: FnMut(&[u8]) -> K,
    {
        let idx = self.partition_point(|raw| key_fn(raw) < target);
        if idx < self.len() && key_fn(self.raw_record(idx)) == target {
            Some(self.get(idx))
        } else {
            None
        }
    }

    /// Contiguous index range `[start, end)` of all records whose extracted key
    /// equals `target` (requires table sorted by `key_fn`).
    #[inline]
    pub fn equal_range_by_key<K: Ord, F>(&self, target: K, mut key_fn: F) -> std::ops::Range<usize>
    where
        F: FnMut(&[u8]) -> K,
    {
        let start = self.partition_point(|raw| key_fn(raw) < target);
        if start >= self.len() || key_fn(self.raw_record(start)) != target {
            return start..start;
        }
        // Binary search upper bound only over `start..len`.
        let mut lo = start;
        let mut hi = self.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if key_fn(self.raw_record(mid)) <= target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        start..lo
    }

    /// Iterate decoded records in `range`.
    #[inline]
    pub fn iter_range(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = T> + '_ {
        range.map(|i| self.get(i))
    }
}

/// Manages hot-swappable immutable generations (`<prefix>.<gen>.ustore`) in a
/// directory so publishers never block readers and old files are cleaned up
/// safely on both Linux and Windows.
pub struct VersionedTable<T: FixedRecord> {
    dir: PathBuf,
    prefix: String,
    current: ArcSwapOption<MmapTable<T>>,
}

impl<T: FixedRecord> VersionedTable<T> {
    pub fn open_latest(dir: &Path, prefix: &str) -> Result<Self, StoreError> {
        fs::create_dir_all(dir)?;
        let latest = find_latest_generation(dir, prefix)?;
        let loaded = match latest {
            Some(path) => Some(Arc::new(MmapTable::<T>::open(&path, true)?)),
            None => None,
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            prefix: prefix.to_string(),
            current: ArcSwapOption::new(loaded),
        })
    }

    #[inline]
    pub fn load(&self) -> Option<Arc<MmapTable<T>>> {
        self.current.load_full()
    }

    pub fn publish(
        &self,
        records: &[T],
        computed_at_unix: i64,
    ) -> Result<Arc<MmapTable<T>>, StoreError> {
        let next_gen = next_generation_num(&self.dir, &self.prefix)?;
        let path = self
            .dir
            .join(format!("{}.{next_gen:010}.ustore", self.prefix));
        let table = Arc::new(MmapTable::write_atomic(&path, records, computed_at_unix)?);
        self.current.store(Some(table.clone()));
        best_effort_prune_old(&self.dir, &self.prefix, next_gen);
        Ok(table)
    }

    pub fn publish_stream(
        &self,
        iter: impl IntoIterator<Item = Result<T, StoreError>>,
        computed_at_unix: i64,
    ) -> Result<Arc<MmapTable<T>>, StoreError> {
        let next_gen = next_generation_num(&self.dir, &self.prefix)?;
        let path = self
            .dir
            .join(format!("{}.{next_gen:010}.ustore", self.prefix));
        let table = Arc::new(MmapTable::write_stream_atomic(
            &path,
            iter,
            computed_at_unix,
        )?);
        self.current.store(Some(table.clone()));
        best_effort_prune_old(&self.dir, &self.prefix, next_gen);
        Ok(table)
    }
}

fn parse_gen(file_name: &str, prefix: &str) -> Option<u64> {
    let rest = file_name.strip_prefix(prefix)?.strip_prefix('.')?;
    let digits = rest.strip_suffix(".ustore")?;
    digits.parse::<u64>().ok()
}

fn find_latest_generation(dir: &Path, prefix: &str) -> Result<Option<PathBuf>, StoreError> {
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some(g) = parse_gen(name_str, prefix)
            && best.as_ref().is_none_or(|(bg, _)| g > *bg)
        {
            best = Some((g, entry.path()));
        }
    }
    Ok(best.map(|(_, p)| p))
}

fn next_generation_num(dir: &Path, prefix: &str) -> Result<u64, StoreError> {
    let mut max_gen = 0u64;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(name_str) = entry.file_name().to_str()
            && let Some(g) = parse_gen(name_str, prefix)
        {
            max_gen = max_gen.max(g);
        }
    }
    Ok(max_gen + 1)
}

fn best_effort_prune_old(dir: &Path, prefix: &str, keep_gen: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(name_str) = entry.file_name().to_str()
            && let Some(g) = parse_gen(name_str, prefix)
            && g < keep_gen
        {
            // On Windows an old generation still held by an in-flight reader
            // returns sharing violation; ignore and retry on next publish.
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::{ConfidenceCode, PackedItemKey, QualityScoreRecord};

    #[test]
    fn versioned_mmap_table_publishes_searches_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let vt = VersionedTable::<QualityScoreRecord>::open_latest(dir.path(), "quality").unwrap();
        assert!(vt.load().is_none());

        let rows = vec![
            QualityScoreRecord {
                world_id: 40,
                quality_score: 90,
                confidence_band: ConfidenceCode::High,
                item_key: PackedItemKey::new(10, false),
            },
            QualityScoreRecord {
                world_id: 40,
                quality_score: 60,
                confidence_band: ConfidenceCode::Medium,
                item_key: PackedItemKey::new(20, true),
            },
            QualityScoreRecord {
                world_id: 73,
                quality_score: 80,
                confidence_band: ConfidenceCode::High,
                item_key: PackedItemKey::new(10, false),
            },
        ];
        let t1 = vt.publish(&rows, 1_700_000_000).unwrap();
        assert_eq!(t1.len(), 3);
        let range = t1.equal_range_by_key(40u16, QualityScoreRecord::decode_world_id);
        assert_eq!(range, 0..2);
        let w73 = t1.equal_range_by_key(73u16, QualityScoreRecord::decode_world_id);
        assert_eq!(w73, 2..3);

        // Verify CRC validation on reopen.
        let reopened = MmapTable::<QualityScoreRecord>::open(t1.path(), true).unwrap();
        assert_eq!(reopened.get(1), rows[1]);
    }
}
