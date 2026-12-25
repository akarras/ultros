//! Every year of sales from one read of `sale_history`. Exporting year by year
//! reads the whole table twice for each, because no index leads with the sale
//! time. The rows arrive in table order and are sorted here, a year at a time.
//!
//! The same export loads closed years into an empty volume and certifies a
//! copy of the live one. It lists the sales still queued for delivery, so the
//! worker only has to be stopped until the snapshot exists.
use super::*;
use crate::{StoreConfig, UltrosStore, archive::lock_imports};
use std::collections::BTreeMap;

const MARKER: &str = "ultros-sales-history-v1";
/// Sales buffered across all years before the largest one is sorted to disk.
const BUFFER_ROWS: usize = 2 * RUN_ROWS;

/// A psql script for `from` to `through`, both included. It refuses a database
/// without capture: a sale stored between this snapshot and the start of
/// capture would be in neither.
pub fn history_sql(from: i32, through: i32) -> Result<String, StoreError> {
    years(from, through)?;
    let start = format!("TIMESTAMP '{from}-01-01'");
    let end = format!("TIMESTAMP '{}-01-01'", through + 1);
    Ok(format!(
        r"\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'UTC';
{REFUSE_TRIMMED}
SELECT store_id AS owner FROM native_sale_subscription \gset
\warn Snapshot taken. A stopped worker can start again now.
SELECT count(*) FILTER (WHERE sold_date >= {start}) AS source_rows, greatest(floor(extract(epoch FROM max(sold_date) FILTER (WHERE sold_date < {start})))::bigint + 1, 0) AS covers_from FROM sale_history WHERE sold_date < {end} \gset
\echo {MARKER} :owner {from} {through} :source_rows :covers_from
COPY (SELECT pg_id FROM native_sale_outbox WHERE quarantined_reason IS NULL ORDER BY pg_id) TO STDOUT;
COPY (
    SELECT sold_item_id AS item_id, hq::integer AS hq, world_id,
           floor(extract(epoch FROM sold_date))::bigint AS sold_date,
           id AS pg_id, price_per_item, quantity, buying_character_id
    FROM sale_history WHERE sold_date >= {start} AND sold_date < {end}
) TO STDOUT WITH (FORMAT csv, HEADER true, DELIMITER E'\t');
COMMIT;
\echo {MARKER} complete
"
    ))
}

fn years(from: i32, through: i32) -> Result<Vec<(i32, u32, u32)>, StoreError> {
    if from > through {
        return Err(StoreError::InvalidInput(
            "the first year is after the last".into(),
        ));
    }
    year_bounds(from)?;
    year_bounds(through)?;
    (from..=through)
        .map(|year| year_bounds(year).map(|(lo, hi)| (year, lo, hi)))
        .collect()
}

fn invalid(reason: &str) -> StoreError {
    StoreError::InvalidInput(format!("PostgreSQL history: {reason}"))
}

struct Header {
    owner: String,
    years: Vec<(i32, u32, u32)>,
    rows: u64,
    covers_from: u32,
}

impl Header {
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.strip_prefix(MARKER)?.strip_prefix(' ')?.split(' ');
        let owner = words.next().filter(|id| !id.is_empty())?.to_owned();
        let years = years(words.next()?.parse().ok()?, words.next()?.parse().ok()?).ok()?;
        let rows = words.next()?.parse().ok()?;
        let covers_from = words.next()?.parse().ok()?;
        (words.next().is_none() && covers_from <= years[0].1).then_some(Self {
            owner,
            years,
            rows,
            covers_from,
        })
    }
}

struct Lines<R> {
    input: R,
    line: String,
}

impl<R: BufRead> Lines<R> {
    fn next(&mut self) -> Result<&str, StoreError> {
        self.line.clear();
        let len = self.input.by_ref().take(160).read_line(&mut self.line)?;
        if len == 0 || len >= 160 {
            return Err(invalid("missing completion marker or oversized row"));
        }
        Ok(self.line.trim_end_matches(['\r', '\n']))
    }
}

#[derive(Default)]
struct Year {
    buffer: Vec<SaleRecord>,
    runs: Vec<PathBuf>,
    rows: u64,
    newest: u32,
}

/// A complete export, sorted by year. Years without a sale are left out, and
/// the certificate of the next year says so.
struct History {
    owner: String,
    years: Vec<(i32, u32, u32)>,
    sources: BTreeMap<i32, Source>,
    /// Sorted IDs of sales the worker had not confirmed yet.
    queued: Vec<i32>,
}

fn read_history(
    input: impl BufRead,
    dir: &Path,
    accept: impl FnOnce(&Header) -> Result<(), StoreError>,
    buffer_rows: usize,
    fan_in: usize,
) -> Result<History, StoreError> {
    let mut lines = Lines {
        input,
        line: String::new(),
    };
    let header = Header::parse(lines.next()?).ok_or_else(|| invalid("incorrect first line"))?;
    accept(&header)?;
    let mut queued = Vec::new();
    loop {
        let line = lines.next()?;
        if line == HEADER {
            break;
        }
        queued.push(
            line.parse::<i32>()
                .map_err(|_| invalid("invalid queued sale ID"))?,
        );
    }
    queued.sort_unstable();

    let mut found = BTreeMap::<i32, Year>::new();
    let (mut rows, mut buffered) = (0u64, 0);
    loop {
        let line = lines.next()?;
        if line.starts_with(MARKER) {
            if line != format!("{MARKER} complete") || rows != header.rows {
                return Err(invalid("incorrect count or completion marker"));
            }
            break;
        }
        let sale = parse_sale(line)
            .map_err(|e| StoreError::InvalidInput(format!("row {}: {e}", rows + 1)))?;
        rows += 1;
        let after = header
            .years
            .partition_point(|&(_, _, hi)| hi <= sale.sold_date);
        let &(id, ..) = header
            .years
            .get(after)
            .filter(|&&(_, lo, _)| lo <= sale.sold_date)
            .ok_or_else(|| invalid("sale outside the requested UTC years"))?;
        let year = found.entry(id).or_default();
        year.rows += 1;
        year.newest = year.newest.max(sale.sold_date);
        year.buffer.push(sale);
        buffered += 1;
        if buffered == buffer_rows
            && let Some((id, year)) = found.iter_mut().max_by_key(|(_, y)| y.buffer.len())
        {
            buffered -= year.buffer.len();
            spill_year(dir, *id, year)?;
        }
    }
    if !lines.input.fill_buf()?.is_empty() {
        return Err(invalid("trailing input"));
    }
    if rows == 0 {
        return Err(invalid("no sales"));
    }

    let mut covers_from = header.covers_from;
    let mut sources = BTreeMap::new();
    for (id, mut year) in found {
        spill_year(dir, id, &mut year)?;
        let source = merge_runs(&dir.join(id.to_string()), year.runs, year.rows, fan_in)?;
        sources.insert(
            id,
            Source {
                covers_from: Some(covers_from),
                ..source
            },
        );
        covers_from = year.newest + 1;
    }
    Ok(History {
        owner: header.owner,
        years: header.years,
        sources,
        queued,
    })
}

fn spill_year(dir: &Path, id: i32, year: &mut Year) -> Result<(), StoreError> {
    let dir = dir.join(id.to_string());
    fs::create_dir_all(&dir)?;
    // Give the memory back. Each year in turn can hold most of the buffer.
    let mut rows = std::mem::take(&mut year.buffer);
    spill(&dir, &mut year.runs, &mut rows)
}

/// Build one immutable archive per closed year. `done` reports each as it is
/// published.
pub fn import_history(
    dir: &Path,
    input: impl BufRead,
    zstd_level: i32,
    mut done: impl FnMut(&ArchiveYearEntry),
) -> Result<(), StoreError> {
    let lock = lock_imports(dir)?;
    let scratch = tempfile::tempdir_in(dir)?;
    let refuse_existing = |header: &Header| {
        for &(year, ..) in &header.years {
            closed_year(year)?;
            refuse_archived(dir, year)?;
        }
        Ok(())
    };
    let history = read_history(input, scratch.path(), refuse_existing, BUFFER_ROWS, FAN_IN)?;
    for (year, source) in history.sources {
        let staging = scratch.path().join(year.to_string());
        let entry = compact_year_archive(&staging, year, &source.runs, zstd_level)?;
        source.check_count(entry.row_count)?;
        let entry = publish_year(dir, &staging, entry)?;
        fs::remove_dir_all(staging)?;
        done(&entry);
    }
    drop(lock);
    Ok(())
}

#[derive(Debug)]
pub struct Certified {
    /// Sales found in the store with the same eight fields.
    pub matched: u64,
    /// Queued sales the store did not have yet. The queue still holds them.
    pub waiting: u64,
}

/// Compare a copy of the live volume with an export taken while the worker was
/// still stopped, and certify each year that agrees. One bad year does not
/// hide the result of the others.
pub fn certify_history(
    root: &Path,
    input: impl BufRead,
    mut done: impl FnMut(i32, Result<Certified, StoreError>),
) -> Result<(), StoreError> {
    let identity = fs::read_to_string(root.join("native-sale-store-id"))?;
    let store = UltrosStore::open(StoreConfig::new(root))?;
    let wal = store.recover_live_sales()?;
    let files = store.all_sales_parquet_files()?;
    let scratch = tempfile::tempdir_in(root)?;
    let same_store = |header: &Header| {
        if header.owner == identity.trim() {
            Ok(())
        } else {
            Err(invalid("the database delivers to another store"))
        }
    };
    let history = read_history(input, scratch.path(), same_store, BUFFER_ROWS, FAN_IN)?;
    debug_assert_eq!(history.owner, identity.trim());
    for (year, lo, hi) in history.years {
        let actual = || -> Result<_, StoreError> {
            Ok(KWaySaleMerge::open(&files, wal.clone(), lo, hi)?.reject_conflicts())
        };
        let Some(source) = history.sources.get(&year) else {
            match actual().and_then(|mut rows| rows.next_record()) {
                Ok(None) => {}
                Ok(Some(_)) => done(
                    year,
                    Err(invalid("the store has sales, PostgreSQL has none")),
                ),
                Err(err) => done(year, Err(err)),
            }
            continue;
        };
        let check = || -> Result<_, StoreError> {
            let mut pg = KWaySaleMerge::open(&source.runs, Vec::new(), lo, hi)?.reject_conflicts();
            let mut actual = actual()?;
            let matched = compare(
                year,
                source,
                &mut pg,
                std::iter::from_fn(|| actual.next_record().transpose()),
                None,
                &history.queued,
            )?;
            store.certify_year(year, matched, source.covers_from)?;
            Ok(Certified {
                matched,
                waiting: source.rows - matched,
            })
        };
        done(year, check());
        let _ = fs::remove_dir_all(scratch.path().join(year.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::verify_entry;

    // 2021, 2023 and 2024. There is no sale in 2022.
    const OLD: &str = "1\t0\t63\t1640995199\t7\t90\t1\t5";
    const A: &str = "1\t0\t63\t1703980800\t2147483647\t100\t3\t847329";
    const B: &str = "1\t0\t63\t1704067200\t-2147483648\t200\t2\t781346";
    const C: &str = "7\t1\t64\t1735689599\t5\t50\t1\t774981";

    fn export(owner: &str, span: &str, queued: &[i32], rows: &[&str]) -> String {
        let mut out = format!("{MARKER} {owner} {span} {} 0\n", rows.len());
        for id in queued {
            out += &format!("{id}\n");
        }
        out += &format!("{HEADER}\n");
        for row in rows {
            out += &format!("{row}\n");
        }
        out + &format!("{MARKER} complete\n")
    }

    fn sales(rows: &[&str]) -> Vec<SaleRecord> {
        rows.iter().map(|r| parse_sale(r).unwrap()).collect()
    }

    /// A year, and how many of its sales matched and how many are still queued.
    type Outcome = (i32, Result<(u64, u64), String>);

    fn certify(root: &Path, input: &str) -> Vec<Outcome> {
        let mut out = Vec::new();
        certify_history(root, input.as_bytes(), |year, result| {
            out.push((
                year,
                result
                    .map(|c| (c.matched, c.waiting))
                    .map_err(|e| e.to_string()),
            ));
        })
        .unwrap();
        out
    }

    #[test]
    fn the_export_reads_the_table_twice_and_only_with_capture_on() {
        let sql = history_sql(2013, 2026).unwrap();
        assert_eq!(sql.matches("FROM sale_history").count(), 2);
        assert!(sql.contains("sold_date < TIMESTAMP '2027-01-01'"));
        let owner = sql.find("FROM native_sale_subscription \\gset").unwrap();
        let ready = sql.find("\\warn Snapshot taken").unwrap();
        assert!(sql.find("REPEATABLE READ READ ONLY").unwrap() < owner);
        assert!(owner < ready && ready < sql.find("FROM sale_history").unwrap());
        assert!(history_sql(2026, 2013).is_err());
        assert!(history_sql(1960, 2013).is_err());
    }

    #[test]
    fn one_export_builds_every_closed_year() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let input = export("store", "2021 2024", &[5], &[C, A, OLD, B]);
        let mut entries = Vec::new();
        import_history(dir.path(), input.as_bytes(), 1, |e| entries.push(e.clone()))?;
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.year, e.row_count))
                .collect::<Vec<_>>(),
            [(2021, 1), (2023, 1), (2024, 2)]
        );
        assert_eq!(read_manifest(dir.path())?.entries, entries);
        let file = verify_entry(dir.path(), &entries[2])?;
        let rows = external_sales(&file)?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(rows, sales(&[B, C]));
        assert!(import_history(dir.path(), input.as_bytes(), 1, |_| ()).is_err());
        Ok(())
    }

    #[test]
    fn a_small_buffer_and_many_runs_give_the_same_years() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let input = export("store", "2021 2024", &[], &[C, A, OLD, B]);
        let history = read_history(input.as_bytes(), dir.path(), |_| Ok(()), 2, 2)?;
        let covers: Vec<_> = history
            .sources
            .iter()
            .map(|(year, s)| (*year, s.rows, s.covers_from.unwrap()))
            .collect();
        assert_eq!(
            covers,
            [
                (2021, 1, 0),
                (2023, 1, 1_640_995_200),
                (2024, 2, 1_703_980_801)
            ]
        );
        Ok(())
    }

    #[test]
    fn a_damaged_or_cut_off_export_publishes_nothing() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let good = export("store", "2023 2024", &[5], &[A, B, C]);
        let open = chrono::Utc::now().year();
        for bad in [
            String::new(),
            good.replace(" complete\n", ""),
            good.replace(&format!("{MARKER} complete\n"), ""),
            good.replace("2024 3 0", "2024 4 0"),
            good.replace("2023 2024", "2024 2024"),
            good.replace("2023 2024", "2024 2023"),
            good.replace("2023 2024", &format!("2023 {open}")),
            good.replace("\n5\n", "\nx\n"),
            good.replace("2024 3 0", "2024 3 1672531201"),
            format!("{good}more\n"),
            export("store", "2023 2024", &[], &[A, A]),
            export("store", "2023 2024", &[], &[]),
        ] {
            assert!(import_history(dir.path(), bad.as_bytes(), 1, |_| ()).is_err());
            assert!(read_manifest(dir.path())?.entries.is_empty(), "{bad}");
        }
        import_history(dir.path(), good.as_bytes(), 1, |_| ())
    }

    #[test]
    fn queued_sales_may_be_missing_but_never_different() -> Result<(), StoreError> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        {
            let store = UltrosStore::open(StoreConfig::new(root))?;
            fs::write(root.join("native-sale-store-id"), "store\n")?;
            store.append_sales(&sales(&[OLD, A]))?;
            store.flush_live_sales()?;
            store.append_sales(&sales(&[B]))?;
        }
        let rows = [OLD, A, B, C];
        // C is only queued. B is in the WAL and its confirmation was lost.
        let queued = [i32::MIN, 5];
        assert_eq!(
            certify(root, &export("store", "2021 2024", &queued, &rows)),
            [(2021, Ok((1, 0))), (2023, Ok((1, 0))), (2024, Ok((1, 1)))]
        );
        let store = UltrosStore::open(StoreConfig::new(root))?;
        assert_eq!(store.activate_sales(1_735_689_599)?, 0, "all of history");
        drop(store);

        fs::remove_file(root.join("parquet/sales/reconciled-2024.json"))?;
        let changed = B.replace("\t200\t", "\t201\t");
        for (queued, rows, reason) in [
            (&[][..], [OLD, A, B, C], "missing=1, extra=0, changed=0"),
            (
                &queued[..],
                [OLD, A, &changed, C],
                "missing=0, extra=0, changed=1",
            ),
            (&queued[..], [OLD, A, C, C], "extra=1"),
        ] {
            let mut results = certify(root, &export("store", "2021 2024", queued, &rows));
            let (year, last) = results.pop().unwrap();
            assert_eq!(year, 2024);
            let error = last.unwrap_err();
            assert!(
                error.contains(reason) || error.contains("duplicate"),
                "{error}"
            );
            assert!(results.iter().all(|(_, r)| r.is_ok()));
            assert!(!root.join("parquet/sales/reconciled-2024.json").exists());
        }
        // The store must not know a year that PostgreSQL has nothing in.
        let results = certify(root, &export("store", "2021 2024", &queued, &[OLD, B, C]));
        assert!(results.iter().any(|(y, r)| *y == 2023 && r.is_err()));

        let other = export("other", "2021 2024", &queued, &rows);
        assert!(certify_history(root, other.as_bytes(), |_, _| ()).is_err());
        Ok(())
    }
}
