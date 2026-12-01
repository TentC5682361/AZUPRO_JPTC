use super::{archive, blank, csv_check::CheckedCsv, Pair, Result, Tables};
use indexmap::IndexMap;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};
use zip::ZipArchive;

pub type Texts = IndexMap<String, String>;
pub type Assets = IndexMap<String, Texts>;
pub type Fonts = IndexMap<String, Vec<u8>>;
#[derive(Debug)]
pub struct Share {
    pub build: String,
    pub resource_version: Option<u64>,
    pub count: usize,
    pub tables: Tables,
    pub assets: Assets,
    pub fonts: Fonts,
}
const RAW_LIMIT: u64 = 256 * 1024 * 1024;
const SHARE_LIMIT: u64 = 64 * 1024 * 1024;
const FORMAT: &str = "APTextBridge/TW-ZSTD/2";
const OLD_FORMAT: &str = "APTextBridge/TW-ZSTD/1";
const SLOTS: [&str; 5] = [
    "update_labels",
    "builtin_labels",
    "update_startup",
    "builtin_startup",
    "resources",
];
fn name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
fn key(s: &str) -> Option<u64> {
    if s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        u64::from_str_radix(s, 16).ok()
    } else {
        None
    }
}
fn put_main(share: &mut Share, table: &str, id: u64, value: &str) -> bool {
    let entries = match share.tables.get_mut(table) {
        Some(entries) => entries,
        None => share.tables.entry(table.to_owned()).or_default(),
    };
    let old = entries.insert(id, value.to_owned());
    share.count += 1;
    old.is_none()
}
fn base_share(build: &str) -> Share {
    Share {
        build: build.into(),
        resource_version: None,
        count: 0,
        tables: IndexMap::new(),
        assets: Assets::new(),
        fonts: Fonts::new(),
    }
}
fn build(meta: &Value) -> Option<&str> {
    meta["build"].as_str().filter(|s| s.chars().count() <= 80)
}
fn resource_version(meta: &Value) -> Result<Option<u64>> {
    match meta.get("resource_version") {
        Some(v) => Ok(Some(v.as_u64().ok_or("台服資源版本欄位不正確。")?)),
        None => Ok(build(meta).and_then(|s| s.parse().ok())),
    }
}
fn zip_metadata(zip: &mut ZipArchive<File>) -> Result<Value> {
    let file = zip.by_name("metadata.json")?;
    if file.size() > 16384 {
        return Err("分享檔超出支援大小。".into());
    }
    Ok(serde_json::from_reader(file.take(16385))?)
}
fn bin_metadata(reader: &mut impl BufRead) -> Result<Value> {
    let mut header = Vec::new();
    reader.take(4096).read_until(b'\n', &mut header)?;
    if !header.ends_with(b"\n") {
        return Err("資源包標頭不完整。".into());
    }
    let meta: Value = serde_json::from_slice(&header)?;
    if !matches!(meta["format"].as_str(), Some(FORMAT | OLD_FORMAT))
        || meta["region"] != "TW"
        || meta["locale"] != "cht"
    {
        return Err("請選擇台服繁體中文資源包。".into());
    }
    Ok(meta)
}
pub fn installed_version(path: &Path) -> Result<Option<u64>> {
    let file = File::open(path)?;
    if file.metadata()?.len() > SHARE_LIMIT {
        return Err("資源包超過檔案大小上限。".into());
    }
    let meta = if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
    {
        let meta = zip_metadata(&mut ZipArchive::new(file)?)?;
        if meta["format"] != "APTextBridge/1" || meta["region"] != "TW" || meta["locale"] != "cht" {
            return Err("請選擇台服繁體中文資源包。".into());
        }
        meta
    } else {
        return bin_version(file);
    };
    resource_version(&meta)
}
pub fn bin_version(reader: impl Read) -> Result<Option<u64>> {
    let mut decoder = zstd::stream::read::Decoder::new(reader)?;
    decoder.window_log_max(28)?;
    resource_version(&bin_metadata(&mut BufReader::new(decoder))?)
}
fn read_zip(path: &Path) -> Result<Share> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    if zip.len() != 2
        || zip.index_for_name("metadata.json").is_none()
        || zip.index_for_name("text.csv").is_none()
    {
        return Err("分享 ZIP 應包含 metadata.json 與 text.csv。".into());
    }
    let meta = zip_metadata(&mut zip)?;
    if meta["format"] != "APTextBridge/1" {
        return Err("無法辨識分享檔版本。".into());
    }
    let version = build(&meta).ok_or("分享檔版本或地區資料無效。")?;
    if !matches!(meta["region"].as_str(), Some("TW" | "JP" | "unknown")) {
        return Err("分享檔版本或地區資料無效。".into());
    }
    if !meta["locale"].as_str().is_some_and(name) {
        return Err("分享檔語言無效。".into());
    }
    let mut share = base_share(version);
    share.resource_version = resource_version(&meta)?;
    let file = zip.by_name("text.csv")?;
    if file.size() > RAW_LIMIT {
        return Err("分享檔超出支援大小。".into());
    }
    let mut csv = csv::ReaderBuilder::new().from_reader(CheckedCsv::new(file.take(RAW_LIMIT + 1)));
    if !csv.headers()?.iter().eq(["table", "text_key", "text"]) {
        return Err("分享檔欄位不符。".into());
    }
    for rec in csv.records() {
        let r = rec?;
        let id = key(&r[1]);
        if !name(&r[0]) || id.is_none() || r[2].contains('\0') {
            return Err(format!(
                "分享檔第 {} 行無效。",
                r.position().map(|p| p.line()).unwrap_or(0)
            )
            .into());
        }
        if !put_main(&mut share, &r[0], id.unwrap(), &r[2]) {
            return Err(format!("分享檔有重複 ID：{}/{}", &r[0], &r[1]).into());
        }
    }
    if meta["rows"].as_u64() != Some(share.count as u64) {
        return Err("分享檔文字筆數與中繼資料不符。".into());
    }
    if meta["region"] != "TW" || meta["locale"] != "cht" {
        return Err("請選擇台服繁體中文資源包。".into());
    }
    Ok(share)
}
pub fn load_share(path: &Path) -> Result<Share> {
    if fs::metadata(path)?.len() > SHARE_LIMIT {
        return Err("資源包超過檔案大小上限。".into());
    }
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
    {
        return read_zip(path);
    }
    let frame = fs::read(path)?;
    let size = zstd::zstd_safe::get_frame_content_size(&frame)
        .map_err(|_| "資源包標頭不完整。")?
        .filter(|s| (1..=RAW_LIMIT).contains(s))
        .ok_or("資源包的解壓縮大小超出允許範圍。")?;
    if zstd::zstd_safe::find_frame_compressed_size(&frame).map_err(|_| "資源包壓縮資料不完整。")?
        != frame.len()
    {
        return Err("資源包含有多餘的壓縮資料。".into());
    }
    let mut decoder = zstd::stream::read::Decoder::new(frame.as_slice())?;
    decoder.window_log_max(28)?;
    // Bounded streaming also validates the frame checksum when the reader reaches EOF.
    let mut reader = BufReader::new(decoder.take(size + 1));
    let meta = bin_metadata(&mut reader)?;
    let mut share = base_share(build(&meta).ok_or("資源包版本欄位不正確。")?);
    share.resource_version = resource_version(&meta)?;
    if meta["format"] == FORMAT {
        for (name, value) in meta["fonts"]
            .as_object()
            .ok_or("資源包的字型索引不正確。")?
        {
            let len = value
                .as_u64()
                .filter(|s| (1..=32 * 1024 * 1024).contains(s))
                .ok_or("資源包的字型索引不正確。")?;
            if !matches!(name.as_str(), "a00" | "b00" | "c00") {
                return Err("資源包的字型索引不正確。".into());
            }
            let mut bytes = vec![0u8; len as usize];
            reader
                .read_exact(&mut bytes)
                .map_err(|_| format!("資源包的 {name} 字型資料不完整。"))?;
            share.fonts.insert(name.clone(), bytes);
        }
    }
    let mut csv = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(CheckedCsv::new(reader));
    let mut r = csv::StringRecord::new();
    while csv.read_record(&mut r)? {
        if r.len() != 4 {
            return Err("資源包文字欄位數量無效。".into());
        }
        let (kind, section, k, value) = (&r[0], &r[1], &r[2], &r[3]);
        if k.contains('\0') || value.contains('\0') {
            return Err("資源包包含無效文字。".into());
        }
        let unique = match kind {
            "main" if name(section) && key(k).is_some() => {
                put_main(&mut share, section, key(k).unwrap(), value)
            }
            "asset" if SLOTS.contains(&section) && !k.is_empty() && k.chars().count() <= 200 => {
                share
                    .assets
                    .entry(section.to_owned())
                    .or_default()
                    .insert(k.to_owned(), value.to_owned())
                    .is_none()
            }
            _ => return Err(format!("資源包包含未知的文字欄位 {section}。").into()),
        };
        if !unique {
            return Err(format!("資源包包含重複文字鍵 {section}/{k}。").into());
        }
    }
    if csv.into_inner().inner.get_ref().limit() != 1 {
        return Err("資源包的解壓縮大小超出允許範圍。".into());
    }
    if share.count == 0 {
        return Err("資源包沒有主文本。".into());
    }
    Ok(share)
}

pub fn export_share(
    pair: &Pair,
    version: u64,
    output: &Path,
    assets: &Assets,
    fonts: &Fonts,
    confirm: impl FnOnce() -> Result<()>,
) -> Result<Share> {
    let parent = output.parent().ok_or("請選擇 .bin 輸出檔案")?;
    let mut source = tempfile::tempfile_in(parent)?;
    let font_sizes: IndexMap<_, _> = fonts
        .iter()
        .map(|(name, bytes)| (name, bytes.len()))
        .collect();
    #[derive(serde::Serialize)]
    struct Header<'a> {
        format: &'a str,
        build: &'a str,
        resource_version: u64,
        locale: &'a str,
        region: &'a str,
        fonts: IndexMap<&'a String, usize>,
    }
    serde_json::to_writer(
        &mut source,
        &Header {
            format: FORMAT,
            build: &pair.build,
            resource_version: version,
            locale: "cht",
            region: "TW",
            fonts: font_sizes,
        },
    )?;
    source.write_all(b"\n")?;
    for bytes in fonts.values() {
        source.write_all(bytes)?;
    }
    {
        let data = archive::open(pair)?;
        let langs = data.langs.get("cht").ok_or("這個遊戲資源沒有 cht 語言。")?;
        let mut csv = csv::WriterBuilder::new()
            .terminator(csv::Terminator::CRLF)
            .from_writer(&mut source);
        let mut id = String::with_capacity(16);
        for (name, &pos) in langs {
            for row in archive::rows(&data.table, pos)? {
                let value = data.layout.string(&data.pool, row.id)?;
                if !blank(value) {
                    use std::fmt::Write as _;
                    id.clear();
                    write!(&mut id, "{:016X}", row.key)?;
                    csv.write_record(["main", name, &id, value])?;
                }
            }
        }
        for (slot, entries) in assets {
            for (key, value) in entries {
                if !blank(value) {
                    csv.write_record(["asset", slot, key, value])?;
                }
            }
        }
        csv.flush()?;
    }
    let size = source.stream_position()?;
    if size > RAW_LIMIT {
        return Err("文本超出資源包大小上限。".into());
    }
    source.seek(SeekFrom::Start(0))?;
    let mut output_tmp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut encoder = zstd::stream::Encoder::new(output_tmp.as_file_mut(), zstd::zstd_safe::max_c_level())?;
        encoder.include_checksum(true)?;
        encoder.set_pledged_src_size(Some(size))?;
        std::io::copy(&mut source, &mut encoder)?;
        encoder.finish()?;
    }
    let share = load_share(output_tmp.path())?;
    if share.build != pair.build || share.resource_version != Some(version) {
        return Err("匯出的資源包版本回讀不符。".into());
    }
    confirm()?;
    output_tmp.persist(output)?;
    Ok(share)
}
