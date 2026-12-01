use super::Result;
use indexmap::IndexMap;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub(super) const SPAN: usize = 0x1018;
const PREFIX: &[u8] = b"\x01\0\0\0\x10\x10\0\0";
const POOL: &str = "raw_base_package";
const TABLE: &str = "raw_streaming_package";

pub(super) fn transform(_data: &mut [u8]) -> Result<()> {
    Err("Game archive encryption is disabled in this edition.".into())
}

pub(super) fn word(raw: &[u8], at: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(raw.get(at..at + 4).ok_or("封包資料不完整")?.try_into()?) as usize)
}
pub(super) fn long(raw: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        raw.get(at..at + 8).ok_or("封包資料不完整")?.try_into()?,
    ))
}
fn read_name(raw: &[u8], pos: &mut usize) -> Result<String> {
    let size = word(raw, *pos)?;
    *pos += 4;
    let s = raw
        .get(*pos..*pos + size)
        .ok_or("Invalid archive name length")?;
    if s.is_empty() || size > 255 || !s.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') {
        return Err("Invalid archive name".into());
    }
    *pos += size;
    Ok(std::str::from_utf8(s)?.to_owned())
}
type Directory = IndexMap<String, usize>;
fn directory(raw: &[u8], pos: &mut usize) -> Result<Directory> {
    let count = word(raw, *pos)?;
    *pos += 4;
    if count > (raw.len() - *pos) / 9 {
        return Err("Invalid archive directory count".into());
    }
    let mut entries = IndexMap::with_capacity(count);
    for _ in 0..count {
        let key = read_name(raw, pos)?;
        let target = word(raw, *pos)?
            .checked_sub(SPAN)
            .ok_or("Invalid directory offset")?;
        if target + 12 > raw.len() || entries.insert(key, target).is_some() {
            return Err("Invalid directory entry".into());
        }
        *pos += 4;
    }
    Ok(entries)
}
pub(super) type Locales = IndexMap<String, Directory>;
pub(super) fn locales(raw: &[u8]) -> Result<Locales> {
    let mut pos = 0;
    let globals = directory(raw, &mut pos)?;
    let count = word(raw, pos)?;
    pos += 4;
    if !(1..=64).contains(&count) {
        return Err("No supported language directory found".into());
    }
    let mut langs = IndexMap::with_capacity(count);
    for _ in 0..count {
        let name = read_name(raw, &mut pos)?;
        if langs.insert(name, directory(raw, &mut pos)?).is_some() {
            return Err("Duplicate language".into());
        }
    }
    if langs.values().all(Directory::is_empty)
        || globals
            .values()
            .chain(langs.values().flat_map(|d| d.values()))
            .min()
            != Some(&pos)
    {
        return Err("Unexpected language directory length".into());
    }
    Ok(langs)
}
pub(super) struct Row {
    pub key: u64,
    pub id: usize,
    pub id_offset: usize,
}

pub(super) fn rows(raw: &[u8], start: usize) -> Result<Vec<Row>> {
    let end = start + 4 + word(raw, start)?;
    let nbytes = word(raw, start + 36)?;
    let count = nbytes / 12;
    let keys = end
        .checked_sub(count * 8 + nbytes)
        .ok_or("Invalid localized table length")?;
    if raw.get(start + 4..start + 12) != Some(b"LRGB1001")
        || nbytes % 12 != 0
        || end > raw.len()
        || keys < start + 40
    {
        return Err(format!("Invalid localized table length at {start}").into());
    }
    let mut result = Vec::with_capacity(count);
    let mut seen = HashSet::with_capacity(count);
    for i in 0..count {
        let at = end - nbytes + 12 * i;
        let key = long(raw, at)?;
        if long(raw, keys + 8 * i)? != key || !seen.insert(key) {
            return Err(format!("Invalid localized key {key} at {start}").into());
        }
        result.push(Row {
            key,
            id: word(raw, at + 8)?,
            id_offset: at + 8,
        });
    }
    Ok(result)
}

#[derive(Clone, Debug)]
pub struct Pair {
    pub data_root: PathBuf,
    pub pool_path: PathBuf,
    pub table_path: PathBuf,
    pub locales: Vec<String>,
    pub build: String,
    pub pool_sha256: String,
    pub table_sha256: String,
    pool_source: PathBuf,
    table_source: PathBuf,
}
pub(super) struct Archive {
    pub pool: Vec<u8>,
    pub table: Vec<u8>,
    pub layout: super::pool::Layout,
    pub langs: Locales,
    pub pool_header: Vec<u8>,
    pub table_header: Vec<u8>,
}
pub(super) fn decode(_path: &Path, _expected: Option<&str>) -> Result<(Vec<u8>, Vec<u8>, String)> {
    Err("Game archive encryption is disabled in this edition.".into())
}
pub(super) fn open(pair: &Pair) -> Result<Archive> {
    let (pool_header, pool, _) = decode(&pair.pool_source, Some(&pair.pool_sha256))?;
    let (table_header, table, _) = decode(&pair.table_source, Some(&pair.table_sha256))?;
    let layout = super::pool::Layout::parse(&pool)?;
    let langs = locales(&table)?;
    if !langs.keys().eq(pair.locales.iter()) {
        return Err("Language directory changed after scanning".into());
    }
    // Scan validated the keys and string ID bounds of these exact file hashes.
    Ok(Archive {
        pool_header,
        pool,
        table_header,
        table,
        langs,
        layout,
    })
}
fn paths(dir: &Path) -> Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.map(|f| f.path()).map_err(Into::into))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}
fn resources(path: &Path) -> Result<Vec<PathBuf>> {
    if path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(".res"))
        || path.join(POOL).is_dir()
    {
        return Ok(vec![path.into()]);
    }
    let mut children: Vec<_> = paths(path)?
        .into_iter()
        .filter(|p| {
            p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                let s = s.to_ascii_lowercase();
                s.starts_with("azurpromilia") && s.ends_with("_data")
            })
        })
        .collect();
    children.sort();
    Ok(std::iter::once(path.to_owned())
        .chain(children)
        .flat_map(|p| [p.join(".res"), p.join("StreamingAssets/.res")])
        .filter(|p| p.is_dir())
        .collect())
}
fn builds(root: &Path, package: &str) -> Result<BTreeSet<String>> {
    let dir = root.join(package);
    let prefix = format!("0release_{package}_");
    let mut builds = BTreeSet::new();
    for folder in [dir.join("ManifestFiles"), dir] {
        for path in paths(&folder)? {
            if let Some(v) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix(&prefix))
                .and_then(|s| s.strip_suffix(".bytes"))
            {
                builds.insert(v.to_owned());
            }
        }
    }
    Ok(builds)
}
struct Candidate<T> {
    path: PathBuf,
    source: PathBuf,
    hash: String,
    value: T,
}
fn candidates<T>(
    root: &Path,
    package: &str,
    originals: &HashMap<PathBuf, PathBuf>,
    allowed: Option<&HashSet<PathBuf>>,
    check: impl Fn(&[u8]) -> Result<()>,
    parse: impl Fn(&[u8]) -> Result<T>,
) -> Result<Vec<Candidate<T>>> {
    let dir = root.join(package);
    let mut all = paths(&dir)?;
    all.extend(paths(&dir.join("BundleFiles"))?);
    all.sort();
    let mut found = Vec::new();
    for path in all {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("r"))
            || !path.is_file()
            || allowed.is_some_and(|a| !a.contains(&path))
        {
            continue;
        }
        let source = originals.get(&path).unwrap_or(&path);
        let mut f = File::open(source)?;
        let mut prefix = [0u8; 8];
        if f.read(&mut prefix)? != 8 || prefix != PREFIX {
            continue;
        }
        f.seek(SeekFrom::Start(SPAN as u64))?;
        let mut sample = [0; 264];
        let n = f.read(&mut sample)?;
        transform(&mut sample[..n])?;
        if check(&sample[..n]).is_err() {
            continue;
        }
        let (.., raw, hash) = match decode(source, None) {
            Ok(r) => r,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() != std::io::ErrorKind::UnexpectedEof) =>
            {
                return Err(e)
            }
            Err(_) => continue,
        };
        if let Ok(value) = parse(&raw) {
            found.push(Candidate {
                source: source.clone(),
                path,
                hash,
                value,
            });
        }
    }
    Ok(found)
}
pub fn discover(
    root: &Path,
    originals: &HashMap<PathBuf, PathBuf>,
    allowed: Option<&HashSet<PathBuf>>,
) -> Result<Vec<Pair>> {
    let root = dunce::canonicalize(root)?;
    for dir in resources(&root)? {
        let tables = candidates(
            &dir,
            TABLE,
            originals,
            allowed,
            |s| {
                let mut pos = if word(s, 0)? == 0 { 8 } else { 4 };
                read_name(s, &mut pos).map(|_| ())
            },
            |s| {
                let langs = locales(s)?;
                let mut max = None;
                for &offset in langs
                    .values()
                    .flat_map(|d| d.values())
                    .collect::<BTreeSet<_>>()
                {
                    for row in rows(s, offset)? {
                        max = Some(max.unwrap_or(0).max(row.id));
                    }
                }
                Ok((langs.into_keys().collect::<Vec<_>>(), max))
            },
        )?;
        if tables.is_empty() {
            continue;
        }
        let pools = candidates(
            &dir,
            POOL,
            originals,
            allowed,
            |s| super::pool::Layout::header(s).map(|_| ()),
            |s| super::pool::Layout::parse(s).map(|p| p.count),
        )?;
        let t = builds(&dir, TABLE)?;
        let p = builds(&dir, POOL)?;
        let shared: Vec<_> = t.intersection(&p).collect();
        if !t.is_empty() && !p.is_empty() && shared.is_empty() {
            continue;
        }
        let build = if shared.len() == 1 {
            shared[0].clone()
        } else {
            String::new()
        };
        let base = dir.parent().ok_or("找不到遊戲資料夾")?;
        let data_root = if base
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("StreamingAssets"))
        {
            base.parent().ok_or("找不到遊戲資料夾")?
        } else {
            base
        };
        let mut pairs = Vec::new();
        for table in &tables {
            for pool in &pools {
                if table.value.1.is_none_or(|i| i < pool.value) {
                    pairs.push(Pair {
                        data_root: data_root.into(),
                        pool_path: pool.path.clone(),
                        table_path: table.path.clone(),
                        pool_source: pool.source.clone(),
                        table_source: table.source.clone(),
                        pool_sha256: pool.hash.clone(),
                        table_sha256: table.hash.clone(),
                        locales: table.value.0.clone(),
                        build: build.clone(),
                    });
                }
            }
        }
        if !pairs.is_empty() {
            return Ok(pairs);
        }
    }
    Ok(vec![])
}
pub fn scan(root: &Path, locale: &str, allowed: Option<&HashSet<PathBuf>>) -> Result<Pair> {
    let mut pairs = discover(root, &HashMap::new(), allowed)?;
    if pairs.is_empty() {
        return Err("找不到支援的字串池與語言索引組合。".into());
    }
    if pairs.len() != 1 {
        return Err("找到多組可能的字串池與語言索引，請選擇只有同一版本資源的資料夾。".into());
    }
    let pair = pairs.pop().unwrap();
    if !pair.locales.iter().any(|l| l == locale) {
        return Err(format!("這個遊戲資源沒有 {locale} 語言。").into());
    }
    Ok(pair)
}
