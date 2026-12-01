use crate::{
    game::{Result, PACKAGES},
    manifest,
    restore::{self, Entry},
    transaction,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const JOURNAL: &str = "rollback-in-progress";

#[derive(Deserialize, Serialize)]
struct Change {
    relative: String,
    before: Option<String>,
    after: String,
}

// Cross-version restore may replace an unrecognised hash or recreate a missing file.
// Limit that authority to the asset paths that the localization tool actually patches.
fn asset(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = relative.replace('\\', "/");
    let path = relative
        .strip_prefix("StreamingAssets/")
        .unwrap_or(&relative);
    let parts: Vec<_> = path.split('/').collect();
    let bundle = match parts.as_slice() {
        [".res", package, name] | [".res", package, "BundleFiles", name] => {
            PACKAGES.contains(package) && manifest::is_pack(name)
        }
        _ => false,
    };
    if relative != "resources.assets" && !bundle {
        return Err(format!("跨版本備份含有未識別的資產路徑：{relative}").into());
    }
    let target = restore::inside(root, &relative)?;
    for p in target.ancestors().take_while(|p| *p != root) {
        match fs::symlink_metadata(p) {
            Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(format!("資產路徑指向連結：{}", p.display()).into())
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
    }
    Ok(target)
}

pub(crate) fn recover(root: &Path) -> Result<()> {
    let backup = crate::game::backup_dir(&root);
    let journal = backup.join(JOURNAL);
    if !journal.try_exists()? {
        return Ok(());
    }
    if !restore::plain_directory(&journal)? {
        return Err("跨版本還原暫存路徑無效。".into());
    }
    let changes: Vec<Change> = transaction::read(&journal.join("changes.json"))?;
    let work = tempfile::tempdir_in(&backup)?;
    for (i, c) in changes.iter().enumerate().rev() {
        let target = asset(root, &c.relative)?;
        if !restore::valid_hash(&c.after)
            || c.before.as_deref().is_some_and(|v| !restore::valid_hash(v))
        {
            return Err("跨版本還原暫存雜湊無效。".into());
        }
        if !restore::matches(&target, &c.after)? {
            continue;
        }
        if let Some(before) = &c.before {
            let staged = work.path().join(i.to_string());
            restore::verified_copy(
                &journal.join(i.to_string()),
                &staged,
                before,
                format!("無法驗證還原前的暫存副本：{}", c.relative),
            )?;
            if restore::matches(&target, &c.after)? {
                fs::rename(staged, target)?;
            }
        } else {
            fs::remove_file(target)?;
        }
    }
    if journal.join("active").try_exists()? {
        fs::rename(journal.join("active"), backup.join("active"))?;
    }
    fs::rename(journal, work.path().join("recovered"))?;
    Ok(())
}

pub(crate) fn from_active(active: &Path) -> Result<Vec<(Entry, PathBuf)>> {
    restore::receipt(active)?
        .into_iter()
        .map(|e| {
            let path = transaction::original(active, &e)?;
            Ok((e, path))
        })
        .collect()
}

pub(crate) fn apply(root: &Path, selected: Vec<(Entry, PathBuf)>) -> Result<(usize, usize)> {
    let backup = crate::game::backup_dir(&root);
    let active = backup.join("active");
    let installed = active.join("patch.json").try_exists()?;
    let mut files = BTreeMap::new();
    for (e, source) in selected {
        let key = e.relative.replace('\\', "/");
        if files.insert(key, (e, source, true)).is_some() {
            return Err("備份內含重複的資產路徑。".into());
        }
    }
    if files.is_empty() {
        return Err("這份備份沒有可跨版本還原的原檔。".into());
    }
    if installed {
        // Uninstall any additional assets belonging only to the current patch, but
        // preserve newer or removed game files outside the selected snapshot.
        for e in restore::receipt(&active)? {
            let key = e.relative.replace('\\', "/");
            if !files.contains_key(&key) {
                let source = transaction::original(&active, &e)?;
                files.insert(key, (e, source, false));
            }
        }
    }
    let work = tempfile::tempdir_in(&backup)?;
    let undo = work.path().join("undo");
    fs::create_dir(&undo)?;
    let journal = backup.join(JOURNAL);
    let mut changes = Vec::new();
    let mut skipped = 0;
    let mut parents = BTreeSet::new();
    for (name, (e, source, selected)) in &files {
        let target = asset(root, name)?;
        let before = restore::current(&target)?;
        if !selected && before.as_ref() != Some(&e.patched) && before.as_ref() != Some(&e.original)
        {
            skipped += 1;
            continue;
        }
        let index = changes.len().to_string();
        if before.as_ref() == Some(&e.original) {
            if !restore::matches(source, &e.original)? {
                return Err(format!("原版備份驗證失敗 {name}。").into());
            }
            continue;
        }
        restore::verified_copy(
            source,
            &work.path().join(&index),
            &e.original,
            format!("原版備份驗證失敗 {name}。"),
        )?;
        if let Some(hash) = &before {
            restore::verified_copy(
                &target,
                &undo.join(&index),
                hash,
                format!("還原前檔案已變更 {name}。"),
            )?;
        }
        parents.insert(target.parent().ok_or("檔案路徑無效")?.to_owned());
        changes.push(Change {
            relative: name.clone(),
            before,
            after: e.original.clone(),
        });
    }
    transaction::save(&undo.join("changes.json"), &changes)?;
    for dir in parents {
        fs::create_dir_all(dir)?;
    }
    fs::rename(undo, &journal)?;
    let commit = (|| -> Result<()> {
        for (i, c) in changes.iter().enumerate() {
            let target = asset(root, &c.relative)?;
            if restore::current(&target)? != c.before {
                return Err(format!("還原前檔案已變更 {}。", c.relative).into());
            }
            fs::rename(work.path().join(i.to_string()), &target)?;
            if !restore::matches(&target, &c.after)? {
                return Err(format!("還原後驗證失敗 {}。", c.relative).into());
            }
        }
        if installed {
            fs::rename(&active, journal.join("active"))?;
        }
        fs::rename(&journal, work.path().join("completed"))?;
        Ok(())
    })();
    if let Err(e) = commit {
        recover(root).map_err(|recovery| format!("{e}；作業中斷，復原暫存已保留：{recovery}"))?;
        return Err(e);
    }
    Ok((files.len() - skipped, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_backup_is_detected_before_replacing_any_file() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = &game.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let active = crate::game::backup_dir(&root).join("active");
        fs::create_dir_all(active.join(".res/default_package"))?;
        fs::create_dir_all(root.join(".res/default_package"))?;
        let mut entries = vec![];
        for name in [".res/default_package/test.r", "resources.assets"] {
            fs::write(active.join(name), b"old")?;
            fs::write(root.join(name), b"new")?;
            let hash = restore::current(&active.join(name))?.unwrap();
            entries.push(Entry {
                relative: name.into(),
                original: hash.clone(),
                patched: hash,
            });
        }
        transaction::save(&active.join("patch.json"), &entries)?;
        fs::write(active.join("resources.assets"), b"broken")?;
        assert!(apply(root, from_active(&active)?).is_err());
        assert_eq!(fs::read(root.join(".res/default_package/test.r"))?, b"new");
        assert!(active.join("patch.json").is_file());
        assert!(!crate::game::backup_dir(&root).join(JOURNAL).exists());
        fs::write(active.join("resources.assets"), b"old")?;
        let q = serde_json::json!({"crossVersion":true});
        crate::run_jp("restore", &q, root, root, &|_| {})?;
        assert_eq!(fs::read(root.join("resources.assets"))?, b"old");
        assert!(!active.exists());
        Ok(())
    }

    #[test]
    fn interrupted_rollback_recovers_overwritten_and_created_files() -> Result<()> {
        let game = tempfile::tempdir()?;
        let root = &game.path().join("AzurPromiliaJP_Data");
        fs::create_dir_all(root)?;
        let backup = crate::game::backup_dir(&root);
        let journal = backup.join(JOURNAL);
        fs::create_dir_all(journal.join("active"))?;
        fs::create_dir_all(root.join(".res/default_package"))?;
        fs::write(journal.join("0"), b"before")?;
        fs::write(root.join("resources.assets"), b"after")?;
        fs::write(root.join(".res/default_package/foo.r"), b"after")?;
        let before = restore::current(&journal.join("0"))?;
        let after = restore::current(&root.join("resources.assets"))?.unwrap();
        let changes = [
            Change {
                relative: "resources.assets".into(),
                before,
                after: after.clone(),
            },
            Change {
                relative: ".res/default_package/foo.r".into(),
                before: None,
                after,
            },
        ];
        transaction::save(&journal.join("changes.json"), &changes)?;
        recover(root)?;
        recover(root)?;
        assert_eq!(fs::read(root.join("resources.assets"))?, b"before");
        assert!(!root.join(".res/default_package/foo.r").exists());
        assert!(backup.join("active").is_dir());
        assert!(!journal.exists());
        assert!(asset(root, "boot.config").is_err());
        assert!(asset(root, ".res/default_package/../boot.config").is_err());
        Ok(())
    }
}
