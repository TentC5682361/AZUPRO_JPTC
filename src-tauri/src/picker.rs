use crate::game::Result;
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

fn safe_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p).is_some_and(|n| {
                n.len() == 1 && n.as_bytes()[0].is_ascii_digit() || matches!(n, "¹" | "²" | "³")
            })
        })
}

fn resolve(base: &str, input: &str) -> Result<PathBuf> {
    let path = Path::new(input);
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        Path::new(base).join(path)
    };
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::UNC(_, _)))
        || path
            .components()
            .any(|p| matches!(p, Component::Normal(s) if !s.to_str().is_some_and(safe_name)))
    {
        return Err("請輸入有效的 Windows 檔案或資料夾路徑。".into());
    }
    Ok(path)
}

fn accepts(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
}

pub fn browse(action: &str, mode: &str, base: &str, input: &str) -> Result<Value> {
    if !matches!(mode, "folder" | "open" | "save") {
        return Err("無效的選檔模式。".into());
    }
    let mut path = resolve(base, input)?;
    if action == "mkdir" {
        if !safe_name(input) {
            return Err("請輸入一個有效的資料夾名稱。".into());
        }
        fs::create_dir(&path)?;
    } else if action == "choose" {
        if mode == "folder" {
            if !path.is_dir() {
                return Err("請選擇現有的資料夾。".into());
            }
        } else {
            if mode == "save" && path.extension().is_none() {
                path.set_extension("bin");
            }
            if !accepts(&path) {
                return Err("請選擇支援的資源包副檔名。".into());
            }
            if !path.parent().is_some_and(Path::is_dir) {
                return Err("找不到目的資料夾。".into());
            }
        }
        let exists = match fs::metadata(&path) {
            Ok(m) if mode == "folder" && m.is_dir() || mode != "folder" && m.is_file() => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound && mode == "save" => false,
            _ => return Err("找不到指定的檔案，或所選項目類型不符。".into()),
        };
        let result = if exists {
            dunce::canonicalize(path)?
        } else {
            path
        };
        return Ok(json!({"path":result,"exists":exists}));
    } else if action != "list" {
        return Err("無效的選檔操作。".into());
    }
    let dir = dunce::canonicalize(&path)?;
    let mut entries = Vec::new();
    for item in fs::read_dir(&dir)? {
        let item = item?;
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(ty) = item.file_type() else { continue };
        let folder = ty.is_dir() || (ty.is_symlink() && item.path().is_dir());
        if folder || mode != "folder" && accepts(&item.path()) {
            entries.push((folder, name));
        }
    }
    entries.sort_by_cached_key(|(folder, name)| (!*folder, name.to_lowercase()));
    let mask = unsafe { GetLogicalDrives() };
    let drives: Vec<_> = (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", char::from(b'A' + i)))
        .collect();
    Ok(json!({"path":dir,"parent":dir.parent(),"drives":drives,"entries":entries}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browse_and_validate_open_folder_and_save() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().to_str().unwrap();
        fs::write(temp.path().join("既有.BIN"), b"unchanged")?;
        fs::write(temp.path().join("notes.txt"), b"unrelated")?;
        fs::write(temp.path().join("舊包.zip"), b"legacy")?;
        browse("mkdir", "folder", base, "中文資料夾")?;
        let list = browse("list", "open", base, base)?;
        assert_eq!(
            list["entries"],
            json!([[true, "中文資料夾"], [false, "既有.BIN"]])
        );
        assert_eq!(browse("choose", "open", base, "既有.BIN")?["exists"], true);
        assert!(browse("choose", "open", base, "舊包.zip").is_err());
        assert!(browse("choose", "folder", base, "既有.BIN").is_err());
        assert!(browse("choose", "open", base, "missing.bin").is_err());
        assert!(browse("choose", "save", base, "CON.bin").is_err());
        assert!(browse("mkdir", "folder", base, "../outside").is_err());
        assert_eq!(browse("choose", "save", base, "既有.BIN")?["exists"], true);
        let save = browse("choose", "save", base, "新包")?;
        assert_eq!(save["path"], json!(temp.path().join("新包.bin")));
        assert_eq!(save["exists"], false);
        assert_eq!(fs::read(temp.path().join("既有.BIN"))?, b"unchanged");
        Ok(())
    }
}
