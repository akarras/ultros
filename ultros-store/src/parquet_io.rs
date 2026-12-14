//! Standard Apache Parquet (ZSTD-compressed) writer, row-group min/max pruned
//! reader, and streaming k-way sorted merge across multiple daily/yearly files.
//!
//! All Parquet files are sorted by `(item_id, hq, world_id, timestamp, ...)`
//! with `65,536`-row groups so single-item historical queries prune >99% of
//! row groups purely from Parquet footer statistics and never scan whole files.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::{self, File};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use arrow_array::{Int32Array, RecordBatch, UInt8Array, UInt16Array, UInt32Array};
use arrow_schema::{DataType, Field, Schema};
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder, RowSelection,
};
use parquet::arrow::{ArrowWriter, ProjectionMask};
use parquet::basic::{Compression, Encoding, ZstdLevel};
use parquet::file::metadata::PageIndexPolicy;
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

/// Keep only the newest metadata per file path. The daily file is replaced
/// every flush, so retaining all earlier lengths grows without bound.
#[derive(Default)]
pub struct ParquetMetaCache {
    entries: RwLock<HashMap<PathBuf, CachedMetadata>>,
}

struct CachedMetadata {
    len: u64,
    modified: std::time::SystemTime,
    reader: ArrowReaderMetadata,
}

impl ParquetMetaCache {
    pub fn load(&self, path: &Path, file: &File) -> Result<ArrowReaderMetadata, StoreError> {
        let metadata = file.metadata()?;
        let len = metadata.len();
        let modified = metadata.modified()?;
        if let Some(cached) = self
            .entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
            && (cached.len, cached.modified) == (len, modified)
        {
            return Ok(cached.reader.clone());
        }
        let opts = ArrowReaderOptions::new().with_page_index_policy(PageIndexPolicy::Optional);
        let reader = ArrowReaderMetadata::load(file, opts)?;
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                path.to_path_buf(),
                CachedMetadata {
                    len,
                    modified,
                    reader: reader.clone(),
                },
            );
        Ok(reader)
    }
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

/// Build a page-index-pruned [`RowSelection`] across `matching_rgs` selecting
/// only pages of column 0 (`item_id`) whose `[min, max]` covers `item_id`.
/// Returns `Ok(None)` if no page matched (skip the whole file!) or `Ok(Some(sel))`.
fn build_item_page_selection(
    meta: &parquet::file::metadata::ParquetMetaData,
    matching_rgs: &[usize],
    item_id: i32,
) -> Option<RowSelection> {
    let page_index = meta.page_index()?;
    let mut ranges: Vec<Range<usize>> = Vec::with_capacity(matching_rgs.len() * 2);
    let mut rg_row_offset: usize = 0;
    let mut any_indexed = false;

    for &rg_idx in matching_rgs {
        let rg_rows = meta.row_group(rg_idx).num_rows() as usize;
        if let (Some(ColumnIndexMetaData::INT32(col_idx)), Some(off_idx)) = (
            page_index.column_index(rg_idx, 0),
            page_index.offset_index(rg_idx, 0),
        ) {
            any_indexed = true;
            let locs = off_idx.page_locations();
            let num_pages = locs.len().min(col_idx.min_values().len());
            for page_i in 0..num_pages {
                if col_idx.is_null_page(page_i) {
                    continue;
                }
                let min_v = col_idx.min_values()[page_i];
                let max_v = col_idx.max_values()[page_i];
                if item_id < min_v || item_id > max_v {
                    continue;
                }
                let start = rg_row_offset + locs[page_i].first_row_index as usize;
                let end = rg_row_offset
                    + if page_i + 1 < num_pages {
                        locs[page_i + 1].first_row_index as usize
                    } else {
                        rg_rows
                    };
                if start < end {
                    if let Some(prev) = ranges.last_mut()
                        && prev.end == start
                    {
                        prev.end = end;
                    } else {
                        ranges.push(start..end);
                    }
                }
            }
        } else {
            ranges.push(rg_row_offset..rg_row_offset + rg_rows);
        }
        rg_row_offset += rg_rows;
    }

    if !any_indexed {
        return None;
    }
    Some(RowSelection::from_consecutive_ranges(
        ranges.into_iter(),
        rg_row_offset,
    ))
}

fn find_matching_sale_row_groups(
    meta: &parquet::file::metadata::ParquetMetaData,
    item_id: i32,
    from_ts: u32,
    to_ts: u32,
) -> Vec<usize> {
    let mut matching_rgs = Vec::new();
    for (rg_idx, rg) in meta.row_groups().iter().enumerate() {
        let item_matches = match rg.column(0).statistics() {
            Some(Statistics::Int32(s)) => {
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
    let file = File::open(path)?;
    let reader_meta = match cache {
        Some(c) => c.load(path, &file)?,
        None => ArrowReaderMetadata::load(
            &file,
            ArrowReaderOptions::new().with_page_index_policy(PageIndexPolicy::Optional),
        )?,
    };
    let meta = reader_meta.metadata();
    let matching_rgs = find_matching_sale_row_groups(meta, item_id, from_ts, to_ts);
    if matching_rgs.is_empty() {
        return Ok(());
    }
    let page_selection = build_item_page_selection(meta, &matching_rgs, item_id);
    if let Some(ref sel) = page_selection
        && sel.row_count() == 0
    {
        return Ok(());
    }
    let mut builder = ParquetRecordBatchReaderBuilder::new_with_metadata(file, reader_meta)
        .with_row_groups(matching_rgs);
    if let Some(sel) = page_selection {
        builder = builder.with_row_selection(sel);
    }
    let reader = builder.build()?;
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
    let file = File::open(path)?;
    let reader_meta = match cache {
        Some(c) => c.load(path, &file)?,
        None => ArrowReaderMetadata::load(
            &file,
            ArrowReaderOptions::new().with_page_index_policy(PageIndexPolicy::Optional),
        )?,
    };
    let meta = reader_meta.metadata();
    let matching_rgs = find_matching_sale_row_groups(meta, item_id, from_ts, to_ts);
    if matching_rgs.is_empty() {
        return Ok(());
    }
    let page_selection = build_item_page_selection(meta, &matching_rgs, item_id);
    if let Some(ref sel) = page_selection
        && sel.row_count() == 0
    {
        return Ok(());
    }
    let projection = ProjectionMask::roots(reader_meta.parquet_schema(), [0, 1, 2, 3, 5]);
    let mut builder = ParquetRecordBatchReaderBuilder::new_with_metadata(file, reader_meta)
        .with_row_groups(matching_rgs)
        .with_projection(projection);
    if let Some(sel) = page_selection {
        builder = builder.with_row_selection(sel);
    }
    let reader = builder.build()?;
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
    fn open(path: &Path, from_ts: u32, to_ts: u32) -> Result<Self, StoreError> {
        let file = File::open(path)?;
        let builder = ParquetRecordBatchReaderBuilder::try_new(file)?.with_batch_size(8192);
        if builder.schema().fields() != sale_parquet_schema().fields() {
            return Err(StoreError::Parquet(format!(
                "{}: expected canonical sales schema",
                path.display()
            )));
        }
        let reader = builder.build()?;
        let mut cursor = Self {
            reader,
            buf: Vec::with_capacity(8192),
            pos: 0,
            from_ts,
            to_ts,
        };
        cursor.refill()?;
        Ok(cursor)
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
    last_emitted_key: Option<(u32, u16, u32, i32)>,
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
            sources.push(MergeSource::Parquet(SaleParquetCursor::open(
                p, from_ts, to_ts,
            )?));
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
            last_emitted_key: None,
        })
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
            if self.last_emitted_key == Some(top.key) {
                continue;
            }
            self.last_emitted_key = Some(top.key);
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
