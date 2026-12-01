use crate::{
    game::{self, Result},
    restore::{self, Entry},
    transaction,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u8 = 3;

#[derive(Serialize, Deserialize, PartialEq)]
struct Contents {
    versions: Value,
    tw: Option<u64>,
    share_hash: Option<String>,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    generation: u64,
    created: u64,
    contents: Contents,
}

// Keep generations unique across deletion, including when the last slot is removed.
#[derive(Default, Deserialize, Serialize)]
struct Removed {
    generation: u64,
    fingerprint: String,
}

fn fingerprint(contents: &Contents) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(contents)?)
    ))
}

fn directory(root: &Path) -> Result<PathBuf> {
    let backup = crate::game::backup_dir(&root);
    let history = backup.join("history");
    for path in [&backup, &history] {
        if fs::symlink_metadata(path).is_ok() && !restore::plain_directory(path)? {
            return Err(format!("備份路徑並非一般資料夾：{}", path.display()).into());
        }
    }
    Ok(history)
}

fn records(history: &Path) -> Result<Vec<(u8, Record)>> {
    let mut list = Vec::new();
    for slot in 1..=LIMIT {
        let dir = history.join(slot.to_string());
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(_) if !restore::plain_directory(&dir)? => return Err("備份槽路徑無效。".into()),
            Ok(_) => (),
        }
        let file = restore::inside(&dir, "record.json")?;
        let record: Record =
            transaction::read(&file).map_err(|e| format!("無法讀取備份 {slot} 記錄：{e}"))?;
        if record
            .contents
            .entries
            .iter()
            .any(|e| !restore::valid_hash(&e.original) || !restore::valid_hash(&e.patched))
        {
            return Err(format!("備份 {slot} 的檔案雜湊無效。").into());
        }
        list.push((slot, record));
    }
    list.sort_by_key(|(_, r)| std::cmp::Reverse(r.generation));
    Ok(list)
}

fn compatible(saved: &Value, current: &Value) -> bool {
    saved.as_object().is_some_and(|m| !m.is_empty()) && saved == current
}

pub(crate) fn list(root: &Path, current: &Value) -> Result<Vec<Value>> {
    Ok(records(&directory(root)?)?
        .into_iter()
        .map(|(slot, r)| {
            json!({"slot":slot,"generation":r.generation,"created":r.created,
               "jpVersion":game::version(&r.contents.versions),"twVersion":r.contents.tw,
               "compatible":compatible(&r.contents.versions,current)})
        })
        .collect())
}

pub(crate) fn import_legacy(root: &Path) -> Result<()> {
    let history = directory(root)?;
    if !history.join("removed.json").try_exists()? && records(&history)?.is_empty() {
        capture(root, false)?;
    }
    Ok(())
}

pub(crate) fn delete(root: &Path, slot: u64, generation: u64) -> Result<()> {
    let history = directory(root)?;
    let (_, record) = records(&history)?
        .into_iter()
        .find(|(n, r)| u64::from(*n) == slot && r.generation == generation)
        .ok_or("這份備份已變更，請重新選擇。")?;
    let dir = history.join(slot.to_string());
    for item in fs::read_dir(&dir)? {
        let item = item?;
        let name = item.file_name();
        if !item.file_type()?.is_file()
            || !name
                .to_str()
                .is_some_and(|s| s == "record.json" || restore::valid_hash(s))
        {
            return Err("備份資料夾內有無法辨識的項目，已保留該份備份。".into());
        }
    }
    let marker = history.join("removed.json");
    let removed: Removed = transaction::read_or(&marker)?;
    if generation >= removed.generation {
        transaction::save(
            &marker,
            &Removed {
                generation,
                fingerprint: fingerprint(&record.contents)?,
            },
        )?;
    }
    let trash = tempfile::tempdir_in(&history)?;
    fs::rename(dir, trash.path().join("backup"))?;
    trash
        .close()
        .map_err(|e| format!("紀錄已移除；清理歷史備份檔案時發生錯誤：{e}"))?;
    Ok(())
}

// The slot record is replaced atomically after all its original files are available.
// Leftover blobs from an interrupted rotation can be collected on the next capture.
fn prune(dir: &Path, record: &Record) -> Result<()> {
    let keep: BTreeSet<_> = record
        .contents
        .entries
        .iter()
        .map(|e| e.original.as_str())
        .collect();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        if let Some(hash) = name.to_str().filter(|n| restore::valid_hash(n)) {
            if !keep.contains(hash) && item.file_type()?.is_file() {
                fs::remove_file(item.path())?;
            }
        }
    }
    Ok(())
}

pub(crate) fn capture(root: &Path, new_install: bool) -> Result<()> {
    let active = crate::game::backup_dir(&root).join("active");
    let mut entries = restore::receipt(&active)?;
    entries.sort_by(|a, b| a.relative.cmp(&b.relative));
    let share = transaction::saved_share(&active);
    let contents = Contents {
        versions: transaction::read_or(&active.join("versions.json"))?,
        tw: share
            .as_deref()
            .and_then(|p| crate::textcore::installed_version(p).ok().flatten()),
        share_hash: share
            .as_deref()
            .map(restore::current)
            .transpose()?
            .flatten(),
        entries,
    };
    let history = directory(root)?;
    fs::create_dir_all(&history)?;
    let list = records(&history)?;
    let removed: Removed = transaction::read_or(&history.join("removed.json"))?;
    let newest = list.first().map_or(0, |(_, r)| r.generation);
    if !new_install && removed.generation > newest && removed.fingerprint == fingerprint(&contents)?
    {
        return Ok(());
    }
    if let Some((slot, last)) = list.first() {
        if !new_install && last.contents == contents {
            return prune(&history.join(slot.to_string()), last);
        }
    }
    let slot = (1..=LIMIT)
        .find(|s| !list.iter().any(|(n, _)| n == s))
        .unwrap_or_else(|| list.last().unwrap().0);
    let generation = newest
        .max(removed.generation)
        .checked_add(1)
        .ok_or("備份序號超出範圍。")?;
    let dest = history.join(slot.to_string());
    let stage = if dest.try_exists()? {
        None
    } else {
        Some(tempfile::tempdir_in(&history)?)
    };
    let dir = stage.as_ref().map_or(dest.as_path(), |d| d.path());
    let mut saved = BTreeSet::new();
    for entry in &contents.entries {
        if !saved.insert(&entry.original) {
            continue;
        }
        let blob = restore::inside(dir, &entry.original)?;
        if !restore::matches(&blob, &entry.original)? {
            let from = transaction::original(&active, entry)?;
            let work = tempfile::tempdir_in(dir)?;
            let staged = work.path().join("original");
            if fs::hard_link(&from, &staged).is_err() {
                fs::copy(&from, &staged)?;
            }
            if !restore::matches(&staged, &entry.original)? {
                return Err(format!("原版備份驗證失敗 {}。", entry.relative).into());
            }
            fs::rename(staged, blob)?;
        }
    }
    let record = Record {
        generation,
        created: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        contents,
    };
    transaction::save(&dir.join("record.json"), &record)?;
    if let Some(stage) = stage {
        fs::rename(stage.path(), &dest)?;
    }
    prune(&dest, &record)
}

pub(crate) fn restore_slot(
    root: &Path,
    slot: u64,
    generation: u64,
    cross_version: bool,
) -> Result<(usize, usize)> {
    let history = directory(root)?;
    let (_, record) = records(&history)?
        .into_iter()
        .find(|(n, r)| u64::from(*n) == slot && r.generation == generation)
        .ok_or("這份備份已輪替，請重新選擇。")?;
    if !cross_version && !compatible(&record.contents.versions, &game::versions(root)?) {
        return Err("日服資源清單與備份不同。請重新選擇備份並確認跨版本還原。".into());
    }
    let dir = history.join(slot.to_string());
    let active = crate::game::backup_dir(&root).join("active");
    let installed = active.join("patch.json").try_exists()?;
    if installed {
        restore::recover(root, &active)?;
    }
    let selected = record
        .contents
        .entries
        .into_iter()
        .map(|e| {
            let source = restore::inside(&dir, &e.original)?;
            Ok((e, source))
        })
        .collect::<Result<Vec<_>>>()?;
    if cross_version {
        return crate::rollback::apply(root, selected);
    }
    let mut files = BTreeMap::new();
    for (e, source) in selected {
        files.insert(e.relative.clone(), (e, source));
    }
    if installed {
        let versions: Value = transaction::read_or(&active.join("versions.json"))?;
        for e in restore::receipt(&active)? {
            if let Some((old, _)) = files.get_mut(&e.relative) {
                if old.original != e.original {
                    return Err(format!("{} 的原版檔案與目前安裝紀錄不符。", e.relative).into());
                }
                old.patched = e.patched;
            } else {
                if versions != record.contents.versions {
                    return Err("目前安裝另有其他版本的檔案，請先修復或還原目前安裝。".into());
                }
                let source = transaction::original(&active, &e)?;
                files.insert(e.relative.clone(), (e, source));
            }
        }
    }
    restore::restore_files(
        root,
        files.into_values().collect(),
        installed.then_some(active.as_path()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn save_share(active: &Path, version: u64) -> Result<()> {
        let mut zip = zip::ZipWriter::new(fs::File::create(active.join("share.zip"))?);
        zip.start_file("metadata.json", zip::write::SimpleFileOptions::default())?;
        serde_json::to_writer(
            &mut zip,
            &json!({"format":"APTextBridge/1","region":"TW","locale":"cht","resource_version":version}),
        )?;
        zip.flush()?;
        zip.finish()?;
        Ok(())
    }

    #[test]
    fn rotate_and_restore_by_generation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = &temp.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let active = crate::game::backup_dir(&root).join("active");
        let package = root.join(".res/default_package");
        fs::create_dir_all(&package)?;
        fs::create_dir_all(&active)?;
        let manifest = package.join("0release_default_package_9.bytes");
        fs::write(&manifest, b"manifest")?;
        let versions = game::versions(root)?;
        transaction::save(&active.join("versions.json"), &versions)?;
        fs::write(active.join("a"), b"stock")?;
        let original = restore::current(&active.join("a"))?.unwrap();
        for i in 1..=4 {
            fs::write(root.join("a"), [i])?;
            let e = Entry {
                relative: "a".into(),
                original: original.clone(),
                patched: restore::current(&root.join("a"))?.unwrap(),
            };
            transaction::save(&active.join("patch.json"), &[e])?;
            save_share(&active, u64::from(i))?;
            capture(root, false)?;
            capture(root, false)?;
        }
        let rows = list(root, &versions)?;
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter()
                .map(|r| r["slot"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![1, 3, 2]
        );
        assert_eq!(rows[0]["generation"], 4);
        assert_eq!(rows[0]["jpVersion"], 9);
        assert_eq!(rows[0]["twVersion"], 4);
        assert_eq!(rows[2]["twVersion"], 2);
        assert!(restore_slot(root, 1, 1, false).is_err());
        fs::write(&manifest, b"hotfix")?;
        assert_eq!(list(root, &game::versions(root)?)?[0]["compatible"], false);
        assert!(restore_slot(root, 2, 2, false).is_err());
        assert_eq!(fs::read(root.join("a"))?, [4]);
        fs::write(&manifest, b"manifest")?;
        assert_eq!(restore_slot(root, 2, 2, false)?, (1, 0));
        assert_eq!(fs::read(root.join("a"))?, b"stock");
        assert!(!active.exists());
        fs::write(root.join("a"), [2])?;
        assert_eq!(restore_slot(root, 2, 2, false)?, (1, 0));
        assert_eq!(fs::read(root.join("a"))?, b"stock");
        assert_eq!(list(root, &versions)?.len(), 3);
        Ok(())
    }

    #[test]
    fn deleting_history_preserves_active_and_rejects_stale_selections() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("AzurPromiliaJP_Data");
        let active = crate::game::backup_dir(&root).join("active");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&active)?;
        fs::write(root.join("resources.assets"), b"translated")?;
        fs::write(active.join("resources.assets"), b"original")?;
        let entry = Entry {
            relative: "resources.assets".into(),
            original: restore::current(&active.join("resources.assets"))?.unwrap(),
            patched: restore::current(&root.join("resources.assets"))?.unwrap(),
        };
        transaction::save(&active.join("patch.json"), &[entry])?;
        capture(&root, true)?;
        let q = json!({"action":"delete_backup","jp":root,"slot":1,"generation":1});
        crate::native(&q, tmp.path(), &|_| {})?;
        import_legacy(&root)?;
        capture(&root, false)?;
        assert!(records(&directory(&root)?)?.is_empty());
        assert_eq!(fs::read(root.join("resources.assets"))?, b"translated");
        save_share(&active, 2)?;
        capture(&root, false)?;
        assert!(crate::native(&q, tmp.path(), &|_| {}).is_err());
        assert_eq!(records(&directory(&root)?)?[0].1.generation, 2);
        delete(&root, 1, 2)?;
        crate::run_jp("restore", &json!({}), tmp.path(), &root, &|_| {})?;
        assert_eq!(fs::read(root.join("resources.assets"))?, b"original");
        assert!(records(&directory(&root)?)?.is_empty());
        Ok(())
    }

    #[test]
    fn cross_version_restores_updated_and_deleted_assets_after_failed_repair() -> Result<()> {
        use crate::rollback;
        let game = tempfile::tempdir()?;
        let root = game.path().join("AzurPromiliaJP_Data");
        let active = crate::game::backup_dir(&root).join("active");
        let package = root.join(".res/default_package");
        let removed = "StreamingAssets/.res/static_package/old.r";
        fs::create_dir_all(&package)?;
        fs::create_dir_all(active.join("StreamingAssets/.res/static_package"))?;
        fs::write(
            package.join("0release_default_package_1.bytes"),
            b"old manifest",
        )?;
        let versions = game::versions(&root)?;
        transaction::save(&active.join("versions.json"), &versions)?;
        fs::write(root.join("resources.assets"), b"patched")?;
        let patched = restore::current(&root.join("resources.assets"))?.unwrap();
        let mut entries = vec![];
        for path in ["resources.assets", removed] {
            fs::write(active.join(path), path.as_bytes())?;
            entries.push(Entry {
                relative: path.into(),
                original: restore::current(&active.join(path))?.unwrap(),
                patched: patched.clone(),
            });
        }
        transaction::save(&active.join("patch.json"), &entries)?;
        capture(&root, true)?;
        let newer = package.join("0release_default_package_2.bytes");
        fs::write(&newer, b"new manifest")?;
        let current = game::versions(&root)?;
        assert_ne!(current, versions);
        fs::write(root.join("resources.assets"), b"updated")?;
        let extra = ".res/default_package/new.r";
        fs::create_dir_all(active.join(".res/default_package"))?;
        fs::write(active.join(extra), b"current stock")?;
        fs::write(root.join(extra), b"patched")?;
        fs::write(root.join("keep"), b"unrelated")?;
        // The active receipt is newer than the selected backup and has an extra patched file.
        entries[0].original = restore::current(&root.join("resources.assets"))?.unwrap();
        entries.push(Entry {
            relative: extra.into(),
            original: restore::current(&active.join(extra))?.unwrap(),
            patched,
        });
        transaction::save(&active.join("versions.json"), &current)?;
        transaction::save(&active.join("patch.json"), &entries)?;
        assert!(crate::run_jp("repair", &json!({}), game.path(), &root, &|_| {}).is_err());
        assert!(restore_slot(&root, 1, 1, false).is_err());
        assert!(restore_slot(&root, 1, 99, true).is_err());
        let q = json!({"slot":1,"generation":1,"crossVersion":true});
        let result = crate::run_jp("restore", &q, game.path(), &root, &|_| {})?;
        assert_eq!(result["rows"][0], json!(["已還原", 3]));
        assert_eq!(
            fs::read(root.join("resources.assets"))?,
            b"resources.assets"
        );
        assert_eq!(fs::read(root.join(removed))?, removed.as_bytes());
        assert_eq!(fs::read(root.join(extra))?, b"current stock");
        assert_eq!(fs::read(root.join("keep"))?, b"unrelated");
        assert_eq!(fs::read(newer)?, b"new manifest");
        assert!(!active.exists());
        assert_eq!(list(&root, &current)?.len(), 1);
        fs::remove_file(root.join("resources.assets"))?;
        assert!(game::data_directory(&root, game::Region::Jp).is_some());
        assert_eq!(restore_slot(&root, 1, 1, true)?, (2, 0));
        assert_eq!(
            fs::read(root.join("resources.assets"))?,
            b"resources.assets"
        );
        // No pending transaction remains after a successful rollback.
        rollback::recover(&root)?;
        Ok(())
    }
}
