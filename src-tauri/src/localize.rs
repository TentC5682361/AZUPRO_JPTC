use crate::{
    assets,
    discovery::{self, FontTargets, Hints, Notes, TextSlots},
    drift::Pending,
    game::{self, Result},
    manifest::{self, Catalog, DEFAULT, RAW, TABLE},
    restore::{self, Entry},
    textcore::{self, Pair, Share},
    transaction::{self, Stage, State},
};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn formatted(n: usize) -> String {
    let s = n.to_string();
    s.chars()
        .enumerate()
        .flat_map(|(i, c)| {
            ((i > 0 && (s.len() - i) % 3 == 0).then_some(','))
                .into_iter()
                .chain(Some(c))
        })
        .collect()
}
pub fn export(root: &Path, output: &Path, log: &dyn Fn(&str)) -> Result<Value> {
    if !output.is_absolute()
        || !output
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("bin"))
    {
        return Err("請選擇 .bin 輸出檔案".into());
    }
    let cat = Catalog::read(root, log)?;
    let version = cat
        .update
        .get(DEFAULT)
        .or_else(|| cat.builtin.get(DEFAULT))
        .ok_or("找不到台服資源版本清單。")?
        .version;
    let inventory = cat.inventory(root)?;
    let pair = stock_pair(root, "cht", &inventory)?;
    for path in [&pair.pool_path, &pair.table_path] {
        cat.verify(root, &manifest::rel(root, path)?, path)?;
    }
    let hints = Hints::new(root, "cht", &cat, None, log);
    log("正在辨識更新包與內建包的介面及啟動文本…");
    let (slots, errors) = discovery::scan_text(root, "cht", &cat, &hints, None, None, None)?;
    if !slots.keys().any(|k| k.ends_with("_labels")) {
        return Err("找不到固定介面文字。".into());
    }
    for (relative, _) in slots.values() {
        cat.verify(root, relative, &root.join(relative))?;
    }
    let mut texts: textcore::Assets = slots
        .into_iter()
        .map(|(slot, (_, asset))| (slot, asset.texts))
        .collect();
    texts.insert(
        "resources".into(),
        assets::read_resources(&fs::read(root.join("resources.assets"))?, "cht")?,
    );
    log("正在提取台服字型…");
    let targets = discovery::font_targets(root, "cht", &cat, &hints, None)?;
    let (fonts, notes) = discovery::export_fonts(root, &targets);
    for id in fonts.keys() {
        let relative = &targets[id];
        cat.verify(root, relative, &root.join(relative))?;
    }
    log("正在壓縮資源包…");
    let share = textcore::export_share(&pair, version, output, &texts, &fonts, || {
        if Catalog::read(root, &|_| {})?.fingerprints() != cat.fingerprints() {
            return Err("提取期間台服清單已更新，請重新提取。".into());
        }
        Ok(())
    })?;
    let mut rows = vec![
        json!(["台服資源版本", version]),
        json!(["主文本", share.count]),
    ];
    rows.extend(share.assets.iter().map(|(k, v)| json!([k, v.len()])));
    rows.extend(
        share
            .fonts
            .keys()
            .map(|k| json!([format!("字型 {k}"), "已匯出"])),
    );
    rows.extend(errors.into_iter().chain(notes).map(|e| json!(e)));
    Ok(
        json!({"rows":rows,"summary":format!("已提取 {} 筆主文本",formatted(share.count)),"output":output.parent()}),
    )
}
fn is_main(path: &str) -> bool {
    path.split('/').any(|s| s == RAW || s == TABLE)
}
fn stock_pair(root: &Path, locale: &str, inventory: &BTreeSet<String>) -> Result<Pair> {
    let allowed = inventory
        .iter()
        .filter(|p| is_main(p))
        .map(|p| root.join(p))
        .collect();
    textcore::scan(root, locale, Some(&allowed))
}
fn classify(p: &str, font_paths: &BTreeSet<&str>) -> Result<String> {
    if font_paths.contains(p) {
        return Ok("font".into());
    }
    if is_main(p) {
        return Ok("main".into());
    }
    if p == "resources.assets" {
        return Ok("resources".into());
    }
    let channel = if p.starts_with("StreamingAssets/") {
        "builtin"
    } else {
        "update"
    };
    match p
        .split('/')
        .find(|s| *s == DEFAULT || *s == manifest::STATIC)
    {
        Some(DEFAULT) => Ok(format!("{channel}_labels")),
        Some(_) => Ok(format!("{channel}_startup")),
        _ => Err(format!("無法辨識補丁檔案 {p}。").into()),
    }
}
fn slot_texts<'a>(share: &'a Share, slot: &str) -> Option<&'a textcore::Texts> {
    share.assets.get(slot).or_else(|| {
        let (channel, kind) = slot.split_once('_')?;
        let other = if channel == "update" {
            "builtin"
        } else {
            "update"
        };
        share.assets.get(&format!("{other}_{kind}"))
    })
}
struct Review<'a> {
    pending: Pending,
    previous: &'a Share,
    originals: BTreeMap<String, &'a Entry>,
    active: &'a Path,
}
impl Review<'_> {
    fn old_texts(&self, slot: &str, path: &str, state: &State) -> Result<Option<assets::Texts>> {
        let Some(e) = self.originals.get(slot) else {
            return Ok(None);
        };
        if path == e.relative
            && (state.retained(e) || state.hashes[path].as_ref() == Some(&e.original))
        {
            return Ok(None);
        }
        let original = transaction::original(self.active, e)?;
        if !restore::matches(&original, &e.original)? {
            return Err(format!("無法核對舊版日文原始備份 {}。", e.relative).into());
        }
        if slot == "resources" {
            return Ok(Some(assets::read_resources(&fs::read(original)?, "jp")?));
        }
        let kind = slot.split_once('_').ok_or("無法辨識文本類型。")?.1;
        let mut found = assets::scan_text(&original, kind, "jp")?;
        if found.len() != 1 {
            return Err(format!("無法唯一辨識舊版 {slot} 日文備份。").into());
        }
        Ok(found.pop().map(|asset| asset.texts))
    }
}
// A delta update can carry a translated UnityFS segment into a differently named pack.
// Accept a reconstructed backup only when the new manifest verifies the entire pack.
fn recover_moved_text(
    root: &Path,
    active: &Path,
    cat: &Catalog,
    stage: &mut Stage,
    slots: &mut TextSlots,
    removed: &BTreeMap<String, Vec<&Entry>>,
    log: &dyn Fn(&str),
) -> Result<()> {
    use sha2::{Digest, Sha256};
    for (slot, (relative, asset)) in slots.iter_mut() {
        let Some(previous) = removed.get(slot) else {
            continue;
        };
        let current = restore::inside(root, relative)?;
        if cat.verify(root, relative, &current).is_ok() {
            continue;
        }
        let live = fs::read(&current)?;
        for entry in previous {
            let original = transaction::original(active, entry)?;
            if !restore::matches(&original, &entry.original)? {
                continue;
            }
            let old = assets::scan_text(&original, &asset.kind, "jp")?;
            let [old] = old.as_slice() else { continue };
            if old.size != asset.size {
                continue;
            }
            let bytes = fs::read(&original)?;
            let mut stock = live.clone();
            stock[asset.offset..asset.offset + asset.size]
                .copy_from_slice(&bytes[old.offset..old.offset + old.size]);
            let mut tmp = tempfile::NamedTempFile::new_in(stage.path())?;
            tmp.write_all(&stock)?;
            tmp.flush()?;
            let tmp = tmp.into_temp_path();
            if cat.verify(root, relative, &tmp).is_err() {
                continue;
            }
            let mut found = assets::scan_text(&tmp, &asset.kind, "jp")?;
            if found.len() != 1 {
                continue;
            }
            *asset = found.pop().unwrap();
            stage.recovered.insert(
                relative.clone(),
                (tmp, format!("{:x}", Sha256::digest(&live))),
            );
            log(&format!("已依新版清單驗證換名封包的原始備份：{relative}"));
            break;
        }
    }
    Ok(())
}
fn stage_text(
    root: &Path,
    state: &State,
    stage: &mut Stage,
    share: &Share,
    slots: TextSlots,
    resources: bool,
    review: &mut Review,
    log: &dyn Fn(&str),
) -> Result<()> {
    for (slot, (relative, asset)) in slots {
        let old = review.old_texts(&slot, &relative, state)?;
        let texts = review.pending.edits(
            &slot,
            &asset.texts,
            slot_texts(share, &slot),
            old.as_ref(),
            slot_texts(review.previous, &slot),
        );
        if texts.is_empty()
            && !stage.recovered.contains_key(&relative)
            && !review.originals.contains_key(&slot)
        {
            continue;
        }
        log(&format!("正在重建並回讀 {slot}…"));
        let raw = match stage.recovered.get(&relative) {
            Some((tmp, _)) => fs::read(tmp)?,
            None => fs::read(state.source(&restore::inside(root, &relative)?))?,
        };
        let new = if texts.is_empty() {
            raw.clone()
        } else {
            assets::patch_text(&raw, &asset, &texts)
                .map_err(|e| format!("{slot}（{relative}）：{e}"))?
        };
        stage.add(&relative, &raw, &new)?;
    }
    if resources {
        let raw = fs::read(state.source(&root.join("resources.assets")))?;
        let old = review.old_texts("resources", "resources.assets", state)?;
        let translations = review.pending.edits(
            "resources",
            &assets::read_resources(&raw, "jp")?,
            slot_texts(share, "resources"),
            old.as_ref(),
            slot_texts(review.previous, "resources"),
        );
        log("正在重建並回讀 resources…");
        let rebuilt = assets::patch_resources(&raw, &translations)?;
        if rebuilt != raw || review.originals.contains_key("resources") {
            stage.add("resources.assets", &raw, &rebuilt)?;
        }
    }
    Ok(())
}
fn stage_fonts(
    root: &Path,
    state: &State,
    stage: &mut Stage,
    share: &Share,
    targets: &FontTargets,
    ids: &BTreeSet<String>,
    log: &dyn Fn(&str),
) -> Result<Notes> {
    let mut selected = ids.clone();
    for id in ids {
        selected.insert(format!("{}_sdf", id.split('_').next().unwrap()));
    }
    let paths: BTreeSet<_> = selected.iter().filter_map(|id| targets.get(id)).collect();
    let mut fonts: Vec<_> = targets
        .iter()
        .filter(|(id, p)| {
            !id.ends_with("_fallback")
                && paths.contains(p)
                && share.fonts.contains_key(id.split('_').next().unwrap())
        })
        .collect();
    fonts.sort_by_key(|(id, _)| id.ends_with("_sdf"));
    let mut notes = vec![];
    for (id, relative) in fonts {
        let family = id.split('_').next().unwrap();
        let font = &share.fonts[family];
        log(&format!("正在產生並回讀日服字型 {id}…"));
        let rebuild = (|| -> Result<(Vec<u8>, Vec<u8>)> {
            let stock = fs::read(state.source(&restore::inside(root, relative)?))?;
            let effective = |p: &str| -> Result<Vec<u8>> {
                if stage.files.contains_key(p) {
                    Ok(fs::read(restore::inside(stage.path(), p)?)?)
                } else {
                    Ok(fs::read(restore::inside(root, p)?)?)
                }
            };
            let src = if stage.files.contains_key(relative) {
                fs::read(restore::inside(stage.path(), relative)?)?
            } else {
                stock.clone()
            };
            let new = if id.ends_with("_sdf") {
                let base = targets.get(family).ok_or("缺少對應的來源或後備字型。")?;
                let fallback = targets
                    .get(&format!("{family}_fallback"))
                    .ok_or("缺少對應的來源或後備字型。")?;
                assets::route_static(&src, family, font, &effective(base)?, &effective(fallback)?)?
            } else {
                assets::rebuild_font(&src, id, font)?
            };
            Ok((stock, new))
        })();
        match rebuild {
            Ok((stock, new)) => {
                if new != stock {
                    stage.add(relative, &stock, &new)?;
                }
            }
            Err(e) => notes.push((id.clone(), format!("略過：{e}"))),
        }
    }
    Ok(notes)
}
pub struct Report {
    pub backup: PathBuf,
    pub checked: usize,
    pub written: Vec<String>,
    pub retained: usize,
    pub notes: Notes,
    pub held: Notes,
    pub unresolved: Vec<String>,
}
fn main_pair(
    root: &Path,
    state: &State,
    inventory: &BTreeSet<String>,
    new: &BTreeSet<String>,
    force: bool,
) -> Result<Option<Pair>> {
    let active: HashSet<_> = inventory
        .iter()
        .filter(|s| is_main(s))
        .map(|s| root.join(s))
        .collect();
    let mut candidates: HashSet<_> = state
        .previous
        .iter()
        .filter(|e| is_main(&e.relative) && state.hashes[&e.relative].is_some())
        .map(|e| root.join(&e.relative))
        .filter(|p| active.contains(p))
        .collect();
    let fresh: HashSet<_> = new
        .iter()
        .filter(|s| is_main(s))
        .map(|s| root.join(s))
        .collect();
    candidates.extend(fresh.iter().cloned());
    let mut pairs = textcore::discover(root, &state.originals, Some(&candidates))?;
    if pairs.is_empty() && fresh.is_empty() {
        pairs = textcore::discover(root, &state.originals, Some(&active))?;
    }
    if pairs.is_empty() {
        return Err("更新後找不到相容的 JP 主字串池與語言索引。".into());
    }
    let score = |p: &Pair| fresh.contains(&p.pool_path) as u8 + fresh.contains(&p.table_path) as u8;
    let best = pairs.iter().map(score).max().unwrap();
    pairs.retain(|p| score(p) == best && p.locales.iter().any(|s| s == "jp"));
    if pairs.len() != 1 {
        return Err("更新後無法唯一確認 JP 主字串池與語言索引。".into());
    }
    let p = pairs.pop().unwrap();
    if !force
        && [&p.pool_path, &p.table_path]
            .iter()
            .all(|path| state.originals.contains_key(*path))
    {
        Ok(None)
    } else {
        Ok(Some(p))
    }
}
fn stage_main(
    pair: Option<&Pair>,
    share: &Share,
    stage: &mut Stage,
    review: &mut Review,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let Some(pair) = pair else { return Ok(0) };
    log("正在寫入並回讀主文本…");
    let old = match (review.originals.get(RAW), review.originals.get(TABLE)) {
        (Some(pool), Some(table))
            if pool.original != pair.pool_sha256 || table.original != pair.table_sha256 =>
        {
            log("正在逐筆比對前後兩版日文主文本…");
            Some(textcore::previous_jp(
                &transaction::original(review.active, pool)?,
                &pool.original,
                &transaction::original(review.active, table)?,
                &table.original,
            )?)
        }
        (None, Some(_)) | (Some(_), None) => {
            return Err("舊版主文本的原始備份不成對，無法核對文字變更。".into())
        }
        _ => None,
    };
    let (n, files) = textcore::stage_main(pair, share, stage.path(), |name, key, jp, tw| {
        review
            .pending
            .main(name, key, jp, tw, old.as_ref(), review.previous)
    })?;
    for e in files {
        stage.files.insert(
            e.relative.clone(),
            Entry {
                relative: e.relative,
                original: e.original,
                patched: e.patched,
            },
        );
    }
    Ok(n)
}
fn metadata(
    cat: &Catalog,
    versions: &Value,
    inventory: &BTreeSet<String>,
    targets: &FontTargets,
    notes: &Notes,
) -> BTreeMap<&'static str, Value> {
    let mut m = BTreeMap::from([
        ("candidates.json", json!(inventory)),
        ("manifests.json", json!(cat.fingerprints())),
        ("font_targets.json", json!(targets)),
        ("versions.json", versions.clone()),
    ]);
    if !notes.iter().any(|(_, s)| s.starts_with("略過")) {
        m.insert("font_revision.json", json!(3));
    }
    m
}
pub fn apply(
    root: &Path,
    path: Option<&Path>,
    repair_only: bool,
    log: &dyn Fn(&str),
) -> Result<Report> {
    let backup = crate::game::backup_dir(&root);
    let active = backup.join("active");
    let installed = active.is_dir();
    if repair_only && !active.join("patch.json").is_file() {
        return Err("找不到已安裝的中文包紀錄，請先安裝。".into());
    }
    let versions = game::versions(root)?;
    let state = State::load(root, &active)?;
    let cat = Catalog::read(root, log)?;
    let inventory = cat.inventory(root)?;
    if !installed {
        let input = path.ok_or("請先選擇台服資源包。")?;
        let hints = Hints::new(root, "jp", &cat, None, log);
        let targets = discovery::font_targets(root, "jp", &cat, &hints, None)?;
        let pair = stock_pair(root, "jp", &inventory)?;
        let (slots, _) = discovery::scan_text(root, "jp", &cat, &hints, None, None, None)?;
        if !slots.keys().any(|s| s.ends_with("_labels")) {
            return Err("找不到固定介面文字。".into());
        }
        let mut stage = Stage::new(&backup)?;
        transaction::cache_share(stage.path(), input)?;
        let input = transaction::saved_share(stage.path()).ok_or("無法暫存台服資源包。")?;
        let share = textcore::load_share(&input)?;
        let mut review = Review {
            pending: Pending::default(),
            previous: &share,
            originals: BTreeMap::new(),
            active: &active,
        };
        stage_main(Some(&pair), &share, &mut stage, &mut review, log)?;
        stage_text(
            root,
            &state,
            &mut stage,
            &share,
            slots,
            true,
            &mut review,
            log,
        )?;
        let notes = stage_fonts(
            root,
            &state,
            &mut stage,
            &share,
            &targets,
            &targets.keys().cloned().collect(),
            log,
        )?;
        if stage.files.is_empty() {
            return Err("沒有可替換的文字或字型。".into());
        }
        let meta = metadata(&cat, &versions, &inventory, &targets, &notes);
        let written = transaction::install(root, &active, &cat, &stage, Some(&input), &meta)?;
        return Ok(Report {
            checked: written.len(),
            backup: active,
            written,
            retained: 0,
            notes,
            held: vec![],
            unresolved: vec![],
        });
    }
    log("正在核對已套用檔案的 SHA-256…");
    let cached = transaction::saved_share(&active);
    let pending: Pending = transaction::read_or(&active.join("pending_text.json"))?;
    let different = match (path, cached.as_deref()) {
        (Some(a), Some(b)) => a != b && restore::current(a)? != restore::current(b)?,
        (Some(_), None) => true,
        _ => false,
    };
    let dirty: Vec<_> = state
        .previous
        .iter()
        .filter(|e| !state.retained(e))
        .collect();
    let checked = state.previous.len();
    let retained = checked - dirty.len();
    let known: BTreeSet<String> = if active.join("candidates.json").is_file() {
        transaction::read(&active.join("candidates.json"))?
    } else {
        inventory.clone()
    };
    let old: Value = transaction::read_or(&active.join("manifests.json"))?;
    let old_versions: Value = transaction::read_or(&active.join("versions.json"))?;
    let old_targets: FontTargets = transaction::read_or(&active.join("font_targets.json"))?;
    let upgrade = transaction::read_or::<Value>(&active.join("font_revision.json"))? != 3;
    let changed_pkg = |channel: &str, pkg: &str| -> bool {
        if channel == "builtin" {
            let k = format!("builtin/{pkg}");
            versions[&k] != old_versions[&k]
                || cat
                    .builtin
                    .get(pkg)
                    .is_some_and(|m| old[&k] != m.fingerprint)
        } else {
            cat.update
                .get(pkg)
                .is_some_and(|m| old[pkg] != m.fingerprint)
        }
    };
    for e in state
        .previous
        .iter()
        .filter(|e| state.retained(e) && inventory.contains(&e.relative))
    {
        let (channel, path) = e
            .relative
            .strip_prefix("StreamingAssets/")
            .map_or(("update", e.relative.as_str()), |p| ("builtin", p));
        let package = path.split('/').nth(1).unwrap_or("");
        // Older repairs could record an already-translated pack as its own original.
        if changed_pkg(channel, package) || (e.relative.ends_with(".r") && e.original == e.patched)
        {
            let original = transaction::original(&active, e)?;
            cat.verify(root, &e.relative, &original).map_err(|err| {
                format!(
                    "{} 的原版備份無法對應目前清單。請用啟動器補齊更新後再修復。\n{err}",
                    e.relative
                )
            })?;
        }
    }
    let mut new = BTreeSet::new();
    for p in &inventory {
        if state.hashes.contains_key(p) {
            continue;
        }
        let (ch, s) = p
            .strip_prefix("StreamingAssets/")
            .map_or(("update", p.as_str()), |s| ("builtin", s));
        let pkg = s.split('/').nth(1).unwrap_or("");
        if !known.contains(p) || changed_pkg(ch, pkg) {
            new.insert(p.clone());
        }
    }
    let font_scan = different
        || upgrade
        || !active.join("font_targets.json").is_file()
        || changed_pkg("builtin", DEFAULT)
        || old[DEFAULT] != json!(cat.update.get(DEFAULT).map(|m| &m.fingerprint))
        || inventory
            .symmetric_difference(&known)
            .any(|p| p.contains("/default_package/"));
    if repair_only && !different && dirty.is_empty() && new.is_empty() && !font_scan {
        for (k, v) in metadata(&cat, &versions, &inventory, &old_targets, &vec![]) {
            transaction::save(&active.join(k), &v)?;
        }
        return Ok(Report {
            backup: active,
            checked,
            written: vec![],
            retained,
            notes: vec![],
            held: pending.notes(),
            unresolved: vec![],
        });
    }
    let hints = Hints::new(root, "jp", &cat, Some(&state), log);
    let targets = if font_scan {
        discovery::font_targets(root, "jp", &cat, &hints, Some(&state))?
    } else {
        old_targets.clone()
    };
    let font_paths: BTreeSet<_> = targets
        .values()
        .chain(old_targets.values())
        .map(String::as_str)
        .collect();
    let mut ids = BTreeSet::new();
    for (id, p) in &targets {
        if upgrade
            || different
            || old_targets.get(id) != Some(p)
            || dirty.iter().any(|e| e.relative == *p)
            || (!repair_only && !state.hashes.contains_key(p))
        {
            ids.insert(id.clone());
        }
    }
    let mut needed = BTreeSet::new();
    for e in &dirty {
        needed.insert(classify(&e.relative, &font_paths)?);
    }
    let needs_main = different || needed.contains("main") || new.iter().any(|p| is_main(p));
    let pair = if needs_main {
        main_pair(root, &state, &inventory, &new, different)?
    } else {
        None
    };
    let mut slots = IndexMap::new();
    let mut scan_notes = vec![];
    if different {
        log("已選擇不同的台服資源包，正在重新比對目前日服清單內的所有文字表…");
    }
    if different || !new.is_empty() {
        let candidates = if different { &inventory } else { &new };
        let (found, errors) = discovery::scan_text(
            root,
            "jp",
            &cat,
            &hints,
            Some(&state),
            None,
            Some(candidates),
        )?;
        if let Some((p, e)) = errors.iter().find(|(p, _)| new.contains(p)) {
            return Err(format!("新增封包無法讀取 {p}：{e}").into());
        }
        slots = found;
        scan_notes = errors;
    }
    let retained_slots: BTreeSet<_> = state
        .previous
        .iter()
        .filter(|e| state.retained(e))
        .map(|e| classify(&e.relative, &font_paths))
        .collect::<Result<_>>()?;
    let mut missing = BTreeSet::new();
    for e in &state.previous {
        let slot = classify(&e.relative, &font_paths)?;
        if !slot.ends_with("_labels") && !slot.ends_with("_startup") {
            continue;
        }
        if slots.contains_key(&slot) || state.retained(e) && !different {
            continue;
        }
        if state.hashes[&e.relative].is_some() && inventory.contains(&e.relative) {
            let path = state.source(&restore::inside(root, &e.relative)?);
            let mut found = assets::scan_text(&path, slot.split_once('_').unwrap().1, "jp")?;
            if found.len() > 1 {
                return Err(format!("封包有多份相同類型的文本 {}。", e.relative).into());
            }
            if let Some(asset) = found.pop() {
                slots.insert(slot, (e.relative.clone(), asset));
                continue;
            }
        }
        if !retained_slots.contains(&slot) {
            missing.insert(slot);
        }
    }
    if !missing.is_empty() {
        let (found, _) = discovery::scan_text(
            root,
            "jp",
            &cat,
            &hints,
            Some(&state),
            Some(&missing),
            Some(&inventory),
        )?;
        if let Some(slot) = missing.iter().find(|s| !found.contains_key(*s)) {
            return Err(format!("更新後找不到文本封包 {slot}。").into());
        }
        slots.extend(found);
    }
    let resources = different || needed.contains("resources");
    if pair.is_none() && slots.is_empty() && !resources && ids.is_empty() {
        if dirty.is_empty() {
            for (k, v) in metadata(&cat, &versions, &inventory, &targets, &vec![]) {
                transaction::save(&active.join(k), &v)?;
            }
        }
        return Ok(Report {
            backup: active,
            checked,
            written: vec![],
            retained,
            notes: vec![],
            held: pending.notes(),
            unresolved: dirty.iter().map(|e| e.relative.clone()).collect(),
        });
    }
    let input = path
        .or(cached.as_deref())
        .ok_or("這份舊版備份未保存台服資源包，請選擇原先的資源包後再安裝。")?;
    let mut stage = Stage::new(&backup)?;
    // Parse and commit the same immutable copy, even if the selected file is replaced mid-repair.
    let staged_share = if different {
        transaction::cache_share(stage.path(), input)?;
        Some(transaction::saved_share(stage.path()).ok_or("無法暫存新版台服資源包。")?)
    } else {
        None
    };
    let input = staged_share.as_deref().unwrap_or(input);
    let share = textcore::load_share(input)?;
    let old_share = if different {
        cached.as_deref().map(textcore::load_share).transpose()?
    } else {
        None
    };
    let mut originals: BTreeMap<String, &Entry> = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    for e in &state.previous {
        let slot = if let Some(package) = e.relative.split('/').find(|s| *s == RAW || *s == TABLE) {
            package.to_owned()
        } else {
            classify(&e.relative, &font_paths)?
        };
        if slot == "font" {
            continue;
        }
        // A retired installed pack can remain on disk after an official rename.
        if let Some(previous) = originals.get(&slot) {
            let rank = |path: &str| (known.contains(path), inventory.contains(path));
            match rank(&e.relative).cmp(&rank(&previous.relative)) {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => {
                    ambiguous.insert(slot);
                    continue;
                }
                std::cmp::Ordering::Greater => {
                    ambiguous.remove(&slot);
                }
            }
        }
        originals.insert(slot, e);
    }
    if let Some(slot) = ambiguous.first() {
        return Err(format!("舊版備份有多份 {slot}，無法唯一確認原文。").into());
    }
    let mut review = Review {
        pending: pending.clone(),
        previous: old_share.as_ref().unwrap_or(&share),
        originals,
        active: &active,
    };
    let mut removed = BTreeMap::<String, Vec<&Entry>>::new();
    for &entry in &dirty {
        if state.hashes[&entry.relative].is_none() {
            removed
                .entry(classify(&entry.relative, &font_paths)?)
                .or_default()
                .push(entry);
        }
    }
    recover_moved_text(root, &active, &cat, &mut stage, &mut slots, &removed, log)?;
    let n = stage_main(pair.as_ref(), &share, &mut stage, &mut review, log)?;
    if pair.is_some() && n == 0 {
        return Err("更新後的主文本沒有可對應的譯文，請選擇新版台服資源包。".into());
    }
    stage_text(
        root,
        &state,
        &mut stage,
        &share,
        slots,
        resources,
        &mut review,
        log,
    )?;
    let mut notes = stage_fonts(root, &state, &mut stage, &share, &targets, &ids, log)?;
    notes.extend(scan_notes);
    let repaired: BTreeSet<_> = stage
        .files
        .keys()
        .map(|p| classify(p, &font_paths))
        .collect::<Result<_>>()?;
    let moved: BTreeSet<_> = targets
        .iter()
        .filter(|(id, p)| {
            old_targets.get(*id).is_some_and(|o| o != *p) && stage.files.contains_key(*p)
        })
        .filter_map(|(id, _)| old_targets.get(id))
        .collect();
    let mut unresolved = vec![];
    let mut keep: Vec<_> = state
        .previous
        .iter()
        .filter(|e| state.retained(e))
        .cloned()
        .collect();
    for e in dirty {
        let slot = classify(&e.relative, &font_paths)?;
        if !stage.files.contains_key(&e.relative)
            && !moved.contains(&e.relative)
            && (slot == "font" || !repaired.contains(&slot))
        {
            unresolved.push(e.relative.clone());
            keep.push(e.clone());
        }
    }
    if pending != review.pending {
        stage.pending = Some(review.pending.clone());
    }
    if different && !unresolved.is_empty() {
        return Err(format!(
            "新版台服資源包尚有 {} 個檔案無法修復，已保留原先的資源包與補丁。\n{}",
            unresolved.len(),
            unresolved.join("\n")
        )
        .into());
    }
    let meta = if unresolved.is_empty() {
        metadata(&cat, &versions, &inventory, &targets, &notes)
    } else {
        BTreeMap::new()
    };
    let written = transaction::repair(root, &active, &cat, &state, &stage, keep, meta)?;
    let retained = state
        .previous
        .iter()
        .filter(|e| state.retained(e) && !written.contains(&e.relative))
        .count()
        + stage
            .recovered
            .keys()
            .filter(|p| !written.contains(p))
            .count();
    let held = review.pending.notes();
    Ok(Report {
        backup: active,
        checked,
        written,
        retained,
        notes,
        held,
        unresolved,
    })
}
