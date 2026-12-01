mod camera;
mod fonts;
mod resources;
mod serialized;
pub use camera::{camera_rewrite, contains_camera_path};
pub use fonts::{font_names, read_font, rebuild_font, route_static};
pub use resources::{patch_resources, read_resources};

use crate::bundle::{segments, Bundle, Node};
use indexmap::IndexMap;
use serialized::{File, Object, Reader};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub type Texts = IndexMap<String, String>;
pub type Result<T> = std::result::Result<T, String>;
const LABEL: &str = "ast_staticTextKeyConfig";
const STARTUP: &str = "updatableBuiltInLangString";

fn mapped<T>(path: &Path, f: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    use std::os::windows::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() == 0 {
        return f(&[]);
    }
    // SAFETY: exclusive deny-write sharing covers the lifetime of this read-only mapping.
    let map = unsafe { memmap2::MmapOptions::new().map(&file) }.map_err(|e| e.to_string())?;
    f(&map)
}

fn node_file(
    bundle: &mut Bundle<'_>,
    node: &Node,
    head: &[u8],
    object_trees: bool,
) -> Result<File> {
    let (len, off) = serialized::header(head)?;
    if len != node.size {
        return Err("Invalid cabinet size".into());
    }
    if off <= head.len() {
        File::parse(head, len, object_trees)
    } else {
        File::parse(&bundle.read_range(node.offset, off)?, len, object_trees)
    }
}
fn object_data(bundle: &mut Bundle<'_>, node: &Node, obj: &Object) -> Result<Vec<u8>> {
    bundle.read_range(node.offset + obj.start, obj.size)
}
fn paths(bundle: &mut Bundle<'_>, node: &Node, file: &File) -> Result<Vec<(String, i64)>> {
    let mut result = vec![];
    for obj in file.objects.iter().filter(|o| o.class == 142) {
        result.extend(serialized::container(&object_data(bundle, node, obj)?)?);
    }
    Ok(result)
}

fn scan_nodes(
    raw: &[u8],
    strict_tail: bool,
    mut visitor: impl FnMut(usize, &[u8], &mut Bundle<'_>, &Node, &[u8]) -> Result<()>,
) -> Result<()> {
    if raw.is_empty() || !raw.starts_with(b"UnityFS\0") {
        return Ok(());
    }
    let mut next = 0;
    for segment in segments(raw) {
        if !strict_tail && !raw[next..].starts_with(b"UnityFS\0") {
            break;
        }
        let (at, segment) = segment?;
        next = at + segment.len();
        let mut b = Bundle::parse(segment)?;
        for node in b.nodes.clone().into_iter().filter(|n| n.flags & 4 != 0) {
            let head = b.read_range(node.offset, node.size.min(131072))?;
            visitor(at, segment, &mut b, &node, &head)?;
        }
    }
    Ok(())
}
#[derive(Clone, Debug)]
pub struct TextAsset {
    pub texts: Texts,
    pub offset: usize,
    pub kind: String,
    pub locale: String,
    pub(crate) size: usize,
    first: usize,
    last: usize,
    digest: [u8; 32],
}

fn labels(raw: &[u8]) -> Result<Texts> {
    let mut r = Reader::new(raw);
    r.take(28)?;
    r.string()?;
    r.string()?;
    let count = r.count(8)?;
    let mut out = Texts::with_capacity(count);
    for _ in 0..count {
        let key = r.string()?;
        let value = r.string()?;
        if out.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("Duplicate interface key: {key}"));
        }
    }
    if r.pos != raw.len() {
        return Err("Unexpected interface object length".into());
    }
    Ok(out)
}
fn scan_text_bytes(raw: &[u8], kind: &str, locale: &str) -> Result<Vec<TextAsset>> {
    let is_label = kind == "labels";
    let suffix = if is_label {
        format!("/{}.asset", LABEL.to_ascii_lowercase())
    } else {
        format!("/{}.csv", STARTUP.to_ascii_lowercase())
    };
    let locale_path = format!("/resourceslang/{locale}/");
    let mut out = vec![];
    scan_nodes(raw, false, |at, segment, b, node, head| {
        if is_label && memchr::memmem::find(head, LABEL.as_bytes()).is_none() {
            return Ok(());
        }
        let file = node_file(b, node, head, false)?;
        for (path, id) in paths(b, node, &file)? {
            if !path.ends_with(&suffix) || (is_label && !path.contains(&locale_path)) {
                continue;
            }
            let Some(obj) = file.objects.iter().find(|o| o.id == id) else {
                continue;
            };
            if (is_label && (obj.class != 114 || node.offset != 0))
                || (!is_label && obj.class != 49)
            {
                return Err("Unsupported interface object layout".into());
            }
            let bytes = object_data(b, node, obj)?;
            let texts = if is_label {
                labels(&bytes)?
            } else {
                resources::csv_texts(resources::payload(&bytes)?.2, locale)?
            };
            let first = if is_label {
                0
            } else {
                b.block_containing(node.offset + obj.start)?
            };
            let last = b.block_containing(node.offset + obj.start + obj.size - 1)?;
            if !is_label && first != last {
                return Err("Startup CSV spans multiple UnityFS blocks".into());
            }
            out.push(TextAsset {
                texts,
                offset: at,
                kind: kind.to_owned(),
                locale: locale.to_owned(),
                size: segment.len(),
                first,
                last,
                digest: Sha256::digest(segment).into(),
            });
        }
        Ok(())
    })?;
    Ok(out)
}
pub fn scan_text(path: &Path, kind: &str, locale: &str) -> Result<Vec<TextAsset>> {
    mapped(path, |r| scan_text_bytes(r, kind, locale))
}
pub fn patch_text(raw: &[u8], asset: &TextAsset, edits: &Texts) -> Result<Vec<u8>> {
    let segment = raw
        .get(asset.offset..asset.offset + asset.size)
        .ok_or("Invalid bundle segment range")?;
    if Sha256::digest(segment)[..] != asset.digest {
        return Err("資產已變更，請重新掃描".into());
    }
    let mut bundle = Bundle::parse(segment)?;
    let translations = edits.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let new = bundle.rewrite_text(
        if asset.kind == "labels" {
            "labels"
        } else {
            "csv"
        },
        asset.first,
        asset.last,
        &translations,
    )?;
    if new.len() != segment.len() {
        return Err("封包長度改變".into());
    }
    let check = scan_text_bytes(&new, &asset.kind, &asset.locale)?;
    let mut expected = asset.texts.clone();
    expected.extend(edits.clone());
    if check.len() != 1 || check[0].texts != expected {
        return Err("封包文字回讀失敗".into());
    }
    let mut result = raw.to_vec();
    result[asset.offset..asset.offset + asset.size].copy_from_slice(&new);
    Ok(result)
}
