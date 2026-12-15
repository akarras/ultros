//! Immutable, independently compressed blocks. A small index at the end of
//! the same file means a rename publishes metadata and observations together.
//! Reading a single item needs only the index and intersecting blocks.
use super::*;
use crate::{live_sales::sync_dir, records::FixedRecord};
use serde::{Deserialize, Serialize};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};

const MAGIC: &[u8; 8] = b"ULTMKT01";
const FOOTER: u64 = 20;
const MAX_BLOCK: usize = 4096;
const MAX_INDEX: u64 = 256 << 20;

fn corrupt() -> StoreError {
    StoreError::CorruptTable("invalid market segment or checksum".into())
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
}

#[derive(Debug, Serialize, Deserialize)]
struct Block {
    stream: u8,
    world: u16,
    lo: i32,
    hi: i32,
    first: u32,
    last: u32,
    count: u32,
    offset: u64,
    len: u32,
    crc: u32,
    #[serde(skip)]
    upper: i32,
}

#[derive(Serialize, Deserialize)]
struct Index {
    origin: Origin,
    blocks: Vec<Block>,
}

pub(super) struct Builder {
    file: BufWriter<tempfile::NamedTempFile>,
    index: Index,
    raw: Vec<u8>,
    offset: u64,
    compressor: zstd::bulk::Compressor<'static>,
}

impl Builder {
    pub fn new(dir: &Path, origin: Origin) -> Result<Self, StoreError> {
        Ok(Self {
            file: BufWriter::with_capacity(1 << 20, tempfile::NamedTempFile::new_in(dir)?),
            index: Index {
                origin,
                blocks: Vec::new(),
            },
            raw: Vec::with_capacity(MAX_BLOCK * EventRecord::SIZE),
            offset: 0,
            compressor: zstd::bulk::Compressor::new(3)?,
        })
    }

    pub fn add(&mut self, mut rows: &[EventRecord]) -> Result<(), StoreError> {
        if !rows.is_sorted() {
            return Err(invalid("unsorted market segment"));
        }
        while let Some(begin) = rows.first() {
            let n = rows[..rows.len().min(MAX_BLOCK)]
                .partition_point(|r| (r.stream, r.world) == (begin.stream, begin.world));
            let part = &rows[..n];
            self.raw.resize(n * EventRecord::SIZE, 0);
            let (mut first, mut last) = (u32::MAX, 0);
            for (r, buf) in part
                .iter()
                .zip(self.raw.as_chunks_mut::<{ EventRecord::SIZE }>().0)
            {
                first = first.min(r.at);
                last = last.max(r.at);
                r.encode(buf);
            }
            let compressed = self.compressor.compress(&self.raw)?;
            self.file.write_all(&compressed)?;
            self.index.blocks.push(Block {
                stream: begin.stream,
                world: begin.world,
                lo: begin.key.item_id(),
                hi: part[n - 1].key.item_id(),
                first,
                last,
                count: n as u32,
                offset: self.offset,
                len: compressed.len() as u32,
                crc: crc32fast::hash(&self.raw),
                upper: 0,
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
    blocks: BTreeMap<(u8, u16), Vec<Block>>,
}

impl Segment {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut file = fs::File::open(path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::End(-(FOOTER as i64)))?;
        let mut footer = [0; FOOTER as usize];
        file.read_exact(&mut footer)?;
        let bytes = u64::from_le_bytes(footer[..8].try_into().unwrap());
        if &footer[12..] != MAGIC || bytes > MAX_INDEX || bytes + FOOTER > len {
            return Err(corrupt());
        }
        let data_end = len - FOOTER - bytes;
        file.seek(SeekFrom::Start(data_end))?;
        let mut raw = vec![0; bytes as usize];
        file.read_exact(&mut raw)?;
        if crc32fast::hash(&raw).to_le_bytes() != footer[8..12] {
            return Err(corrupt());
        }
        let index: Index = serde_json::from_slice(&raw).map_err(|_| corrupt())?;
        let mut blocks = BTreeMap::<_, Vec<_>>::new();
        let mut offset = 0;
        for b in index.blocks {
            if b.offset != offset
                || b.count == 0
                || b.count > MAX_BLOCK as u32
                || b.len == 0
                || b.len > (MAX_BLOCK * EventRecord::SIZE * 2) as u32
                || b.first > b.last
                || b.lo > b.hi
                || b.world == 0
                || !(LISTINGS..=SALE_REPLAY).contains(&b.stream)
            {
                return Err(corrupt());
            }
            offset += u64::from(b.len);
            blocks.entry((b.stream, b.world)).or_default().push(b);
        }
        if offset != data_end || blocks.is_empty() {
            return Err(corrupt());
        }
        for parts in blocks.values_mut() {
            parts.sort_unstable_by_key(|b| (b.lo, b.offset));
            let mut bound = 0;
            for part in parts {
                bound = bound.max(part.hi);
                part.upper = bound;
            }
        }
        Ok(Self {
            path: path.to_owned(),
            origin: index.origin,
            blocks,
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
        for (&key, parts) in &self.blocks {
            let entry = map.entry(key).or_default();
            for b in parts {
                entry.add(b.first, b.last, u64::from(b.count));
            }
        }
    }

    pub fn item_weights(
        &self,
        worlds: &[u16],
        from: i64,
        to: i64,
        weights: &mut BTreeMap<i32, u64>,
    ) {
        for &world in worlds {
            for stream in [LISTINGS, RECEIPTS, FLOORS] {
                let Some(parts) = self.blocks.get(&(stream, world)) else {
                    continue;
                };
                for part in parts {
                    if i64::from(part.first) >= to
                        || (stream == LISTINGS && i64::from(part.last) < from)
                    {
                        continue;
                    }
                    *weights.entry(part.lo).or_default() += u64::from(part.count);
                }
            }
        }
    }

    pub fn scan(
        &self,
        filter: &EventFilter<'_>,
        visit: &mut impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let mut reader = None;
        for &stream in filter.streams {
            for &world in filter.worlds {
                let Some(parts) = self.blocks.get(&(stream, world)) else {
                    continue;
                };
                let start = parts.partition_point(|b| b.upper < *filter.items.start());
                for b in parts[start..]
                    .iter()
                    .take_while(|b| b.lo <= *filter.items.end())
                {
                    if b.hi < *filter.items.start()
                        || i64::from(b.first) >= filter.time.end
                        || i64::from(b.last) < filter.time.start
                    {
                        continue;
                    }
                    if reader.is_none() {
                        reader = Some(Reader::open(&self.path)?);
                    }
                    reader.as_mut().unwrap().read(b, |row| {
                        if filter.items.contains(&row.key.item_id())
                            && filter.time.contains(&i64::from(row.at))
                        {
                            visit(row)?;
                        }
                        Ok(())
                    })?;
                }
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
        let mut reader = Reader::open(&self.path)?;
        let mut parts = self.blocks.values().flatten().collect::<Vec<_>>();
        parts.sort_unstable_by_key(|b| b.offset);
        let mut count = 0;
        for b in parts {
            reader.read(b, |row| {
                if (row.delivery_id() == 0) != matches!(self.origin, Origin::History { .. }) {
                    return Err(corrupt());
                }
                count += 1;
                visit(row)
            })?;
        }
        Ok(count)
    }
}

struct Reader {
    file: fs::File,
    raw: Vec<u8>,
    compressed: Vec<u8>,
    decompressor: zstd::bulk::Decompressor<'static>,
}

impl Reader {
    fn open(path: &Path) -> Result<Self, StoreError> {
        Ok(Self {
            file: fs::File::open(path)?,
            compressed: Vec::new(),
            raw: Vec::new(),
            decompressor: zstd::bulk::Decompressor::new()?,
        })
    }

    fn read(
        &mut self,
        block: &Block,
        mut visit: impl FnMut(EventRecord) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.file.seek(SeekFrom::Start(block.offset))?;
        self.compressed.resize(block.len as usize, 0);
        self.file.read_exact(&mut self.compressed)?;
        self.raw.resize(block.count as usize * EventRecord::SIZE, 0);
        if self
            .decompressor
            .decompress_to_buffer(&self.compressed, self.raw.as_mut_slice())?
            != self.raw.len()
            || crc32fast::hash(&self.raw) != block.crc
        {
            return Err(corrupt());
        }
        let (mut first, mut last, mut lo, mut hi) = (u32::MAX, 0, i32::MAX, i32::MIN);
        for bytes in self.raw.as_chunks::<{ EventRecord::SIZE }>().0 {
            let row = EventRecord::decode(bytes);
            if (row.stream, row.world) != (block.stream, block.world) {
                return Err(corrupt());
            }
            first = first.min(row.at);
            last = last.max(row.at);
            lo = lo.min(row.key.item_id());
            hi = hi.max(row.key.item_id());
            visit(row)?;
        }
        if (first, last, lo, hi) != (block.first, block.last, block.lo, block.hi) {
            return Err(corrupt());
        }
        Ok(())
    }
}
