//! Offline rollback. The boundary is read under the same write locks as the
//! switch. Exact delete counts and sums cover out-of-order IDs and gaps.
use super::*;
use crate::archive::sha256_file;
use serde_json::json;
use std::io::{BufWriter, Write};
use ultros_api_types::market_event::{ListingAction, ListingSource};

const FILES: [&str; 5] = [
    "listing_events.jsonl",
    "sale_receipts.jsonl",
    "floor_changes.jsonl",
    "floor_anchors.jsonl",
    "sales.tsv",
];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Boundary {
    store_id: String,
    stop_id: i64,
    acknowledged: u64,
    replay_rows: u64,
    id_sum: String,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    rows: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    boundary: Boundary,
    files: BTreeMap<String, Entry>,
}

/// Verify the exact file set, digest and total before attempting a restore.
/// The staging import must also compare the destination counts.
pub fn verify_delta(dir: &Path) -> Result<u64, StoreError> {
    let manifest: Manifest = serde_json::from_reader(fs::File::open(dir.join("manifest.json"))?)
        .map_err(|_| invalid("invalid delta manifest"))?;
    if manifest.format != "ultros-replay-v1" || manifest.files.len() != FILES.len() {
        return Err(invalid("wrong replay format or file count"));
    }
    let mut rows = 0u64;
    for name in FILES {
        let entry = manifest
            .files
            .get(name)
            .ok_or_else(|| invalid("missing replay file"))?;
        if sha256_file(&dir.join(name))? != entry.sha256 {
            return Err(invalid("replay checksum mismatch"));
        }
        rows = rows
            .checked_add(entry.rows)
            .ok_or_else(|| invalid("replay count overflow"))?;
    }
    if rows != manifest.boundary.replay_rows {
        return Err(invalid("wrong replay count"));
    }
    Ok(rows)
}

fn project(out: &mut impl Write, event: MarketEvent) -> Result<(), StoreError> {
    let value = match event {
        MarketEvent::SaleReplay {
            world,
            item,
            hq,
            price,
            quantity,
            pg_id,
            sold_at,
            buyer_id,
            ..
        } => {
            writeln!(
                out,
                "{pg_id}\t{item}\t{hq}\t{world}\t{sold_at}\t{price}\t{quantity}\t{buyer_id}"
            )?;
            return Ok(());
        }
        MarketEvent::Listing {
            at,
            world,
            item,
            hq,
            price,
            quantity,
            action,
            source,
            listing_id,
            pg_id,
            retainer,
            previous_price,
            previous_quantity,
            reviewed_at,
        } => {
            let kind = match action {
                ListingAction::Added => "added",
                ListingAction::Updated => "updated",
                ListingAction::Removed => "removed",
            };
            let source = match source {
                ListingSource::Websocket => "websocket",
                ListingSource::Catchup => "catchup",
                ListingSource::Manual => "manual",
                ListingSource::Snapshot => "snapshot",
            };
            json!({"event_time":at,"item_id":item,"world_id":world,"hq":u8::from(hq),
                "kind":kind,"source":source,"listing_id":listing_id,"pg_listing_id":pg_id,
                "retainer_id":retainer,"price_per_unit":price,"quantity":quantity,
                "prev_price":previous_price,"prev_quantity":previous_quantity,"reviewed_at":reviewed_at})
        }
        MarketEvent::Floor {
            at,
            world,
            item,
            hq,
            price,
            reason,
        } => {
            let reason = match reason {
                1 => "listing",
                2 => "refill",
                3 => "resync",
                _ => return Err(invalid("invalid replay floor reason")),
            };
            json!({"event_time":at,"world_id":world,"item_id":item,"hq":u8::from(hq),
                "price_per_unit":price,"reason":reason})
        }
        MarketEvent::Anchor { world, at } => json!({"anchored_at":at,"world_id":world}),
        MarketEvent::Receipt {
            at,
            world,
            item,
            hq,
            price,
            quantity,
            pg_id,
            sold_at,
        } => json!({"received_at":at,"sold_at":sold_at,"world_id":world,"item_id":item,
                "hq":u8::from(hq),"price_per_unit":price,"quantity":quantity,"pg_id":pg_id}),
    };
    serde_json::to_writer(&mut *out, &value).map_err(std::io::Error::other)?;
    out.write_all(b"\n")?;
    Ok(())
}

impl UltrosStore {
    /// Requires a quiescent volume. Only the final, synced manifest makes an
    /// export usable. Refuse to overwrite even a partially written directory.
    pub fn export_delta(&self, boundary_file: &Path, dir: &Path) -> Result<u64, StoreError> {
        let boundary: Boundary = serde_json::from_reader(fs::File::open(boundary_file)?)
            .map_err(|_| invalid("invalid PostgreSQL replay boundary"))?;
        let store_id = fs::read_to_string(self.root_dir().join("native-sale-store-id"))?;
        let snapshot = self.event_snapshot();
        if boundary.store_id != store_id.trim()
            || boundary.store_id.is_empty()
            || boundary.stop_id <= 0
            || boundary.acknowledged != snapshot.delivered_rows()
        {
            return Err(invalid(
                "replay boundary does not match the acknowledged volume",
            ));
        }
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        builder.create(dir)?;
        let mut outputs = FILES
            .iter()
            .map(|name| {
                fs::File::create_new(dir.join(name)).map(|file| (BufWriter::new(file), 0u64))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut sum = 0u128;
        let mut rows = 0u64;
        let mut emit = |row: EventRecord| {
            let id = row.delivery_id();
            if id <= 0 || id == boundary.stop_id {
                return Err(invalid("unexpected delivery at replay fence"));
            }
            if id < boundary.stop_id {
                return Ok(());
            }
            let (file, count) = outputs
                .get_mut(usize::from(row.stream.wrapping_sub(1)))
                .ok_or_else(|| invalid("unexpected replay stream"))?;
            project(file, row.event()?)?;
            *count += 1;
            rows += 1;
            sum += id as u128;
            Ok(())
        };
        for segment in &snapshot.segments {
            if matches!(segment.origin, Origin::Delta { .. }) {
                segment.visit_all(&mut emit)?;
            }
        }
        for row in snapshot.tail.iter().flat_map(|batch| batch.iter()) {
            emit(*row)?;
        }
        if rows != boundary.replay_rows || sum.to_string() != boundary.id_sum {
            return Err(invalid(
                "replay does not match PostgreSQL delivery counts and IDs",
            ));
        }
        let mut files = BTreeMap::new();
        for (name, (mut file, count)) in FILES.into_iter().zip(outputs) {
            file.flush()?;
            file.get_ref().sync_all()?;
            drop(file);
            files.insert(
                name.to_string(),
                Entry {
                    rows: count,
                    sha256: sha256_file(&dir.join(name))?,
                },
            );
        }
        sync_dir(dir)?;
        let manifest = Manifest {
            format: "ultros-replay-v1".to_string(),
            boundary,
            files,
        };
        let mut marker = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut marker, &manifest).map_err(std::io::Error::other)?;
        writeln!(marker)?;
        marker.as_file().sync_all()?;
        marker
            .persist_noclobber(dir.join("manifest.json"))
            .map_err(|e| e.error)?;
        sync_dir(dir)?;
        sync_dir(
            dir.parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        verify_delta(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoreConfig;

    #[test]
    fn export_both_wal_and_sealed_deltas_without_history_or_pre_stop_rows() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path();
        let root = dir.join("volume");
        let open = || UltrosStore::open(StoreConfig::new(root.clone())).unwrap();
        let store = open();
        fs::write(root.join("native-sale-store-id"), "known-volume\n").unwrap();
        let anchor = MarketEvent::Anchor { at: 4, world: 5 };
        let late_sale = MarketEvent::SaleReplay {
            at: 20,
            world: 5,
            item: 1,
            hq: true,
            price: 40,
            quantity: 2,
            pg_id: -10,
            sold_at: 2,
            buyer_id: 3,
        };
        let batch = vec![
            EventRecord::new(1, &anchor).unwrap(),
            EventRecord::new(7, &late_sale).unwrap(),
        ];
        store.append_market(batch).unwrap();
        store.seal_market().unwrap();
        store
            .append_market(vec![EventRecord::new(5, &anchor).unwrap()])
            .unwrap();
        drop(store);
        let store = open();
        assert_eq!(store.event_snapshot().delivered_rows(), 3);
        let boundary = dir.join("boundary.json");
        let output = dir.join("export");
        let write = |sum: &str| {
            fs::write(
                &boundary,
                json!({"store_id":"known-volume","stop_id":3,
            "acknowledged":3,"replay_rows":2,"id_sum":sum})
                .to_string(),
            )
            .unwrap()
        };
        write("13");
        let failed = dir.join("failed");
        assert!(store.export_delta(&boundary, &failed).is_err());
        assert!(!failed.join("manifest.json").exists());
        write("12");
        assert_eq!(store.export_delta(&boundary, &output).unwrap(), 2);
        assert!(store.export_delta(&boundary, &output).is_err());
        assert_eq!(
            fs::read_to_string(output.join("sales.tsv")).unwrap(),
            "-10\t1\ttrue\t5\t2\t40\t2\t3\n"
        );
        assert_eq!(
            fs::read_to_string(output.join("floor_anchors.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert_eq!(verify_delta(&output).unwrap(), 2);
        fs::write(output.join("floor_changes.jsonl"), "{}\n").unwrap();
        assert!(verify_delta(&output).is_err());
    }
}
