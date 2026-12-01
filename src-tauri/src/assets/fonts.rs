use super::serialized::{array_rows, fields, Fields, Node, Object, Reader};
use super::{mapped, node_file, object_data, paths, scan_nodes, Result};
use crate::bundle::Bundle;
use std::{collections::BTreeMap, path::Path};
use ttf_parser::Face;

fn suffixes(locale: &str, ids: &[&str]) -> Vec<(String, String, i32)> {
    let mut out = Vec::new();
    for id in ids {
        let (family, kind) = id.split_once('_').unwrap_or((id, ""));
        if matches!(kind, "sdf" | "fallback") {
            let prefix = if kind == "fallback" { "fallback_" } else { "" };
            out.push((
                format!("/resourceslang/{locale}/ui/fontasset/{prefix}sdf_{family}.asset"),
                id.to_string(),
                114,
            ));
        } else {
            for ext in ["otf", "ttf"] {
                out.push((
                    format!("/resourceslang/{locale}/ui/font/{id}.{ext}"),
                    id.to_string(),
                    128,
                ))
            }
        }
    }
    out
}
struct FontObject {
    segment: usize,
    length: usize,
    node: usize,
    name: String,
    externals: Vec<String>,
    obj: Object,
    tree: Vec<Node>,
    bytes: Vec<u8>,
    fields: Fields,
}
impl FontObject {
    fn field(&self, name: &str) -> Result<&[u8]> {
        let (_, range) = self
            .fields
            .get(name)
            .ok_or_else(|| format!("Missing font field {name}"))?;
        Ok(&self.bytes[range.clone()])
    }
    fn int(&self, name: &str) -> Result<u32> {
        Reader::new(self.field(name)?).u32()
    }
    fn font(&self) -> Result<&[u8]> {
        let mut r = Reader::new(self.field("m_FontData")?);
        let len = r.u32()? as usize;
        r.take(len)
    }
    fn points(&self, pointer: &[u8], other: &Self) -> Result<bool> {
        let mut r = Reader::new(pointer);
        let id = r.u32()? as usize;
        let path = r.i64()?;
        let name = if id == 0 {
            Some(self.name.as_str())
        } else {
            self.externals
                .get(id - 1)
                .and_then(|s| s.rsplit(['\\', '/']).next())
        };
        Ok(name == Some(other.name.as_str()) && path == other.obj.id)
    }
    fn replace(&self, pack: &[u8], updates: BTreeMap<&str, Vec<u8>>) -> Result<Vec<u8>> {
        let mut ranges = vec![];
        for (name, value) in updates {
            let range = self
                .fields
                .get(name)
                .ok_or_else(|| format!("Missing font field {name}"))?
                .1
                .clone();
            ranges.push((range, value))
        }
        ranges.sort_by_key(|(r, _)| r.start);
        let mut buf = Vec::with_capacity(self.obj.size);
        let mut pos = 0;
        for (r, value) in ranges {
            buf.extend(&self.bytes[pos..r.start]);
            buf.extend(value);
            pos = r.end;
        }
        buf.extend(&self.bytes[pos..]);
        if buf.len() > self.obj.size {
            return Err(format!(
                "台服字型物件需要 {} 位元組，超出原有 {} 位元組空間。",
                buf.len(),
                self.obj.size
            ));
        }
        let size = buf.len() as u32;
        buf.resize(self.obj.size, 0);
        let segment = &pack[self.segment..self.segment + self.length];
        let mut bundle = Bundle::parse(segment)?;
        let new = bundle.replace_ranges(&[
            (self.node + self.obj.size_at, size.to_le_bytes().to_vec()),
            (self.node + self.obj.start, buf),
        ])?;
        let mut result = pack.to_vec();
        result[self.segment..self.segment + self.length].copy_from_slice(&new);
        Ok(result)
    }
}
fn scan(
    raw: &[u8],
    locale: &str,
    names: &[&str],
    get_object: bool,
) -> Result<(Vec<String>, Vec<FontObject>)> {
    let suffixes = suffixes(locale, names);
    let mut ids = vec![];
    let mut objects = vec![];
    scan_nodes(raw, false, |segment, seg, b, node, head| {
        if !get_object
            && memchr::memmem::find(head, b"m_FontData").is_none()
            && memchr::memmem::find(head, b"m_AtlasPopulationMode").is_none()
        {
            let lower = head.to_ascii_lowercase();
            if !suffixes
                .iter()
                .any(|(s, _, _)| memchr::memmem::find(&lower, s.as_bytes()).is_some())
            {
                return Ok(());
            }
        }
        let file = node_file(b, node, head, get_object)?;
        for (path, id) in paths(b, node, &file)? {
            let Some((_, name, class)) = suffixes.iter().find(|(s, _, _)| path.ends_with(s)) else {
                continue;
            };
            let Some(obj) = file
                .objects
                .iter()
                .find(|o| o.id == id && o.class == *class)
            else {
                continue;
            };
            ids.push(name.clone());
            if get_object {
                let bytes = object_data(b, node, obj)?;
                let tree = file.trees[obj.ty].clone();
                let f = fields(&bytes, &tree)?;
                objects.push(FontObject {
                    segment,
                    length: seg.len(),
                    node: node.offset,
                    name: node.name.clone(),
                    externals: file.externals.clone(),
                    obj: obj.clone(),
                    tree,
                    fields: f,
                    bytes,
                });
            }
        }
        Ok(())
    })?;
    Ok((ids, objects))
}
fn one(raw: &[u8], locale: &str, id: &str) -> Result<FontObject> {
    let (_, mut objects) = scan(raw, locale, &[id], true)?;
    if objects.len() != 1 {
        return Err(format!("無法確認唯一的 {id} 字型物件。"));
    }
    Ok(objects.pop().unwrap())
}
fn family(id: &str) -> Result<(&'static str, &'static str)> {
    match id.split('_').next() {
        Some("a00") => Ok(("MiSans TC", "Regular")),
        Some("b00") => Ok(("MiSans TC", "Semibold")),
        Some("c00") => Ok(("Noto Serif TC", "Bold")),
        _ => Err(format!("未知的字型 {id}")),
    }
}
pub fn validate_font<'a>(id: &str, data: &'a [u8]) -> Result<Face<'a>> {
    if data.is_empty() || data.len() > 32 * 1024 * 1024 {
        return Err("字型資料大小超出允許範圍。".into());
    }
    let (family, style) = family(id)?;
    let face = Face::parse(data, 0).map_err(|e| e.to_string())?;
    let check = |ids: &[u16], s: &str| {
        face.names()
            .into_iter()
            .any(|n| ids.contains(&n.name_id) && n.to_string().as_deref() == Some(s))
    };
    if !check(&[1, 16], family) || !check(&[2, 17], style) {
        return Err(format!("字型樣式不符，預期為 {family} {style}。"));
    }
    Ok(face)
}
pub fn font_names(path: &Path, locale: &str, names: &[&str]) -> Result<Vec<String>> {
    mapped(path, |raw| {
        scan(raw, locale, names, false).map(|(ids, _)| ids)
    })
}
pub fn read_font(raw: &[u8], locale: &str, id: &str) -> Result<Vec<u8>> {
    let obj = one(raw, locale, id)?;
    let data = obj.font()?;
    if locale == "cht" {
        validate_font(id, data)?;
    }
    Ok(data.to_vec())
}
fn packed(bytes: &[u8]) -> Vec<u8> {
    let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
    out.extend(bytes);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}
pub fn rebuild_font(raw: &[u8], id: &str, tw: &[u8]) -> Result<Vec<u8>> {
    let obj = one(raw, "jp", id)?;
    let face = validate_font(id, tw)?;
    let scale = f32::from_bits(obj.int("m_FontSize")?) as f64 / f64::from(face.units_per_em());
    let hhea = &face.tables().hhea;
    let metric = |units: i32| ((f64::from(units) * scale) as f32).to_le_bytes().to_vec();
    let (family, _) = family(id)?;
    let mut names = 1u32.to_le_bytes().to_vec();
    names.extend(packed(family.as_bytes()));
    let mut changes = BTreeMap::from([
        ("m_FontNames", names.clone()),
        ("m_FontData", packed(tw)),
        ("m_Ascent", metric(hhea.ascender.into())),
        ("m_Descent", metric(hhea.descender.into())),
    ]);
    if !id.ends_with("_noheight") {
        changes.insert(
            "m_LineSpacing",
            metric(i32::from(hhea.ascender) - i32::from(hhea.descender) + i32::from(hhea.line_gap)),
        );
    }
    let out = obj.replace(raw, changes)?;
    let check = one(&out, "jp", id)?;
    if check.font()? != tw || check.field("m_FontNames")? != names {
        return Err("台服原字型回讀驗證失敗。".into());
    }
    Ok(out)
}

pub fn route_static(
    raw: &[u8],
    family: &str,
    tw: &[u8],
    native_raw: &[u8],
    fallback_raw: &[u8],
) -> Result<Vec<u8>> {
    let base = one(native_raw, "jp", family)?;
    let fallback = one(fallback_raw, "jp", &format!("{family}_fallback"))?;
    let id = format!("{family}_sdf");
    let obj = one(raw, "jp", &id)?;
    let chain = obj.field("m_FallbackFontAssetTable")?;
    let mut r = Reader::new(chain);
    if obj.int("m_AtlasPopulationMode")? != 0
        || r.u32()? == 0
        || !obj.points(r.take(12)?, &fallback)?
        || fallback.int("m_AtlasPopulationMode")? != 1
        || fallback.int("m_CharacterTable")? != 0
        || !fallback.points(fallback.field("m_SourceFontFile")?, &base)?
        || base.font()? != tw
    {
        return Err("無法確認預製字表指向已套用的台服原字型。".into());
    }
    let face = validate_font(family, tw)?;
    let cmap = face.tables().cmap.ok_or("Missing font cmap")?;
    let pref = [
        (3, 10),
        (0, 6),
        (0, 4),
        (3, 1),
        (0, 3),
        (0, 2),
        (0, 1),
        (0, 0),
    ];
    let table = pref
        .iter()
        .find_map(|&(p, e)| {
            cmap.subtables
                .into_iter()
                .find(|s| s.platform_id as u16 == p && s.encoding_id == e)
        })
        .ok_or("Missing Unicode cmap")?;
    let idx = obj
        .fields
        .get("m_CharacterTable")
        .ok_or("Missing font character table")?
        .0;
    let rows = array_rows(obj.field("m_CharacterTable")?, &obj.tree, idx)?;
    let elem = idx + 3;
    if elem >= obj.tree.len() {
        return Err("Missing character table element".into());
    }
    let mut retained = Vec::new();
    let mut count = 0u32;
    for row in &rows {
        let layout = super::serialized::child_fields(row, &obj.tree, elem)?;
        let range = &layout
            .get("m_Unicode")
            .ok_or("Missing character code point")?
            .1;
        let cp = Reader::new(&row[range.clone()]).u32()?;
        if table.glyph_index(cp).is_none() {
            count += 1;
            retained.extend_from_slice(row)
        }
    }
    if count as usize == rows.len() {
        return Ok(raw.to_vec());
    }
    let mut array = count.to_le_bytes().to_vec();
    array.extend(retained);
    let out = obj.replace(raw, BTreeMap::from([("m_CharacterTable", array.clone())]))?;
    let check = one(&out, "jp", &id)?;
    if check.field("m_CharacterTable")? != array {
        return Err("預製字表回讀驗證失敗。".into());
    }
    Ok(out)
}
