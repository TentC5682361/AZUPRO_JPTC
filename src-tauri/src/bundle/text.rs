use super::sequences::{self, Span};
use super::{compress_block, unpack, Bundle, Result};
use std::collections::BTreeMap;
use std::ops::Range;

const BAD_LABEL: &str = "The interface label table has an unexpected format.";
const BAD_CSV: &str = "The startup text table has an unexpected format.";
const BOM: &[u8] = b"\xef\xbb\xbf";

fn le32(data: &[u8], pos: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(data.get(pos..pos + 4).ok_or(BAD_LABEL)?.try_into().unwrap()) as usize)
}
fn label(data: &[u8], p: usize) -> Result<(&str, usize)> {
    let len = le32(data, p)?;
    let end = p + 4 + len;
    let next = (end + 3) & !3;
    if next > data.len() {
        return Err(BAD_LABEL.into());
    }
    Ok((
        std::str::from_utf8(&data[p + 4..end]).map_err(|_| BAD_LABEL)?,
        next,
    ))
}
fn labels(old: &[u8], translations: &BTreeMap<String, String>) -> Result<(Vec<u8>, Vec<Span>)> {
    if super::be32(old, 8)? < 22 {
        return Err(BAD_LABEL.into());
    }
    let start = super::be64(old, 32)?;
    let tag = b"ast_staticTextKeyConfig";
    let mut names = old.windows(tag.len()).enumerate().filter_map(|(at, s)| {
        (s == tag && at >= 4 && at % 4 == 0 && le32(old, at - 4).ok() == Some(tag.len()))
            .then_some(at)
    });
    let at = names
        .next()
        .ok_or("The interface label table was not found.")?;
    if names.next().is_some() || at <= start {
        return Err(BAD_LABEL.into());
    }
    let (_, lang_at) = label(old, at - 4)?;
    let (_, count_at) = label(old, lang_at)?;
    let count = le32(old, count_at)?;
    let mut p = count_at + 4;
    let mut changes = Vec::new();
    for _ in 0..count {
        let (key, value_at) = label(old, p)?;
        let (value, end) = label(old, value_at)?;
        if let Some(new) = translations.get(key).filter(|s| s.as_str() != value) {
            changes.push((value_at..end, new));
        }
        p = end;
    }
    let mut entry = [0u8; 12];
    entry[8..].copy_from_slice(
        &u32::try_from(p - start)
            .map_err(|_| BAD_LABEL)?
            .to_le_bytes(),
    );
    let mut matches = old[..start]
        .windows(12)
        .enumerate()
        .filter(|(_, s)| *s == entry);
    let size_at = matches.next().ok_or(BAD_LABEL)?.0 + 8;
    if matches.next().is_some() {
        return Err(BAD_LABEL.into());
    }
    let mut new = old[..lang_at].to_vec();
    let mut spans = vec![
        (0, 0, size_at),
        (size_at + 4, size_at + 4, lang_at - size_at - 4),
    ];
    let mut run = lang_at;
    let append = |new: &mut Vec<u8>, spans: &mut Vec<Span>, r: Range<usize>| {
        if !r.is_empty() {
            spans.push((r.start, new.len(), r.len()));
            new.extend_from_slice(&old[r]);
        }
    };
    for (r, value) in changes {
        append(&mut new, &mut spans, run..r.start);
        new.extend_from_slice(
            &u32::try_from(value.len())
                .map_err(|_| BAD_LABEL)?
                .to_le_bytes(),
        );
        new.extend_from_slice(value.as_bytes());
        new.resize((new.len() + 3) & !3, 0);
        run = r.end;
    }
    append(&mut new, &mut spans, run..p);
    if new.len() > p {
        return Err(format!(
            "翻譯後的介面標籤超出原表容量 {} 位元組。",
            new.len() - p
        ));
    }
    let new_size = (new.len() - start) as u32;
    new[size_at..size_at + 4].copy_from_slice(&new_size.to_le_bytes());
    new.resize(p, 0);
    append(&mut new, &mut spans, p..old.len());
    spans.retain(|s| s.2 > 0);
    Ok((new, spans))
}

// The replacement uses original byte spans so quoting, the BOM and untouched cells survive exactly.
fn csv_cells(s: &str) -> Result<Vec<Vec<(String, Range<usize>)>>> {
    let bytes = s.as_bytes();
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut p = 0;
    while p < bytes.len() {
        let start = p;
        let value = if bytes[p] == b'"' {
            p += 1;
            let mut value = String::new();
            loop {
                let next = p + bytes[p..].iter().position(|&b| b == b'"').ok_or(BAD_CSV)?;
                value.push_str(&s[p..next]);
                p = next + 1;
                if bytes.get(p) != Some(&b'"') {
                    break;
                }
                value.push('"');
                p += 1;
            }
            value
        } else {
            while p < bytes.len() && !matches!(bytes[p], b',' | b'\n') {
                p += 1
            }
            s[start..p].to_owned()
        };
        row.push((value, start..p));
        if bytes.get(p) == Some(&b',') {
            p += 1;
            if p == bytes.len() || bytes[p] == b'\n' {
                row.push((String::new(), p..p))
            }
        }
        if bytes.get(p) == Some(&b'\n') {
            rows.push(std::mem::take(&mut row));
            p += 1;
        } else if p < bytes.len() && bytes[p] != b',' && bytes[p - 1] != b',' {
            return Err(BAD_CSV.into());
        }
    }
    if !row.is_empty() {
        rows.push(row)
    }
    Ok(rows)
}

fn csv(plain: &[u8], strings: &BTreeMap<String, String>) -> Result<(Vec<u8>, Vec<Span>)> {
    let tag = b"updatableBuiltInLangString";
    let mut matches = plain
        .windows(tag.len())
        .enumerate()
        .filter(|(_, s)| *s == tag);
    let at = matches
        .next()
        .ok_or("The startup text table was not found.")?
        .0;
    if matches.next().is_some() {
        return Err("The startup text table was not found.".into());
    }
    let field = (at + tag.len() + 3) & !3;
    let len = le32(plain, field)?;
    let start = field + 4;
    let raw = plain.get(start..start + len).ok_or(BAD_CSV)?;
    let body = raw.strip_prefix(BOM).unwrap_or(raw);
    let text = std::str::from_utf8(body).map_err(|_| BAD_CSV)?;
    if !text.ends_with(",\n") {
        return Err(BAD_CSV.into());
    }
    let rows = csv_cells(text)?;
    let hdr = rows.first().ok_or(BAD_CSV)?;
    let key = hdr.iter().position(|(x, _)| x == "key").ok_or(BAD_CSV)?;
    let jp = hdr.iter().position(|(x, _)| x == "jp").ok_or(BAD_CSV)?;
    let mut out = Vec::new();
    let mut last = 0;
    for row in &rows[1..] {
        let (Some((key, _)), Some((_, range))) = (row.get(key), row.get(jp)) else {
            continue;
        };
        let Some(value) = strings.get(key) else {
            continue;
        };
        out.extend_from_slice(&body[last..range.start]);
        if value.contains([',', '"', '\n']) {
            out.push(b'"');
            out.extend_from_slice(value.replace('"', "\"\"").as_bytes());
            out.push(b'"')
        } else {
            out.extend_from_slice(value.as_bytes())
        }
        last = range.end;
    }
    out.extend_from_slice(&body[last..]);
    if out.len() > body.len() {
        return Err(format!(
            "翻譯後的啟動文字超出原表容量 {} 位元組。",
            out.len() - body.len()
        ));
    }
    if !out.ends_with(b",\n") {
        return Err(BAD_CSV.into());
    }
    out.pop();
    out.resize(body.len() - 1, b' ');
    out.push(b'\n');
    let mut new = plain.to_vec();
    let body_at = start + raw.len() - body.len();
    new[body_at..body_at + body.len()].copy_from_slice(&out);
    let common = sequences::common(plain, &new);
    Ok((new, common))
}

impl Bundle<'_> {
    pub fn rewrite_text(
        &mut self,
        kind: &str,
        first_block: usize,
        last_block: usize,
        strings: &BTreeMap<String, String>,
    ) -> Result<Vec<u8>> {
        if first_block > last_block || last_block >= self.blocks.len() {
            return Err("Invalid text block range.".into());
        }
        let first_offset = self.blocks[first_block].plain.start;
        let len = self.blocks[last_block].plain.end - first_offset;
        let old = self.read_range(first_offset, len)?;
        let (new, spans) = match kind {
            "labels" => labels(&old, strings)?,
            "csv" => csv(&old, strings)?,
            _ => return Err("Unknown text table kind.".into()),
        };
        let range = |i: usize| {
            self.blocks[i].plain.start - first_offset..self.blocks[i].plain.end - first_offset
        };
        let indices: Vec<_> = (first_block..=last_block)
            .filter(|&i| old[range(i)] != new[range(i)])
            .collect();
        let Some(&last) = indices.last() else {
            return Ok(self.raw.to_vec());
        };
        let budget: usize = indices.iter().map(|&i| self.blocks[i].stored.len()).sum();
        let mut streams = BTreeMap::new();
        for &i in &indices {
            if !matches!(self.blocks[i].flags & 63, 2 | 3) {
                return Err("A text bundle block is not LZ4 compressed.".into());
            }
            streams.insert(i, compress_block(&new[range(i)], true)?);
        }
        let fill = |streams: &BTreeMap<usize, Vec<u8>>| -> Result<usize> {
            let used: usize = streams
                .iter()
                .filter(|(i, _)| **i != last)
                .map(|(_, v)| v.len())
                .sum();
            budget
                .checked_sub(used)
                .ok_or_else(|| "Changed text blocks exceed their compressed budget.".into())
        };
        let last_plain = &new[range(last)];
        let seqs = sequences::parse(&streams[&last], last_plain.len())?;
        let normal =
            fill(&streams).and_then(|target| sequences::pack(seqs, last_plain, Some(target)));
        if let Ok(bytes) = normal {
            streams.insert(last, bytes);
        } else {
            let chunks = (first_block..=last_block)
                .map(|i| {
                    let size = self.blocks[i].plain.len();
                    Ok((size, sequences::parse(&self.stream(i)?, size)?))
                })
                .collect::<Result<Vec<_>>>()?;
            let moved = sequences::moved(&chunks, &spans);
            for &i in &indices {
                let r = range(i);
                let kept = sequences::kept(&moved, &new[r.clone()], r.start);
                let target = if i == last {
                    Some(fill(&streams)?)
                } else {
                    None
                };
                streams.insert(i, sequences::rewrite(&kept, &new[r], target)?);
            }
        }
        let mut out = self.raw.to_vec();
        let mut dest = self.blocks[indices[0]].stored.start;
        let mut table = self.table.clone();
        for i in indices[0]..=last {
            if let Some(mut packed) = streams.remove(&i) {
                let block = &self.blocks[i];
                if unpack(&packed, block.plain.len())? != new[range(i)] {
                    return Err("A rebuilt text block did not verify.".into());
                }
                table[24 + i * 10..28 + i * 10]
                    .copy_from_slice(&(packed.len() as u32).to_be_bytes());
                if block.flags & 0x100 != 0 {
                    self.cipher.transform(&mut packed, i, false)?
                }
                out[dest..dest + packed.len()].copy_from_slice(&packed);
                dest += packed.len();
            } else {
                let stored = &self.raw[self.blocks[i].stored.clone()];
                out[dest..dest + stored.len()].copy_from_slice(stored);
                dest += stored.len();
            }
        }
        if dest != self.blocks[last].stored.end {
            return Err("A rebuilt text bundle did not verify.".into());
        }
        if table != self.table {
            let info_seqs =
                sequences::parse(&self.raw[128..128 + self.table_size], self.table.len())?;
            let moved = sequences::moved(
                &[(self.table.len(), info_seqs)],
                &sequences::common(&self.table, &table),
            );
            let kept = sequences::kept(&moved, &table, 0);
            let packed = match sequences::rewrite(&kept, &table, Some(self.table_size)) {
                Ok(packed) => packed,
                Err(err) => {
                    let packed = sequences::rewrite(&kept, &table, None)?;
                    if super::align16(128 + packed.len()) != self.blocks[0].stored.start {
                        return Err(err);
                    }
                    out[32..36].copy_from_slice(&(packed.len() as u32).to_be_bytes());
                    out[128 + packed.len()..self.blocks[0].stored.start].fill(0);
                    packed
                }
            };
            out[128..128 + packed.len()].copy_from_slice(&packed);
        }
        let mut verify = Bundle::parse(&out)?;
        if verify.read_range(first_offset, len)? != new {
            return Err("A rebuilt text bundle did not verify.".into());
        }
        Ok(out)
    }
}
