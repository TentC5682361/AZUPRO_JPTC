use crate::{
    game::Result,
    manifest::Catalog,
    restore::{self, Entry},
};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

pub fn save<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or("檔案路徑無效")?)?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.flush()?;
    tmp.persist(path)?;
    Ok(())
}
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(File::open(path)?)?)
}
pub fn read_or<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if path.try_exists()? {
        read(path)
    } else {
        Ok(T::default())
    }
}
pub fn original(active: &Path, e: &Entry) -> Result<PathBuf> {
    let vault = restore::inside(active, &format!("originals/{}", e.original))?;
    if vault.is_file() {
        Ok(vault)
    } else {
        restore::inside(active, &e.relative)
    }
}
pub struct State {
    pub previous: Vec<Entry>,
    pub hashes: BTreeMap<String, Option<String>>,
    pub originals: HashMap<PathBuf, PathBuf>,
}
impl State {
    pub fn load(root: &Path, active: &Path) -> Result<Self> {
        let previous = if active.is_dir() {
            restore::recover(root, active)?;
            restore::receipt(active)?
        } else {
            vec![]
        };
        let mut hashes = BTreeMap::new();
        let mut originals = HashMap::new();
        for e in &previous {
            let p = restore::inside(root, &e.relative)?;
            let hash = restore::current(&p)?;
            if hash.as_ref() == Some(&e.patched) {
                originals.insert(p, original(active, e)?);
            }
            hashes.insert(e.relative.clone(), hash);
        }
        Ok(Self {
            previous,
            hashes,
            originals,
        })
    }
    pub fn retained(&self, e: &Entry) -> bool {
        self.hashes.get(&e.relative).and_then(Option::as_ref) == Some(&e.patched)
    }
    pub fn source(&self, path: &Path) -> PathBuf {
        self.originals
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_owned())
    }
}

pub struct Stage {
    pub dir: tempfile::TempDir,
    pub files: indexmap::IndexMap<String, Entry>,
    pub recovered: BTreeMap<String, (tempfile::TempPath, String)>,
    pub pending: Option<crate::drift::Pending>,
}
impl Stage {
    pub fn new(base: &Path) -> Result<Self> {
        Ok(Self {
            dir: tempfile::tempdir_in(base)?,
            files: Default::default(),
            recovered: BTreeMap::new(),
            pending: None,
        })
    }
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn add(&mut self, relative: &str, stock: &[u8], rebuilt: &[u8]) -> Result<()> {
        use sha2::{Digest, Sha256};
        if relative.ends_with(".r") && rebuilt != stock {
            return Err(format!("{relative}: game bundle modification is disabled in this edition.").into());
        }
        let file = restore::inside(self.path(), relative)?;
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, rebuilt)?;
        self.files.insert(
            relative.into(),
            Entry {
                relative: relative.into(),
                original: format!("{:x}", Sha256::digest(stock)),
                patched: format!("{:x}", Sha256::digest(rebuilt)),
            },
        );
        Ok(())
    }
}
pub fn saved_share(dir: &Path) -> Option<PathBuf> {
    ["bin", "zst", "zip"]
        .map(|s| dir.join(format!("share.{s}")))
        .into_iter()
        .find(|p| p.is_file())
}
pub fn cache_share(dir: &Path, path: &Path) -> Result<()> {
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !["bin", "zip", "zst"].contains(&suffix.as_str()) {
        return Err("不支援的資源包副檔名".into());
    }
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    fs::copy(path, tmp.path())?;
    tmp.persist(dir.join(format!("share.{suffix}")))?;
    for ext in ["bin", "zip", "zst"] {
        let p = dir.join(format!("share.{ext}"));
        if ext != suffix && p.is_file() {
            fs::remove_file(p)?;
        }
    }
    Ok(())
}

/// The caller holds operation.lock for the complete scan, staging and commit.
pub fn install(
    root: &Path,
    active: &Path,
    catalog: &Catalog,
    stage: &Stage,
    share: Option<&Path>,
    metadata: &BTreeMap<&str, serde_json::Value>,
) -> Result<Vec<String>> {
    if active.try_exists()? {
        return Err("已有 AP Text Bridge 補丁備份，請先還原。".into());
    }
    let work = tempfile::tempdir_in(crate::game::backup_dir(&root))?;
    let backup = work.path().join("backup");
    fs::create_dir(&backup)?;
    for e in stage.files.values() {
        let target = restore::inside(root, &e.relative)?;
        let original = restore::inside(&backup, &e.relative)?;
        fs::create_dir_all(original.parent().unwrap())?;
        restore::verified_copy(
            &target,
            &original,
            &e.original,
            format!("遊戲檔案已變更，請重新掃描 {}。", e.relative),
        )?;
        catalog.verify(root, &e.relative, &original)?;
        let staged = restore::inside(stage.path(), &e.relative)?;
        if !restore::matches(&staged, &e.patched)? {
            return Err("補丁驗證失敗".into());
        }
    }
    save(
        &backup.join("patch.json"),
        &stage.files.values().collect::<Vec<_>>(),
    )?;
    if let Some(share) = share {
        cache_share(&backup, share)?;
    }
    for (key, value) in metadata {
        save(&backup.join(key), value)?;
    }
    fs::rename(&backup, active)?;
    let mut applied: Vec<&Entry> = vec![];
    let write = (|| -> Result<()> {
        for e in stage.files.values() {
            let target = restore::inside(root, &e.relative)?;
            if !restore::matches(&target, &e.original)? {
                return Err(format!("套用前檔案已變更 {}。", e.relative).into());
            }
            fs::rename(restore::inside(stage.path(), &e.relative)?, &target)?;
            applied.push(e);
            if !restore::matches(&target, &e.patched)? {
                return Err(format!("套用後驗證失敗 {}。", e.relative).into());
            }
        }
        Ok(())
    })();
    if let Err(error) = write {
        for e in applied.iter().rev() {
            let target = restore::inside(root, &e.relative)?;
            if !restore::matches(&target, &e.patched)? {
                return Err(format!("{error}；{} 需要從原版備份手動核對。", e.relative).into());
            }
            let tmp = work.path().join("rollback");
            restore::verified_copy(
                &restore::inside(active, &e.relative)?,
                &tmp,
                &e.original,
                "原版備份驗證失敗。".into(),
            )?;
            fs::rename(tmp, target)?;
        }
        fs::rename(active, work.path().join("rolled-back"))?;
        return Err(error);
    }
    Ok(stage.files.keys().cloned().collect())
}

pub fn repair(
    root: &Path,
    active: &Path,
    catalog: &Catalog,
    state: &State,
    stage: &Stage,
    keep: Vec<Entry>,
    metadata: BTreeMap<&str, serde_json::Value>,
) -> Result<Vec<String>> {
    let mut updated: indexmap::IndexMap<_, _> =
        keep.into_iter().map(|e| (e.relative.clone(), e)).collect();
    let vault = active.join("originals");
    fs::create_dir_all(&vault)?;
    let work = tempfile::tempdir_in(active)?;
    let journal = work.path().join("repair");
    fs::create_dir(&journal)?;
    let mut targets: Vec<(String, String, String)> = vec![];
    for e in stage.files.values() {
        updated.insert(e.relative.clone(), e.clone());
        let dest = restore::inside(root, &e.relative)?;
        let recovered = stage.recovered.get(&e.relative);
        let source = recovered.map_or_else(|| state.source(&dest), |(tmp, _)| tmp.to_path_buf());
        let original = if state
            .previous
            .iter()
            .any(|old| old.relative == e.relative && old.original == e.original)
        {
            let saved = original(active, e)?;
            if saved.is_file() {
                saved
            } else {
                vault.join(&e.original)
            }
        } else {
            vault.join(&e.original)
        };
        // A carried translation can already match the staged output. Verify the Japanese
        // backup against the current manifest even when the live file needs no write.
        if original.is_file() {
            if !restore::matches(&original, &e.original)? {
                return Err(format!("修復備份驗證失敗 {}。", e.relative).into());
            }
            catalog.verify(root, &e.relative, &original)?;
        } else {
            let tmp = work.path().join("original");
            restore::verified_copy(
                &source,
                &tmp,
                &e.original,
                format!("修復備份不符 {}。", e.relative),
            )?;
            catalog.verify(root, &e.relative, &tmp)?;
            fs::rename(tmp, &original)?;
        }
        let before = recovered
            .map(|(_, hash)| hash.clone())
            .or_else(|| {
                state
                    .hashes
                    .get(&e.relative)
                    .cloned()
                    .unwrap_or_else(|| Some(e.original.clone()))
            })
            .ok_or("遊戲檔案已移除。")?;
        if before == e.patched {
            if !restore::matches(&dest, &before)? {
                return Err(format!("修復前遊戲檔案已變更 {}。", e.relative).into());
            }
            continue;
        }
        restore::verified_copy(
            &dest,
            &journal.join(targets.len().to_string()),
            &before,
            format!("修復前檔案已變更 {}。", e.relative),
        )?;
        let staged = restore::inside(stage.path(), &e.relative)?;
        if !restore::matches(&staged, &e.patched)? {
            return Err("修復暫存檔驗證失敗。".into());
        }
        targets.push((e.relative.clone(), before, e.patched.clone()));
    }
    let receipt: Vec<_> = updated.into_values().collect();
    let share = saved_share(stage.path());
    if targets.is_empty() && stage.pending.is_none() && share.is_none() && metadata.is_empty() {
        if receipt != state.previous {
            save(&active.join("patch.json"), &receipt)?;
        }
        return Ok(vec![]);
    }
    save(&journal.join("patch.json"), &state.previous)?;
    save(&journal.join("targets.json"), &targets)?;
    if !metadata.is_empty() {
        let mut before = BTreeMap::new();
        for &name in metadata.keys() {
            let file = active.join(name);
            let value = if file.try_exists()? {
                Some(read::<serde_json::Value>(&file)?)
            } else {
                None
            };
            before.insert(name, value);
        }
        save(&journal.join("metadata.json"), &before)?;
    }
    if stage.pending.is_some() {
        let previous: crate::drift::Pending = read_or(&active.join("pending_text.json"))?;
        save(&journal.join("pending_text.json"), &previous)?;
    }
    if share.is_some() {
        let previous = journal.join("previous_share");
        fs::create_dir(&previous)?;
        if let Some(old) = saved_share(active) {
            cache_share(&previous, &old)?;
        }
    }
    fs::rename(&journal, active.join("repair"))?;
    let commit = (|| -> Result<()> {
        for (name, before, after) in &targets {
            let dest = restore::inside(root, name)?;
            if !restore::matches(&dest, before)? {
                return Err(format!("修復前遊戲檔案已變更 {name}。").into());
            }
            fs::rename(restore::inside(stage.path(), name)?, &dest)?;
            if !restore::matches(&dest, after)? {
                return Err(format!("修復後驗證失敗 {name}。").into());
            }
        }
        if let Some(pending) = &stage.pending {
            save(&active.join("pending_text.json"), pending)?;
        }
        if let Some(path) = &share {
            cache_share(active, path)?;
        }
        for (name, value) in &metadata {
            save(&active.join(name), value)?;
        }
        save(&active.join("patch.json"), &receipt)?;
        fs::rename(active.join("repair"), work.path().join("completed"))?;
        Ok(())
    })();
    if let Err(e) = commit {
        restore::recover(root, active)?;
        return Err(e);
    }
    Ok(targets.into_iter().map(|(s, _, _)| s).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn zero_write_repair_requires_a_manifest_verified_original() -> Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path();
        let active = root.join("active");
        fs::create_dir(&active)?;
        let relative = ".res/default_package/BundleFiles/renamed.r";
        let target = root.join(relative);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(&target, b"carried bytes")?;
        let state = State {
            previous: vec![],
            hashes: Default::default(),
            originals: Default::default(),
        };
        let mut stage = Stage::new(root)?;
        stage.add(relative, b"carried bytes", b"carried bytes")?;
        let result = repair(
            root,
            &active,
            &Catalog::default(),
            &state,
            &stage,
            vec![],
            BTreeMap::new(),
        );
        assert!(result.unwrap_err().to_string().contains("資源清單"));
        assert_eq!(fs::read(&target)?, b"carried bytes");
        assert!(!active.join("patch.json").exists());
        assert_eq!(fs::read_dir(active.join("originals"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn interrupted_pack_upgrade_recovers_files_cache_and_versions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let active = root.join("active");
        let journal = active.join("repair");
        fs::create_dir_all(journal.join("previous_share"))?;
        let old = root.join("previous.zst");
        fs::write(&old, b"old package")?;
        cache_share(&journal.join("previous_share"), &old)?;
        let new = active.join("renamed.bin");
        fs::write(&new, b"replacement package")?;
        cache_share(&active, &new)?;
        assert_eq!(
            fs::read(saved_share(&active).unwrap())?,
            b"replacement package"
        );
        save(
            &journal.join("metadata.json"),
            &json!({"versions.json":{"jp":1},"font_revision.json":null}),
        )?;
        save(&active.join("versions.json"), &json!({"jp":2}))?;
        save(&active.join("font_revision.json"), &json!(3))?;
        let target = root.join("resources.assets");
        fs::write(&target, b"new content")?;
        fs::write(journal.join("0"), b"old content")?;
        let before = restore::current(&journal.join("0"))?.unwrap();
        let after = restore::current(&target)?.unwrap();
        save(
            &journal.join("targets.json"),
            &json!([["resources.assets", before, after]]),
        )?;
        save(&journal.join("patch.json"), &json!([]))?;
        restore::recover(root, &active)?;
        assert_eq!(fs::read(target)?, b"old content");
        assert_eq!(fs::read(saved_share(&active).unwrap())?, b"old package");
        assert!(!active.join("share.bin").exists());
        assert_eq!(
            read::<Value>(&active.join("versions.json"))?,
            json!({"jp":1})
        );
        assert!(!active.join("font_revision.json").exists());
        assert!(!journal.exists());
        Ok(())
    }
}
