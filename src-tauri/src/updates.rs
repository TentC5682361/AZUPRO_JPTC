use crate::{
    game::{self, Region, Result},
    restore, textcore, transaction,
};
use reqwest::{blocking::Client, header, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use zip::ZipArchive;

const REPO: &str = "TentC5682361/AZUPRO_JPTC";
const PROGRAM: u64 = 462150600;
const PACK: u64 = 462980670;
// The last release before the Rust updater has no comparable product version.
const LEGACY_PROGRAM_HASH: &str =
    "a6e1b21397e95344dab286e5ebc2d3fc1b9195d498adf46ae7ed6e45b4d23f53";
const PROGRAM_LIMIT: u64 = 256 << 20;
const PACK_LIMIT: u64 = 64 << 20;

#[derive(Deserialize)]
struct Release {
    id: u64,
    draft: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    label: Option<String>,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
    updated_at: String,
}

impl Asset {
    fn hash(&self) -> Result<&str> {
        self.digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| restore::valid_hash(s))
            .ok_or("GitHub 附件缺少有效的 SHA-256。".into())
    }
    fn ext(&self) -> &str {
        self.name.rsplit_once('.').map_or("", |(_, ext)| ext)
    }
}

fn select(release: Release, program: bool) -> Result<Asset> {
    let id = if program { PROGRAM } else { PACK };
    if release.id != id || release.draft {
        return Err("GitHub Release 識別資料不符。".into());
    }
    let extensions: &[&str] = if program { &["exe", "zip"] } else { &["bin"] };
    let mut found = release.assets.into_iter().filter(|a| {
        a.state == "uploaded"
            && extensions
                .iter()
                .any(|ext| a.ext().eq_ignore_ascii_case(ext))
    });
    let asset = found.next().ok_or("Release 目前沒有對應的附件。")?;
    if found.next().is_some() {
        return Err("Release 內有多個可用附件，無法唯一確認版本。".into());
    }
    let name = &asset.name;
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| n.len() == 1 && n.bytes().all(|v| v.is_ascii_digit()))
        });
    if reserved
        || name.starts_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || "/\\:<>\"|?*".contains(c))
        || !asset
            .browser_download_url
            .starts_with(&format!("https://github.com/{REPO}/releases/download/"))
        || asset.size == 0
        || asset.size > if program { PROGRAM_LIMIT } else { PACK_LIMIT }
    {
        return Err("GitHub 附件的名稱、網址或大小無效。".into());
    }
    asset.hash()?;
    Ok(asset)
}

fn metadata(client: &Client, program: bool) -> Result<Asset> {
    let id = if program { PROGRAM } else { PACK };
    let response = client
        .get(format!("https://api.github.com/repos/{REPO}/releases/{id}"))
        .header(header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()?
        .error_for_status()?;
    select(serde_json::from_reader(response.take(2 << 20))?, program)
}

// Read just the ZIP directory and individual headers while checking a renamed archive.
struct Ranges<'a> {
    client: &'a Client,
    asset: &'a Asset,
    pos: u64,
    start: u64,
    bytes: Vec<u8>,
    requests: usize,
}
impl Seek for Ranges<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.asset.size.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
impl Read for Ranges<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.asset.size || buf.is_empty() {
            return Ok(0);
        }
        if !(self.start..self.start + self.bytes.len() as u64).contains(&self.pos) {
            self.requests += 1;
            if self.requests > 20 {
                return Err(io::Error::other("ZIP 索引過大。"));
            }
            let start = (self.pos / 65536) * 65536;
            let end = (start + 65535).min(self.asset.size - 1);
            let response = self
                .client
                .get(&self.asset.browser_download_url)
                .header(header::RANGE, format!("bytes={start}-{end}"))
                .send()
                .map_err(io::Error::other)?;
            if response.status() != StatusCode::PARTIAL_CONTENT
                || response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|s| s.to_str().ok())
                    != Some(format!("bytes {start}-{end}/{}", self.asset.size).as_str())
            {
                return Err(io::Error::other("GitHub 未提供要求的 ZIP 索引範圍。"));
            }
            self.bytes.clear();
            response
                .take(end - start + 2)
                .read_to_end(&mut self.bytes)?;
            if self.bytes.len() as u64 != end - start + 1 {
                return Err(io::Error::other("ZIP 索引下載不完整。"));
            }
            self.start = start;
        }
        let off = (self.pos - self.start) as usize;
        let n = (&self.bytes[off..]).read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

fn executable<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<usize> {
    let mut selected = None;
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i)?;
        if file.is_file() && file.name().to_ascii_lowercase().ends_with(".exe") {
            if selected.is_some() || file.size() > PROGRAM_LIMIT {
                return Err("ZIP 應只有一個程式執行檔。".into());
            }
            selected = Some(i);
        }
    }
    selected.ok_or("ZIP 缺少程式執行檔。".into())
}

fn program_state(client: &Client, asset: &Asset, exe: &Path) -> Result<(bool, String)> {
    if asset.hash()? == LEGACY_PROGRAM_HASH {
        return Ok((false, "目前程式已涵蓋此發布版本".into()));
    }
    if let Some(version) = asset.label.as_deref().and_then(parse_version) {
        let installed = product_version(exe)?;
        return Ok((
            version > installed,
            if version > installed {
                format!("有可用的程式更新（{}）", asset.label.as_deref().unwrap())
            } else {
                "已是相同或更新的程式版本".into()
            },
        ));
    }
    // GitHub can still be serving the preceding public release to a newer local build.
    let published = OffsetDateTime::parse(&asset.updated_at, &Rfc3339)?.unix_timestamp();
    if published < env!("APTEXT_BUILD_TIME").parse::<i64>()? {
        return Ok((false, "目前程式已涵蓋此發布版本".into()));
    }
    let same = if asset.ext().eq_ignore_ascii_case("exe") {
        restore::matches(exe, asset.hash()?)?
    } else {
        let mut zip = ZipArchive::new(Ranges {
            client,
            asset,
            pos: 0,
            start: 0,
            bytes: vec![],
            requests: 0,
        })?;
        let i = executable(&mut zip)?;
        let member = zip.by_index_raw(i)?;
        if fs::metadata(exe)?.len() != member.size() {
            false
        } else {
            let mut crc = crc32fast::Hasher::new();
            let mut f = File::open(exe)?;
            let mut buf = [0; 65536];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                crc.update(&buf[..n]);
            }
            crc.finalize() == member.crc32()
        }
    };
    Ok((
        !same,
        if same {
            "與發布程式相同"
        } else {
            "有可用的程式更新"
        }
        .into(),
    ))
}

fn parse_version(text: &str) -> Option<[u16; 4]> {
    let text = text.trim().trim_start_matches('v');
    let parts: Vec<_> = text.split('.').collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let mut version = [0; 4];
    for (part, digit) in parts.iter().zip(&mut version) {
        *digit = part.parse().ok()?;
    }
    Some(version)
}

fn product_version(exe: &Path) -> Result<[u16; 4]> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FFI_SIGNATURE,
        VS_FIXEDFILEINFO,
    };
    let name: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let size = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), ptr::null_mut()) };
    if size == 0 {
        return Err("無法辨識程式的 Windows 產品版本。".into());
    }
    let mut data = vec![0u8; size as usize];
    let mut block = ptr::null_mut();
    let mut len = 0;
    // The queried root points into data and stays valid until the version fields are copied.
    let ok = unsafe {
        GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) != 0
            && VerQueryValueW(
                data.as_ptr().cast(),
                windows_sys::core::w!("\\"),
                &mut block,
                &mut len,
            ) != 0
    };
    if !ok || block.is_null() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
        return Err("程式版本資料不完整。".into());
    }
    let info = unsafe { block.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if info.dwSignature != VS_FFI_SIGNATURE as u32 {
        return Err("無效的程式版本資料。".into());
    }
    let hi = info.dwProductVersionMS;
    let lo = info.dwProductVersionLS;
    Ok([(hi >> 16) as u16, hi as u16, (lo >> 16) as u16, lo as u16])
}

#[derive(Serialize)]
#[serde(tag = "stage", rename_all = "lowercase")]
pub enum DownloadProgress {
    Downloading { percent: u8 },
    Verifying,
    Restarting,
}

fn download(
    client: &Client,
    asset: &Asset,
    tmp: &mut NamedTempFile,
    progress: &dyn Fn(DownloadProgress),
) -> Result<()> {
    let response = client
        .get(&asset.browser_download_url)
        .send()?
        .error_for_status()?;
    receive(response, asset, tmp, progress)
}

fn receive(
    source: impl Read,
    asset: &Asset,
    tmp: &mut NamedTempFile,
    progress: &dyn Fn(DownloadProgress),
) -> Result<()> {
    let mut response = source.take(asset.size + 1);
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    let mut size = 0;
    let mut last_percent = 0;
    progress(DownloadProgress::Downloading { percent: 0 });
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        tmp.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        size += n as u64;
        if size > asset.size {
            break;
        }
        let percent = (size * 100 / asset.size) as u8;
        if percent != last_percent {
            progress(DownloadProgress::Downloading { percent });
            last_percent = percent;
        }
    }
    if size != asset.size {
        return Err("附件大小驗證失敗，請重新檢查更新。".into());
    }
    progress(DownloadProgress::Verifying);
    if format!("{:x}", hash.finalize()) != asset.hash()? {
        return Err("附件大小或 SHA-256 驗證失敗，請重新檢查更新。".into());
    }
    tmp.as_file().sync_all()?;
    Ok(())
}

fn installed_pack(q: &Value) -> Result<Option<PathBuf>> {
    Ok(
        game::data_directory(Path::new(q["jp"].as_str().unwrap_or("")), Region::Jp)
            .map(|p| crate::game::backup_dir(&p).join("active"))
            .map(|active| -> Result<_> {
                if active.join("repair").try_exists()? {
                    return Err("請先完成上次修復，再核對備份資源包。".into());
                }
                Ok(transaction::saved_share(&active))
            })
            .transpose()?
            .flatten(),
    )
}

fn pack_state(
    q: &Value,
    hash: &str,
    release_version: impl FnOnce() -> Result<Option<u64>>,
) -> Result<(bool, String)> {
    let installed = installed_pack(q)?;
    let selected = q["share"].as_str().filter(|s| !s.is_empty()).map(Path::new);
    let local = selected.or(installed.as_deref()).filter(|p| p.is_file());
    let label = if selected.is_some() {
        "指定資源包"
    } else {
        "安裝備份"
    };
    let read_version = |p: &Path| textcore::installed_version(p).ok().flatten();
    let version = local.and_then(read_version);
    let same = match local {
        Some(p) => restore::matches(p, hash)?,
        None => false,
    };
    let published = if same { version } else { release_version()? };
    if let Some(remote) = published {
        let backup_version = installed
            .as_deref()
            .filter(|p| Some(*p) != local)
            .and_then(read_version);
        if let Some((newest, source)) = version
            .map(|n| (n, label))
            .into_iter()
            .chain(backup_version.map(|n| (n, "安裝備份")))
            .max_by_key(|(n, _)| *n)
            .filter(|(n, _)| *n > remote)
        {
            return Ok((
                false,
                format!("{source} {newest} 高於發布版本 {remote}，已略過更新"),
            ));
        }
    }
    let display = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_else(|| "未知".into());
    if same {
        return Ok((
            false,
            format!("{label} {}，與發布資源包相同", display(version)),
        ));
    }
    let detail = if local.is_some() {
        format!(
            "{label} {}，發布版本 {}（{}）",
            display(version),
            display(published),
            if version.is_some() && version == published {
                "同版號，內容不同"
            } else {
                "內容不同"
            }
        )
    } else {
        format!("發布版本 {}，本機尚無可比對的資源包", display(published))
    };
    Ok((true, detail))
}

pub fn run(
    q: &Value,
    exe: &Path,
    log: &dyn Fn(&str),
    progress: &dyn Fn(DownloadProgress),
) -> Result<Value> {
    let home = exe.parent().ok_or("找不到工具資料夾。")?;
    let program = match q["kind"].as_str() {
        Some("program") => true,
        Some("pack") => false,
        _ => return Err("未知的更新類型。".into()),
    };
    let client = Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(150))
        .connect_timeout(Duration::from_secs(12))
        .user_agent("APTextBridge/".to_owned() + env!("CARGO_PKG_VERSION"))
        .build()?;
    let asset = metadata(&client, program)?;
    let hash = asset.hash()?;
    let (available, detail) = if program {
        program_state(&client, &asset, exe)?
    } else {
        pack_state(q, hash, || {
            let response = client
                .get(&asset.browser_download_url)
                .header(header::RANGE, "bytes=0-262143")
                .send()?
                .error_for_status()?;
            textcore::bin_version(response.take(262144))
        })?
    };
    let mut result = json!({"id":asset.id,"name":asset.name,"url":asset.browser_download_url,"hash":hash,"available":available,"detail":detail});
    if q["action"] == "check_update" {
        if program {
            if let Err(e) = crate::config::checked(home, OffsetDateTime::now_utc().unix_timestamp())
            {
                result["scheduleWarning"] = json!(format!("無法儲存上次程式更新檢查時間：{e}"));
            }
        }
        return Ok(result);
    }
    if q["action"] != "download_update"
        || q["id"].as_u64() != Some(asset.id)
        || q["hash"].as_str() != Some(hash)
    {
        return Err("發布附件已變更，請重新檢查更新。".into());
    }
    if !available {
        if !program {
            return Ok(result);
        }
        return Err(detail.into());
    }
    log(&format!("正在下載並驗證 {}…", asset.name));
    if program {
        let work = tempfile::tempdir_in(home)?;
        let mut tmp = NamedTempFile::new_in(work.path())?;
        download(&client, &asset, &mut tmp, progress)?;
        let candidate = work.path().join("update.exe");
        if asset.ext().eq_ignore_ascii_case("zip") {
            let mut zip = ZipArchive::new(File::open(tmp.path())?)?;
            let i = executable(&mut zip)?;
            let mut member = zip.by_index(i)?;
            let mut out = File::create(&candidate)?;
            let expected = member.size();
            if io::copy(&mut (&mut member).take(PROGRAM_LIMIT + 1), &mut out)? != expected {
                return Err("ZIP 執行檔不完整。".into());
            }
            out.sync_all()?;
        } else {
            tmp.persist(&candidate)?;
        }
        let candidate_version = product_version(&candidate)?;
        if candidate_version < product_version(exe)? {
            return Err("發布附件內的程式版本較舊，已保留目前程式。".into());
        }
        if asset
            .label
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|v| v != candidate_version)
        {
            return Err("附件的程式版本與發布標示不符。".into());
        }
        progress(DownloadProgress::Restarting);
        replace_and_launch(exe, &candidate)?;
        result["restart"] = json!(true);
    } else {
        let dir = home.join("downloads").join(hash);
        fs::create_dir_all(&dir)?;
        let dest = dir.join(&asset.name);
        if !restore::matches(&dest, hash)? {
            let mut tmp = tempfile::Builder::new().suffix(".bin").tempfile_in(&dir)?;
            download(&client, &asset, &mut tmp, progress)?;
            textcore::load_share(tmp.path())?;
            tmp.persist(&dest)?;
        }
        result["path"] = json!(dest);
        result["version"] = json!(textcore::installed_version(&dest)?);
    }
    Ok(result)
}

fn replace_and_launch(exe: &Path, candidate: &Path) -> Result<()> {
    let home = exe.parent().ok_or("找不到工具資料夾。")?;
    let original = NamedTempFile::new_in(home)?;
    fs::copy(exe, original.path())?;
    if let Err(e) = self_replace::self_replace(candidate) {
        if !exe.try_exists()? {
            original.persist(exe)?;
        }
        return Err(e.into());
    }
    if let Err(e) = std::process::Command::new(exe).current_dir(home).spawn() {
        // The running image has already been renamed by self-replace. Restore using the original path.
        original.persist(exe)?;
        return Err(format!("無法啟動新版，已復原原本程式：{e}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_updates_respect_selected_and_installed_versions() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let jp = temp.path().join("AzurPromiliaJP_Data");
        let active = crate::game::backup_dir(&jp).join("active");
        fs::create_dir_all(&jp)?;
        fs::create_dir_all(&active)?;
        fs::write(active.join("patch.json"), "[]")?;
        let pack = |path: &Path, version: u64| -> Result<()> {
            let meta = json!({"format":"APTextBridge/TW-ZSTD/2","region":"TW","locale":"cht","resource_version":version});
            fs::write(path, zstd::encode_all(format!("{meta}\n").as_bytes(), 1)?)?;
            Ok(())
        };
        let installed = active.join("share.bin");
        let selected = temp.path().join("custom.bin");
        let mut q = json!({"jp":jp,"share":selected});
        let other_hash = "ab".repeat(32);
        pack(&selected, 8)?;
        pack(&installed, 10)?;
        let check = |q: &Value, remote| pack_state(q, &other_hash, || Ok(Some(remote)));
        let (available, detail) = check(&q, 9)?;
        assert!(!available && detail.contains("安裝備份 10"));
        assert!(check(&q, 11)?.0);
        let selected_hash = restore::current(&selected)?.unwrap();
        assert!(!pack_state(&q, &selected_hash, || panic!("identical pack"))?.0);
        pack(&selected, 12)?;
        let (available, detail) = check(&q, 11)?;
        assert!(!available && detail.contains("指定資源包 12"));
        q["share"] = json!("");
        assert!(!check(&q, 9)?.0);
        let (available, detail) = check(&q, 10)?;
        assert!(available && detail.contains("同版號，內容不同"));
        let installed_hash = restore::current(&installed)?.unwrap();
        assert!(!pack_state(&q, &installed_hash, || panic!("identical pack"))?.0);
        Ok(())
    }

    fn asset(name: &str) -> Value {
        json!({"id":17, "name":name, "state":"uploaded", "size":73, "updated_at":"2025-01-01T00:00:00Z",
            "digest":format!("sha256:{}", "ab".repeat(32)), "browser_download_url":format!("https://github.com/{REPO}/releases/download/renamed/{name}")})
    }

    #[test]
    fn download_progress_counts_received_bytes_and_checks_integrity() -> Result<()> {
        let bytes = vec![42; 4 * 65536];
        let mut release: Asset = serde_json::from_value(asset("update.zip"))?;
        release.size = bytes.len() as u64;
        release.digest = Some(format!("sha256:{:x}", Sha256::digest(&bytes)));
        let events = std::cell::RefCell::new(Vec::new());
        let record = |event| events.borrow_mut().push(json!(event));
        receive(&bytes[..], &release, &mut NamedTempFile::new()?, &record)?;
        let mut expected = [0, 25, 50, 75, 100]
            .map(|n| json!({"stage":"downloading","percent":n}))
            .to_vec();
        expected.push(json!({"stage":"verifying"}));
        assert_eq!(*events.borrow(), expected);
        for damaged in [
            vec![42; bytes.len() - 1],
            vec![42; bytes.len() + 1],
            vec![0; bytes.len()],
        ] {
            assert!(receive(&damaged[..], &release, &mut NamedTempFile::new()?, &|_| {}).is_err());
        }
        Ok(())
    }

    #[test]
    fn selects_renamed_unique_release_attachment() {
        let pack = |assets| {
            serde_json::from_value(json!({"id":PACK,"draft":false,"assets":assets})).unwrap()
        };
        assert_eq!(
            select(pack(vec![asset("notes.txt"), asset("renamed.BIN")]), false)
                .unwrap()
                .name,
            "renamed.BIN"
        );
        assert!(select(pack(vec![asset("a.bin"), asset("b.bin")]), false).is_err());
        assert!(select(pack(vec![asset("CON.bin")]), false).is_err());
        assert!(select(pack(vec![asset("a.exe")]), true).is_err());
        let mut missing = asset("a.bin");
        missing["digest"] = Value::Null;
        assert!(select(pack(vec![missing]), false).is_err());
        assert_eq!(parse_version("v0.12.3"), Some([0, 12, 3, 0]));
        assert!(parse_version("v0.12.3-beta").is_none());
    }

    #[test]
    fn rejects_zip_with_multiple_executables() -> Result<()> {
        for (names, accepted) in [
            (vec!["docs/readme", "portable/program.EXE"], true),
            (vec!["program.exe", "old.exe"], false),
            (vec!["readme"], false),
        ] {
            let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            for name in names {
                zip.start_file(name, zip::write::SimpleFileOptions::default())?;
                zip.write_all(b"fixture")?;
            }
            assert_eq!(
                executable(&mut ZipArchive::new(zip.finish()?)?).is_ok(),
                accepted
            );
        }
        Ok(())
    }

    // Only a copied test binary is ever replaced. The parent also tests rollback after CreateProcess fails.
    #[test]
    fn replace_relaunch_and_recover() -> Result<()> {
        use std::process::Command;
        let current = std::env::current_exe()?;
        if let Some(candidate) = std::env::var_os("APTEXT_TEST_REPLACE_CANDIDATE") {
            let candidate = PathBuf::from(candidate);
            assert_eq!(
                current.file_name(),
                Some(std::ffi::OsStr::new("bridge-test.exe"))
            );
            assert_eq!(current.parent(), candidate.parent());
            let result = replace_and_launch(&current, &candidate);
            if candidate.extension().is_some_and(|ext| ext == "invalid") {
                assert!(result.is_err());
            } else {
                result?;
            }
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("probe.rs");
        fs::write(
            &source,
            r#"fn main(){std::fs::write("started", std::env::current_exe().unwrap().to_str().unwrap()).unwrap();}"#,
        )?;
        let good = dir.path().join("probe.exe");
        assert!(Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&good)
            .status()?
            .success());
        let bad = dir.path().join("bad.invalid");
        fs::write(&bad, b"invalid executable fixture")?;
        let installed = dir.path().join("bridge-test.exe");
        fs::copy(&current, &installed)?;
        for candidate in [&bad, &good] {
            let child = Command::new(&installed)
                .args(["--exact", "updates::tests::replace_relaunch_and_recover"])
                .env("APTEXT_TEST_REPLACE_CANDIDATE", candidate)
                .status()?;
            assert!(child.success());
            if candidate == &bad {
                assert_eq!(restore::current(&installed)?, restore::current(&current)?);
            }
        }
        let marker = dir.path().join("started");
        for _ in 0..100 {
            if marker.is_file() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(PathBuf::from(fs::read_to_string(marker)?), installed);
        assert_eq!(restore::current(&installed)?, restore::current(&good)?);
        Ok(())
    }
}
