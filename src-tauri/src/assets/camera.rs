use super::{mapped, node_file, object_data, paths, serialized, Result};
use crate::bundle::{segments, Bundle};
use std::path::Path;

const PREFIXES: [&str; 2] = [
    "assets/resourcesassets/program/camera/",
    "assets/resourcesassets/timeline/skill/",
];
const SETTINGS: [(&str, i32); 11] = [
    ("hide_distance", 0),
    ("voidNpcRadius", 0),
    ("void_coefficient", 0),
    ("void_distance", 0),
    ("void_max_angle", -361),
    ("void_max_angle_mount", -361),
    ("void_npc_angle", -360),
    ("void_npc_distance", 0),
    ("void_npc_radius", 0),
    ("void_start_angle", -360),
    ("void_start_angle_mount", -360),
];

fn camera_objects(bundle: &mut Bundle<'_>, probe: bool) -> Result<(usize, Vec<(usize, Vec<u8>)>)> {
    let mut found = 0;
    let mut edits = Vec::new();
    for node in bundle
        .nodes
        .clone()
        .into_iter()
        .filter(|n| n.flags & 4 != 0)
    {
        let head = bundle.read_range(node.offset, node.size.min(131072))?;
        let has_prefix = |bytes: &[u8]| {
            PREFIXES
                .iter()
                .any(|s| memchr::memmem::find(bytes, s.as_bytes()).is_some())
        };
        if !has_prefix(&head) {
            let mut lower = head.clone();
            lower.make_ascii_lowercase();
            if !has_prefix(&lower) {
                continue;
            }
        }
        let file = node_file(bundle, &node, &head, true)?;
        if !paths(bundle, &node, &file)?
            .iter()
            .any(|(p, _)| PREFIXES.iter().any(|s| p.starts_with(s)))
        {
            continue;
        }
        let mut types = Vec::new();
        for (i, tree) in file.trees.iter().enumerate() {
            let Some(root) = tree.first() else { continue };
            let mut n = 1;
            let mut hits = 0;
            while n < root.end {
                if SETTINGS.iter().any(|(key, _)| *key == tree[n].name) {
                    hits += 1
                }
                n = tree[n].end;
            }
            if hits == SETTINGS.len() {
                types.push(i)
            }
        }
        for obj in file
            .objects
            .iter()
            .filter(|o| o.class == 114 && types.contains(&o.ty))
        {
            let tree = &file.trees[obj.ty];
            let mut data = object_data(bundle, &node, obj)?;
            let layout = serialized::fields(&data, tree)?;
            if !SETTINGS.iter().all(|(name, _)| layout.contains_key(*name)) {
                continue;
            }
            found += 1;
            if probe {
                return Ok((found, edits));
            }
            let mut changed = false;
            for (name, value) in SETTINGS {
                let (idx, range) = &layout[name];
                let dest = data
                    .get_mut(range.clone())
                    .filter(|d| d.len() == 4)
                    .ok_or("Invalid camera field size")?;
                let new = match tree[*idx].ty.as_str() {
                    "float" => {
                        if f32::from_le_bytes((&*dest).try_into().unwrap()) == value as f32 {
                            continue;
                        }
                        (value as f32).to_le_bytes()
                    }
                    "int" | "SInt32" | "UInt32" | "unsigned int" => value.to_le_bytes(),
                    other => {
                        return Err(format!(
                            "Unsupported camera setting type {other} for {name}"
                        ))
                    }
                };
                if dest != new {
                    dest.copy_from_slice(&new);
                    changed = true
                }
            }
            if changed {
                edits.push((node.offset + obj.start, data));
            }
        }
    }
    Ok((found, edits))
}

pub fn contains_camera(raw: &[u8]) -> Result<bool> {
    if !raw.starts_with(b"UnityFS\0") {
        return Ok(false);
    }
    for item in segments(raw) {
        let (_, segment) = item?;
        if camera_objects(&mut Bundle::parse(segment)?, true)?.0 > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}
pub fn contains_camera_path(path: &Path) -> Result<bool> {
    mapped(path, contains_camera)
}
pub fn camera_rewrite(raw: &[u8]) -> Result<(Vec<u8>, usize)> {
    let mut result = raw.to_vec();
    let mut count = 0;
    for item in segments(raw) {
        let (offset, segment) = item?;
        let mut bundle = Bundle::parse(segment)?;
        let (found, edits) = camera_objects(&mut bundle, false)?;
        count += found;
        if edits.is_empty() {
            continue;
        }
        let rewritten = bundle.replace_ranges(&edits)?;
        let mut check = Bundle::parse(&rewritten)?;
        for (position, data) in edits {
            if check.read_range(position, data.len())? != data {
                return Err("Camera settings failed readback".into());
            }
        }
        result[offset..offset + segment.len()].copy_from_slice(&rewritten);
    }
    Ok((result, count))
}
