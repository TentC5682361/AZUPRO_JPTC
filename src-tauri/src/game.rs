use serde_json::{json, Map, Value};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        Security::Cryptography::CryptHashCertificate2,
        Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives},
        System::{Diagnostics::ToolHelp::*, Environment::ExpandEnvironmentStringsW},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};
use winreg::{enums::*, RegKey};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const BACKUP: &str = "APTextBridge-backup";
pub(crate) const PACKAGES: [&str; 4] = [
    "default_package",
    "raw_base_package",
    "raw_streaming_package",
    "static_package",
];

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_absolute() || !path.is_dir() {
        return Err("找不到資料夾".into());
    }
    let path = wide(path.as_os_str());
    let code = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            w!("open"),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if code <= 32 {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    Ok(())
}

pub fn running() -> Result<Vec<&'static str>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    let mut seen = [false; 2];
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
    while ok != 0 {
        let end = entry
            .szExeFile
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        for (i, exe) in ["azupro_jp_gamelauncher.exe", "azurpromiliajp.exe"]
            .iter()
            .enumerate()
        {
            seen[i] |= name.eq_ignore_ascii_case(exe);
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    let error = io::Error::last_os_error();
    unsafe { CloseHandle(snapshot) };
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error.into());
    }
    Ok(["啟動器", "主程式"]
        .into_iter()
        .zip(seen)
        .filter_map(|(role, seen)| seen.then_some(role))
        .collect())
}

#[derive(Clone, Copy)]
pub enum Region {
    Jp,
    Tw,
}

impl Region {
    fn data(self) -> &'static str {
        match self {
            Self::Jp => "AzurPromiliaJP_Data",
            Self::Tw => "AzurPromilia_Data",
        }
    }
    fn folders(self) -> &'static [&'static str] {
        match self {
            Self::Jp => &[r"YostarGames\AZUPRO_JP", "AZUPRO_JP"],
            Self::Tw => &[
                r"AzurPromilia_TC\AzurPromilia_TC_game",
                "AzurPromilia_TC_game",
                "AzurPromilia_TC",
            ],
        }
    }
}

pub fn data_directory(path: &Path, region: Region) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let mut path = path.to_owned();
    for name in [".res", "StreamingAssets"] {
        if path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
        {
            path.pop();
        }
    }
    if !path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case(region.data()))
    {
        path.push(region.data());
    }
    let recoverable = matches!(region, Region::Jp)
        && [path.join(BACKUP), backup_dir(&path)].iter().any(|backup| {
            backup.join("active/patch.json").is_file()
                || (1..=3).any(|i| backup.join(format!("history/{i}/record.json")).is_file())
        });
    if recoverable
        || (path.join("resources.assets").is_file()
            && (path.join(".res").is_dir() || path.join("StreamingAssets/.res").is_dir()))
    {
        return dunce::canonicalize(path).ok();
    }
    None
}

/// Backups sit beside the game executable, one level above the data folder.
pub(crate) fn backup_dir(root: &Path) -> PathBuf {
    root.parent().unwrap_or(root).join(BACKUP)
}

/// Moves a backup that earlier versions kept inside the data folder.
pub(crate) fn migrate_backup(root: &Path) -> Result<()> {
    let old = root.join(BACKUP);
    if !crate::restore::plain_directory(&old)? {
        return Ok(());
    }
    let new = backup_dir(root);
    if fs::symlink_metadata(&new).is_ok() {
        return Err(format!(
            "舊備份資料夾與新位置同時存在，請保留其中一份後再操作。\n舊：{}\n新：{}",
            old.display(),
            new.display()
        )
        .into());
    }
    // An older version may still be working inside the old folder.
    match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(old.join("operation.lock"))
    {
        Ok(lock) => lock
            .try_lock()
            .map_err(|_| "另一個 JP 套用工具正在處理這份遊戲。")?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    fs::rename(&old, &new)?;
    Ok(())
}

fn label(region: &str) -> &'static str {
    match region {
        "jp" => "日服",
        "tw" => "台服",
        _ => "國服",
    }
}

// Unity stores a TextAsset as a length-prefixed name, padded to 4 bytes, then its text.
fn config_regions(path: &Path, found: &mut BTreeSet<&'static str>) -> Result<()> {
    let data = match fs::metadata(path) {
        Ok(m) if m.len() > 256 * 1024 * 1024 => return Err("遊戲設定檔過大，無法確認區服。".into()),
        Ok(_) => fs::read(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for name in ["appConfig", "MJSDKConfig"] {
        let mut needle = (name.len() as u32).to_le_bytes().to_vec();
        needle.extend_from_slice(name.as_bytes());
        for offset in memchr::memmem::find_iter(&data, &needle) {
            let at = offset + ((4 + name.len() + 3) & !3);
            let Some(size) = data
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
                .filter(|s| (2..=1024 * 1024).contains(s))
            else {
                continue;
            };
            let Some(Ok(config)) = data
                .get(at + 4..at + 4 + size)
                .map(serde_json::from_slice::<Value>)
            else {
                continue;
            };
            // Only markers that survive version bumps: gameId, the channel suffix and HMT.
            if name == "MJSDKConfig" {
                if config.get("app_id").is_some() && config["region"] == "HMT" {
                    found.insert("tw");
                }
                continue;
            }
            if config.get("gameId").is_none() {
                continue;
            }
            let id = &config["gameId"];
            let id = id.as_str().map(str::to_owned).or_else(|| id.as_u64().map(|n| n.to_string()));
            found.extend(match id.as_deref() {
                Some("43") => Some("tw"),
                Some("42") => Some("jp"),
                Some("34") => Some("cn"),
                _ => None,
            });
            let channel = config["channel"].as_str().unwrap_or_default();
            if channel.ends_with("_tc") {
                found.insert("tw");
            } else if channel.ends_with("_jp") {
                found.insert("jp");
            }
        }
    }
    Ok(())
}

/// Rejects a data folder whose release config names another server.
pub(crate) fn check_region(root: &Path, region: Region) -> Result<()> {
    let mut found = BTreeSet::new();
    config_regions(&root.join("resources.assets"), &mut found)?;
    let expected = match region {
        Region::Jp => "jp",
        Region::Tw => "tw",
    };
    match found.len() {
        // An unreadable or changed config layout keeps the folder-name check only.
        0 => Ok(()),
        1 if found.contains(expected) => Ok(()),
        1 => Err(format!(
            "區服不符：這是{}的遊戲資料夾，請改選{}的資料夾。\n{}",
            label(found.first().unwrap()),
            label(expected),
            root.display()
        )
        .into()),
        _ => Err(format!(
            "遊戲設定裡的區服標記互相矛盾（{}），為避免寫錯檔案，未進行任何操作。\n{}",
            found.iter().map(|r| label(r)).collect::<Vec<_>>().join("、"),
            root.display()
        )
        .into()),
    }
}

fn expand(value: &str) -> String {
    let input = wide(OsStr::new(value));
    let len = unsafe { ExpandEnvironmentStringsW(input.as_ptr(), ptr::null_mut(), 0) };
    if len == 0 {
        return value.to_owned();
    }
    let mut buf = vec![0; len as usize];
    let copied = unsafe { ExpandEnvironmentStringsW(input.as_ptr(), buf.as_mut_ptr(), len) };
    if copied == 0 || copied > len {
        return value.to_owned();
    }
    OsString::from_wide(&buf[..copied as usize - 1])
        .to_string_lossy()
        .into_owned()
}

fn registered() -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    let executable = regex::Regex::new(r#"(?i)^"?([^"]+?\.exe)(?:"|\s|,|$)"#).unwrap();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
                KEY_READ | view,
            ) else {
                continue;
            };
            for name in key.enum_keys().filter_map(std::result::Result::ok) {
                let Ok(app) = key.open_subkey(name) else {
                    continue;
                };
                let values = [
                    "DisplayName",
                    "InstallLocation",
                    "DisplayIcon",
                    "UninstallString",
                ]
                .map(|key| {
                    app.get_value::<String, _>(key)
                        .map(|value| expand(value.trim()))
                        .unwrap_or_default()
                });
                if !values.iter().any(|v| {
                    [
                        "azupro",
                        "azurpromilia",
                        "azur promilia",
                        "藍色星原",
                        "蓝色星原",
                    ]
                    .iter()
                    .any(|m| v.to_lowercase().contains(m))
                }) {
                    continue;
                }
                paths.insert(PathBuf::from(values[1].trim_matches('"')));
                for text in &values[2..] {
                    if let Some(cap) = executable.captures(text) {
                        if let Some(parent) = Path::new(&cap[1]).parent() {
                            paths.insert(parent.to_owned());
                        }
                    }
                }
            }
        }
    }
    paths.retain(|p| p.is_absolute() && p.to_string_lossy().as_bytes().get(1) == Some(&b':'));
    paths
}

fn find_game(region: Region, home: &Path, installed: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    let mut hints = BTreeSet::new();
    for dir in home
        .ancestors()
        .chain(installed.iter().map(PathBuf::as_path))
    {
        hints.insert(dir.to_owned());
        hints.extend(region.folders().iter().map(|folder| dir.join(folder)));
    }
    hints.extend(
        installed
            .iter()
            .filter_map(|p| p.parent().map(Path::to_owned)),
    );
    let drives = unsafe { GetLogicalDrives() };
    for drive in 0..26 {
        if drives & (1 << drive) == 0 {
            continue;
        }
        let root = PathBuf::from(format!("{}:\\", char::from(b'A' + drive)));
        if unsafe { GetDriveTypeW(wide(root.as_os_str()).as_ptr()) } != 3 {
            continue;
        }
        for base in ["", "Games", "Program Files", "Program Files (x86)"] {
            hints.extend(
                region
                    .folders()
                    .iter()
                    .map(|folder| root.join(base).join(folder)),
            );
        }
    }
    let matches: BTreeSet<_> = hints
        .iter()
        .filter_map(|p| data_directory(p, region))
        .filter(|p| check_region(p, region).is_ok())
        .collect();
    if matches.len() == 1 {
        matches.into_iter().next()
    } else {
        None
    }
}

fn saved(home: &Path) -> Option<String> {
    let data = fs::read_to_string(home.join("APTextBridge.cfg")).ok()?;
    // The original ConfigParser writes [Paths] and lowercases option names.
    let mut section = "";
    let mut saved = None;
    for line in data.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name;
            continue;
        }
        let (key, value) = line.split_once(['=', ':'])?;
        if section == "Paths" && key.trim().eq_ignore_ascii_case("jp_game") {
            if saved.is_some() {
                return None;
            }
            saved = Some(value.trim().to_owned());
        }
    }
    saved
}

pub(crate) fn latest(root: &Path, package: &str) -> Option<(u64, PathBuf)> {
    let base = root.join(".res").join(package);
    let prefix = format!("0release_{package}_");
    [base.join("ManifestFiles"), base]
        .iter()
        .filter_map(|p| fs::read_dir(p).ok())
        .flatten()
        .filter_map(|r| {
            let path = r.ok()?.path();
            let digits = path
                .file_name()?
                .to_str()?
                .strip_prefix(&prefix)?
                .strip_suffix(".bytes")?;
            if !digits.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some((digits.parse().ok()?, path))
        })
        .max()
}

fn md5(path: &Path) -> Result<String> {
    let data = fs::read(path)?;
    md5_bytes(&data)
}

pub(crate) fn md5_bytes(data: &[u8]) -> Result<String> {
    let mut digest = [0u8; 16];
    let mut size = 16;
    let ok = unsafe {
        CryptHashCertificate2(
            w!("MD5"),
            0,
            ptr::null(),
            data.as_ptr(),
            data.len().try_into()?,
            digest.as_mut_ptr(),
            &mut size,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

pub(crate) fn versions(root: &Path) -> Result<Value> {
    let mut out = Map::new();
    for (channel, path) in [
        ("update", root.to_owned()),
        ("builtin", root.join("StreamingAssets")),
    ] {
        for package in PACKAGES {
            if let Some((version, manifest)) = latest(&path, package) {
                let hashfile = manifest.with_extension("hash");
                let hash = if hashfile.is_file() {
                    let raw = fs::read_to_string(hashfile)?;
                    if !raw.is_ascii() {
                        return Err("清單雜湊格式錯誤".into());
                    }
                    raw.trim().to_ascii_lowercase()
                } else {
                    md5(&manifest)?
                };
                out.insert(format!("{channel}/{package}"), json!([version, hash]));
            }
        }
    }
    Ok(out.into())
}

pub(crate) fn version(snapshot: &Value) -> Value {
    ["update/default_package", "builtin/default_package"]
        .iter()
        .find_map(|key| snapshot[*key].get(0))
        .cloned()
        .unwrap_or(json!(""))
}

pub fn status(q: &Value, home: &Path) -> Result<Value> {
    let detect = q["action"] == "detect";
    let jp_hint = q["jp"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| if detect { saved(home) } else { None })
        .unwrap_or_default();
    let mut jp = data_directory(Path::new(&jp_hint), Region::Jp);
    let mut tw = data_directory(Path::new(q["tw"].as_str().unwrap_or_default()), Region::Tw);
    // A saved path may point at another server; detection then falls back to searching.
    for (dir, region) in [(&mut jp, Region::Jp), (&mut tw, Region::Tw)] {
        if let Some(Err(e)) = dir.as_deref().map(|p| check_region(p, region)) {
            if !detect {
                return Err(e);
            }
            *dir = None;
        }
    }
    if detect && (jp.is_none() || tw.is_none()) {
        let registered = registered();
        if jp.is_none() {
            jp = find_game(Region::Jp, home, &registered);
        }
        if tw.is_none() {
            tw = find_game(Region::Tw, home, &registered);
        }
    }
    let mut camera = false;
    let mut installed = false;
    let mut backup = PathBuf::new();
    let mut backup_version = json!("");
    let mut installed_version = None;
    let mut history = Vec::new();
    let mut history_error = None;
    let mut updated = false;
    let mut jp_version = json!("");
    if let Some(jp) = &jp {
        let snapshot = versions(jp)?;
        jp_version = version(&snapshot);
        match migrate_backup(jp).and_then(|()| crate::history::list(jp, &snapshot)) {
            Ok(list) => history = list,
            Err(e) => history_error = Some(e.to_string()),
        }
        let active = backup_dir(jp).join("active");
        installed = file_exists(&active.join("patch.json"))?;
        camera = file_exists(&backup_dir(jp).join("deblur/patch.json"))?;
        if installed {
            if !active.join("repair").try_exists()? {
                installed_version = crate::transaction::saved_share(&active)
                    .and_then(|p| crate::textcore::installed_version(&p).ok().flatten());
            }
            let record = active.join("versions.json");
            let legacy = active.join("manifests.json");
            if record.try_exists()? {
                let previous: Value = serde_json::from_slice(&fs::read(record)?)?;
                backup_version = version(&previous);
                updated = previous != snapshot;
            } else if file_exists(&legacy)? {
                let previous: Value = serde_json::from_slice(&fs::read(legacy)?)?;
                let updates: Map<_, _> = snapshot
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter_map(|(k, v)| {
                        k.strip_prefix("update/")
                            .map(|key| (key.to_owned(), v[1].clone()))
                    })
                    .collect();
                updated = Value::Object(updates) != previous;
            }
            backup = active;
        }
    }
    let tw_version = tw.as_ref().map(|root| {
        latest(root, "default_package")
            .or_else(|| latest(&root.join("StreamingAssets"), "default_package"))
            .map(|(v, _)| v)
    });
    let running: Vec<&str> = Vec::new();
    let backup_root = jp.as_deref().map(backup_dir).unwrap_or_default();
    Ok(
        json!({"jp":jp.unwrap_or_default(),"tw":tw.unwrap_or_default(),"home":home,"installed":installed,
        "camera":camera,"updated":updated,"backup":backup,"backupRoot":backup_root,"backupVersion":backup_version,"installedTwVersion":installed_version.map(|v|v.to_string()),
        "history":history,"historyError":history_error,
        "jpVersion":jp_version,"twVersion":tw_version.map_or(json!(""),|v| json!(v)),"running":running}),
    )
}

fn file_exists(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(m) => Ok(m.is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{} ({})", e, path.display()).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_asset(name: &str, text: &str) -> Vec<u8> {
        let mut out = b"\x01\x02\x03".to_vec();
        out.extend((name.len() as u32).to_le_bytes());
        out.extend(name.as_bytes());
        out.resize(3 + ((4 + name.len() + 3) & !3), 0);
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(text.as_bytes());
        out
    }

    #[test]
    fn region_config_accepts_its_server_and_rejects_others() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = game.path().join("AzurPromilia_Data");
        fs::create_dir(&root)?;
        let assets = root.join("resources.assets");
        let app = |region: &str, id: u64, channel: &str| {
            text_asset(
                "appConfig",
                &json!({"gameId":id,"channel":channel,"region":region}).to_string(),
            )
        };
        assert!(check_region(&root, Region::Tw).is_ok());
        fs::write(&assets, b"no release config")?;
        assert!(check_region(&root, Region::Tw).is_ok());
        let mut tw = app("cht", 43, "ob1.0_tc");
        tw.extend(text_asset("MJSDKConfig", r#"{"region":"HMT","app_id":"432"}"#));
        fs::write(&assets, &tw)?;
        check_region(&root, Region::Tw)?;
        assert!(check_region(&root, Region::Jp).unwrap_err().to_string().contains("台服"));
        fs::write(&assets, app("chs", 34, "ob1.0"))?;
        assert!(check_region(&root, Region::Tw).unwrap_err().to_string().contains("國服"));
        fs::write(&assets, app("cht", 42, "ob1.0_tc"))?;
        assert!(check_region(&root, Region::Tw).unwrap_err().to_string().contains("矛盾"));
        fs::write(&assets, app("jp", 42, "ob1.0_jp"))?;
        check_region(&root, Region::Jp)?;
        // A later release may rename the channel prefix or the region field.
        fs::write(&assets, app("whatever", 42, "ob2.3_jp"))?;
        check_region(&root, Region::Jp)?;
        fs::write(&assets, app("", 43, "ob9_tc"))?;
        check_region(&root, Region::Tw)?;
        Ok(())
    }

    #[test]
    fn backup_moves_beside_the_game_executable() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = game.path().join("AzurPromiliaJP_Data");
        let old = root.join(BACKUP);
        fs::create_dir_all(old.join("active"))?;
        fs::write(old.join("active/patch.json"), b"[]")?;
        let lock = fs::File::create(old.join("operation.lock"))?;
        lock.lock()?;
        assert!(migrate_backup(&root).is_err());
        drop(lock);
        migrate_backup(&root)?;
        assert!(!old.exists());
        assert!(game.path().join(BACKUP).join("active/patch.json").is_file());
        migrate_backup(&root)?;
        fs::create_dir(&old)?;
        assert!(migrate_backup(&root).unwrap_err().to_string().contains("同時存在"));
        assert!(old.is_dir());
        Ok(())
    }
}
