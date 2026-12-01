use crate::{
    assets,
    game::Result,
    manifest::{self, Catalog, Manifest, DEFAULT},
    restore::{self, Entry},
    transaction::{self, Stage, State},
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const BUNDLES: &[&str] = &[
    ".res/default_package/BundleFiles/vcnqp22wy61m2n1z1kyxrg.r",
    "StreamingAssets/.res/default_package/6ffhq8vxxcxhajv2smenba.r",
    "StreamingAssets/.res/default_package/f4izs5z5g3dowxewfbsww.r",
    "StreamingAssets/.res/default_package/vrvljtvqpritdz11tc6eg.r",
];

#[derive(Serialize, Deserialize)]
struct Scan {
    manifest: Option<String>,
    paths: BTreeSet<String>,
    #[serde(default)]
    existing: BTreeMap<String, String>,
}

fn camera_paths(
    root: &Path,
    update: Option<&Manifest>,
    previous: &[Entry],
) -> Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    let Some(update) = update else {
        for &relative in BUNDLES {
            if restore::inside(root, relative)?.is_file() {
                paths.insert(relative.into());
            }
        }
        return Ok(paths);
    };
    let mut downloaded = BTreeSet::new();
    for path in manifest::local_files(root, DEFAULT)? {
        let name = path.file_name().unwrap().to_string_lossy();
        if update.owns(&name) {
            downloaded.insert(name.into_owned());
            paths.insert(manifest::rel(root, &path)?);
        }
    }
    for relative in BUNDLES[1..]
        .iter()
        .copied()
        .chain(previous.iter().map(|e| e.relative.as_str()))
    {
        let name = relative.rsplit('/').next().unwrap_or_default();
        if relative.starts_with("StreamingAssets/")
            && update.owns(name)
            && !downloaded.contains(name)
            && restore::inside(root, relative)?.is_file()
        {
            paths.insert(relative.into());
        }
    }
    Ok(paths)
}

fn candidates(
    root: &Path,
    known: Option<&Scan>,
    state: &State,
    scan: &mut Scan,
) -> Result<BTreeSet<String>> {
    let retained = state
        .previous
        .iter()
        .filter(|e| state.retained(e))
        .map(|e| e.relative.as_str())
        .collect::<BTreeSet<_>>();
    let Some(known) = known.filter(|s| s.manifest == scan.manifest) else {
        return Ok(scan
            .paths
            .iter()
            .filter(|p| !retained.contains(p.as_str()))
            .cloned()
            .collect());
    };
    let mut candidates = scan
        .paths
        .iter()
        .filter(|p| {
            !known.paths.contains(*p)
                || (state.hashes.contains_key(*p) && !retained.contains(p.as_str()))
        })
        .cloned()
        .collect::<BTreeSet<_>>();
    for (p, hash) in &known.existing {
        if !scan.paths.contains(p) {
            continue;
        }
        if restore::matches(&restore::inside(root, p)?, hash)? {
            scan.existing.insert(p.clone(), hash.clone());
            candidates.remove(p);
        } else {
            candidates.insert(p.clone());
        }
    }
    Ok(candidates)
}

pub fn apply(root: &Path, log: &dyn Fn(&str)) -> Result<(usize, Vec<String>)> {
    let root = dunce::canonicalize(root)?;
    let backup = crate::game::backup_dir(&root);
    let active = backup.join("deblur");
    let state = State::load(&root, &active)?;
    let mut catalog = Catalog::default();
    if let Some(m) = Manifest::load(&root, DEFAULT)? {
        catalog.update.insert(DEFAULT.into(), m);
    }
    let update = catalog.update.get(DEFAULT);
    let record = active.join("scan.json");
    let known: Option<Scan> = transaction::read_or(&record)?;
    let mut scan = Scan {
        manifest: update.map(|m| m.fingerprint.clone()),
        paths: camera_paths(&root, update, &state.previous)?,
        existing: BTreeMap::new(),
    };
    let candidates = candidates(&root, known.as_ref(), &state, &mut scan)?;
    let mut stage = Stage::new(&backup)?;
    if !candidates.is_empty() {
        log(&format!(
            "正在從 {} 個本機封包辨識鏡頭資源…",
            candidates.len()
        ));
        let paths = candidates
            .into_iter()
            .map(|p| Ok((restore::inside(&root, &p)?, p)))
            .collect::<Result<Vec<_>>>()?;
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(8)
            .min(paths.len());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let matches: Vec<_> = pool.install(|| {
            paths
                .par_iter()
                .map(|(path, _)| {
                    assets::contains_camera_path(path)
                        .map_err(|e| format!("{}：{e}", path.display()))
                })
                .collect()
        });
        for ((path, relative), found) in paths.into_iter().zip(matches) {
            if !found? {
                continue;
            }
            log(&format!(
                "正在驗證本機鏡頭資料：{}",
                path.file_name().unwrap().to_string_lossy()
            ));
            let stock = fs::read(&path)?;
            let (rebuilt, count) = assets::camera_rewrite(&stock)?;
            if count == 0 {
                continue;
            }
            if stock == rebuilt {
                scan.existing
                    .insert(relative, format!("{:x}", Sha256::digest(&stock)));
            } else {
                stage.add(&relative, &stock, &rebuilt)?;
            }
        }
    }
    if !stage.files.is_empty() {
        if let Some(m) = Manifest::load(&root.join("StreamingAssets"), DEFAULT)? {
            catalog.builtin.insert(DEFAULT.into(), m);
        }
    }
    let written = if active.join("patch.json").is_file() {
        if stage.files.is_empty()
            && scan.existing.is_empty()
            && !state
                .previous
                .iter()
                .any(|e| scan.paths.contains(&e.relative) && state.retained(e))
        {
            return Err("目前的日服清單找不到可驗證的反虛化鏡頭資源。".into());
        }
        let files = transaction::repair(
            &root,
            &active,
            &catalog,
            &state,
            &stage,
            state.previous.clone(),
            BTreeMap::new(),
        )?;
        transaction::save(&record, &scan)?;
        files.len()
    } else if stage.files.is_empty() {
        if scan.existing.is_empty() {
            return Err("找不到可套用的日服鏡頭資源。".into());
        }
        0
    } else {
        let metadata = BTreeMap::from([("scan.json", serde_json::to_value(&scan)?)]);
        transaction::install(&root, &active, &catalog, &stage, None, &metadata)?.len()
    };
    Ok((written, scan.existing.into_keys().collect()))
}
