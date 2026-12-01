use crate::{
    assets,
    game::Result,
    manifest::{self, Catalog, DEFAULT, RAW, STATIC},
    textcore,
    transaction::State,
};
use indexmap::IndexMap;
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub const FAMILIES: [&str; 3] = ["a00", "b00", "c00"];
pub const FONT_IDS: [&str; 11] = [
    "a00",
    "b00",
    "c00",
    "a00_jp_input_noheight",
    "b00_jp_input_noheight",
    "a00_sdf",
    "a00_fallback",
    "b00_sdf",
    "b00_fallback",
    "c00_sdf",
    "c00_fallback",
];
const TW_FONTS: [&str; 3] = [
    "a66pm5ie1rrjguuzlsyq.r",
    "qagwbpouz9gmykhtik1ldw.r",
    "p4hifvtlpthiunufa1lslg.r",
];
const JP_FONTS: [&str; 5] = [
    "xlpsyuxnoz1cjmawi1wcxa.r",
    "awcxxitzquckttvmx0c5q.r",
    "rpgxilrqhjgj9am5g799fa.r",
    "e5e4oijae8zliat91bgbw.r",
    "hqqoy0ojvzpggukcf5m85w.r",
];
pub type FontTargets = IndexMap<String, String>;
pub type Notes = Vec<(String, String)>;
pub type TextSlots = IndexMap<String, (String, assets::TextAsset)>;
fn paths(base: &Path, package: &str, name: &str) -> Vec<PathBuf> {
    let dir = base.join(".res").join(package);
    [dir.join(name), dir.join("BundleFiles").join(name)]
        .into_iter()
        .filter(|p| p.is_file())
        .collect()
}
fn builtin_font(id: &str, locale: &str) -> String {
    let idx = FONT_IDS.iter().position(|&s| s == id).unwrap();
    let file = if locale == "cht" {
        TW_FONTS[idx]
    } else {
        JP_FONTS[idx.min(JP_FONTS.len() - 1)]
    };
    format!("StreamingAssets/.res/default_package/{file}")
}
pub struct Hints {
    labels: BTreeMap<String, BTreeSet<PathBuf>>,
    fonts: BTreeMap<String, BTreeSet<PathBuf>>,
}
impl Hints {
    pub fn new(
        root: &Path,
        locale: &str,
        cat: &Catalog,
        state: Option<&State>,
        log: &dyn Fn(&str),
    ) -> Self {
        let mut out = Self {
            labels: Default::default(),
            fonts: Default::default(),
        };
        let prefix = format!("/resourceslang/{locale}/");
        let mut suffixes = BTreeMap::new();
        let ids = if locale == "jp" {
            &FONT_IDS[..]
        } else {
            &FAMILIES[..]
        };
        for &id in ids {
            let (family, suffix) = id.split_once('_').unwrap_or((id, ""));
            if ["sdf", "fallback"].contains(&suffix) {
                suffixes.insert(
                    format!(
                        "{prefix}ui/fontasset/{}sdf_{family}.asset",
                        if suffix == "fallback" {
                            "fallback_"
                        } else {
                            ""
                        }
                    ),
                    id,
                );
            } else {
                for ext in ["ttf", "otf"] {
                    suffixes.insert(format!("{prefix}ui/font/{id}.{ext}"), id);
                }
            }
        }
        for (channel, base, manifests) in [
            ("update", root.to_owned(), &cat.update),
            ("builtin", root.join("StreamingAssets"), &cat.builtin),
        ] {
            let result = (|| -> Result<()> {
                let d = manifests.get(DEFAULT).ok_or("缺少封包清單")?;
                let r = manifests.get(RAW).ok_or("缺少字串池清單")?;
                if d.version != r.version {
                    return Err("清單與字串池版本無法配對".into());
                }
                let names: BTreeSet<_> = r
                    .assets
                    .iter()
                    .filter(|(_, k)| *k == 1)
                    .map(|(b, _)| r.owner(*b))
                    .collect::<Result<_>>()?;
                if names.len() != 1 {
                    return Err("字串池定位不唯一".into());
                }
                let pp = paths(&base, RAW, names.into_iter().next().unwrap());
                if pp.len() != 1 {
                    return Err("找不到唯一的本機字串池".into());
                }
                let source = state
                    .map(|s| s.source(&pp[0]))
                    .unwrap_or_else(|| pp[0].clone());
                let pool = textcore::PathPool::read(&source)?;
                if !pool
                    .get(1)?
                    .to_ascii_lowercase()
                    .ends_with("/vstring.bytes")
                {
                    return Err("字串池路徑校驗失敗".into());
                }
                let mut matches: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
                for &(bundle, key) in &d.assets {
                    let value = pool.get(key)?.to_ascii_lowercase();
                    if let Some(pos) = value.find(&prefix) {
                        let suffix = &value[pos..];
                        let kind = if suffix.ends_with("/ast_statictextkeyconfig.asset") {
                            Some("labels")
                        } else {
                            suffixes.get(suffix).copied()
                        };
                        if let Some(kind) = kind {
                            matches.entry(kind).or_default().insert(d.owner(bundle)?);
                        }
                    }
                }
                for (kind, names) in matches {
                    let mut found = BTreeSet::new();
                    for name in names {
                        let mut files = paths(&base, DEFAULT, name);
                        if files.is_empty()
                            && kind != "labels"
                            && locale == "jp"
                            && channel == "update"
                        {
                            files = paths(&root.join("StreamingAssets"), DEFAULT, name);
                        }
                        if files.is_empty() && kind == "labels" {
                            found.clear();
                            break;
                        }
                        found.extend(files);
                    }
                    if !found.is_empty() {
                        if kind == "labels" {
                            out.labels.insert(format!("{channel}_labels"), found);
                        } else if channel == "update" {
                            out.fonts.insert(kind.into(), found);
                        }
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                log(&format!("無法使用 {channel} 路徑索引，改用封包搜尋：{e}"))
            }
        }
        out
    }
}
fn source(path: &Path, state: Option<&State>) -> PathBuf {
    state
        .map(|s| s.source(path))
        .unwrap_or_else(|| path.to_owned())
}
pub fn scan_text(
    root: &Path,
    locale: &str,
    cat: &Catalog,
    hints: &Hints,
    state: Option<&State>,
    only: Option<&BTreeSet<String>>,
    candidates: Option<&BTreeSet<String>>,
) -> Result<(TextSlots, Notes)> {
    let mut slots = TextSlots::new();
    let mut errors = vec![];
    for (channel, base, manifests) in [
        ("update", root.to_owned(), &cat.update),
        ("builtin", root.join("StreamingAssets"), &cat.builtin),
    ] {
        for (kind, package) in [("labels", DEFAULT), ("startup", STATIC)] {
            let slot = format!("{channel}_{kind}");
            if only.is_some_and(|s| !s.contains(&slot)) {
                continue;
            }
            let select = |path: &Path| {
                candidates.is_none_or(|s| manifest::rel(root, path).is_ok_and(|r| s.contains(&r)))
            };
            if let Some(files) = hints.labels.get(&slot).filter(|f| f.len() == 1) {
                let path = files.first().unwrap();
                if select(path) {
                    if let Ok(mut a) = assets::scan_text(&source(path, state), kind, locale) {
                        if a.len() == 1 {
                            slots.insert(slot, (manifest::rel(root, path)?, a.pop().unwrap()));
                            continue;
                        }
                    }
                }
            }
            let files: Vec<_> = manifest::listed_files(&base, package, manifests.get(package))?
                .into_iter()
                .filter(|p| select(p))
                .collect();
            let values: Vec<_> = files
                .par_iter()
                .map(|p| assets::scan_text(&source(p, state), kind, locale))
                .collect();
            for (path, v) in files.iter().zip(values) {
                match v {
                    Err(e) => errors.push((manifest::rel(root, path)?, e.to_string())),
                    Ok(found) => {
                        for asset in found {
                            if let Some((first, _)) = slots.get(&slot) {
                                return Err(format!(
                                    "找到多份 {slot} 資產。請核對 {first} 和 {}。",
                                    path.display()
                                )
                                .into());
                            }
                            slots.insert(slot.clone(), (manifest::rel(root, path)?, asset));
                        }
                    }
                }
            }
        }
    }
    Ok((slots, errors))
}
fn find_fonts(
    paths: &[PathBuf],
    locale: &str,
    ids: &[&str],
    state: Option<&State>,
) -> BTreeMap<String, Vec<PathBuf>> {
    let mut out = BTreeMap::<String, Vec<PathBuf>>::new();
    let jobs: Vec<_> = paths
        .par_iter()
        .map(|p| assets::font_names(&source(p, state), locale, ids).unwrap_or_default())
        .collect();
    for (p, names) in paths.iter().zip(jobs) {
        for name in names {
            out.entry(name).or_default().push(p.clone());
        }
    }
    out
}
pub fn font_targets(
    root: &Path,
    locale: &str,
    cat: &Catalog,
    hints: &Hints,
    state: Option<&State>,
) -> Result<FontTargets> {
    let expected = if locale == "jp" {
        &FONT_IDS[..]
    } else {
        &FAMILIES[..]
    };
    let manifest = cat.update.get(DEFAULT);
    let mut out = FontTargets::new();
    for &id in expected {
        if let Some(files) = hints.fonts.get(id).filter(|v| v.len() == 1) {
            let path = files.first().unwrap();
            if assets::font_names(&source(path, state), locale, &[id])
                .is_ok_and(|v| v.iter().any(|s| s == id))
            {
                out.insert(id.into(), manifest::rel(root, path)?);
            }
        }
    }
    let missing: Vec<_> = expected
        .iter()
        .copied()
        .filter(|id| !out.contains_key(*id))
        .collect();
    let updates = if let Some(m) = manifest.filter(|_| !missing.is_empty()) {
        let files: Vec<_> = manifest::local_files(root, DEFAULT)?
            .into_iter()
            .filter(|p| m.owns(&p.file_name().unwrap().to_string_lossy()))
            .collect();
        find_fonts(&files, locale, &missing, state)
    } else {
        Default::default()
    };
    for id in missing {
        if let Some(matches) = updates.get(id) {
            if matches.len() != 1 {
                return Err(format!("新版清單有多份 {id} 字型封包，無法確認要使用哪一份。").into());
            }
            out.insert(id.into(), manifest::rel(root, &matches[0])?);
            continue;
        }
        let p = builtin_font(id, locale);
        if locale == "cht"
            || (root.join(&p).is_file()
                && manifest.is_none_or(|m| m.owns(p.rsplit('/').next().unwrap())))
        {
            out.insert(id.into(), p);
        }
    }
    if locale == "jp" && out.len() != expected.len() {
        if let Some(m) = manifest {
            let missing: Vec<_> = expected
                .iter()
                .copied()
                .filter(|id| !out.contains_key(*id))
                .collect();
            let files: Vec<_> = manifest::local_files(&root.join("StreamingAssets"), DEFAULT)?
                .into_iter()
                .filter(|p| m.owns(&p.file_name().unwrap().to_string_lossy()))
                .collect();
            for (id, v) in find_fonts(&files, locale, &missing, state) {
                if v.len() == 1 {
                    out.insert(id, manifest::rel(root, &v[0])?);
                }
            }
        }
    }
    Ok(expected
        .iter()
        .filter_map(|id| out.shift_remove_entry(*id))
        .collect())
}
pub fn export_fonts(root: &Path, targets: &FontTargets) -> (textcore::Fonts, Notes) {
    let mut fonts = textcore::Fonts::new();
    let mut notes = vec![];
    for id in FAMILIES {
        let load = (|| -> Result<Vec<u8>> {
            let path = root.join(targets.get(id).ok_or("找不到對應的台服字型封包。")?);
            let bytes = std::fs::read(&path)?;
            Ok(assets::read_font(&bytes, "cht", id)?)
        })();
        match load {
            Ok(bytes) => {
                fonts.insert(id.into(), bytes);
            }
            Err(e) => notes.push((id.into(), format!("略過台服字型：{e}"))),
        }
    }
    (fonts, notes)
}
