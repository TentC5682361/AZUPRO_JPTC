mod cipher;
mod sequences;
mod text;

use cipher::Cipher;
use lz4::block::decompress;
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub offset: usize,
    pub size: usize,
    pub flags: u32,
}

#[derive(Clone)]
struct Block {
    plain: Range<usize>,
    stored: Range<usize>,
    flags: u16,
}

pub struct Bundle<'a> {
    raw: &'a [u8],
    cipher: Cipher,
    table: Vec<u8>,
    table_size: usize,
    blocks: Vec<Block>,
    pub nodes: Vec<Node>,
    cache: VecDeque<(usize, Vec<u8>)>,
}

fn be32(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        data.get(at..at + 4)
            .ok_or("Incomplete UnityFS field.")?
            .try_into()
            .unwrap(),
    ))
}
fn be64(data: &[u8], at: usize) -> Result<usize> {
    u64::from_be_bytes(
        data.get(at..at + 8)
            .ok_or("Incomplete UnityFS field.")?
            .try_into()
            .unwrap(),
    )
    .try_into()
    .map_err(|_| "UnityFS field too large.".into())
}
fn align16(n: usize) -> usize {
    (n + 15) & !15
}

pub fn segments(raw: &[u8]) -> impl Iterator<Item = Result<(usize, &[u8])>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= raw.len() {
            return None;
        }
        let data = &raw[at..];
        if !data.starts_with(b"UnityFS\0") {
            at = raw.len();
            return if data.iter().all(|&v| v == 0) {
                None
            } else {
                Some(Err("Unrecognized trailing UnityFS data.".into()))
            };
        }
        let entry = be64(data, 24).and_then(|n| {
            if n < 128 || n > data.len() {
                Err("Invalid UnityFS segment size".into())
            } else {
                Ok((at, &data[..n]))
            }
        });
        at = match &entry {
            Ok((_, s)) => at + s.len(),
            Err(_) => raw.len(),
        };
        Some(entry)
    })
}

fn unpack(bytes: &[u8], size: usize) -> Result<Vec<u8>> {
    let size = i32::try_from(size).map_err(|_| "Invalid LZ4 block size.")?;
    let data = decompress(bytes, Some(size)).map_err(|_| "Bad LZ4 data.")?;
    if data.len() != size as usize {
        return Err("Incorrect UnityFS block size".into());
    }
    Ok(data)
}

fn compress_block(bytes: &[u8], high: bool) -> Result<Vec<u8>> {
    use std::ffi::c_void;
    // Python-lz4 uses a fresh stream without loading a dictionary in both modes.
    // The standalone compressors may choose different matches for the same input.
    extern "C" {
        fn LZ4_createStreamHC() -> *mut c_void;
        fn LZ4_freeStreamHC(stream: *mut c_void) -> i32;
        fn LZ4_resetStreamHC(stream: *mut c_void, level: i32);
        fn LZ4_compress_HC_continue(
            stream: *mut c_void,
            source: *const u8,
            dest: *mut u8,
            input_size: i32,
            capacity: i32,
        ) -> i32;
    }
    let capacity = lz4::block::compress_bound(bytes.len()).map_err(|e| e.to_string())?;
    let mut output = vec![0; capacity];
    // SAFETY: the bound covers every input, and the stream is owned until freed below.
    let written = unsafe {
        if high {
            let state = LZ4_createStreamHC();
            if state.is_null() {
                return Err("Unable to initialize LZ4 stream.".into());
            }
            LZ4_resetStreamHC(state, 12);
            let result = LZ4_compress_HC_continue(
                state,
                bytes.as_ptr(),
                output.as_mut_ptr(),
                bytes.len() as i32,
                capacity as i32,
            );
            LZ4_freeStreamHC(state);
            result
        } else {
            let state = lz4_sys::LZ4_createStream();
            if state.is_null() {
                return Err("Unable to initialize LZ4 stream.".into());
            }
            let result = lz4_sys::LZ4_compress_continue(
                state,
                bytes.as_ptr(),
                output.as_mut_ptr(),
                bytes.len() as i32,
            );
            lz4_sys::LZ4_freeStream(state);
            result
        }
    };
    if written <= 0 {
        return Err("Could not compress UnityFS data.".into());
    }
    output.truncate(written as usize);
    Ok(output)
}

impl<'a> Bundle<'a> {
    pub fn parse(raw: &'a [u8]) -> Result<Self> {
        if raw.len() < 128 || !raw.starts_with(b"UnityFS\0") || be64(raw, 24)? != raw.len() {
            return Err("Invalid UnityFS segment size".into());
        }
        let table_size = be32(raw, 32)? as usize;
        let unpacked_size = be32(raw, 36)? as usize;
        let flags = be32(raw, 40)?;
        if flags != 0x643 || raw[64..80] != raw[97..113] {
            return Err(format!("Unsupported UnityFS flags or vectors: {flags:#x}"));
        }
        let compressed = raw
            .get(128..128 + table_size)
            .ok_or("Truncated UnityFS block table.")?;
        let table = unpack(compressed, unpacked_size)?;
        let mut packed = align16(128 + table_size);
        let mut plain = 0usize;
        let count = be32(&table, 16)? as usize;
        if count > (table.len() - 20) / 10 {
            return Err("Truncated UnityFS block table.".into());
        }
        let mut blocks = Vec::with_capacity(count);
        let mut at = 20;
        for _ in 0..count {
            let end = plain
                .checked_add(be32(&table, at)? as usize)
                .ok_or("Invalid UnityFS block length.")?;
            let packed_end = packed + be32(&table, at + 4)? as usize;
            let flags = u16::from_be_bytes(table[at + 8..at + 10].try_into().unwrap());
            if packed_end > raw.len() {
                return Err("Incomplete UnityFS block.".into());
            }
            blocks.push(Block {
                plain: plain..end,
                stored: packed..packed_end,
                flags,
            });
            plain = end;
            packed = packed_end;
            at += 10;
        }
        let count = be32(&table, at)? as usize;
        at += 4;
        if count > (table.len() - at) / 21 {
            return Err("Truncated UnityFS node table.".into());
        }
        let mut nodes = Vec::with_capacity(count);
        for _ in 0..count {
            let offset = be64(&table, at)?;
            let size = be64(&table, at + 8)?;
            if offset > plain || size > plain - offset {
                return Err("Invalid UnityFS node range.".into());
            }
            let flags = be32(&table, at + 16)?;
            at += 20;
            let name_len = table[at..]
                .iter()
                .position(|&b| b == 0)
                .ok_or("Incomplete UnityFS node name.")?;
            let name = std::str::from_utf8(&table[at..at + name_len])
                .map_err(|e| e.to_string())?
                .to_owned();
            nodes.push(Node {
                name,
                offset,
                size,
                flags,
            });
            at += name_len + 1;
        }
        Ok(Self {
            raw,
            cipher: Cipher::new(raw)?,
            blocks,
            nodes,
            table,
            table_size,
            cache: VecDeque::new(),
        })
    }
    pub fn len(&self) -> usize {
        self.blocks.last().map_or(0, |b| b.plain.end)
    }
    pub fn block_containing(&self, offset: usize) -> Result<usize> {
        let i = self.blocks.partition_point(|b| b.plain.end <= offset);
        if i >= self.blocks.len() {
            return Err("Read outside UnityFS data.".into());
        }
        Ok(i)
    }
    fn stream(&self, i: usize) -> Result<Vec<u8>> {
        let b = &self.blocks[i];
        let mut stream = self.raw[b.stored.clone()].to_vec();
        if b.flags & 0x100 != 0 && matches!(b.flags & 63, 2 | 3) {
            self.cipher.transform(&mut stream, i, true)?
        }
        Ok(stream)
    }
    fn block(&mut self, i: usize) -> Result<&[u8]> {
        if let Some(pos) = self.cache.iter().position(|(idx, _)| *idx == i) {
            let hit = self.cache.remove(pos).unwrap();
            self.cache.push_back(hit);
        } else {
            let b = &self.blocks[i];
            let stage = self.stream(i)?;
            let data = match b.flags & 63 {
                0 if stage.len() == b.plain.len() => stage,
                2 | 3 => unpack(&stage, b.plain.len())?,
                _ => return Err("Unsupported UnityFS block compression or size.".into()),
            };
            if self.cache.len() == 8 {
                self.cache.pop_front();
            }
            self.cache.push_back((i, data));
        }
        Ok(&self.cache.back().unwrap().1)
    }
    pub fn read_range(&mut self, start: usize, len: usize) -> Result<Vec<u8>> {
        if start > self.len() || len > self.len() - start {
            return Err("Read outside UnityFS data.".into());
        }
        let mut out = Vec::with_capacity(len);
        if len == 0 {
            return Ok(out);
        }
        let mut i = self.block_containing(start)?;
        while out.len() < len {
            let b = &self.blocks[i].plain;
            let a = start.max(b.start) - b.start;
            let z = (start + len).min(b.end) - b.start;
            out.extend_from_slice(&self.block(i)?[a..z]);
            i += 1;
        }
        Ok(out)
    }

    pub fn replace_ranges(&mut self, edits: &[(usize, Vec<u8>)]) -> Result<Vec<u8>> {
        let mut intervals: Vec<_> = edits.iter().collect();
        intervals.sort_by_key(|(at, _)| *at);
        let mut end = 0;
        for &(at, ref data) in &intervals {
            if *at < end || *at > self.len() || data.len() > self.len() - at {
                return Err("Bundle edit ranges overlap or extend beyond the data.".into());
            }
            end = *at + data.len();
        }
        let mut table = self.table.clone();
        let mut changed = BTreeMap::new();
        for i in 0..self.blocks.len() {
            let block = self.blocks[i].clone();
            let first = intervals.partition_point(|(at, v)| at + v.len() <= block.plain.start);
            let last = intervals.partition_point(|(at, _)| *at < block.plain.end);
            if first >= last {
                continue;
            }
            let mut plain = self.block(i)?.to_owned();
            for &(at, ref data) in &intervals[first..last] {
                let from = block.plain.start.max(*at);
                let to = block.plain.end.min(at + data.len());
                plain[from - block.plain.start..to - block.plain.start]
                    .copy_from_slice(&data[from - at..to - at]);
            }
            let mut packed = match block.flags & 63 {
                0 => plain,
                2 | 3 => compress_block(&plain, true)?,
                _ => return Err("Unsupported UnityFS compression.".into()),
            };
            if block.flags & 0x100 != 0 && matches!(block.flags & 63, 2 | 3) {
                self.cipher.transform(&mut packed, i, false)?;
            }
            table[24 + i * 10..28 + i * 10].copy_from_slice(&(packed.len() as u32).to_be_bytes());
            changed.insert(i, packed);
        }
        let packed_table = compress_block(&table, false)?;
        let mut out = self.raw[..128].to_vec();
        out[32..36].copy_from_slice(&(packed_table.len() as u32).to_be_bytes());
        out.extend(packed_table);
        out.resize(align16(out.len()), 0);
        for (i, b) in self.blocks.iter().enumerate() {
            out.extend_from_slice(
                changed
                    .get(&i)
                    .map_or(&self.raw[b.stored.clone()], Vec::as_slice),
            );
        }
        if out.len() > self.raw.len() {
            return Err("The repacked data exceeds the original bundle size.".into());
        }
        out.resize(self.raw.len(), 0);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unityfs_table_matches_reference_lz4_stream() {
        let mut table = vec![0; 16];
        table.extend_from_slice(&1u32.to_be_bytes());
        table.extend_from_slice(&13907u32.to_be_bytes());
        table.extend_from_slice(&4502u32.to_be_bytes());
        table.extend_from_slice(&259u16.to_be_bytes());
        table.extend_from_slice(&1u32.to_be_bytes());
        table.extend_from_slice(&0u64.to_be_bytes());
        table.extend_from_slice(&13907u64.to_be_bytes());
        table.extend_from_slice(&4u32.to_be_bytes());
        table.extend_from_slice(b"CAB-test-0123456789\0");

        let mut reference = vec![
            30, 0, 1, 0, 178, 1, 0, 0, 54, 83, 0, 0, 17, 150, 1, 3, 14, 0, 8, 2, 0, 240, 11, 54,
            83, 0, 0, 0, 4,
        ];
        reference.extend_from_slice(b"CAB-test-0123456789\0");
        assert_eq!(compress_block(&table, false).unwrap(), reference);
        assert_eq!(unpack(&reference, table.len()).unwrap(), table);
    }
}
