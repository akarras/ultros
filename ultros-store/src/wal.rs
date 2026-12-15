//! Crash-safe CRC32-framed append-only write-ahead log (WAL) for fixed-size
//! records.
//!
//! Frame format:
//! - `[0..4]`  `u32` record count
//! - `[4..8]`  `u32` CRC32 of payload bytes
//! - `[8..8 + count * T::SIZE]` tightly packed little-endian records
//!
//! Recovery trims a torn tail before any new append. A checksum mismatch in
//! a complete frame is a hard error so later frames cannot silently disappear.

use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use crate::StoreError;
use crate::records::FixedRecord;

const FRAME_HEADER_BYTES: usize = 8;

/// Append-only writer for a single WAL file.
pub struct WalWriter<T: FixedRecord> {
    path: PathBuf,
    file: File,
    failed: bool,
    scratch: Vec<u8>,
    _marker: PhantomData<T>,
}

impl<T: FixedRecord> WalWriter<T> {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
            failed: false,
            scratch: Vec::with_capacity(64 * 1024),
            _marker: PhantomData,
        })
    }

    /// Append `records` as a single CRC32-protected frame and flush to OS
    /// buffers (optionally `sync_data` for strict durability).
    pub fn append_batch(&mut self, records: &[T], fsync: bool) -> Result<(), StoreError> {
        if records.is_empty() {
            return Ok(());
        }
        let count = u32::try_from(records.len())
            .map_err(|_| StoreError::InvalidInput("WAL batch exceeds u32::MAX".into()))?;
        let payload_len = records.len() * T::SIZE;
        self.scratch.clear();
        self.scratch.resize(FRAME_HEADER_BYTES + payload_len, 0);
        for (i, rec) in records.iter().enumerate() {
            let off = FRAME_HEADER_BYTES + i * T::SIZE;
            rec.encode(&mut self.scratch[off..off + T::SIZE]);
        }
        let crc = crc32fast::hash(&self.scratch[FRAME_HEADER_BYTES..]);
        self.scratch[0..4].copy_from_slice(&count.to_le_bytes());
        self.scratch[4..8].copy_from_slice(&crc.to_le_bytes());
        self.ensure_writable()?;
        let offset = self.file.metadata()?.len();
        let write = (|| -> std::io::Result<()> {
            self.file.write_all(&self.scratch)?;
            self.file.flush()?;
            if fsync {
                self.file.sync_data()?;
            }
            Ok(())
        })();
        if let Err(error) = write {
            // A retry must never land behind an incomplete frame. If we
            // cannot restore the old boundary, require replay on reopen.
            self.failed = true;
            let file = OpenOptions::new().write(true).open(&self.path)?;
            file.set_len(offset)?;
            file.sync_all()?;
            self.failed = false;
            return Err(error.into());
        }
        Ok(())
    }

    fn ensure_writable(&self) -> Result<(), StoreError> {
        if self.failed {
            return Err(StoreError::CorruptTable(
                "WAL rollback failed, reopen store".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn sync(&self) -> Result<(), StoreError> {
        self.ensure_writable()?;
        self.file.sync_all()?;
        Ok(())
    }

    /// Truncate the WAL to 0 bytes after its contents have been compacted into
    /// an immutable Parquet file.
    pub fn reset(&mut self) -> Result<(), StoreError> {
        self.ensure_writable()?;
        // On Windows, a handle opened with `OpenOptions::append(true)` only
        // receives `FILE_APPEND_DATA` (not `FILE_WRITE_DATA`), so `set_len(0)`
        // fails with `ERROR_ACCESS_DENIED`. Reopening with `.write(true).truncate(true)`
        // and then re-acquiring the append handle works cleanly on all OSes.
        let truncated = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        truncated.sync_all()?;
        drop(truncated);
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Restore complete frames and remove a torn tail under the store writer lock.
/// Otherwise a later append would be unreachable on the next restart.
pub fn replay_wal<T: FixedRecord>(path: &Path) -> Result<Vec<T>, StoreError> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let len = file.metadata()?.len();
    let mut offset = 0u64;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut out = Vec::new();
    let mut header = [0u8; FRAME_HEADER_BYTES];
    let mut payload = Vec::new();

    loop {
        match reader.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let count = u32::from_le_bytes(header[0..4].try_into().unwrap()) as usize;
        let expected_crc = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let Some(payload_len) = count.checked_mul(T::SIZE) else {
            break;
        };
        if payload_len as u64 > len.saturating_sub(offset + FRAME_HEADER_BYTES as u64) {
            break;
        }
        payload.resize(payload_len, 0);
        match reader.read_exact(&mut payload) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                tracing::warn!(
                    path = %path.display(),
                    "truncated trailing WAL frame ignored during recovery"
                );
                break;
            }
            Err(e) => return Err(e.into()),
        }
        let actual_crc = crc32fast::hash(&payload);
        if actual_crc != expected_crc {
            return Err(StoreError::CorruptTable(format!(
                "{}: bad WAL checksum at offset {offset}",
                path.display()
            )));
        }
        offset += (FRAME_HEADER_BYTES + payload_len) as u64;
        out.reserve(count);
        for chunk in payload.chunks_exact(T::SIZE) {
            out.push(T::decode(chunk));
        }
    }
    if offset != len {
        tracing::warn!(path = %path.display(), offset, len, "trimming torn WAL tail");
        reader.get_ref().set_len(offset)?;
        reader.get_ref().sync_data()?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::{PackedItemKey, SaleRecord};

    #[test]
    fn failed_write_preserves_the_previous_frame_and_allows_retry() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sales.wal");
        let first = SaleRecord {
            pg_id: -1,
            ..SaleRecord::default()
        };
        let next = SaleRecord { pg_id: -2, ..first };
        let mut wal = WalWriter::open(&path)?;
        wal.append_batch(&[first], true)?;
        // Cause a real I/O error independent of filesystem permissions.
        wal.file = File::open(&path)?;
        assert!(wal.append_batch(&[next], true).is_err());
        assert_eq!(replay_wal::<SaleRecord>(&path)?, [first]);
        wal.file = OpenOptions::new().append(true).open(&path)?;
        wal.append_batch(&[next], true)?;
        assert_eq!(replay_wal::<SaleRecord>(&path)?, [first, next]);
        Ok(())
    }

    #[test]
    fn wal_roundtrip_and_torn_tail_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.wal");
        let r1 = SaleRecord {
            item_key: PackedItemKey::new(10, false),
            world_id: 40,
            quantity: 5,
            sold_date: 1_700_000_000,
            price_per_item: 500,
            buying_character_id: 1,
            pg_id: 100,
        };
        let r2 = SaleRecord {
            pg_id: 101,
            price_per_item: 600,
            ..r1
        };
        let mut w = WalWriter::<SaleRecord>::open(&path).unwrap();
        w.append_batch(&[r1], false).unwrap();
        w.append_batch(&[r2], true).unwrap();
        drop(w);

        // Simulate a crash mid-write by appending garbage trailing bytes.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&[99, 0, 0, 0, 1, 2, 3, 4, 5, 6]).unwrap();
        drop(f);

        let replayed = replay_wal::<SaleRecord>(&path).unwrap();
        assert_eq!(replayed, vec![r1, r2]);
        WalWriter::open(&path)
            .unwrap()
            .append_batch(&[r1], true)
            .unwrap();
        assert_eq!(replay_wal::<SaleRecord>(&path).unwrap(), vec![r1, r2, r1]);
        let mut corrupt = fs::read(&path).unwrap();
        corrupt[10] ^= 1;
        fs::write(&path, &corrupt).unwrap();
        assert!(replay_wal::<SaleRecord>(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), corrupt);
    }
}
