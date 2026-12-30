//! Immutable, independently compressed blocks. A small index at the end of
//! the same file means a rename publishes metadata and observations together.
//! Rows are sorted by item, then world, so one item's history across a region
//! is usually one block per file. Inside a block, fixed-width row heads come
//! first, followed by the listing IDs.
use super::{
    record::{HEAD, Peek, peek},
    *,
};
use crate::{live_sales::sync_dir, records::PackedItemKey};
use serde::{Deserialize, Serialize};
use std::io::{BufWriter, Write};

const MAGIC: &[u8; 8] = b"ULTMKT02";
const FOOTER: u64 = 20;
pub(super) const MAX_BLOCK: usize = 4096;
const MAX_INDEX: u64 = 256 << 20;

/// Unfinished output. Opening the store removes any left by a killed process.
pub(super) const SCRATCH: &str = ".segment-";

fn corrupt() -> StoreError {
    StoreError::CorruptTable("invalid market segment or checksum".into())
}

/// Read without moving a shared cursor. Queries and a merge can use the same
/// open handle at once.
fn read_at(file: &fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(file, buf, offset);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(
                file,
                &mut buf[done..],
                offset + done as u64,
            )? {
                0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub(super) enum Origin {
    History {
        start: u32,
        end: u32,
        manifest: String,
    },
    Delta {
        digest: String,
    },
    /// Sealed deliveries rewritten as one larger file. If a crash leaves an
    /// input on disk, this list is the proof that its rows are counted here.
    Merged {
        level: u8,
        inputs: Vec<String>,
    },
    /// Last floor of each item and world before a moment, taken from the
    /// named files. Kept in a directory of its own.
    Floors {
        before: u32,
        covers: Vec<String>,
    },
}

/// How a floor cache names imported history, which always has the same path.
pub(super) const HISTORY: &str = "history-";

/// Item and world of a row, in sort order.
type Place = (u32, u16);

fn item(place: Place) -> i32 {
    PackedItemKey(place.0).item_id()
}

#[derive(Debug, Serialize, Deserialize)]
struct Block {
    stream: u8,
    lo: Place,
    hi: Place,
    first: u32,
    last: u32,
    count: u32,
    offset: u64,
    len: u32,
    crc: u32,
    #[serde(skip)]
    upper: Place,
}

#[derive(Serialize, Deserialize)]
struct Index {
    origin: Origin,
    blocks: Vec<Block>,
    /// Blocks mix worlds, so what each world contributed is recorded here.
    coverage: Vec<(u8, u16, Span)>,
}

/// A query with its worlds as a lookup table. It is checked for every row.
pub(super) struct Selection<'a> {
    filter: &'a EventFilter<'a>,
    worlds: Vec<bool>,
}

impl<'a> Selection<'a> {
    pub fn new(filter: &'a EventFilter<'a>) -> Self {
        let size = filter
            .worlds
            .iter()
            .max()
            .map_or(0, |&w| usize::from(w) + 1);
        let mut worlds = vec![false; size];
        for &world in filter.worlds {
            worlds[usize::from(world)] = true;
        }
        Self { filter, worlds }
    }

    fn world(&self, world: u16) -> bool {
        self.worlds.get(usize::from(world)) == Some(&true)
    }

    fn row(&self, row: &Peek) -> bool {
        self.filter.items.contains(&row.key.item_id())
            && self.filter.time.contains(&i64::from(row.at))
            && self.world(row.world)
    }

    fn block(&self, b: &Block) -> bool {
        item(b.hi) >= *self.filter.items.start()
            && i64::from(b.first) < self.filter.time.end
            && i64::from(b.last) >= self.filter.time.start
            // A busy item fills whole blocks, each with a narrow world range.
            && (b.lo.0 != b.hi.0 || (b.lo.1..=b.hi.1).any(|w| self.world(w)))
    }
}

pub(super) struct Builder {
    file: BufWriter<tempfile::NamedTempFile>,
    index: Index,
    coverage: BTreeMap<(u8, u16), Span>,
    raw: Vec<u8>,
    offset: u64,
    compressor: zstd::bulk::Compressor<'static>,
}

impl Builder {
    pub fn new(dir: &Path, origin: Origin) -> Result<Self, StoreError> {
        Ok(Self {
            file: BufWriter::with_capacity(
                1 << 20,
                tempfile::Builder::new().prefix(SCRATCH).tempfile_in(dir)?,
            ),
            index: Index {
                origin,
                blocks: Vec::new(),
                coverage: Vec::new(),
            },
            coverage: BTreeMap::new(),
            raw: Vec::new(),
            offset: 0,
            compressor: zstd::bulk::Compressor::new(3)?,
        })
    }

    pub fn add(&mut self, mut rows: &[EventRecord]) -> Result<(), StoreError> {
        if !rows.is_sorted() {
            return Err(invalid("unsorted market segment"));
        }
        while let Some(begin) = rows.first() {
            let n = rows[..rows.len().min(MAX_BLOCK)].partition_point(|r| r.stream == begin.stream);
            let part = &rows[..n];
            self.raw.clear();
            self.raw.resize(n * HEAD, 0);
            let (mut first, mut last) = (u32::MAX, 0);
            for (r, head) in part.iter().zip(self.raw.as_chunks_mut().0) {
                first = first.min(r.at);
                last = last.max(r.at);
                r.encode_head(head);
                self.coverage
                    .entry((r.stream, r.world))
                    .or_default()
                    .add(r.at, r.at, 1);
            }
            for r in part {
                self.raw.extend_from_slice(r.identity());
            }
            let compressed = self.compressor.compress(&self.raw)?;
            self.file.write_all(&compressed)?;
            self.index.blocks.push(Block {
                stream: begin.stream,
                lo: (begin.key.0, begin.world),
                hi: (part[n - 1].key.0, part[n - 1].world),
                first,
                last,
                count: n as u32,
                offset: self.offset,
                len: compressed.len() as u32,
                crc: crc32fast::hash(&self.raw),
                upper: (0, 0),
            });
            self.offset += compressed.len() as u64;
            rows = &rows[n..];
        }
        Ok(())
    }

    pub fn publish(mut self, path: &Path) -> Result<Segment, StoreError> {
        if self.index.blocks.is_empty() {
            return Err(invalid("empty market segment"));
        }
        self.index.coverage = self
            .coverage
            .into_iter()
            .map(|((stream, world), span)| (stream, world, span))
            .collect();
        let metadata = serde_json::to_vec(&self.index).map_err(|_| corrupt())?;
        if metadata.len() as u64 > MAX_INDEX {
            return Err(invalid("market index requires smaller partitions"));
        }
        self.file.write_all(&metadata)?;
        self.file
            .write_all(&(metadata.len() as u64).to_le_bytes())?;
        self.file
            .write_all(&crc32fast::hash(&metadata).to_le_bytes())?;
        self.file.write_all(MAGIC)?;
        let temp = self.file.into_inner().map_err(|e| e.into_error())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path).map_err(|e| e.error)?;
        sync_dir(path.parent().ok_or_else(corrupt)?)?;
        Segment::open(path)
    }
}

pub(super) struct Segment {
    pub path: PathBuf,
    pub origin: Origin,
    /// Latest observation. Merging in this order keeps files narrow in time.
    pub last: u32,
    blocks: BTreeMap<u8, Vec<Block>>,
    coverage: BTreeMap<(u8, u16), Span>,
    /// Held open so a query that started before a merge can still finish
    /// after the merged inputs have been removed.
    file: fs::File,
}

impl Segment {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let file = fs::File::open(path)?;
        let len = file.metadata()?.len();
        let mut footer = [0; FOOTER as usize];
        read_at(
            &file,
            &mut footer,
            len.checked_sub(FOOTER).ok_or_else(corrupt)?,
        )?;
        let bytes = u64::from_le_bytes(footer[..8].try_into().unwrap());
        if &footer[12..] != MAGIC || bytes > MAX_INDEX || bytes + FOOTER > len {
            return Err(corrupt());
        }
        let data_end = len - FOOTER - bytes;
        let mut raw = vec![0; bytes as usize];
        read_at(&file, &mut raw, data_end)?;
        if crc32fast::hash(&raw).to_le_bytes() != footer[8..12] {
            return Err(corrupt());
        }
        let index: Index = serde_json::from_slice(&raw).map_err(|_| corrupt())?;
        let mut blocks = BTreeMap::<_, Vec<_>>::new();
        let mut offset = 0;
        let mut last = 0;
        for b in index.blocks {
            if b.offset != offset
                || b.count == 0
                || b.count > MAX_BLOCK as u32
                || b.len == 0
                || b.len > (MAX_BLOCK * EventRecord::SIZE * 2) as u32
                || b.first > b.last
                || b.lo > b.hi
                || !(LISTINGS..=SALE_REPLAY).contains(&b.stream)
            {
                return Err(corrupt());
            }
            offset += u64::from(b.len);
            last = last.max(b.last);
            blocks.entry(b.stream).or_default().push(b);
        }
        if offset != data_end || blocks.is_empty() {
            return Err(corrupt());
        }
        for parts in blocks.values_mut() {
            parts.sort_unstable_by_key(|b| (b.lo, b.offset));
            // These indexes stay in memory for as long as the file exists.
            parts.shrink_to_fit();
            let mut bound = (0, 0);
            for part in parts {
                bound = bound.max(part.hi);
                part.upper = bound;
            }
        }
        let coverage: BTreeMap<_, _> = index
            .coverage
            .into_iter()
            .map(|(stream, world, span)| ((stream, world), span))
            .collect();
        for (stream, parts) in &blocks {
            let rows = coverage
                .range((*stream, 0)..=(*stream, u16::MAX))
                .map(|(_, span)| span.rows)
                .sum::<u64>();
            if rows != parts.iter().map(|b| u64::from(b.count)).sum::<u64>() {
                return Err(corrupt());
            }
        }
        if coverage
            .keys()
            .any(|(stream, world)| *world == 0 || !blocks.contains_key(stream))
        {
            return Err(corrupt());
        }
        Ok(Self {
            path: path.to_owned(),
            origin: index.origin,
            last,
            blocks,
            coverage,
            file,
        })
    }

    pub fn name(&self) -> Result<String, StoreError> {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
            .ok_or_else(corrupt)
    }

    /// Names the contents. Delivery files are already named by content.
    pub fn identity(&self) -> String {
        match &self.origin {
            Origin::History { manifest, .. } => format!("{HISTORY}{manifest}"),
            _ => self
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// Imported history is never merged with acknowledged deliveries.
    pub fn level(&self) -> Option<u8> {
        match self.origin {
            Origin::History { .. } | Origin::Floors { .. } => None,
            Origin::Delta { .. } => Some(0),
            Origin::Merged { level, .. } => Some(level),
        }
    }

    /// Stream a sealed file in its sorted order, one block at a time.
    pub fn rows(&self) -> Result<Rows<'_>, StoreError> {
        Ok(Rows {
            blocks: Box::new(self.blocks.values().flatten()),
            file: &self.file,
            reader: Reader::new()?,
            at: (0, 0, 0),
            prior: None,
        })
    }

    pub fn row_count(&self) -> u64 {
        self.blocks
            .values()
            .flatten()
            .map(|block| u64::from(block.count))
            .sum()
    }

    pub fn coverage(&self, map: &mut BTreeMap<(u8, u16), Span>) {
        for (&key, span) in &self.coverage {
            map.entry(key)
                .or_default()
                .add(span.first, span.last, span.rows);
        }
    }

    /// Estimated rows by item. A block holds every world, so count the share
    /// that these worlds have of the whole stream.
    pub fn item_weights(
        &self,
        streams: &[u8],
        worlds: &[u16],
        from: i64,
        to: i64,
        weights: &mut BTreeMap<i32, u64>,
    ) {
        for &stream in streams {
            let Some(parts) = self.blocks.get(&stream) else {
                continue;
            };
            let total = parts.iter().map(|b| u64::from(b.count)).sum::<u64>();
            let selected = worlds
                .iter()
                .filter_map(|&world| self.coverage.get(&(stream, world)))
                .map(|span| span.rows)
                .sum::<u64>();
            for part in parts {
                if i64::from(part.first) >= to || i64::from(part.last) < from {
                    continue;
                }
                *weights.entry(item(part.lo)).or_default() +=
                    (u64::from(part.count) * selected).div_ceil(total);
            }
        }
    }

    pub fn scan(
        &self,
        selection: &Selection<'_>,
        reader: &mut Reader,
        visit: &mut impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let filter = selection.filter;
        for stream in filter.streams {
            if !filter
                .worlds
                .iter()
                .any(|&world| self.coverage.contains_key(&(*stream, world)))
            {
                continue;
            }
            let Some(parts) = self.blocks.get(stream) else {
                continue;
            };
            let start = parts.partition_point(|b| item(b.upper) < *filter.items.start());
            for b in parts[start..]
                .iter()
                .take_while(|b| item(b.lo) <= *filter.items.end())
                .filter(|b| selection.block(b))
            {
                reader.read(&self.file, b, |row| selection.row(row), &mut *visit)?;
            }
        }
        Ok(())
    }

    pub fn verify(&self) -> Result<u64, StoreError> {
        self.visit_all(|_| Ok(()))
    }

    pub fn visit_all(
        &self,
        mut visit: impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<u64, StoreError> {
        let mut reader = Reader::new()?;
        let mut parts = self.blocks.values().flatten().collect::<Vec<_>>();
        parts.sort_unstable_by_key(|b| b.offset);
        let mut count = 0;
        let mut found = BTreeMap::<_, Span>::new();
        for b in parts {
            reader.read(
                &self.file,
                b,
                |_| true,
                |row| {
                    let imported = row.delivery_id() == 0;
                    if match self.origin {
                        Origin::History { .. } => !imported,
                        // The last floors come from both kinds of file.
                        Origin::Floors { .. } => false,
                        Origin::Delta { .. } | Origin::Merged { .. } => imported,
                    } {
                        return Err(corrupt());
                    }
                    count += 1;
                    found
                        .entry((row.stream, row.world))
                        .or_default()
                        .add(row.at, row.at, 1);
                    visit(row)
                },
            )?;
        }
        if found != self.coverage {
            return Err(corrupt());
        }
        Ok(count)
    }
}

/// Rows of one sealed file with a checksum of each encoded row.
pub(super) struct Rows<'a> {
    blocks: Box<dyn Iterator<Item = &'a Block> + 'a>,
    file: &'a fs::File,
    reader: Reader,
    /// Next row, row count and identity offset in the current block.
    at: (usize, usize, usize),
    prior: Option<EventRecord>,
}

impl Iterator for Rows<'_> {
    type Item = Result<(EventRecord, u32), StoreError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.at.0 == self.at.1 {
            let block = self.blocks.next()?;
            if let Err(e) = self.reader.load(self.file, block) {
                return Some(Err(e));
            }
            let count = block.count as usize;
            self.at = (0, count, count * HEAD);
        }
        let (i, _, offset) = self.at;
        let Some((row, crc)) = self.reader.row(i, offset) else {
            return Some(Err(corrupt()));
        };
        self.at.0 += 1;
        self.at.2 += row.identity().len();
        if self.prior.replace(row).is_some_and(|p| p > row) {
            return Some(Err(corrupt()));
        }
        Some(Ok((row, crc)))
    }
}

/// Reusable buffers. One set serves every file a query touches.
pub(super) struct Reader {
    raw: Vec<u8>,
    compressed: Vec<u8>,
    decompressor: zstd::bulk::Decompressor<'static>,
}

impl Reader {
    pub fn new() -> Result<Self, StoreError> {
        Ok(Self {
            compressed: Vec::new(),
            raw: Vec::new(),
            decompressor: zstd::bulk::Decompressor::new()?,
        })
    }

    fn load(&mut self, file: &fs::File, block: &Block) -> Result<(), StoreError> {
        self.compressed.resize(block.len as usize, 0);
        read_at(file, &mut self.compressed, block.offset)?;
        self.raw.clear();
        self.raw.reserve(block.count as usize * EventRecord::SIZE);
        self.decompressor
            .decompress_to_buffer(&self.compressed, &mut self.raw)?;
        if self.raw.len() < block.count as usize * HEAD || crc32fast::hash(&self.raw) != block.crc {
            return Err(corrupt());
        }
        Ok(())
    }

    fn head(&self, i: usize) -> Option<&[u8; HEAD]> {
        self.raw.get(i * HEAD..)?.first_chunk()
    }

    fn row(&self, i: usize, offset: usize) -> Option<(EventRecord, u32)> {
        let head = self.head(i)?;
        let identity = self.raw.get(offset..offset + peek(head).identity)?;
        let mut crc = crc32fast::Hasher::new();
        crc.update(head);
        crc.update(identity);
        let row = EventRecord::from_parts(head, identity)?;
        Some((row, crc.finalize()))
    }

    /// Decode only the rows that `keep` selects.
    fn read(
        &mut self,
        file: &fs::File,
        block: &Block,
        keep: impl Fn(&Peek) -> bool,
        mut visit: impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.load(file, block)?;
        let count = block.count as usize;
        let mut offset = count * HEAD;
        let (mut first, mut last) = (u32::MAX, 0);
        let (mut lo, mut hi) = ((u32::MAX, u16::MAX), (0, 0));
        for i in 0..count {
            let head = self.head(i).ok_or_else(corrupt)?;
            let row = peek(head);
            if row.stream != block.stream {
                return Err(corrupt());
            }
            first = first.min(row.at);
            last = last.max(row.at);
            lo = lo.min((row.key.0, row.world));
            hi = hi.max((row.key.0, row.world));
            let end = offset + row.identity;
            if keep(&row) {
                let identity = self.raw.get(offset..end).ok_or_else(corrupt)?;
                visit(EventRecord::from_parts(head, identity).ok_or_else(corrupt)?)?;
            }
            offset = end;
        }
        if offset != self.raw.len()
            || (first, last, lo, hi) != (block.first, block.last, block.lo, block.hi)
        {
            return Err(corrupt());
        }
        Ok(())
    }
}
