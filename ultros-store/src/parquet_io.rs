//! Standard Apache Parquet (ZSTD-compressed) writer, row-group min/max pruned
//! reader, and streaming k-way sorted merge across multiple daily/yearly files.
//!
//! All Parquet files are sorted by `(item_id, hq, world_id, timestamp, ...)`
//! with `65,536`-row groups so single-item historical queries prune >99% of
//! row groups purely from Parquet footer statistics and never scan whole files.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::{self, File};
use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arrow_array::{Int32Array, RecordBatch, UInt8Array, UInt16Array, UInt32Array};
use arrow_schema::{DataType, Field, Schema};
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReader,
    ParquetRecordBatchReaderBuilder, RowSelection,
};
use parquet::arrow::{ArrowWriter, ProjectionMask};
use parquet::basic::{Compression, Encoding, ZstdLevel};
use parquet::file::metadata::page_index::{PageIndex, PageIndexProvider};
use parquet::file::metadata::{
    ColumnChunkMask, FileMetaData, PageIndexPolicy, ParquetMetaData, ParquetMetaDataReader,
    ParquetMetaDataWriter,
};
use parquet::file::page_index::column_index::ColumnIndexMetaData;
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::file::statistics::Statistics;

use crate::StoreError;
use crate::records::{FloorChangeRecord, PackedItemKey, SaleRecord, UndercutRecord};

/// Row-group size tuned for both high ZSTD compression (~7–10 B/row) and sharp
/// `item_id` min/max row-group pruning on single-item reads.
pub const DEFAULT_ROW_GROUP_ROWS: usize = 65_536;

pub fn sale_parquet_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("item_id", DataType::Int32, false),
        Field::new("hq", DataType::UInt8, false),
        Field::new("world_id", DataType::UInt16, false),
        Field::new("sold_date", DataType::UInt32, false),
        Field::new("pg_id", DataType::Int32, false),
        Field::new("price_per_item", DataType::UInt32, false),
        Field::new("quantity", DataType::UInt16, false),
        Field::new("buying_character_id", DataType::Int32, false),
    ]))
}

pub fn floor_parquet_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("item_id", DataType::Int32, false),
        Field::new("hq", DataType::UInt8, false),
        Field::new("world_id", DataType::UInt16, false),
        Field::new("event_time", DataType::UInt32, false),
        Field::new("price_per_unit", DataType::UInt32, false),
        Field::new("reason", DataType::UInt8, false),
    ]))
}

pub fn undercut_parquet_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("item_id", DataType::Int32, false),
        Field::new("hq", DataType::UInt8, false),
        Field::new("world_id", DataType::UInt16, false),
        Field::new("event_time", DataType::UInt32, false),
        Field::new("retainer_id", DataType::Int32, false),
        Field::new("prev_price", DataType::UInt32, false),
        Field::new("price", DataType::UInt32, false),
    ]))
}

/// Data-page row count limit so Parquet Page Index (`ColumnIndex` +
/// `OffsetIndex`) lets single-item queries skip ~98.5% of pages inside a
/// matching 65,536-row group while preserving high ZSTD compression.
pub const DEFAULT_DATA_PAGE_ROWS: usize = 1_024;

/// Row groups whose footers are decoded together. Every file in a query pays
/// for one part, so a small part matters more than the best compression.
const PART_GROUPS: usize = 4;

/// Compressed footer of a run of row groups, and the items it covers.
struct FooterPart {
    items: RangeInclusive<i32>,
    size: usize,
    bytes: Box<[u8]>,
}

struct CachedFooter {
    len: u64,
    modified: std::time::SystemTime,
    parts: Arc<[FooterPart]>,
}

/// Every sale file's footer, compressed. An all-history chart needs all of
/// them, and decoded they come to hundreds of MiB for a few busy years. This
/// takes a few MiB, so nothing is evicted, and a query decodes only the parts
/// that cover its item. Page indexes stay in the file. They are read for the
/// row groups a query selects.
#[derive(Default)]
pub struct ParquetMetaCache {
    files: Mutex<HashMap<PathBuf, CachedFooter>>,
}

impl ParquetMetaCache {
    pub(crate) fn forget(&self, path: &Path) {
        self.files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(path);
    }

    pub(crate) fn warm(&self, path: &Path) -> Result<(), StoreError> {
        self.load(path, &File::open(path)?).map(|_| ())
    }

    fn load(&self, path: &Path, file: &File) -> Result<Arc<[FooterPart]>, StoreError> {
        let metadata = file.metadata()?;
        let (len, modified) = (metadata.len(), metadata.modified()?);
        if let Some(entry) = self
            .files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
            && (entry.len, entry.modified) == (len, modified)
        {
            return Ok(entry.parts.clone());
        }
        // No lock held during I/O. Live writers explicitly invalidate the
        // replaced path under the WAL fence even on coarse-mtime filesystems.
        let parts: Arc<[FooterPart]> = split_footer(file)?.into();
        self.files.lock().unwrap_or_else(|e| e.into_inner()).insert(
            path.to_path_buf(),
            CachedFooter {
                len,
                modified,
                parts: parts.clone(),
            },
        );
        Ok(parts)
    }
}

fn split_footer(file: &File) -> Result<Vec<FooterPart>, StoreError> {
    let meta = ParquetMetaDataReader::new().parse_and_finish(file)?;
    let file_meta = meta.file_metadata();
    // The embedded Arrow schema repeats what the Parquet types already say.
    let file_meta = FileMetaData::new(
        file_meta.version(),
        file_meta.num_rows(),
        None,
        None,
        file_meta.schema_descr_ptr(),
        file_meta.column_orders().cloned(),
    );
    let mut compressor = zstd::bulk::Compressor::new(3)?;
    meta.row_groups()
        .chunks(PART_GROUPS)
        .map(|groups| {
            let (mut first, mut last) = (i32::MAX, i32::MIN);
            for group in groups {
                let (lo, hi) = match group.column(0).statistics() {
                    Some(Statistics::Int32(s)) => (
                        s.min_opt().copied().unwrap_or(i32::MIN),
                        s.max_opt().copied().unwrap_or(i32::MAX),
                    ),
                    _ => (i32::MIN, i32::MAX),
                };
                (first, last) = (first.min(lo), last.max(hi));
            }
            let part = ParquetMetaData::new(file_meta.clone(), groups.to_vec());
            let mut raw = Vec::new();
            ParquetMetaDataWriter::new(&mut raw, &part).finish()?;
            // The trailing length and magic belong to a file, not to a part.
            raw.truncate(raw.len() - 8);
            Ok(FooterPart {
                items: first..=last,
                size: raw.len(),
                bytes: compressor.compress(&raw)?.into(),
            })
        })
        .collect()
}

/// Open the row groups and pages that can hold this item in these worlds and
/// this time range.
fn sale_readers(
    cache: Option<&ParquetMetaCache>,
    path: &Path,
    item_id: i32,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
    columns: &[usize],
) -> Result<Vec<ParquetRecordBatchReader>, StoreError> {
    let file = File::open(path)?;
    let parts = match cache {
        Some(cache) => cache.load(path, &file)?,
        None => split_footer(&file)?.into(),
    };
    let mut readers = Vec::new();
    let mut decompressor = zstd::bulk::Decompressor::new()?;
    for part in parts.iter().filter(|p| p.items.contains(&item_id)) {
        let raw = decompressor.decompress(&part.bytes, part.size)?;
        let meta = ParquetMetaDataReader::decode_metadata(&raw)?;
        let groups = find_matching_sale_row_groups(&meta, Some(item_id), from_ts, to_ts);
        if groups.is_empty() {
            continue;
        }
        // A file holds every group's column indexes, then every group's offset
        // indexes. One read of both kinds would also fetch all that lies
        // between them, which is tens of MiB in a busy year.
        let (meta, bounds) = ParquetMetaDataReader::new_with_metadata(meta)
            .with_column_index_policy(PageIndexPolicy::Optional)
            // Only the columns that `select_sale_pages` filters on.
            .with_column_index_mask(ColumnChunkMask::row_groups_and_columns(
                groups.iter().copied(),
                [0, 2, 3],
            ))
            .read_page_index_and_finish(&file)?;
        let mut offsets = ParquetMetaDataReader::new_with_metadata(meta)
            .with_offset_index_policy(PageIndexPolicy::Optional)
            .with_offset_index_mask(ColumnChunkMask::row_groups(groups.iter().copied()));
        offsets.read_page_indexes(&file)?;
        let meta = offsets.finish()?;
        let selection = bounds.and_then(|bounds| {
            select_sale_pages(&meta, &bounds, &groups, item_id, world_ids, from_ts, to_ts)
        });
        if selection.as_ref().is_some_and(|s| s.row_count() == 0) {
            continue;
        }
        let options = ArrowReaderOptions::new().with_skip_arrow_metadata(true);
        let meta = ArrowReaderMetadata::try_new(Arc::new(meta), options)?;
        let projection = ProjectionMask::roots(meta.parquet_schema(), columns.iter().copied());
        let mut builder =
            ParquetRecordBatchReaderBuilder::new_with_metadata(file.try_clone()?, meta)
                .with_row_groups(groups)
                .with_projection(projection);
        if let Some(selection) = selection {
            builder = builder.with_row_selection(selection);
        }
        readers.push(builder.build()?);
    }
    Ok(readers)
}

/// A footer-only read, once per partition generation. Labels are not
/// evidence of coverage (older/manual files can span several UTC days).
/// If any group lacks usable statistics, include the file conservatively.
pub(crate) fn sale_time_bounds(path: &Path) -> Result<(u32, u32), StoreError> {
    let file = File::open(path)?;
    let reader = ArrowReaderMetadata::load(&file, ArrowReaderOptions::new())?;
    let mut bounds = (u32::MAX, 0u32);
    for rg in reader.metadata().row_groups() {
        let Some(Statistics::Int32(s)) = rg.columns().get(3).and_then(|c| c.statistics()) else {
            return Ok((0, u32::MAX));
        };
        let (Some(&lo), Some(&hi)) = (s.min_opt(), s.max_opt()) else {
            return Ok((0, u32::MAX));
        };
        if lo < 0 || hi < lo {
            return Ok((0, u32::MAX));
        }
        bounds.0 = bounds.0.min(lo as u32);
        bounds.1 = bounds.1.max(hi as u32);
    }
    Ok(bounds)
}

fn writer_props(zstd_level: i32, row_group_rows: usize) -> Result<WriterProperties, StoreError> {
    let level = ZstdLevel::try_new(zstd_level)
        .map_err(|e| StoreError::Parquet(format!("invalid zstd level {zstd_level}: {e}")))?;
    Ok(WriterProperties::builder()
        .set_compression(Compression::ZSTD(level))
        .set_max_row_group_row_count(Some(row_group_rows))
        // Disable dictionary fallback on integer columns so Parquet emits true
        // 1,024-row data pages (rather than buffering all 65k rows into one
        // <1 MiB dictionary page!) and DELTA_BINARY_PACKED + ZSTD compresses
        // sorted integer columns even tighter while enabling 64× page skipping.
        .set_dictionary_enabled(false)
        .set_encoding(Encoding::DELTA_BINARY_PACKED)
        .set_statistics_enabled(EnabledStatistics::Page)
        .set_data_page_row_count_limit(DEFAULT_DATA_PAGE_ROWS)
        .set_write_batch_size(DEFAULT_DATA_PAGE_ROWS)
        .build())
}

/// Sort, deduplicate by `(item_key, world_id, sold_date, pg_id)`, and
/// atomically write `sales` as a standard ZSTD-compressed Apache Parquet file.
pub fn write_sales_parquet(
    path: &Path,
    records: &mut [SaleRecord],
    zstd_level: i32,
) -> Result<u64, StoreError> {
    records.sort_unstable_by_key(SaleRecord::sort_key);
    let mut deduped = Vec::with_capacity(records.len());
    let mut prev_key: Option<(u32, u16, u32, i32)> = None;
    for &r in records.iter() {
        let k = r.sort_key();
        if prev_key == Some(k) {
            continue;
        }
        prev_key = Some(k);
        deduped.push(r);
    }
    write_presorted_sales_parquet(path, &deduped, zstd_level, DEFAULT_ROW_GROUP_ROWS)
}

/// Write an already-sorted, already-deduplicated slice of [`SaleRecord`]s to
/// `path` via atomic tmp + rename.
pub fn write_presorted_sales_parquet(
    path: &Path,
    records: &[SaleRecord],
    zstd_level: i32,
    row_group_rows: usize,
) -> Result<u64, StoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("parquet.tmp");
    let schema = sale_parquet_schema();
    let props = writer_props(zstd_level, row_group_rows)?;
    {
        let file = File::create(&tmp)?;
        let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(props))?;
        for chunk in records.chunks(row_group_rows.max(1)) {
            let batch = sales_to_batch(&schema, chunk)?;
            writer.write(&batch)?;
            writer.flush()?;
        }
        let file = writer.into_inner()?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(records.len() as u64)
}

/// Stream-write already-sorted [`SaleRecord`]s from an iterator directly into a
/// ZSTD Parquet file (bounded memory — holds only one `65,536`-row chunk at a
/// time!). Ideal for yearly archive compaction across 365 daily files.
pub fn write_sales_parquet_stream(
    path: &Path,
    iter: impl IntoIterator<Item = Result<SaleRecord, StoreError>>,
    zstd_level: i32,
    row_group_rows: usize,
) -> Result<u64, StoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("parquet.tmp");
    let schema = sale_parquet_schema();
    let props = writer_props(zstd_level, row_group_rows)?;
    let mut written: u64 = 0;
    {
        let file = File::create(&tmp)?;
        let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(props))?;
        let mut buf = Vec::with_capacity(row_group_rows);
        let mut prev_key: Option<(u32, u16, u32, i32)> = None;
        for row in iter {
            // Propagate input errors before the rename. An error must never
            // publish a partial replacement for the previous generation.
            let r = row?;
            let k = r.sort_key();
            if prev_key.is_some_and(|prev| prev > k) {
                return Err(StoreError::InvalidInput(
                    "sales must be sorted by item_id, hq, world_id, sold_date, pg_id".into(),
                ));
            }
            if prev_key == Some(k) {
                continue;
            }
            prev_key = Some(k);
            buf.push(r);
            if buf.len() >= row_group_rows {
                let batch = sales_to_batch(&schema, &buf)?;
                writer.write(&batch)?;
                writer.flush()?;
                written += buf.len() as u64;
                buf.clear();
            }
        }
        if !buf.is_empty() {
            let batch = sales_to_batch(&schema, &buf)?;
            writer.write(&batch)?;
            writer.flush()?;
            written += buf.len() as u64;
        }
        let file = writer.into_inner()?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(written)
}

fn sales_to_batch(schema: &Arc<Schema>, chunk: &[SaleRecord]) -> Result<RecordBatch, StoreError> {
    let mut item_ids = Vec::with_capacity(chunk.len());
    let mut hqs = Vec::with_capacity(chunk.len());
    let mut worlds = Vec::with_capacity(chunk.len());
    let mut dates = Vec::with_capacity(chunk.len());
    let mut pg_ids = Vec::with_capacity(chunk.len());
    let mut prices = Vec::with_capacity(chunk.len());
    let mut qtys = Vec::with_capacity(chunk.len());
    let mut buyers = Vec::with_capacity(chunk.len());
    for r in chunk {
        item_ids.push(r.item_key.item_id());
        hqs.push(r.item_key.hq_u8());
        worlds.push(r.world_id);
        dates.push(r.sold_date);
        pg_ids.push(r.pg_id);
        prices.push(r.price_per_item);
        qtys.push(r.quantity);
        buyers.push(r.buying_character_id);
    }
    Ok(RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(Int32Array::from(item_ids)),
            Arc::new(UInt8Array::from(hqs)),
            Arc::new(UInt16Array::from(worlds)),
            Arc::new(UInt32Array::from(dates)),
            Arc::new(Int32Array::from(pg_ids)),
            Arc::new(UInt32Array::from(prices)),
            Arc::new(UInt16Array::from(qtys)),
            Arc::new(Int32Array::from(buyers)),
        ],
    )?)
}

/// Read all sales matching `(item_id, optional hq, world_ids, [from_ts, to_ts))`
/// from a sorted Parquet file, pruning both row groups AND 1,024-row data pages
/// using Parquet footer + Page Index (`ColumnIndex` / `OffsetIndex`) statistics.
#[allow(clippy::too_many_arguments)]
pub fn query_sales_parquet(
    path: &Path,
    item_id: i32,
    hq: Option<bool>,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
    out: &mut Vec<SaleRecord>,
) -> Result<(), StoreError> {
    query_sales_parquet_cached(None, path, item_id, hq, world_ids, from_ts, to_ts, out)
}

/// Rows of `groups` in pages where `keep` accepts this column's smallest and
/// largest value. `None` if the file has no page index for the column.
fn select_pages(
    meta: &ParquetMetaData,
    bounds: &PageIndex,
    groups: &[usize],
    column: usize,
    keep: impl Fn(i32, i32) -> bool,
) -> Option<RowSelection> {
    let offsets = meta.page_index()?;
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut group_start = 0;
    let mut indexed = false;
    for &group in groups {
        let rows = meta.row_group(group).num_rows() as usize;
        let mut add = |range: Range<usize>| match ranges.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ if range.is_empty() => {}
            _ => ranges.push(range),
        };
        if let (Some(ColumnIndexMetaData::INT32(values)), Some(offsets)) = (
            bounds.column_index(group, column),
            offsets.offset_index(group, column),
        ) {
            indexed = true;
            let pages = offsets.page_locations();
            for (i, page) in pages.iter().enumerate() {
                if !values.is_null_page(i) && keep(values.min_values()[i], values.max_values()[i]) {
                    let end = pages
                        .get(i + 1)
                        .map_or(rows, |p| p.first_row_index as usize);
                    add(group_start + page.first_row_index as usize..group_start + end);
                }
            }
        } else {
            add(group_start..group_start + rows);
        }
        group_start += rows;
    }
    indexed.then(|| RowSelection::from_consecutive_ranges(ranges.into_iter(), group_start))
}

/// Sales are sorted by item, HQ, world and date, so for a busy item most pages
/// hold a single world and a narrow range of dates.
fn select_sale_pages(
    meta: &ParquetMetaData,
    bounds: &PageIndex,
    groups: &[usize],
    item_id: i32,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
) -> Option<RowSelection> {
    let item = select_pages(meta, bounds, groups, 0, |lo, hi| {
        (lo..=hi).contains(&item_id)
    });
    let world = select_pages(meta, bounds, groups, 2, |lo, hi| {
        world_ids.is_empty()
            || world_ids
                .iter()
                .any(|&world| (lo..=hi).contains(&i32::from(world)))
    });
    // Dates are unsigned. A negative bound is one past 2038, so keep the page.
    let date = select_pages(meta, bounds, groups, 3, |lo, hi| {
        lo < 0 || hi < 0 || ((lo as u32) < to_ts && (hi as u32) >= from_ts)
    });
    [item, world, date]
        .into_iter()
        .flatten()
        .reduce(|a, b| a.intersection(&b))
}

fn find_matching_sale_row_groups(
    meta: &parquet::file::metadata::ParquetMetaData,
    item_id: Option<i32>,
    from_ts: u32,
    to_ts: u32,
) -> Vec<usize> {
    let mut matching_rgs = Vec::new();
    for (rg_idx, rg) in meta.row_groups().iter().enumerate() {
        let item_matches = match (item_id, rg.column(0).statistics()) {
            (Some(item_id), Some(Statistics::Int32(s))) => {
                s.min_opt().is_none_or(|&min| item_id >= min)
                    && s.max_opt().is_none_or(|&max| item_id <= max)
            }
            _ => true,
        };
        if !item_matches {
            continue;
        }
        let time_matches = match rg.column(3).statistics() {
            Some(Statistics::Int32(s)) => {
                let min_ok = s.min_opt().is_none_or(|&m| m < 0 || (m as u32) < to_ts);
                let max_ok = s.max_opt().is_none_or(|&m| m < 0 || (m as u32) >= from_ts);
                min_ok && max_ok
            }
            _ => true,
        };
        if time_matches {
            matching_rgs.push(rg_idx);
        }
    }
    matching_rgs
}

/// Cached + Page-Index-pruned single-item sales Parquet reader.
#[allow(clippy::too_many_arguments)]
pub fn query_sales_parquet_cached(
    cache: Option<&ParquetMetaCache>,
    path: &Path,
    item_id: i32,
    hq: Option<bool>,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
    out: &mut Vec<SaleRecord>,
) -> Result<(), StoreError> {
    let columns = [0, 1, 2, 3, 4, 5, 6, 7];
    let readers = sale_readers(cache, path, item_id, world_ids, from_ts, to_ts, &columns)?;
    for batch_res in readers.into_iter().flatten() {
        let batch = batch_res?;
        let item_ids = batch
            .column(0)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        let hqs = batch
            .column(1)
            .as_any()
            .downcast_ref::<UInt8Array>()
            .unwrap();
        let worlds = batch
            .column(2)
            .as_any()
            .downcast_ref::<UInt16Array>()
            .unwrap();
        let dates = batch
            .column(3)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        let pg_ids = batch
            .column(4)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        let prices = batch
            .column(5)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        let qtys = batch
            .column(6)
            .as_any()
            .downcast_ref::<UInt16Array>()
            .unwrap();
        let buyers = batch
            .column(7)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();

        let item_slice = item_ids.values();
        let lo = item_slice.partition_point(|&id| id < item_id);
        for i in lo..item_slice.len() {
            if item_slice[i] != item_id {
                break;
            }
            let hq_val = hqs.value(i) != 0;
            if let Some(wanted) = hq
                && hq_val != wanted
            {
                continue;
            }
            let w = worlds.value(i);
            if !world_ids.is_empty() && !world_ids.contains(&w) {
                continue;
            }
            let ts = dates.value(i);
            if ts < from_ts || ts >= to_ts {
                continue;
            }
            out.push(SaleRecord {
                item_key: PackedItemKey::new(item_id, hq_val),
                world_id: w,
                quantity: qtys.value(i),
                sold_date: ts,
                price_per_item: prices.value(i),
                buying_character_id: buyers.value(i),
                pg_id: pg_ids.value(i),
            });
        }
    }
    Ok(())
}

/// Column-projected + Page-Index-pruned Parquet reader for `price_density`
/// (reads only `item_id, hq, world_id, sold_date, price_per_item` — skipping
/// `pg_id`, `quantity`, and `buying_character_id`!).
#[allow(clippy::too_many_arguments)]
pub fn query_sales_prices_parquet_cached(
    cache: Option<&ParquetMetaCache>,
    path: &Path,
    item_id: i32,
    hq: Option<bool>,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
    out: &mut Vec<(u32, u32)>,
) -> Result<(), StoreError> {
    let readers = sale_readers(
        cache,
        path,
        item_id,
        world_ids,
        from_ts,
        to_ts,
        &[0, 1, 2, 3, 5],
    )?;
    for batch_res in readers.into_iter().flatten() {
        let batch = batch_res?;
        let item_ids = batch
            .column(0)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        let hqs = batch
            .column(1)
            .as_any()
            .downcast_ref::<UInt8Array>()
            .unwrap();
        let worlds = batch
            .column(2)
            .as_any()
            .downcast_ref::<UInt16Array>()
            .unwrap();
        let dates = batch
            .column(3)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        let prices = batch
            .column(4)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();

        let item_slice = item_ids.values();
        let lo = item_slice.partition_point(|&id| id < item_id);
        for i in lo..item_slice.len() {
            if item_slice[i] != item_id {
                break;
            }
            let hq_val = hqs.value(i) != 0;
            if let Some(wanted) = hq
                && hq_val != wanted
            {
                continue;
            }
            let w = worlds.value(i);
            if !world_ids.is_empty() && !world_ids.contains(&w) {
                continue;
            }
            let ts = dates.value(i);
            if ts < from_ts || ts >= to_ts {
                continue;
            }
            out.push((ts, prices.value(i)));
        }
    }
    Ok(())
}

/// Write pre-sorted [`FloorChangeRecord`]s to a ZSTD Parquet file.
pub fn write_floor_parquet(
    path: &Path,
    records: &mut [FloorChangeRecord],
    zstd_level: i32,
) -> Result<u64, StoreError> {
    records.sort_unstable_by_key(FloorChangeRecord::sort_key);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("parquet.tmp");
    let schema = floor_parquet_schema();
    let props = writer_props(zstd_level, DEFAULT_ROW_GROUP_ROWS)?;
    {
        let file = File::create(&tmp)?;
        let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(props))?;
        for chunk in records.chunks(DEFAULT_ROW_GROUP_ROWS) {
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(Int32Array::from_iter_values(
                        chunk.iter().map(|r| r.item_key.item_id()),
                    )),
                    Arc::new(UInt8Array::from_iter_values(
                        chunk.iter().map(|r| r.item_key.hq_u8()),
                    )),
                    Arc::new(UInt16Array::from_iter_values(
                        chunk.iter().map(|r| r.world_id),
                    )),
                    Arc::new(UInt32Array::from_iter_values(
                        chunk.iter().map(|r| r.event_time),
                    )),
                    Arc::new(UInt32Array::from_iter_values(
                        chunk.iter().map(|r| r.price_per_unit),
                    )),
                    Arc::new(UInt8Array::from_iter_values(chunk.iter().map(|r| r.reason))),
                ],
            )?;
            writer.write(&batch)?;
            writer.flush()?;
        }
        let file = writer.into_inner()?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(records.len() as u64)
}

/// Write pre-sorted [`UndercutRecord`]s to a ZSTD Parquet file.
pub fn write_undercut_parquet(
    path: &Path,
    records: &mut [UndercutRecord],
    zstd_level: i32,
) -> Result<u64, StoreError> {
    records.sort_unstable_by_key(UndercutRecord::sort_key);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("parquet.tmp");
    let schema = undercut_parquet_schema();
    let props = writer_props(zstd_level, DEFAULT_ROW_GROUP_ROWS)?;
    {
        let file = File::create(&tmp)?;
        let mut writer = ArrowWriter::try_new(file, schema.clone(), Some(props))?;
        for chunk in records.chunks(DEFAULT_ROW_GROUP_ROWS) {
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(Int32Array::from_iter_values(
                        chunk.iter().map(|r| r.item_key.item_id()),
                    )),
                    Arc::new(UInt8Array::from_iter_values(
                        chunk.iter().map(|r| r.item_key.hq_u8()),
                    )),
                    Arc::new(UInt16Array::from_iter_values(
                        chunk.iter().map(|r| r.world_id),
                    )),
                    Arc::new(UInt32Array::from_iter_values(
                        chunk.iter().map(|r| r.event_time),
                    )),
                    Arc::new(Int32Array::from_iter_values(
                        chunk.iter().map(|r| r.retainer_id),
                    )),
                    Arc::new(UInt32Array::from_iter_values(
                        chunk.iter().map(|r| r.prev_price),
                    )),
                    Arc::new(UInt32Array::from_iter_values(chunk.iter().map(|r| r.price))),
                ],
            )?;
            writer.write(&batch)?;
            writer.flush()?;
        }
        let file = writer.into_inner()?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(records.len() as u64)
}

/// Row-group pruned single-item reader for pre-paired [`UndercutRecord`] Parquet
/// files.
pub fn query_undercuts_parquet(
    path: &Path,
    item_id: i32,
    hq: Option<bool>,
    world_id: u16,
    from_ts: u32,
    to_ts: u32,
    out: &mut Vec<UndercutRecord>,
) -> Result<(), StoreError> {
    let file = File::open(path)?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
    let meta = builder.metadata();
    let matching_rgs: Vec<usize> = meta
        .row_groups()
        .iter()
        .enumerate()
        .filter_map(|(idx, rg)| {
            let ok = match rg.column(0).statistics() {
                Some(Statistics::Int32(s)) => {
                    s.min_opt().is_none_or(|&min| item_id >= min)
                        && s.max_opt().is_none_or(|&max| item_id <= max)
                }
                _ => true,
            };
            ok.then_some(idx)
        })
        .collect();
    if matching_rgs.is_empty() {
        return Ok(());
    }
    let reader = builder.with_row_groups(matching_rgs).build()?;
    for batch_res in reader {
        let batch = batch_res?;
        let item_ids = batch
            .column(0)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        let hqs = batch
            .column(1)
            .as_any()
            .downcast_ref::<UInt8Array>()
            .unwrap();
        let worlds = batch
            .column(2)
            .as_any()
            .downcast_ref::<UInt16Array>()
            .unwrap();
        let times = batch
            .column(3)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        let retainers = batch
            .column(4)
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        let prevs = batch
            .column(5)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        let prices = batch
            .column(6)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        let item_slice = item_ids.values();
        let lo = item_slice.partition_point(|&id| id < item_id);
        for i in lo..item_slice.len() {
            if item_slice[i] != item_id {
                break;
            }
            if worlds.value(i) != world_id {
                continue;
            }
            let hq_val = hqs.value(i) != 0;
            if let Some(wanted) = hq
                && hq_val != wanted
            {
                continue;
            }
            let t = times.value(i);
            if t < from_ts || t >= to_ts {
                continue;
            }
            out.push(UndercutRecord {
                item_key: PackedItemKey::new(item_id, hq_val),
                world_id,
                _pad: 0,
                event_time: t,
                retainer_id: retainers.value(i),
                prev_price: prevs.value(i),
                price: prices.value(i),
            });
        }
    }
    Ok(())
}

/// Streaming single-file Parquet cursor yielding sorted [`SaleRecord`]s in
/// small batches (`batch_size = 8192`) so even a 90-file k-way merge stays well
/// under ~50 MiB total RAM.
struct SaleParquetCursor {
    reader: parquet::arrow::arrow_reader::ParquetRecordBatchReader,
    buf: Vec<SaleRecord>,
    pos: usize,
    from_ts: u32,
    to_ts: u32,
}

impl SaleParquetCursor {
    fn open(path: &Path, from_ts: u32, to_ts: u32) -> Result<Option<Self>, StoreError> {
        let file = File::open(path)?;
        let builder = ParquetRecordBatchReaderBuilder::try_new(file)?.with_batch_size(8192);
        if builder.schema().fields() != sale_parquet_schema().fields() {
            return Err(StoreError::Parquet(format!(
                "{}: expected canonical sales schema",
                path.display()
            )));
        }
        // Window refreshes receive the full archive list. Read only footers
        // for cold years and release their file handles before the merge.
        // Files may contain late sales, so never infer coverage from filenames.
        let groups = find_matching_sale_row_groups(builder.metadata(), None, from_ts, to_ts);
        if groups.is_empty() {
            return Ok(None);
        }
        let reader = builder.with_row_groups(groups).build()?;
        let mut cursor = Self {
            reader,
            buf: Vec::with_capacity(8192),
            pos: 0,
            from_ts,
            to_ts,
        };
        cursor.refill()?;
        Ok((!cursor.buf.is_empty()).then_some(cursor))
    }

    fn refill(&mut self) -> Result<(), StoreError> {
        self.buf.clear();
        self.pos = 0;
        while self.buf.is_empty() {
            let Some(batch_res) = self.reader.next() else {
                break;
            };
            let batch = batch_res?;
            let item_ids = batch
                .column(0)
                .as_any()
                .downcast_ref::<Int32Array>()
                .unwrap();
            let hqs = batch
                .column(1)
                .as_any()
                .downcast_ref::<UInt8Array>()
                .unwrap();
            let worlds = batch
                .column(2)
                .as_any()
                .downcast_ref::<UInt16Array>()
                .unwrap();
            let dates = batch
                .column(3)
                .as_any()
                .downcast_ref::<UInt32Array>()
                .unwrap();
            let pg_ids = batch
                .column(4)
                .as_any()
                .downcast_ref::<Int32Array>()
                .unwrap();
            let prices = batch
                .column(5)
                .as_any()
                .downcast_ref::<UInt32Array>()
                .unwrap();
            let qtys = batch
                .column(6)
                .as_any()
                .downcast_ref::<UInt16Array>()
                .unwrap();
            let buyers = batch
                .column(7)
                .as_any()
                .downcast_ref::<Int32Array>()
                .unwrap();
            for i in 0..batch.num_rows() {
                let ts = dates.value(i);
                if ts < self.from_ts || ts >= self.to_ts {
                    continue;
                }
                self.buf.push(SaleRecord {
                    item_key: PackedItemKey::new(item_ids.value(i), hqs.value(i) != 0),
                    world_id: worlds.value(i),
                    quantity: qtys.value(i),
                    sold_date: ts,
                    price_per_item: prices.value(i),
                    buying_character_id: buyers.value(i),
                    pg_id: pg_ids.value(i),
                });
            }
        }
        Ok(())
    }

    #[inline]
    fn next_record(&mut self) -> Result<Option<SaleRecord>, StoreError> {
        if self.pos < self.buf.len() {
            let r = self.buf[self.pos];
            self.pos += 1;
            return Ok(Some(r));
        }
        self.refill()?;
        if self.pos < self.buf.len() {
            let r = self.buf[self.pos];
            self.pos += 1;
            Ok(Some(r))
        } else {
            Ok(None)
        }
    }
}

enum MergeSource {
    Parquet(SaleParquetCursor),
    InMemory { data: Vec<SaleRecord>, pos: usize },
}

impl MergeSource {
    fn next_record(&mut self) -> Result<Option<SaleRecord>, StoreError> {
        match self {
            Self::Parquet(c) => c.next_record(),
            Self::InMemory { data, pos } => {
                if *pos < data.len() {
                    let r = data[*pos];
                    *pos += 1;
                    Ok(Some(r))
                } else {
                    Ok(None)
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct HeapItem {
    key: (u32, u16, u32, i32),
    source_idx: usize,
    record: SaleRecord,
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key
            .cmp(&other.key)
            .then_with(|| self.source_idx.cmp(&other.source_idx))
    }
}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Streaming, deduplicating k-way sorted merge across any number of sorted
/// Parquet files plus an optional in-memory WAL slice.
///
/// Yields [`SaleRecord`]s in exact canonical `(item_key, world_id, sold_date,
/// pg_id)` order with duplicate `(item_key, world_id, sold_date, pg_id)` keys
/// collapsed on the fly — replacing ClickHouse `FINAL` with bounded O(K) memory!
pub struct KWaySaleMerge {
    sources: Vec<MergeSource>,
    heap: BinaryHeap<Reverse<HeapItem>>,
    last_emitted: Option<SaleRecord>,
    reject_conflicts: bool,
}

impl KWaySaleMerge {
    pub fn open(
        parquet_paths: &[PathBuf],
        mut wal_records: Vec<SaleRecord>,
        from_ts: u32,
        to_ts: u32,
    ) -> Result<Self, StoreError> {
        let mut sources = Vec::with_capacity(parquet_paths.len() + 1);
        for p in parquet_paths {
            if let Some(cursor) = SaleParquetCursor::open(p, from_ts, to_ts)? {
                sources.push(MergeSource::Parquet(cursor));
            }
        }
        wal_records.retain(|r| r.sold_date >= from_ts && r.sold_date < to_ts);
        if !wal_records.is_empty() {
            wal_records.sort_unstable_by_key(SaleRecord::sort_key);
            sources.push(MergeSource::InMemory {
                data: wal_records,
                pos: 0,
            });
        }
        let mut heap = BinaryHeap::with_capacity(sources.len());
        for (idx, src) in sources.iter_mut().enumerate() {
            if let Some(rec) = src.next_record()? {
                heap.push(Reverse(HeapItem {
                    key: rec.sort_key(),
                    source_idx: idx,
                    record: rec,
                }));
            }
        }
        Ok(Self {
            sources,
            heap,
            last_emitted: None,
            reject_conflicts: false,
        })
    }

    pub(crate) fn reject_conflicts(mut self) -> Self {
        self.reject_conflicts = true;
        self
    }

    pub fn next_record(&mut self) -> Result<Option<SaleRecord>, StoreError> {
        while let Some(Reverse(top)) = self.heap.pop() {
            if let Some(next_rec) = self.sources[top.source_idx].next_record()? {
                self.heap.push(Reverse(HeapItem {
                    key: next_rec.sort_key(),
                    source_idx: top.source_idx,
                    record: next_rec,
                }));
            }
            if let Some(last) = self.last_emitted
                && last.sort_key() == top.key
            {
                if self.reject_conflicts && last != top.record {
                    return Err(StoreError::CorruptTable(format!(
                        "conflicting sale {:?}",
                        top.key
                    )));
                }
                continue;
            }
            self.last_emitted = Some(top.record);
            return Ok(Some(top.record));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sale(item: i32, hq: bool, world: u16, ts: u32, pg_id: i32, price: u32) -> SaleRecord {
        SaleRecord {
            item_key: PackedItemKey::new(item, hq),
            world_id: world,
            quantity: 1,
            sold_date: ts,
            price_per_item: price,
            buying_character_id: 7,
            pg_id,
        }
    }

    /// Forty small row groups make ten footer parts. Some items share a row
    /// group, and two continue from one part into the next.
    #[test]
    fn split_footers_return_every_sale_and_follow_a_replaced_file() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sales-2024.parquet");
        let rows: Vec<_> = (0..4000)
            .map(|i| {
                let item = if i < 1000 { i / 7 } else { 200 + i / 2500 };
                sale(item, false, 40, i as u32, i, 300)
            })
            .collect();
        write_presorted_sales_parquet(&path, &rows, 1, 100)?;
        let cache = ParquetMetaCache::default();
        assert_eq!(cache.load(&path, &File::open(&path)?)?.len(), 10);
        for item in [0, 14, 99, 142, 143, 200, 201, 202] {
            for (from, to) in [(0, 5000), (90, 101), (1100, 2600)] {
                let expected: Vec<_> = rows
                    .iter()
                    .filter(|r| r.item_key.item_id() == item && (from..to).contains(&r.sold_date))
                    .copied()
                    .collect();
                for cache in [None, Some(&cache)] {
                    let mut found = Vec::new();
                    query_sales_parquet_cached(
                        cache,
                        &path,
                        item,
                        None,
                        &[],
                        from,
                        to,
                        &mut found,
                    )?;
                    assert_eq!(found, expected, "item {item} from {from} to {to}");
                    let mut prices = Vec::new();
                    query_sales_prices_parquet_cached(
                        cache,
                        &path,
                        item,
                        None,
                        &[],
                        from,
                        to,
                        &mut prices,
                    )?;
                    assert_eq!(prices.len(), expected.len());
                }
            }
        }
        write_presorted_sales_parquet(&path, &rows[..50], 1, 100)?;
        cache.forget(&path);
        assert_eq!(cache.load(&path, &File::open(&path)?)?.len(), 1);
        Ok(())
    }

    #[test]
    fn window_merges_skip_cold_years_and_keep_late_sales_at_the_lower_bound() {
        let dir = tempfile::tempdir().unwrap();
        let cold = dir.path().join("sales-2023.parquet");
        let mixed = dir.path().join("sales-2024.parquet");
        let rows = [
            sale(1, false, 40, 10, 1, 300),
            sale(1, false, 40, 19, 2, 300),
            sale(2, true, 63, 20, -1, 700),
            sale(2, true, 63, 30, 3, 700),
            sale(3, false, 40, 31, 4, 600),
        ];
        write_presorted_sales_parquet(&cold, &rows[..2], 1, 2).unwrap();
        write_presorted_sales_parquet(&mixed, &rows, 1, 2).unwrap();
        assert!(SaleParquetCursor::open(&cold, 20, 30).unwrap().is_none());
        let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(&mixed).unwrap()).unwrap();
        assert_eq!(
            find_matching_sale_row_groups(reader.metadata(), None, 20, 30),
            [1]
        );
        let mut merge = KWaySaleMerge::open(&[cold, mixed], vec![rows[2]], 20, 30).unwrap();
        assert_eq!(merge.next_record().unwrap(), Some(rows[2]));
        assert_eq!(merge.next_record().unwrap(), None);
    }

    #[test]
    fn parquet_roundtrip_row_group_pruning_and_kway_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let p1 = dir.path().join("day1.parquet");
        let p2 = dir.path().join("day2.parquet");

        let mut d1 = vec![
            sale(100, false, 40, 1000, 1, 500),
            sale(100, false, 40, 1000, 1, 500), // duplicate inside file
            sale(500, true, 73, 1200, 2, 9000),
        ];
        let mut d2 = vec![
            sale(100, false, 40, 1000, 1, 500), // duplicate across files
            sale(100, false, 40, 2000, 3, 550),
            sale(200, false, 40, 2100, 4, 300),
        ];
        write_sales_parquet(&p1, &mut d1, 3).unwrap();
        write_sales_parquet(&p2, &mut d2, 3).unwrap();

        let mut found = Vec::new();
        query_sales_parquet(&p2, 100, Some(false), &[40], 0, 10_000, &mut found).unwrap();
        assert_eq!(found.len(), 2);

        let mut merge = KWaySaleMerge::open(&[p1, p2], vec![], 0, 10_000).unwrap();
        let mut merged = Vec::new();
        while let Some(r) = merge.next_record().unwrap() {
            merged.push(r);
        }
        assert_eq!(merged.len(), 4);
        assert_eq!(merged[0].pg_id, 1);
        assert_eq!(merged[1].pg_id, 3);
        assert_eq!(merged[2].pg_id, 4);
        assert_eq!(merged[3].pg_id, 2);
    }
}
