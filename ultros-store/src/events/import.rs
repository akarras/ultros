//! Offline importer for scripts/export_market_history.py. Original Parquet and
//! manifest remain independent recovery inputs. Only publish a complete file.
use super::*;
use arrow_array::{
    Array, BinaryArray, Int32Array, Int64Array, RecordBatch, StringArray, UInt8Array, UInt16Array,
    UInt32Array,
};
use chrono::{Months, NaiveDate};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use ultros_api_types::market_event::{ListingAction, ListingSource};

pub(crate) const HISTORY_FILE: &str = "events/history.market";

#[derive(Deserialize, Debug, PartialEq, Eq)]
struct RangePlan {
    table: String,
    partition: String,
    lo: i32,
    hi: i32,
    rows: u64,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(flatten)]
    range: RangePlan,
    name: String,
    bytes: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Plan<T> {
    version: u32,
    start: u32,
    end: u32,
    chunks: Vec<T>,
}

fn month(id: &str) -> Result<Range<i64>, StoreError> {
    let bad = || invalid("invalid market month");
    if id.len() != 6 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let start = NaiveDate::from_ymd_opt(
        id[..4].parse().map_err(|_| bad())?,
        id[4..].parse().map_err(|_| bad())?,
        1,
    )
    .ok_or_else(bad)?;
    let end = start.checked_add_months(Months::new(1)).ok_or_else(bad)?;
    Ok(start.and_time(chrono::NaiveTime::MIN).and_utc().timestamp()
        ..end.and_time(chrono::NaiveTime::MIN).and_utc().timestamp())
}

fn column<'a, T: Array + 'static>(batch: &'a RecordBatch, name: &str) -> Result<&'a T, StoreError> {
    batch
        .column_by_name(name)
        .filter(|a| a.null_count() == 0)
        .and_then(|a| a.as_any().downcast_ref())
        .ok_or_else(|| {
            StoreError::InvalidInput(format!("missing, nullable or mistyped market field {name}"))
        })
}

fn project(
    batch: &RecordBatch,
    stream: u8,
    mut emit: impl FnMut(MarketEvent) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let world = column::<Int32Array>(batch, "world_id")?;
    let rows = 0..batch.num_rows();
    if stream == ANCHORS {
        let at = column::<UInt32Array>(batch, "anchored_at_unix")?;
        for i in rows {
            emit(MarketEvent::Anchor {
                at: i64::from(at.value(i)),
                world: world.value(i),
            })?;
        }
        return Ok(());
    }
    let item = column::<Int32Array>(batch, "item_id")?;
    let quality = column::<UInt8Array>(batch, "hq")?;
    let prices = column::<UInt32Array>(batch, "price_per_unit")?;
    let price =
        |n| i32::try_from(n).map_err(|_| invalid("market price exceeds signed PostgreSQL range"));
    let hq = |i| match quality.value(i) {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid("invalid market HQ flag")),
    };
    let at = column::<UInt32Array>(
        batch,
        if stream == RECEIPTS {
            "received_at_unix"
        } else {
            "observed_at"
        },
    )?;
    if stream == FLOORS {
        let reason = column::<UInt8Array>(batch, "reason_code")?;
        for i in rows {
            emit(MarketEvent::Floor {
                at: i64::from(at.value(i)),
                world: world.value(i),
                item: item.value(i),
                hq: hq(i)?,
                price: price(prices.value(i))?,
                reason: reason.value(i),
            })?;
        }
        return Ok(());
    }
    let quantity = column::<UInt16Array>(batch, "quantity")?;
    if stream == RECEIPTS {
        let sold = column::<UInt32Array>(batch, "sold_at_unix")?;
        let pg = column::<Int32Array>(batch, "pg_id")?;
        for i in rows {
            emit(MarketEvent::Receipt {
                at: i64::from(at.value(i)),
                world: world.value(i),
                item: item.value(i),
                hq: hq(i)?,
                price: price(prices.value(i))?,
                quantity: i32::from(quantity.value(i)),
                pg_id: pg.value(i),
                sold_at: i64::from(sold.value(i)),
            })?;
        }
        return Ok(());
    }
    let kind = column::<UInt8Array>(batch, "kind_code")?;
    let source = column::<UInt8Array>(batch, "source_code")?;
    let pg = column::<Int64Array>(batch, "pg_listing_id")?;
    let retainer = column::<Int32Array>(batch, "retainer_id")?;
    let previous = column::<UInt32Array>(batch, "prev_price")?;
    let previous_quantity = column::<UInt16Array>(batch, "prev_quantity")?;
    let reviewed = column::<UInt32Array>(batch, "reviewed_at_unix")?;
    let utf = column::<StringArray>(batch, "listing_id").ok();
    let binary = column::<BinaryArray>(batch, "listing_id").ok();
    for i in rows {
        let listing_id = if let Some(text) = utf {
            text.value(i)
        } else if let Some(bytes) = binary {
            std::str::from_utf8(bytes.value(i))
                .map_err(|_| invalid("non-UTF8 market listing identity"))?
        } else {
            return Err(invalid("invalid market listing_id column"));
        };
        emit(MarketEvent::Listing {
            at: i64::from(at.value(i)),
            world: world.value(i),
            item: item.value(i),
            hq: hq(i)?,
            price: price(prices.value(i))?,
            quantity: i32::from(quantity.value(i)),
            pg_id: pg.value(i),
            reviewed_at: i64::from(reviewed.value(i)),
            listing_id: listing_id.to_owned(),
            retainer: retainer.value(i),
            previous_price: price(previous.value(i))?,
            previous_quantity: i32::from(previous_quantity.value(i)),
            action: match kind.value(i) {
                1 => ListingAction::Added,
                2 => ListingAction::Updated,
                3 => ListingAction::Removed,
                _ => return Err(invalid("invalid market listing kind")),
            },
            source: match source.value(i) {
                1 => ListingSource::Websocket,
                2 => ListingSource::Catchup,
                3 => ListingSource::Manual,
                4 => ListingSource::Snapshot,
                _ => return Err(invalid("invalid market listing source")),
            },
        })?;
    }
    Ok(())
}

/// Read a prepared history file in full. `None` means the live volume already
/// has this edition.
pub(crate) fn check_history(prepared: &Path, root: &Path) -> Result<Option<u64>, StoreError> {
    let segment = Segment::open(prepared)?;
    if !matches!(segment.origin, Origin::History { .. }) {
        return Err(invalid("expected an imported market history"));
    }
    let live = root.join(HISTORY_FILE);
    if live.try_exists()? {
        if Segment::open(&live)?.origin != segment.origin {
            return Err(invalid("historical market edition already exists"));
        }
        return Ok(None);
    }
    segment.verify().map(Some)
}

impl UltrosStore {
    /// This offline operation takes the normal store writer lock. PG capture
    /// may remain enabled during import. Replay its pending deliveries on boot.
    pub fn import_market_history(&self, input: &Path) -> Result<u64, StoreError> {
        let path = self.events.dir.join("history.market");
        let manifest = fs::read(input.join("manifest.json"))?;
        let source: Plan<Chunk> =
            serde_json::from_slice(&manifest).map_err(|_| invalid("invalid market manifest"))?;
        let plan: Plan<RangePlan> =
            serde_json::from_reader(fs::File::open(input.join("plan.json"))?)
                .map_err(|_| invalid("invalid market plan"))?;
        let origin = Origin::History {
            start: source.start,
            end: source.end,
            manifest: crate::hex_digest(&Sha256::digest(&manifest)),
        };
        if source.version != 1
            || plan.version != 1
            || source.start >= source.end
            || source.start != plan.start
            || source.end != plan.end
            || !source
                .chunks
                .iter()
                .map(|c| &c.range)
                .eq(plan.chunks.iter())
        {
            return Err(invalid("incomplete market export or plan mismatch"));
        }
        if path.try_exists()? {
            let existing = Segment::open(&path)?;
            if existing.origin != origin {
                return Err(invalid("historical market edition already exists"));
            }
            return existing.verify();
        }
        let mut builder = Builder::new(&self.events.dir, origin)?;
        const BATCH: usize = 1 << 19;
        let mut records = Vec::with_capacity(BATCH);
        let mut seen = BTreeMap::new();
        let mut total = 0u64;
        for (index, chunk) in source.chunks.iter().enumerate() {
            let r = &chunk.range;
            let stream = match r.table.as_str() {
                "listing_events" => LISTINGS,
                "sale_receipts" => RECEIPTS,
                "floor_changes" => FLOORS,
                "floor_anchors" => ANCHORS,
                _ => return Err(invalid("unexpected market export table")),
            };
            let mut time = i64::from(source.start)..i64::from(source.end);
            if stream == ANCHORS {
                if r.partition != "all" {
                    return Err(invalid("unexpected market anchor partition"));
                }
            } else {
                let bounds = month(&r.partition)?;
                time.start = time.start.max(bounds.start);
                time.end = time.end.min(bounds.end);
            }
            if chunk.name != format!("{}-{index:06}.parquet", r.table)
                || r.rows == 0
                || r.lo < 0
                || r.lo >= r.hi
                || seen
                    .insert((stream, &r.partition), r.hi)
                    .is_some_and(|end| end > r.lo)
            {
                return Err(invalid("invalid or overlapping market export range"));
            }
            let input_path = input.join(&chunk.name);
            if fs::metadata(&input_path)?.len() != chunk.bytes
                || crate::archive::sha256_file(&input_path)? != chunk.sha256
            {
                return Err(StoreError::CorruptTable(format!(
                    "market checksum mismatch for {}",
                    chunk.name
                )));
            }
            let reader = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(input_path)?)?
                .with_batch_size(16_384)
                .build()?;
            let mut count = 0;
            for batch in reader {
                project(&batch?, stream, |event| {
                    let row = EventRecord::historical(&event)?;
                    let key = if matches!(stream, RECEIPTS | ANCHORS) {
                        i32::from(row.world)
                    } else {
                        row.key.item_id()
                    };
                    if !(r.lo..r.hi).contains(&key) || !time.contains(&i64::from(row.at)) {
                        return Err(invalid("market observation outside planned shard"));
                    }
                    records.push(row);
                    count += 1;
                    if records.len() == BATCH {
                        records.sort_unstable();
                        builder.add(&records)?;
                        records.clear();
                    }
                    Ok(())
                })?;
            }
            if count != r.rows {
                return Err(invalid("market Parquet count mismatch"));
            }
            total += count;
        }
        if !STREAMS
            .iter()
            .all(|stream| seen.keys().any(|(s, _)| s == stream))
        {
            return Err(invalid("missing market export stream"));
        }
        records.sort_unstable();
        builder.add(&records)?;
        let segment = builder.publish(&path)?;
        let mut snapshot = self
            .events
            .snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner());
        segment.coverage(&mut snapshot.coverage);
        snapshot.history = Some(i64::from(source.start)..i64::from(source.end));
        snapshot.segments.push(Arc::new(segment));
        Ok(total)
    }
}
