//! Cold yearly Parquet archive manager (`sales-YYYY.parquet`) + public open-data
//! dump manifest (SHA-256, row counts, compressed bytes) + single-pass price
//! series and density queries.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use arrow_array::{
    Array, BooleanArray, Int16Array, Int32Array, Int64Array, TimestampMicrosecondArray,
    TimestampMillisecondArray, TimestampNanosecondArray, TimestampSecondArray, UInt8Array,
    UInt16Array, UInt32Array, UInt64Array,
};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::StoreError;
use crate::live_sales::sync_dir;
use crate::parquet_io::{
    DEFAULT_ROW_GROUP_ROWS, KWaySaleMerge, ParquetMetaCache, query_sales_parquet_cached,
    write_sales_parquet_stream,
};
use crate::records::{DailyBarRecord, PackedItemKey, SaleRecord};

pub mod postgres;

/// Public metadata for one immutable yearly Parquet archive file
/// (`sales-YYYY.parquet`), suitable for serving a downloadable archive catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveYearEntry {
    pub year: i32,
    pub filename: String,
    pub row_count: u64,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveManifest {
    pub format: String,
    pub compression: String,
    pub sort_order: String,
    pub entries: Vec<ArchiveYearEntry>,
}

/// Compact `daily_files` into a single immutable yearly ZSTD Parquet file
/// (`sales-{year}.parquet`) via streaming k-way merge and
/// return its verified SHA-256 manifest entry.
pub fn compact_year_archive(
    archive_dir: &Path,
    year: i32,
    daily_files: &[PathBuf],
    zstd_level: i32,
) -> Result<ArchiveYearEntry, StoreError> {
    fs::create_dir_all(archive_dir)?;
    let filename = format!("sales-{year}.parquet");
    let out_path = archive_dir.join(&filename);
    let mut merge = KWaySaleMerge::open(daily_files, Vec::new(), 0, u32::MAX)?;
    let iter = std::iter::from_fn(|| merge.next_record().transpose());
    let row_count = write_year(&out_path, year, iter, zstd_level)?;
    let bytes = fs::metadata(&out_path)?.len();
    let sha256 = sha256_file(&out_path)?;
    Ok(ArchiveYearEntry {
        year,
        filename,
        row_count,
        bytes,
        sha256,
    })
}

pub fn sha256_file(path: &Path) -> Result<String, StoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(crate::hex_digest(&hasher.finalize()))
}

/// Check the manifest against the local bytes before trusting the archive as
/// one side of a reconciliation. This alone says nothing about source coverage.
pub fn verify_entry(dir: &Path, entry: &ArchiveYearEntry) -> Result<PathBuf, StoreError> {
    let filename = &entry.filename;
    let corrupt = |reason: &str| StoreError::CorruptTable(format!("{filename}: {reason}"));
    if *filename != format!("sales-{}.parquet", entry.year)
        || !is_valid_archive_filename(filename)
        || entry.row_count == 0
    {
        return Err(corrupt("invalid archive entry"));
    }
    let path = dir.join(filename);
    if fs::metadata(&path)?.len() != entry.bytes {
        return Err(corrupt("size mismatch"));
    }
    if sha256_file(&path)? != entry.sha256 {
        return Err(corrupt("sha256 mismatch"));
    }
    let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(&path)?)?;
    let rows = reader
        .metadata()
        .row_groups()
        .iter()
        .try_fold(0u64, |n, group| {
            n.checked_add(u64::try_from(group.num_rows()).ok()?)
        });
    if rows != Some(entry.row_count) {
        return Err(corrupt("row count mismatch"));
    }
    Ok(path)
}

/// Strictly validate a cold archive filename (`sales-YYYY.parquet`) to prevent
/// path traversal in public download handlers.
pub fn is_valid_archive_filename(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("sales-") else {
        return false;
    };
    let Some(year_str) = rest.strip_suffix(".parquet") else {
        return false;
    };
    year_str.len() == 4 && year_str.bytes().all(|b| b.is_ascii_digit())
}

/// Read `manifest.json` from `archive_dir` (returns an empty manifest if none
/// exists yet).
pub fn read_manifest(archive_dir: &Path) -> Result<ArchiveManifest, StoreError> {
    let path = archive_dir.join("manifest.json");
    if !path.exists() {
        return Ok(ArchiveManifest {
            format: "apache-parquet".to_string(),
            compression: "zstd-delta-binary-packed".to_string(),
            sort_order: "(item_id, hq, world_id, sold_date, pg_id)".to_string(),
            entries: Vec::new(),
        });
    }
    let bytes = fs::read(&path)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| StoreError::CorruptTable(format!("{}: {e}", path.display())))
}

/// Atomically write `manifest.json` inside `archive_dir`.
pub fn write_manifest(
    archive_dir: &Path,
    manifest: &ArchiveManifest,
) -> Result<PathBuf, StoreError> {
    fs::create_dir_all(archive_dir)?;
    let path = archive_dir.join("manifest.json");
    let tmp = archive_dir.join("manifest.json.tmp");
    let body = serde_json::to_vec_pretty(manifest)
        .map_err(|e| StoreError::InvalidInput(format!("manifest serialize error: {e}")))?;
    let mut file = File::create(&tmp)?;
    file.write_all(&body)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, &path)?;
    sync_dir(archive_dir)?;
    Ok(path)
}

/// Upsert one [`ArchiveYearEntry`] into `manifest.json`, keeping entries sorted
/// by `year`.
pub fn upsert_manifest_entry(
    archive_dir: &Path,
    entry: ArchiveYearEntry,
) -> Result<ArchiveManifest, StoreError> {
    let mut manifest = read_manifest(archive_dir)?;
    manifest.format = "apache-parquet".to_string();
    manifest.compression = "zstd-delta-binary-packed".to_string();
    manifest.sort_order = "(item_id, hq, world_id, sold_date, pg_id)".to_string();
    if let Some(existing) = manifest.entries.iter_mut().find(|e| e.year == entry.year) {
        *existing = entry;
    } else {
        manifest.entries.push(entry);
    }
    manifest.entries.sort_by_key(|e| e.year);
    write_manifest(archive_dir, &manifest)?;
    Ok(manifest)
}

fn col_as_i64(col: &dyn Array, row: usize) -> Result<i64, StoreError> {
    if col.is_null(row) {
        return Err(StoreError::InvalidInput("null value in sale".into()));
    }
    if let Some(a) = col.as_any().downcast_ref::<Int32Array>() {
        return Ok(i64::from(a.value(row)));
    }
    if let Some(a) = col.as_any().downcast_ref::<UInt32Array>() {
        return Ok(i64::from(a.value(row)));
    }
    if let Some(a) = col.as_any().downcast_ref::<Int64Array>() {
        return Ok(a.value(row));
    }
    if let Some(a) = col.as_any().downcast_ref::<UInt64Array>() {
        return i64::try_from(a.value(row)).map_err(|_| invalid_sale("uint64"));
    }
    if let Some(a) = col.as_any().downcast_ref::<UInt16Array>() {
        return Ok(i64::from(a.value(row)));
    }
    if let Some(a) = col.as_any().downcast_ref::<Int16Array>() {
        return Ok(i64::from(a.value(row)));
    }
    if let Some(a) = col.as_any().downcast_ref::<UInt8Array>() {
        return Ok(i64::from(a.value(row)));
    }
    if let Some(a) = col.as_any().downcast_ref::<BooleanArray>() {
        return Ok(i64::from(a.value(row)));
    }
    if let Some(a) = col.as_any().downcast_ref::<TimestampSecondArray>() {
        return Ok(a.value(row));
    }
    if let Some(a) = col.as_any().downcast_ref::<TimestampMillisecondArray>() {
        return Ok(a.value(row) / 1_000);
    }
    if let Some(a) = col.as_any().downcast_ref::<TimestampMicrosecondArray>() {
        return Ok(a.value(row) / 1_000_000);
    }
    if let Some(a) = col.as_any().downcast_ref::<TimestampNanosecondArray>() {
        return Ok(a.value(row) / 1_000_000_000);
    }
    Err(StoreError::Parquet(format!(
        "unsupported Parquet column type {:?} during raw import",
        col.data_type()
    )))
}

fn invalid_sale(field: &str) -> StoreError {
    StoreError::InvalidInput(format!("out-of-range sale field: {field}"))
}

pub(crate) fn year_bounds(year: i32) -> Result<(u32, u32), StoreError> {
    let start = |y| {
        chrono::NaiveDate::from_ymd_opt(y, 1, 1)
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .and_then(|dt| u32::try_from(dt.and_utc().timestamp()).ok())
            .ok_or_else(|| StoreError::InvalidInput(format!("unsupported archive year {year}")))
    };
    Ok((start(year)?, start(year.saturating_add(1))?))
}

fn write_year(
    path: &Path,
    year: i32,
    rows: impl Iterator<Item = Result<SaleRecord, StoreError>>,
    level: i32,
) -> Result<u64, StoreError> {
    let (lo, hi) = year_bounds(year)?;
    let mut rows = rows.peekable();
    if rows.peek().is_none() {
        return Err(StoreError::InvalidInput("empty archive input".into()));
    }
    let checked = rows.map(|row| {
        let sale = row?;
        if !(lo..hi).contains(&sale.sold_date) {
            return Err(StoreError::InvalidInput(format!(
                "sale outside UTC year {year}"
            )));
        }
        Ok(sale)
    });
    write_sales_parquet_stream(path, checked, level, DEFAULT_ROW_GROUP_ROWS)
}

/// Decode the sorted ClickHouse export one Arrow batch at a time. Reject
/// invalid widths instead of silently changing values in the cold copy.
fn external_sales(
    path: &Path,
) -> Result<impl Iterator<Item = Result<SaleRecord, StoreError>>, StoreError> {
    let file = File::open(path)?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
    let schema = builder.schema().clone();
    let col_idx = |names: &[&str]| -> Result<usize, StoreError> {
        for name in names {
            if let Ok(idx) = schema.index_of(name) {
                return Ok(idx);
            }
        }
        Err(StoreError::Parquet(format!(
            "{}: missing required column (tried {:?})",
            path.display(),
            names
        )))
    };
    let idx_item = col_idx(&["item_id", "sold_item_id"])?;
    let idx_hq = col_idx(&["hq"])?;
    let idx_world = col_idx(&["world_id"])?;
    let idx_date = col_idx(&["sold_date", "sold_date_unix"])?;
    let idx_pg = col_idx(&["pg_id", "id"])?;
    let idx_price = col_idx(&["price_per_item"])?;
    let idx_qty = col_idx(&["quantity"])?;
    let idx_buyer = col_idx(&["buying_character_id"])?;

    let reader = builder.with_batch_size(8192).build()?;
    let batches = reader.map(move |batch_res| -> Result<Vec<SaleRecord>, StoreError> {
        let batch = batch_res?;
        let mut out = Vec::with_capacity(batch.num_rows());
        let c_item = batch.column(idx_item).as_ref();
        let c_hq = batch.column(idx_hq).as_ref();
        let c_world = batch.column(idx_world).as_ref();
        let c_date = batch.column(idx_date).as_ref();
        let c_pg = batch.column(idx_pg).as_ref();
        let c_price = batch.column(idx_price).as_ref();
        let c_qty = batch.column(idx_qty).as_ref();
        let c_buyer = batch.column(idx_buyer).as_ref();
        for row in 0..batch.num_rows() {
            let item_id =
                i32::try_from(col_as_i64(c_item, row)?).map_err(|_| invalid_sale("item_id"))?;
            if item_id < 0 {
                return Err(invalid_sale("item_id"));
            }
            let hq = match col_as_i64(c_hq, row)? {
                0 => false,
                1 => true,
                _ => return Err(invalid_sale("hq")),
            };
            let world_id =
                u16::try_from(col_as_i64(c_world, row)?).map_err(|_| invalid_sale("world_id"))?;
            let sold_date =
                u32::try_from(col_as_i64(c_date, row)?).map_err(|_| invalid_sale("sold_date"))?;
            let pg_id = i32::try_from(col_as_i64(c_pg, row)?).map_err(|_| invalid_sale("pg_id"))?;
            let price_per_item = u32::try_from(col_as_i64(c_price, row)?)
                .map_err(|_| invalid_sale("price_per_item"))?;
            let quantity =
                u16::try_from(col_as_i64(c_qty, row)?).map_err(|_| invalid_sale("quantity"))?;
            let buying_character_id = i32::try_from(col_as_i64(c_buyer, row)?)
                .map_err(|_| invalid_sale("buying_character_id"))?;
            out.push(SaleRecord {
                item_key: PackedItemKey::new(item_id, hq),
                world_id,
                quantity,
                sold_date,
                price_per_item,
                buying_character_id,
                pg_id,
            });
        }
        Ok(out)
    });
    Ok(batches.flat_map(|batch| {
        let (rows, error) = match batch {
            Ok(rows) => (rows, None),
            Err(err) => (Vec::new(), Some(err)),
        };
        rows.into_iter().map(Ok).chain(error.map(Err))
    }))
}

/// Import one or more sorted ClickHouse dumps. A failed read never replaces a
/// published year. Use a fresh directory for a corrected edition.
pub fn import_external_parquet_to_year_archive(
    archive_dir: &Path,
    year: i32,
    input_files: &[PathBuf],
    zstd_level: i32,
) -> Result<ArchiveYearEntry, StoreError> {
    if input_files.is_empty() {
        return Err(StoreError::InvalidInput(
            "no input Parquet files supplied".into(),
        ));
    }
    let _lock = begin_import(archive_dir, year)?;
    let staging = tempfile::tempdir_in(archive_dir)?;
    let filename = format!("sales-{year}.parquet");
    let staged_year = staging.path().join(&filename);
    let entry = if input_files.len() == 1 {
        let row_count = write_year(
            &staged_year,
            year,
            external_sales(&input_files[0])?,
            zstd_level,
        )?;
        ArchiveYearEntry {
            year,
            filename,
            row_count,
            bytes: fs::metadata(&staged_year)?.len(),
            sha256: sha256_file(&staged_year)?,
        }
    } else {
        let mut staged = Vec::with_capacity(input_files.len());
        for (i, inp) in input_files.iter().enumerate() {
            let seg = staging.path().join(format!("seg-{i:04}.parquet"));
            write_year(&seg, year, external_sales(inp)?, 1)?;
            staged.push(seg);
        }
        compact_year_archive(staging.path(), year, &staged, zstd_level)?
    };
    publish_year(archive_dir, staging.path(), entry)
}

// Every importer publishes into one manifest. Exclude overlapping imports,
// including different years, to avoid losing a concurrent manifest update.
pub(crate) fn lock_imports(dir: &Path) -> Result<File, StoreError> {
    fs::create_dir_all(dir)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(".import.lock"))?;
    lock.try_lock().map_err(|err| StoreError::Io(err.into()))?;
    Ok(lock)
}

fn begin_import(dir: &Path, year: i32) -> Result<File, StoreError> {
    year_bounds(year)?;
    let lock = lock_imports(dir)?;
    refuse_archived(dir, year)?;
    Ok(lock)
}

fn refuse_archived(dir: &Path, year: i32) -> Result<(), StoreError> {
    if dir.join(format!("sales-{year}.parquet")).try_exists()?
        || read_manifest(dir)?.entries.iter().any(|e| e.year == year)
    {
        return Err(StoreError::InvalidInput(format!(
            "archive for {year} already exists"
        )));
    }
    Ok(())
}

pub(crate) fn publish_year(
    dir: &Path,
    staging: &Path,
    entry: ArchiveYearEntry,
) -> Result<ArchiveYearEntry, StoreError> {
    // Same-filesystem link is atomic and refuses to overwrite an existing archive.
    let destination = dir.join(&entry.filename);
    fs::hard_link(staging.join(&entry.filename), &destination)?;
    sync_dir(dir)?;
    if let Err(err) = upsert_manifest_entry(dir, entry.clone()) {
        // Only remove the link we just created, so a retry can publish the year.
        fs::remove_file(&destination)?;
        return Err(err);
    }
    Ok(entry)
}

/// One aggregated OHLCV + quartile price-series bucket matching
/// `ultros-clickhouse::queries::PriceSeriesRow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceSeriesBucket {
    pub series_id: i32,
    pub bucket_unix: i64,
    pub open: u32,
    pub high: u32,
    pub low: u32,
    pub close: u32,
    pub gil: u64,
    pub units: u64,
    pub sales: u64,
    pub p25: u32,
    pub p50: u32,
    pub p75: u32,
}

/// Aggregate multi-year [`DailyBarRecord`]s into fixed `bucket_seconds`
/// intervals (for daily, weekly, or monthly charts — replacing ClickHouse's
/// 21.5B-row/day raw `sales FINAL` scan!).
pub fn aggregate_daily_bars_to_series(
    bars: &[DailyBarRecord],
    world_to_group: &[(u16, i32)],
    hq: Option<bool>,
    from_ts: u32,
    to_ts: u32,
    bucket_seconds: u32,
) -> Vec<PriceSeriesBucket> {
    if bars.is_empty() || world_to_group.is_empty() || bucket_seconds == 0 {
        return Vec::new();
    }
    let from_day = (from_ts / 86_400) as u16;
    let to_day_excl = to_ts.div_ceil(86_400) as u16;

    #[derive(Default)]
    struct Acc {
        open: u32,
        first_ts: u32,
        close: u32,
        last_ts: u32,
        high: u32,
        low: u32,
        gil: u64,
        units: u64,
        sales: u64,
        p25s: Vec<u32>,
        p50s: Vec<u32>,
        p75s: Vec<u32>,
    }

    let mut groups: BTreeMap<(i32, i64), Acc> = BTreeMap::new();
    for b in bars {
        if b.day < from_day || b.day >= to_day_excl {
            continue;
        }
        if let Some(wanted) = hq
            && b.item_key.hq() != wanted
        {
            continue;
        }
        let Some(&(_, series_id)) = world_to_group.iter().find(|&&(w, _)| w == b.world_id) else {
            continue;
        };
        let day_unix = u64::from(b.day) * 86_400;
        let bucket = ((day_unix / u64::from(bucket_seconds)) * u64::from(bucket_seconds)) as i64;
        let acc = groups.entry((series_id, bucket)).or_insert_with(|| Acc {
            first_ts: u32::MAX,
            low: u32::MAX,
            ..Default::default()
        });
        if b.first_ts < acc.first_ts {
            acc.first_ts = b.first_ts;
            acc.open = b.open;
        }
        if b.last_ts >= acc.last_ts {
            acc.last_ts = b.last_ts;
            acc.close = b.close;
        }
        acc.high = acc.high.max(b.high);
        acc.low = acc.low.min(b.low);
        acc.gil += b.gil;
        acc.units += u64::from(b.units);
        acc.sales += u64::from(b.sales);
        acc.p25s.push(b.p25);
        acc.p50s.push(b.p50);
        acc.p75s.push(b.p75);
    }

    groups
        .into_iter()
        .map(|((series_id, bucket_unix), mut acc)| {
            acc.p25s.sort_unstable();
            acc.p50s.sort_unstable();
            acc.p75s.sort_unstable();
            let p25 = acc.p25s[acc.p25s.len() / 2];
            let p50 = acc.p50s[acc.p50s.len() / 2];
            let p75 = acc.p75s[acc.p75s.len() / 2];
            PriceSeriesBucket {
                series_id,
                bucket_unix,
                open: acc.open,
                high: acc.high,
                low: acc.low,
                close: acc.close,
                gil: acc.gil,
                units: acc.units,
                sales: acc.sales,
                p25,
                p50,
                p75,
            }
        })
        .collect()
}

/// Aggregate raw [`SaleRecord`]s (from pruned Parquet + WAL) into exact
/// sub-day [`PriceSeriesBucket`]s.
pub fn aggregate_raw_sales_to_series(
    sales: &[SaleRecord],
    world_to_group: &[(u16, i32)],
    bucket_seconds: u32,
) -> Vec<PriceSeriesBucket> {
    if sales.is_empty() || world_to_group.is_empty() || bucket_seconds == 0 {
        return Vec::new();
    }
    #[derive(Default)]
    struct Acc {
        open: u32,
        first_ts: u32,
        close: u32,
        last_ts: u32,
        high: u32,
        low: u32,
        gil: u64,
        units: u64,
        sales: u64,
        prices: Vec<u32>,
    }
    let mut groups: BTreeMap<(i32, i64), Acc> = BTreeMap::new();
    for s in sales {
        let Some(&(_, series_id)) = world_to_group.iter().find(|&&(w, _)| w == s.world_id) else {
            continue;
        };
        let bucket = i64::from((s.sold_date / bucket_seconds) * bucket_seconds);
        let acc = groups.entry((series_id, bucket)).or_insert_with(|| Acc {
            first_ts: u32::MAX,
            low: u32::MAX,
            ..Default::default()
        });
        if s.sold_date < acc.first_ts {
            acc.first_ts = s.sold_date;
            acc.open = s.price_per_item;
        }
        if s.sold_date >= acc.last_ts {
            acc.last_ts = s.sold_date;
            acc.close = s.price_per_item;
        }
        acc.high = acc.high.max(s.price_per_item);
        acc.low = acc.low.min(s.price_per_item);
        acc.gil += s.total_gil();
        acc.units += u64::from(s.quantity);
        acc.sales += 1;
        acc.prices.push(s.price_per_item);
    }
    groups
        .into_iter()
        .map(|((series_id, bucket_unix), mut acc)| {
            acc.prices.sort_unstable();
            let n = acc.prices.len();
            let q = |p: f64| acc.prices[((n as f64) * p).floor() as usize % n.max(1)];
            PriceSeriesBucket {
                series_id,
                bucket_unix,
                open: acc.open,
                high: acc.high,
                low: acc.low,
                close: acc.close,
                gil: acc.gil,
                units: acc.units,
                sales: acc.sales,
                p25: q(0.25),
                p50: q(0.50),
                p75: q(0.75),
            }
        })
        .collect()
}

/// One populated `(bucket_unix, price_bin)` cell for the price-density heatmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceDensityCell {
    pub bucket_unix: i64,
    pub price_bin: u16,
    pub count: u64,
}

/// Single-pass price density computation (eliminates ClickHouse's 2-scan
/// `price_min_max` + `price_density`!).
pub fn compute_price_density_single_pass(
    sales: &[SaleRecord],
    bucket_seconds: u32,
    bins: u16,
) -> Option<(u32, u32, Vec<PriceDensityCell>)> {
    let pairs: Vec<(u32, u32)> = sales
        .iter()
        .map(|s| (s.sold_date, s.price_per_item))
        .collect();
    compute_price_density_from_pairs(&pairs, bucket_seconds, bins)
}

/// Keep the internal bin boundaries identical to the wire description.
pub fn density_bin_width(lo: u32, hi: u32, bins: u16) -> f64 {
    ((f64::from(hi.saturating_sub(lo)) + 1.0) / f64::from(bins.max(1))).max(1.0)
}

/// Single-pass price density computation directly from `(sold_date, price_per_item)`
/// pairs (fed by column-projected Parquet reads).
pub fn compute_price_density_from_pairs(
    pairs: &[(u32, u32)],
    bucket_seconds: u32,
    bins: u16,
) -> Option<(u32, u32, Vec<PriceDensityCell>)> {
    if pairs.is_empty() || bins == 0 || bucket_seconds == 0 {
        return None;
    }
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    for &(_, price) in pairs {
        lo = lo.min(price);
        hi = hi.max(price);
    }
    let bin_width = density_bin_width(lo, hi, bins);
    let max_bin = bins - 1;
    let mut grid: BTreeMap<(i64, u16), u64> = BTreeMap::new();
    for &(ts, price) in pairs {
        let bucket = i64::from((ts / bucket_seconds) * bucket_seconds);
        let bin = (((f64::from(price) - f64::from(lo)) / bin_width)
            .floor()
            .clamp(0.0, f64::from(max_bin))) as u16;
        *grid.entry((bucket, bin)).or_default() += 1;
    }
    let cells = grid
        .into_iter()
        .map(|((bucket_unix, price_bin), count)| PriceDensityCell {
            bucket_unix,
            price_bin,
            count,
        })
        .collect();
    Some((lo, hi, cells))
}

/// Query raw sales across any slice of sorted Parquet files (pruning row groups
/// and 1,024-row pages by `item_id` + time) + live WAL tail, deduplicated and
/// ordered by `sold_date`.
#[allow(clippy::too_many_arguments)]
pub fn query_raw_sales_files(
    parquet_files: &[PathBuf],
    wal_tail: &[SaleRecord],
    item_id: i32,
    hq: Option<bool>,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
    limit: usize,
) -> Result<Vec<SaleRecord>, StoreError> {
    query_raw_sales_files_cached(
        None,
        parquet_files,
        wal_tail,
        item_id,
        hq,
        world_ids,
        from_ts,
        to_ts,
        limit,
    )
}

/// Cached variant of [`query_raw_sales_files`] using [`ParquetMetaCache`].
#[allow(clippy::too_many_arguments)]
pub fn query_raw_sales_files_cached(
    cache: Option<&ParquetMetaCache>,
    parquet_files: &[PathBuf],
    wal_tail: &[SaleRecord],
    item_id: i32,
    hq: Option<bool>,
    world_ids: &[u16],
    from_ts: u32,
    to_ts: u32,
    limit: usize,
) -> Result<Vec<SaleRecord>, StoreError> {
    let mut out = Vec::new();
    for p in parquet_files {
        query_sales_parquet_cached(cache, p, item_id, hq, world_ids, from_ts, to_ts, &mut out)?;
    }
    for &r in wal_tail {
        if r.item_key.item_id() != item_id {
            continue;
        }
        if let Some(wanted) = hq
            && r.item_key.hq() != wanted
        {
            continue;
        }
        if !world_ids.is_empty() && !world_ids.contains(&r.world_id) {
            continue;
        }
        if r.sold_date < from_ts || r.sold_date >= to_ts {
            continue;
        }
        out.push(r);
    }
    out.sort_unstable_by_key(SaleRecord::sort_key);
    out.dedup_by_key(|r| r.sort_key());
    out.sort_unstable_by_key(|r| (r.sold_date, r.pg_id));
    if limit > 0 && out.len() > limit {
        out.truncate(limit);
    }
    Ok(out)
}
