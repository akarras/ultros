//! External merge for fixed-width observations. Temporary files are private,
//! removed on close and never serve as a durable copy. Leveling bounds the
//! number of simultaneously open files on arbitrarily long imports.
use crate::{StoreError, records::FixedRecord};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, Write},
    path::Path,
};

const FAN_IN: usize = 32;

struct Run {
    file: File,
    rows: usize,
}

impl Run {
    fn write<T: FixedRecord>(
        dir: &Path,
        rows: impl Iterator<Item = Result<T, StoreError>>,
    ) -> Result<Self, StoreError> {
        let mut writer = BufWriter::with_capacity(128 * 1024, tempfile::tempfile_in(dir)?);
        let mut n = 0;
        let mut bytes = vec![0; T::SIZE];
        for row in rows {
            row?.encode(&mut bytes);
            writer.write_all(&bytes)?;
            n += 1;
        }
        let mut file = writer.into_inner().map_err(|e| e.into_error())?;
        file.rewind()?;
        Ok(Self { file, rows: n })
    }
}

struct Merge<T> {
    readers: Vec<(BufReader<File>, usize)>,
    heap: BinaryHeap<Reverse<(T, usize)>>,
    buffer: Vec<u8>,
}

impl<T: FixedRecord + Ord> Merge<T> {
    fn open(runs: Vec<Run>) -> Result<Self, StoreError> {
        let mut iter = Self {
            readers: runs
                .into_iter()
                .map(|r| (BufReader::with_capacity(128 * 1024, r.file), r.rows))
                .collect(),
            heap: BinaryHeap::new(),
            buffer: vec![0; T::SIZE],
        };
        for i in 0..iter.readers.len() {
            iter.advance(i)?;
        }
        Ok(iter)
    }

    fn advance(&mut self, i: usize) -> Result<(), StoreError> {
        let (reader, remaining) = &mut self.readers[i];
        if *remaining > 0 {
            reader.read_exact(&mut self.buffer)?;
            self.heap.push(Reverse((T::decode(&self.buffer), i)));
            *remaining -= 1;
        }
        Ok(())
    }
}

impl<T: FixedRecord + Ord> Iterator for Merge<T> {
    type Item = Result<T, StoreError>;
    fn next(&mut self) -> Option<Self::Item> {
        let Reverse((row, i)) = self.heap.pop()?;
        Some(self.advance(i).map(|()| row))
    }
}

pub(crate) fn sort<T: FixedRecord + Ord>(
    dir: &Path,
    rows: impl IntoIterator<Item = Result<T, StoreError>>,
    chunk_rows: usize,
) -> Result<impl Iterator<Item = Result<T, StoreError>>, StoreError> {
    let mut levels: Vec<Vec<Run>> = Vec::new();
    let mut buffer = Vec::with_capacity(chunk_rows);
    let mut rows = rows.into_iter();
    loop {
        for row in rows.by_ref().take(chunk_rows) {
            buffer.push(row?);
        }
        if buffer.is_empty() {
            break;
        }
        buffer.sort_unstable();
        let mut run = Run::write(dir, buffer.drain(..).map(Ok))?;
        for level in 0.. {
            if level == levels.len() {
                levels.push(Vec::new());
            }
            let files = &mut levels[level];
            files.push(run);
            if files.len() < FAN_IN {
                break;
            }
            run = Run::write(dir, Merge::<T>::open(std::mem::take(files))?)?;
        }
    }
    let mut runs = levels.into_iter().rev().flatten().collect::<Vec<_>>();
    while runs.len() > FAN_IN {
        let tail = runs.split_off(runs.len() - FAN_IN);
        let merged = Run::write(dir, Merge::<T>::open(tail)?)?;
        runs.insert(0, merged);
    }
    Merge::<T>::open(runs)
}
