use crate::game::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub relative: String,
    pub original: String,
    pub patched: String,
}

pub(crate) fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(crate) fn inside(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    if relative.is_empty()
        || !path.components().all(|s| matches!(s, Component::Normal(_)))
        || relative.contains(':')
    {
        return Err(format!("不正確的補丁路徑 {relative}。").into());
    }
    let root = dunce::canonicalize(root)?;
    let candidate = root.join(path);
    // A deleted game file may have a deleted parent as well. Verify its nearest existing ancestor.
    for ancestor in candidate.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                if !dunce::canonicalize(ancestor)?.starts_with(&root) {
                    return Err(format!("不正確的補丁路徑 {relative}。").into());
                }
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(candidate)
}

pub(crate) fn current(path: &Path) -> Result<Option<String>> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(Some(format!("{:x}", hash.finalize())))
}

pub(crate) fn matches(path: &Path, expected: &str) -> Result<bool> {
    Ok(current(path)?.as_deref() == Some(expected))
}

pub(crate) fn receipt(dir: &Path) -> Result<Vec<Entry>> {
    let entries: Vec<Entry> = serde_json::from_reader(File::open(dir.join("patch.json"))?)?;
    if entries
        .iter()
        .any(|e| !valid_hash(&e.original) || !valid_hash(&e.patched))
    {
        return Err("備份記錄的 SHA-256 格式錯誤。".into());
    }
    Ok(entries)
}

pub(crate) fn verified_copy(
    source: &Path,
    dest: &Path,
    expected: &str,
    error: String,
) -> Result<()> {
    fs::copy(source, dest)?;
    if !matches(dest, expected)? {
        return Err(error.into());
    }
    Ok(())
}

pub(crate) fn recover(root: &Path, active: &Path) -> Result<()> {
    let journal = active.join("repair");
    if !journal.try_exists()? {
        return Ok(());
    }
    let previous = receipt(&journal)?;
    let targets: Vec<(String, String, String)> =
        serde_json::from_reader(File::open(journal.join("targets.json"))?)?;
    let work = tempfile::tempdir_in(active)?;
    for (index, (relative, before, after)) in targets.iter().enumerate() {
        let target = inside(root, relative)?;
        if !valid_hash(before) || !valid_hash(after) {
            return Err("修復記錄的 SHA-256 格式錯誤。".into());
        }
        if !matches(&target, after)? {
            continue;
        }
        let staged = work.path().join(index.to_string());
        verified_copy(
            &journal.join(index.to_string()),
            &staged,
            before,
            format!("修復暫存備份驗證失敗 {relative}。"),
        )?;
        if !matches(&target, after)? {
            return Err(format!("復原修復時檔案已變更 {relative}。").into());
        }
        fs::rename(staged, target)?;
    }
    let pending = journal.join("pending_text.json");
    if pending.is_file() {
        let before: crate::drift::Pending = crate::transaction::read(&pending)?;
        crate::transaction::save(&active.join("pending_text.json"), &before)?;
    }
    let cache = journal.join("previous_share");
    if cache.is_dir() {
        if let Some(before) = crate::transaction::saved_share(&cache) {
            crate::transaction::cache_share(active, &before)?;
        } else {
            while let Some(path) = crate::transaction::saved_share(active) {
                fs::remove_file(path)?;
            }
        }
    }
    let mut record = tempfile::NamedTempFile::new_in(active)?;
    let meta = journal.join("metadata.json");
    if meta.is_file() {
        let previous: std::collections::BTreeMap<String, Option<serde_json::Value>> =
            crate::transaction::read(&meta)?;
        for (name, value) in previous {
            if !matches!(
                name.as_str(),
                "candidates.json"
                    | "manifests.json"
                    | "font_targets.json"
                    | "versions.json"
                    | "font_revision.json"
            ) {
                return Err("修復記錄含有未知的中繼資料。".into());
            }
            let path = active.join(name);
            if let Some(value) = value {
                crate::transaction::save(&path, &value)?;
            } else if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
    }
    serde_json::to_writer_pretty(&mut record, &previous)?;
    record.flush()?;
    record.persist(active.join("patch.json"))?;
    fs::rename(&journal, work.path().join("completed"))?;
    Ok(())
}

pub(crate) fn lock(root: &Path) -> Result<File> {
    let backup = crate::game::backup_dir(&root);
    fs::create_dir_all(&backup)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(backup.join("operation.lock"))?;
    // Windows implements this lock with LockFileEx, overlapping Python's byte-zero msvcrt lock.
    lock.try_lock()
        .map_err(|_| "另一個 JP 套用工具正在處理這份遊戲。")?;
    Ok(lock)
}

pub(crate) fn plain_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) fn clean_legacy_restores(root: &Path, warnings: &mut Vec<String>) -> io::Result<usize> {
    let backup = crate::game::backup_dir(&root);
    if !plain_directory(&backup)? {
        return Ok(0);
    }
    let mut removed = 0;
    for entry in fs::read_dir(fs::canonicalize(backup)?)? {
        let entry = entry?;
        if !entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"restored-")
        {
            continue;
        }
        let path = entry.path();
        match remove_legacy_restore(&path) {
            Ok(true) => removed += 1,
            Ok(false) => (),
            Err(e) => warnings.push(format!("清理舊還原資料夾 {} 失敗：{e}", path.display())),
        }
    }
    Ok(removed)
}

fn remove_legacy_restore(path: &Path) -> io::Result<bool> {
    if !plain_directory(path)? || !plain_directory(&path.join("original"))? {
        return Ok(false);
    }
    fs::remove_dir_all(path)?;
    Ok(true)
}

pub fn restore(root: &Path, component: &str) -> Result<(usize, usize)> {
    let backup = crate::game::backup_dir(&root);
    let active = backup.join(component);
    if !active.join("patch.json").is_file() {
        return Err("找不到這份安裝的套用備份。".into());
    }
    recover(root, &active)?;
    let files = crate::rollback::from_active(&active)?;
    restore_files(root, files, Some(&active))
}

pub(crate) fn restore_files(
    root: &Path,
    files: Vec<(Entry, PathBuf)>,
    retire: Option<&Path>,
) -> Result<(usize, usize)> {
    let backup = crate::game::backup_dir(&root);
    let work = tempfile::tempdir_in(&backup)?;
    let mut skipped = 0;
    let mut prepared = Vec::new();
    for (index, (entry, source)) in files.iter().enumerate() {
        let target = inside(root, &entry.relative)?;
        let hash = current(&target)?;
        if hash.as_deref() != Some(&entry.original) && hash.as_deref() != Some(&entry.patched) {
            skipped += 1;
            continue;
        }
        if !matches(&source, &entry.original)? {
            return Err(format!("原版備份驗證失敗 {}。", entry.relative).into());
        }
        if hash.as_deref() == Some(&entry.original) {
            continue;
        }
        let staged = work.path().join(index.to_string());
        verified_copy(
            &source,
            &staged,
            &entry.original,
            format!("還原副本驗證失敗 {}。", entry.relative),
        )?;
        prepared.push((staged, target, entry));
    }
    for (staged, target, entry) in prepared {
        if !matches(&target, &entry.patched)? {
            return Err(format!("還原前檔案已變更 {}。", entry.relative).into());
        }
        fs::rename(staged, &target)?;
        if !matches(&target, &entry.original)? {
            return Err(format!("還原後驗證失敗 {}。", entry.relative).into());
        }
    }
    if let Some(active) = retire {
        fs::rename(active, work.path().join("completed"))?;
    }
    let retired = work.path().to_owned();
    work.close().map_err(|e| {
        format!(
            "還原已完成，暫存備份清理失敗，可手動刪除 {}：{e}",
            retired.display()
        )
    })?;
    Ok((files.len() - skipped, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cleanup_only_after_verified_restore() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = &game.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let backup = crate::game::backup_dir(&root);
        let active = backup.join("active");
        let deblur = backup.join("deblur");
        fs::create_dir_all(&active)?;
        fs::create_dir(&deblur)?;
        let target = root.join("text.r");
        let stock = active.join("text.r");
        fs::write(&target, b"patched")?;
        fs::write(&stock, b"original")?;
        let entry = Entry {
            relative: "text.r".into(),
            original: current(&stock)?.unwrap(),
            patched: current(&target)?.unwrap(),
        };
        crate::transaction::save(&active.join("patch.json"), &[entry])?;
        let legacy = backup.join("restored-Md1lgL");
        fs::create_dir_all(legacy.join("original"))?;
        let restore_text = || crate::run_jp("restore", &json!({}), root, root, &|_| {});
        fs::write(&stock, b"corrupt")?;
        assert!(restore_text().is_err());
        assert!(legacy.is_dir());
        assert!(active.join("patch.json").is_file());
        assert_eq!(fs::read(&target)?, b"patched");
        fs::write(&stock, b"original")?;
        let result = restore_text()?;
        assert_eq!(result["rows"][0], json!(["已還原", 1]));
        assert_eq!(result["rows"][2], json!(["已清理舊還原資料夾", 1]));
        assert_eq!(result["warnings"], json!([]));
        assert_eq!(fs::read(&target)?, b"original");
        assert!(deblur.is_dir());
        assert!(backup.join("operation.lock").is_file());
        assert!(backup.join("history/1/record.json").is_file());
        assert_eq!(fs::read_dir(backup)?.count(), 3);
        Ok(())
    }

    #[test]
    fn cleanup_matches_only_direct_legacy_directories() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = &game.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let backup = crate::game::backup_dir(&root);
        let keep = [
            "active/original",
            "deblur/restored-old/original",
            "other/original",
            "restored-nested/sub/original",
            "restored-no-marker",
            "restored-plural/originals",
        ];
        for dir in keep {
            fs::create_dir_all(backup.join(dir))?;
        }
        fs::create_dir_all(backup.join("restored-file-marker"))?;
        fs::write(backup.join("restored-file-marker/original"), b"keep")?;
        fs::write(backup.join("restored-file"), b"keep")?;
        fs::create_dir_all(root.join("restored-outside/original"))?;
        for dir in ["restored-a", "restored-a-longer-suffix"] {
            let dir = backup.join(dir);
            fs::create_dir_all(dir.join("original/data"))?;
            fs::write(dir.join("extra"), b"old")?;
        }

        let mut warnings = vec![];
        assert_eq!(clean_legacy_restores(root, &mut warnings)?, 2);
        assert_eq!(clean_legacy_restores(root, &mut warnings)?, 0);
        assert!(warnings.is_empty());
        for dir in keep {
            assert!(backup.join(dir).is_dir());
        }
        assert!(root.join("restored-outside/original").is_dir());
        assert_eq!(fs::read(backup.join("restored-file"))?, b"keep");
        assert_eq!(
            fs::read(backup.join("restored-file-marker/original"))?,
            b"keep"
        );
        assert!(!backup.join("restored-a").try_exists()?);
        assert!(!backup.join("restored-a-longer-suffix").try_exists()?);
        Ok(())
    }

    #[test]
    fn cleanup_does_not_follow_junctions() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = &game.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let backup = crate::game::backup_dir(&root);
        let outside = game.path().join("outside");
        fs::create_dir_all(outside.join("original"))?;
        fs::write(outside.join("original/keep"), b"keep")?;
        fs::create_dir_all(outside.join("restored-external/original"))?;
        let junction = |link: &str| -> Result<()> {
            let result = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/j", link, "outside"])
                .current_dir(game.path())
                .output()?;
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            Ok(())
        };
        junction(crate::game::BACKUP)?;
        let mut warnings = vec![];
        assert_eq!(clean_legacy_restores(root, &mut warnings)?, 0);
        fs::remove_dir(&backup)?;
        fs::create_dir_all(backup.join("restored-marker"))?;
        fs::create_dir_all(backup.join("restored-retired/original"))?;
        junction(r"APTextBridge-backup\restored-link")?;
        junction(r"APTextBridge-backup\restored-marker\original")?;
        junction(r"APTextBridge-backup\restored-retired\original\link")?;

        assert_eq!(clean_legacy_restores(root, &mut warnings)?, 1);
        assert!(warnings.is_empty());
        assert!(backup.join("restored-link").is_dir());
        assert!(backup.join("restored-marker/original").is_dir());
        assert!(!backup.join("restored-retired").try_exists()?);
        assert!(outside.join("restored-external/original").is_dir());
        assert_eq!(fs::read(outside.join("original/keep"))?, b"keep");
        Ok(())
    }

    #[test]
    fn cleanup_after_no_change_repair_and_graphics_restore() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = &game.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let backup = crate::game::backup_dir(&root);
        let legacy = backup.join("restored-old");
        let active = backup.join("active");
        fs::create_dir_all(legacy.join("original"))?;
        fs::create_dir(&active)?;
        fs::write(active.join("patch.json"), b"[]")?;
        fs::write(active.join("font_revision.json"), b"3")?;
        fs::write(active.join("font_targets.json"), b"{}")?;
        let deblur = backup.join("deblur");
        fs::create_dir(&deblur)?;
        fs::write(deblur.join("patch.json"), b"broken")?;
        let run = |action, q| crate::run_jp(action, &q, root, root, &|_| {});
        assert!(run("graphics", json!({})).is_err());
        let incomplete = run("repair", json!({"camera":true}))?;
        assert!(!incomplete["warnings"].as_array().unwrap().is_empty());
        assert!(legacy.is_dir());

        let repaired = run("repair", json!({}))?;
        assert!(repaired["summary"].as_str().unwrap().contains("寫入 0 個"));
        assert_eq!(repaired["rows"][1], json!(["已清理舊還原資料夾", 1]));
        assert!(!legacy.try_exists()?);
        fs::create_dir_all(legacy.join("original"))?;
        fs::write(deblur.join("patch.json"), b"[]")?;
        let graphics = run("graphics", json!({}))?;
        assert_eq!(graphics["rows"][2], json!(["已清理舊還原資料夾", 1]));
        assert!(!legacy.try_exists()?);
        assert!(active.join("patch.json").is_file());
        Ok(())
    }
}
