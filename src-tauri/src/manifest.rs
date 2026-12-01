use crate::game::{self, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub const DEFAULT: &str = "default_package";
pub const RAW: &str = "raw_base_package";
pub const TABLE: &str = "raw_streaming_package";
pub const STATIC: &str = "static_package";

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(n).ok_or("資源清單資料不完整。")?;
        self.0 = rest;
        Ok(data)
    }
    fn string(&mut self) -> Result<&'a str> {
        let n = u16::from_le_bytes(self.take(2)?.try_into()?) as usize;
        Ok(std::str::from_utf8(self.take(n)?)?)
    }
    fn table(&mut self, width: usize) -> Result<&'a [u8]> {
        let n = u32::from_le_bytes(self.take(4)?.try_into()?) as usize;
        self.take(n.checked_mul(width).ok_or("資源清單資料不完整。")?)
    }
}
fn ui32(data: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(data[i..i + 4].try_into().unwrap())
}
fn ui64(data: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(data[i..i + 8].try_into().unwrap())
}
fn decode(mut n: u64) -> String {
    let digits = b" 0123456789abcdefghijklmnopqrstuvwxyz.";
    let mut out = Vec::new();
    while n > 0 {
        out.push(digits[(n % 38) as usize]);
        n /= 38;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}
struct Pack {
    size: u64,
    crc: u32,
    segments: Vec<(usize, u64, u64, u32)>,
}
pub struct Manifest {
    pub version: u64,
    pub fingerprint: String,
    pub assets: Vec<(u32, u32)>,
    names: Vec<String>,
    owners: Vec<usize>,
    packs: BTreeMap<String, Pack>,
}
impl Manifest {
    pub fn load(base: &Path, package: &str) -> Result<Option<Self>> {
        let Some((version, path)) = game::latest(base, package) else {
            return Ok(None);
        };
        let marker = path.with_extension("version");
        if marker.try_exists()?
            && fs::read_to_string(&marker)?
                .trim()
                .trim_start_matches('\u{feff}')
                .parse::<u64>()
                .ok()
                != Some(version)
        {
            return Err(format!("資源版本標記與清單不符：{}", marker.display()).into());
        }
        let data = fs::read(&path)?;
        let fingerprint = game::md5_bytes(&data)?;
        let hash = path.with_extension("hash");
        if hash.is_file() && fs::read_to_string(hash)?.trim().to_ascii_lowercase() != fingerprint {
            return Err(format!(
                "資源清單驗證失敗：{}",
                path.file_name().unwrap().to_string_lossy()
            )
            .into());
        }
        let mut r = Cursor(&data);
        if r.take(4)? != b"OOY\0" || r.string()? != "2.3.1" {
            return Err(format!("不支援的資源清單格式：{}", path.display()).into());
        }
        r.take(11)?;
        r.string()?;
        if r.string()? != package || r.string()? != version.to_string() {
            return Err("資源清單的套件或版本不符。".into());
        }
        r.string()?;
        let assets = r
            .table(24)?
            .chunks_exact(24)
            .map(|s| (ui32(s, 0), ui32(s, 4)))
            .collect();
        r.table(4)?;
        let bundles = r.table(56)?;
        r.table(4)?;
        r.table(16)?;
        let mut names = Vec::new();
        let mut packs = BTreeMap::new();
        for row in r.table(48)?.chunks_exact(48) {
            let name = decode(ui64(row, 0)) + &decode(ui64(row, 8));
            if !is_pack(&name) || packs.contains_key(&name) {
                return Err("資源清單的封包資料不正確。".into());
            }
            names.push(name.clone());
            packs.insert(
                name,
                Pack {
                    size: ui64(row, 32),
                    crc: ui32(row, 44),
                    segments: vec![],
                },
            );
        }
        if !r.0.is_empty() {
            return Err("資源清單包含額外資料。".into());
        }
        let mut owners = Vec::with_capacity(bundles.len() / 56);
        for (i, row) in bundles.chunks_exact(56).enumerate() {
            let owner = ui32(row, 32) as usize;
            let name = names.get(owner).ok_or("清單內的封包索引無效。")?;
            packs.get_mut(name).unwrap().segments.push((
                i,
                ui64(row, 36),
                ui64(row, 0),
                ui32(row, 8),
            ));
            owners.push(owner);
        }
        Ok(Some(Self {
            version,
            fingerprint,
            assets,
            names,
            owners,
            packs,
        }))
    }
    pub fn owns(&self, n: &str) -> bool {
        self.packs.contains_key(n)
    }
    pub fn owner(&self, bundle: u32) -> Result<&str> {
        let i = *self
            .owners
            .get(bundle as usize)
            .ok_or("清單內的資產區段索引無效。")?;
        Ok(&self.names[i])
    }
    fn verify(&self, source: &Path, name: &str) -> Result<()> {
        let pack = self.packs.get(name).ok_or("找不到對應的本機資源清單項目")?;
        let data = fs::read(source)?;
        if data.len() as u64 != pack.size || crc32fast::hash(&data) != pack.crc {
            return Err(format!(
                "原始封包與目前的遊戲資源清單不符。\n{name}（{}）：大小或整包 CRC32 驗證失敗",
                self.version
            )
            .into());
        }
        for &(i, offset, len, crc) in &pack.segments {
            let end = offset.checked_add(len).ok_or("分段長度不正確")?;
            let bytes = data.get(usize::try_from(offset)?..usize::try_from(end)?);
            if bytes.map(crc32fast::hash) != Some(crc) {
                return Err(format!("{name}：分段 {i} 校驗失敗").into());
            }
        }
        Ok(())
    }
}
pub fn is_pack(name: &str) -> bool {
    name.strip_suffix(".r").is_some_and(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}
pub fn local_files(base: &Path, package: &str) -> Result<BTreeSet<PathBuf>> {
    let folder = base.join(".res").join(package);
    let mut files = BTreeSet::new();
    for dir in [folder.join("BundleFiles"), folder] {
        if !dir.is_dir() {
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if is_pack(&entry.file_name().to_string_lossy()) && entry.path().is_file() {
                files.insert(entry.path());
            }
        }
    }
    Ok(files)
}
pub fn rel(root: &Path, path: &Path) -> Result<String> {
    Ok(path
        .strip_prefix(root)?
        .to_string_lossy()
        .replace('\\', "/"))
}
pub fn listed_files(
    base: &Path,
    package: &str,
    manifest: Option<&Manifest>,
) -> Result<BTreeSet<PathBuf>> {
    let mut files = local_files(base, package)?;
    if let Some(manifest) = manifest {
        files.retain(|p| manifest.owns(&p.file_name().unwrap().to_string_lossy()));
    }
    Ok(files)
}
#[derive(Default)]
pub struct Catalog {
    pub update: BTreeMap<String, Manifest>,
    pub builtin: BTreeMap<String, Manifest>,
}
impl Catalog {
    pub fn read(root: &Path, progress: &dyn Fn(&str)) -> Result<Self> {
        let mut out = Self::default();
        for p in game::PACKAGES {
            if let Some(m) = Manifest::load(root, p)? {
                progress(&format!("已核對 {p} 資源清單 {}…", m.version));
                out.update.insert(p.into(), m);
            }
            if let Some(m) = Manifest::load(&root.join("StreamingAssets"), p)? {
                out.builtin.insert(p.into(), m);
            }
        }
        Ok(out)
    }
    pub fn inventory(&self, root: &Path) -> Result<BTreeSet<String>> {
        let mut files = BTreeSet::new();
        for (manifests, base) in [
            (&self.update, root.to_owned()),
            (&self.builtin, root.join("StreamingAssets")),
        ] {
            for package in game::PACKAGES {
                for path in listed_files(&base, package, manifests.get(package))? {
                    files.insert(rel(root, &path)?);
                }
            }
        }
        Ok(files)
    }
    pub fn fingerprints(&self) -> BTreeMap<String, &str> {
        self.update
            .iter()
            .map(|(k, v)| (k.clone(), v.fingerprint.as_str()))
            .chain(
                self.builtin
                    .iter()
                    .map(|(k, v)| (format!("builtin/{k}"), v.fingerprint.as_str())),
            )
            .collect()
    }
    /// Checks that `source` is the stock pack the manifest lists for `relative`.
    pub fn verify(&self, root: &Path, relative: &str, source: &Path) -> Result<()> {
        if !relative.ends_with(".r") {
            return Ok(());
        }
        let (builtin, s) = relative
            .strip_prefix("StreamingAssets/")
            .map_or((false, relative), |s| (true, s));
        let (package, file) = s
            .strip_prefix(".res/")
            .and_then(|s| s.split_once('/'))
            .ok_or("清單封包路徑錯誤")?;
        let name = file.rsplit('/').next().ok_or("清單封包路徑錯誤")?;
        let owner = (if builtin { &self.builtin } else { &self.update })
            .get(package)
            .ok_or_else(|| format!("{name}：找不到對應的本機資源清單項目"))?;
        owner.verify(source, name)?;
        if builtin {
            let base = root.join(".res").join(package);
            if let Some(update) = self.update.get(package).filter(|m| m.owns(name)) {
                if !base.join(name).is_file() && !base.join("BundleFiles").join(name).is_file() {
                    update.verify(source, name)?;
                }
            }
        }
        Ok(())
    }
}
