use super::{
    archive::{self, long, word, SPAN},
    valid_text, Pair, Result, Share,
};
use anyhash::spooky::Spooky;
use std::{
    collections::{HashMap, HashSet},
    fs,
    hash::Hasher,
    io::Write,
    path::Path,
};

pub(super) struct Layout {
    total: usize,
    body: usize,
    buckets: usize,
    hashes: usize,
    offsets: usize,
    strings: usize,
    pub count: usize,
}
impl Layout {
    pub(super) fn header(raw: &[u8]) -> Result<(usize, usize, usize, usize)> {
        let buckets = word(raw, 16)?;
        let body = word(raw, 12)?;
        if word(raw, 4)? != SPAN
            || word(raw, 8)? != SPAN + 24
            || body != SPAN + 24 + 4 * buckets
            || buckets == 0
        {
            return Err("Unexpected string pool header".into());
        }
        Ok((word(raw, 0)?, body - SPAN, buckets, word(raw, 20)?))
    }
    pub(super) fn parse(raw: &[u8]) -> Result<Self> {
        let (total, body, buckets, hashes) = Self::header(raw)?;
        if body > total || total + 20 > raw.len() {
            return Err("Invalid string pool header length".into());
        }
        let begin = word(raw, total + 4)?;
        let offsets = word(raw, total + 8)?;
        let strings = word(raw, total + 12)?;
        let count = word(raw, total + 16)?;
        if begin != total + SPAN
            || offsets != begin + 20
            || strings != offsets + 4 * count
            || total + word(raw, total)? != raw.len()
            || count == 0
            || strings - SPAN > raw.len()
        {
            return Err("Unexpected string pool layout".into());
        }
        Ok(Self {
            total,
            body,
            buckets,
            hashes,
            offsets: offsets - SPAN,
            strings: strings - SPAN,
            count,
        })
    }
    pub fn string<'a>(&self, raw: &'a [u8], id: usize) -> Result<&'a str> {
        if id >= self.count {
            return Err(format!("String ID {id} is outside the pool").into());
        }
        let start = word(raw, self.offsets + id * 4)?
            .checked_sub(SPAN)
            .ok_or("Invalid string offset")?;
        let end = if id + 1 == self.count {
            raw.len()
        } else {
            word(raw, self.offsets + (id + 1) * 4)?
                .checked_sub(SPAN)
                .ok_or("Invalid string offset")?
        };
        let len = word(raw, start)? as u32 as i32;
        if start < self.strings
            || end > raw.len()
            || len < -1
            || end != start + 4 + len.max(0) as usize
        {
            return Err(format!("Invalid string length for ID {id}").into());
        }
        Ok(std::str::from_utf8(&raw[start + 4..end])?)
    }
    fn existing(&self, raw: &[u8], text: &str, hash: u64) -> Result<Option<usize>> {
        let bucket = hash % self.buckets as u64;
        let addr = word(raw, 24 + bucket as usize * 4)?;
        if addr == 0 {
            return Ok(None);
        }
        let start = addr.checked_sub(SPAN).ok_or("字串池的雜湊位置超出範圍。")?;
        if start < self.body || start + 4 > self.total {
            return Err("字串池的雜湊位置超出範圍。".into());
        }
        let count = word(raw, start)?;
        if start + 4 + count * 12 > self.total {
            return Err("字串池的雜湊紀錄超出範圍。".into());
        }
        for i in 0..count {
            let at = start + 4 + i * 12;
            let id = word(raw, at + 8)?;
            if long(raw, at)? == hash && self.string(raw, id)? == text {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
    fn rebuild(&self, raw: &[u8], new: &[(&str, u64)]) -> Result<Vec<u8>> {
        let added_size: usize = new.iter().map(|(s, _)| s.len() + 8).sum();
        let mut records = Vec::new();
        let mut cursor = self.body;
        for i in 0..self.buckets {
            let addr = word(raw, 24 + i * 4)?;
            if addr == 0 {
                continue;
            }
            if addr != SPAN + cursor || cursor + 4 > self.total {
                return Err("字串池雜湊索引格式不符。".into());
            }
            let items = word(raw, cursor)?;
            cursor += 4;
            if cursor + items * 12 > self.total {
                return Err("字串池雜湊索引超出資料範圍。".into());
            }
            for j in 0..items {
                let at = cursor + 12 * j;
                records.push((long(raw, at)?, word(raw, at + 8)?));
            }
            cursor += items * 12;
        }
        let null_slot = word(raw, self.strings)? == u32::MAX as usize;
        if !(records.len() == self.hashes || (null_slot && records.len() + 1 == self.hashes))
            || raw[cursor..self.total].iter().any(|b| *b != 0)
        {
            return Err("字串池含未辨識的索引資料。".into());
        }
        records.extend(
            new.iter()
                .enumerate()
                .map(|(i, (_, hash))| (*hash, self.count + i)),
        );
        let need = added_size + 24 + 12 * records.len() + 16;
        if self.total < need {
            return Err(format!(
                "原始字串池的索引空間不足，保守容量估計差 {} 位元組。",
                need - self.total
            )
            .into());
        }
        let hash_end = self.total - added_size;
        let space = hash_end - 24 - 12 * records.len();
        let mut buckets = self.buckets.min(space / 8);
        while (2..=buckets.isqrt()).any(|d| buckets % d == 0) {
            buckets -= 1;
        }
        let body = 24 + 4 * buckets;
        let mut sizes = vec![0usize; buckets];
        for &(h, _) in &records {
            sizes[(h % buckets as u64) as usize] += 1;
        }
        let mut rebuilt = vec![0; hash_end];
        rebuilt.reserve(raw.len() - hash_end);
        for (i, n) in [
            hash_end,
            SPAN,
            SPAN + 24,
            SPAN + body,
            buckets,
            self.hashes + new.len(),
        ]
        .into_iter()
        .enumerate()
        {
            set_word(&mut rebuilt, i * 4, n)?;
        }
        cursor = body;
        for (i, s) in sizes.iter_mut().enumerate() {
            if *s != 0 {
                set_word(&mut rebuilt, 24 + i * 4, SPAN + cursor)?;
                set_word(&mut rebuilt, cursor, *s)?;
                let amount = *s;
                *s = cursor + 4;
                cursor += 4 + amount * 12;
            }
        }
        for (h, id) in records {
            let ptr = &mut sizes[(h % buckets as u64) as usize];
            rebuilt[*ptr..*ptr + 8].copy_from_slice(&h.to_le_bytes());
            set_word(&mut rebuilt, *ptr + 8, id)?;
            *ptr += 12;
        }
        let count = self.count + new.len();
        let start = SPAN + hash_end;
        let offsets = start + 20;
        let strings = offsets + 4 * count;
        for n in [raw.len() - hash_end, start, offsets, strings, count] {
            push_word(&mut rebuilt, n)?;
        }
        for i in 0..self.count {
            let old = word(raw, self.offsets + 4 * i)?;
            let offset = old
                .checked_sub(SPAN + self.strings)
                .ok_or("Invalid string offset")?;
            push_word(&mut rebuilt, strings + offset)?;
        }
        cursor = strings + raw.len() - self.strings;
        for (text, _) in new {
            push_word(&mut rebuilt, cursor)?;
            cursor += 4 + text.len();
        }
        rebuilt.extend_from_slice(&raw[self.strings..]);
        for (text, _) in new {
            push_word(&mut rebuilt, text.len())?;
            rebuilt.extend_from_slice(text.as_bytes());
        }
        if rebuilt.len() != raw.len() {
            return Err("主字串池等長驗證失敗。".into());
        }
        Ok(rebuilt)
    }
}
fn set_word(raw: &mut [u8], at: usize, n: usize) -> Result<()> {
    raw.get_mut(at..at + 4)
        .ok_or("字串池資料超出範圍。")?
        .copy_from_slice(&u32::try_from(n)?.to_le_bytes());
    Ok(())
}
fn push_word(buf: &mut Vec<u8>, n: usize) -> Result<()> {
    buf.extend_from_slice(&u32::try_from(n)?.to_le_bytes());
    Ok(())
}

pub struct PathPool {
    data: Vec<u8>,
    layout: Layout,
}
impl PathPool {
    pub fn read(path: &Path) -> Result<Self> {
        let (_, data, _) = archive::decode(path, None)?;
        let layout = Layout::parse(&data)?;
        Ok(Self { data, layout })
    }
    pub fn get(&self, key: u32) -> Result<&str> {
        self.layout.string(&self.data, key as usize)
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Staged {
    pub relative: String,
    pub original: String,
    pub patched: String,
}

fn text_hash(bytes: &[u8]) -> u64 {
    // anyhash's bulk path casts an aligned input to u64 words. Separate its
    // tail so valid UTF-8 of any length also takes that path safely.
    let whole_words = bytes.len() & !7;
    let mut hash = Spooky::new();
    hash.write(&bytes[..whole_words]);
    hash.write(&bytes[whole_words..]);
    hash.finish()
}

#[cfg(test)]
#[test]
fn spooky_matches_python_at_block_boundaries() {
    for (len, expected) in [
        (0, 0x232706fc6bf50919),
        (31, 0xa3962a6c761ffe09),
        (191, 0x71043a03b5bb462f),
        (192, 0x02d13f94b2a31a54),
        (193, 0x3000e51613f6e430),
        (287, 0x0a65508970b970ca),
        (288, 0x03d25f35f9d92644),
        (385, 0xd47bfe2caf2e7d80),
        (1001, 0x8675e77781462db8),
    ] {
        let mut input: Vec<_> = (0..len).map(|i| (i % 251) as u8).collect();
        assert_eq!(text_hash(&input), expected);
        input.insert(0, 0);
        assert_eq!(text_hash(&input[1..]), expected);
    }
}

fn write_readback(path: &Path, header: &[u8], mut bytes: Vec<u8>) -> Result<(String, Vec<u8>)> {
    archive::transform(&mut bytes)?;
    fs::create_dir_all(path.parent().ok_or("無法定位輸出資料夾")?)?;
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    writer.write_all(header)?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    drop(writer);
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(header);
    hash.update(&bytes);
    let hash = format!("{:x}", hash.finalize());
    drop(bytes);
    let (_, raw, _) = archive::decode(path, Some(&hash))?;
    Ok((hash, raw))
}

pub fn stage_main(
    pair: &Pair,
    share: &Share,
    stage: &Path,
    mut hold: impl FnMut(&str, u64, &str, &str) -> bool,
) -> Result<(usize, Vec<Staged>)> {
    let mut data = archive::open(pair)?;
    let jp = data.langs.get("jp").ok_or("這個遊戲資源沒有 jp 語言。")?;
    let others: HashSet<_> = data
        .langs
        .iter()
        .filter(|(l, _)| l.as_str() != "jp")
        .flat_map(|(_, t)| t.values().copied())
        .collect();
    let mut new = Vec::new();
    let mut cache: HashMap<&str, usize> = HashMap::new();
    let mut edits = Vec::new();
    let mut held = 0;
    let mut tables: Vec<_> = jp.iter().collect();
    tables.sort_by(|a, b| a.0.cmp(b.0));
    for (name, &table) in tables {
        let Some(values) = share.tables.get(name) else {
            continue;
        };
        let mut rows = archive::rows(&data.table, table)?;
        rows.sort_by_key(|row| row.key);
        for row in rows {
            let original = data.layout.string(&data.pool, row.id)?;
            let translation = values.get(&row.key).map(String::as_str).unwrap_or("");
            if valid_text(translation) && hold(name, row.key, original, translation) {
                held += 1;
                continue;
            }
            if !valid_text(translation) || translation == original {
                continue;
            }
            if others.contains(&table) {
                return Err(format!("語言表 {name} 由多個語言共用，無法單獨替換。").into());
            }
            let id = if let Some(&id) = cache.get(translation) {
                id
            } else {
                let hash = text_hash(translation.as_bytes());
                let id = if let Some(id) = data.layout.existing(&data.pool, translation, hash)? {
                    id
                } else {
                    let id = data.layout.count + new.len();
                    new.push((translation, hash));
                    id
                };
                cache.insert(translation, id);
                id
            };
            set_word(&mut data.table, row.id_offset, id)?;
            edits.push((row.id_offset, id, translation));
        }
    }
    if edits.is_empty() && held == 0 {
        return Ok((0, vec![]));
    }
    if !new.is_empty() {
        data.pool = data.layout.rebuild(&data.pool, &new)?;
    }
    let rel = |path: &Path| -> Result<String> {
        Ok(path
            .strip_prefix(&pair.data_root)?
            .to_str()
            .ok_or("無效資產路徑")?
            .replace('\\', "/"))
    };
    let pool = rel(&pair.pool_path)?;
    let table = rel(&pair.table_path)?;
    let (pool_hash, raw) = write_readback(&stage.join(&pool), &data.pool_header, data.pool)?;
    let (table_hash, index) = write_readback(&stage.join(&table), &data.table_header, data.table)?;
    let layout = Layout::parse(&raw)?;
    for &(at, id, text) in &edits {
        if word(&index, at)? != id || layout.string(&raw, id)? != text {
            return Err("主文本回讀驗證失敗。".into());
        }
    }
    Ok((
        edits.len() + held,
        vec![
            Staged {
                relative: pool,
                original: pair.pool_sha256.clone(),
                patched: pool_hash,
            },
            Staged {
                relative: table,
                original: pair.table_sha256.clone(),
                patched: table_hash,
            },
        ],
    ))
}
