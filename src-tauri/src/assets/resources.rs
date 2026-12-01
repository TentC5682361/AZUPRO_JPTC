use super::serialized::{File, Object, Reader};
use super::{Result, Texts};

fn csv(raw: &[u8]) -> Result<Vec<csv::StringRecord>> {
    let raw = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(raw);
    let mut rows = Vec::new();
    loop {
        // csv skips empty records. Preserve these rows when serializing the original table.
        let mut at = reader.position().byte() as usize;
        if at > 0 && raw.get(at - 1) == Some(&b'\r') && raw.get(at) == Some(&b'\n') {
            at += 1
        }
        while let Some(b'\r' | b'\n') = raw.get(at) {
            let cr = raw[at] == b'\r';
            at += 1;
            if cr && raw.get(at) == Some(&b'\n') {
                at += 1
            }
            rows.push(csv::StringRecord::new());
        }
        let mut row = csv::StringRecord::new();
        if !reader.read_record(&mut row).map_err(|e| e.to_string())? {
            break;
        }
        rows.push(row);
    }
    Ok(rows)
}
fn column(header: &csv::StringRecord, field: &str) -> Result<usize> {
    let mut hits = header.iter().enumerate().filter(|(_, v)| *v == field);
    let idx = hits
        .next()
        .ok_or_else(|| format!("Missing startup CSV column {field}"))?
        .0;
    if hits.next().is_some() {
        return Err(format!("Duplicate startup column {field}"));
    }
    Ok(idx)
}
pub(super) fn csv_texts(raw: &[u8], locale: &str) -> Result<Texts> {
    let rows = csv(raw)?;
    let header = rows.first().ok_or("Missing startup CSV")?;
    let key = column(header, "key")?;
    let col = column(header, locale)?;
    let mut result = Texts::new();
    for row in &rows[1..] {
        let k = row.get(key).unwrap_or("");
        if k.trim().is_empty() {
            continue;
        }
        let value = row
            .get(col)
            .ok_or_else(|| format!("Missing {locale} column or duplicate startup key: {k}"))?;
        if result.insert(k.to_owned(), value.to_owned()).is_some() {
            return Err(format!(
                "Missing {locale} column or duplicate startup key: {k}"
            ));
        }
    }
    Ok(result)
}

pub(super) fn payload(raw: &[u8]) -> Result<(&str, usize, &[u8])> {
    let mut r = Reader::new(raw);
    let name = r.string()?;
    let prefix = r.pos;
    let len = r.u32()? as usize;
    let content = r.take(len)?;
    r.align()?;
    if r.pos != raw.len() {
        return Err("Unexpected TextAsset layout".into());
    }
    Ok((name, prefix, content))
}
fn asset<'a>(
    file: &'a File,
    raw: &'a [u8],
    name: &str,
) -> Result<Option<(&'a Object, usize, &'a [u8])>> {
    let mut found = None;
    for obj in file.objects.iter().filter(|o| o.class == 49) {
        let contents = &raw[obj.start..obj.start + obj.size];
        let mut r = Reader::new(contents);
        if r.string()? != name {
            continue;
        }
        let (_, prefix, content) = payload(contents)?;
        if found.replace((obj, prefix, content)).is_some() {
            return Err(format!("Duplicate TextAsset {name}"));
        }
    }
    Ok(found)
}
pub fn read_resources(raw: &[u8], locale: &str) -> Result<Texts> {
    let file = File::parse(raw, raw.len(), false)?;
    let (_, _, text) =
        asset(&file, raw, "builtInLangString")?.ok_or("Missing builtInLangString TextAsset")?;
    csv_texts(text, locale)
}

fn csv_bytes(rows: &[csv::StringRecord], edits: &Texts, bom: bool) -> Result<Vec<u8>> {
    let key = column(&rows[0], "key")?;
    let jp = column(&rows[0], "jp")?;
    let mut out = if bom { vec![0xef, 0xbb, 0xbf] } else { vec![] };
    for (i, row) in rows.iter().enumerate() {
        for (j, field) in row.iter().enumerate() {
            if j > 0 {
                out.push(b',');
            }
            let value = if i > 0 && j == jp {
                row.get(key)
                    .and_then(|k| edits.get(k))
                    .map_or(field, String::as_str)
            } else {
                field
            };
            if value.contains([',', '"', '\n']) || (row.len() == 1 && value.is_empty()) {
                out.push(b'"');
                for &b in value.as_bytes() {
                    if b == b'"' {
                        out.push(b'"')
                    }
                    out.push(b)
                }
                out.push(b'"');
            } else {
                out.extend(value.as_bytes())
            }
        }
        out.push(b'\n')
    }
    Ok(out)
}
pub fn patch_resources(raw: &[u8], translations: &Texts) -> Result<Vec<u8>> {
    let file = File::parse(raw, raw.len(), false)?;
    let name = "builtInLangString";
    let (obj, prefix, before) = asset(&file, raw, name)?.ok_or("Missing builtInLangString TextAsset")?;
    let existing = csv_texts(before, "jp")?;
    if !translations
        .iter()
        .any(|(key, value)| existing.get(key).is_some_and(|s| s != value))
    {
        return Ok(raw.to_vec());
    }
    let after = csv_bytes(
        &csv(before)?,
        translations,
        before.starts_with(&[0xef, 0xbb, 0xbf]),
    )?;
    let len = (prefix + 4 + after.len()).next_multiple_of(4);
    if len > obj.size {
        return Err(format!(
            "Translated {name} object needs {len} bytes. The JP object slot has {} bytes.",
            obj.size
        ));
    }
    let mut out = raw.to_vec();
    let at = obj.start + prefix;
    out[obj.size_at..obj.size_at + 4].copy_from_slice(&(len as u32).to_le_bytes());
    out[at..at + 4].copy_from_slice(&(after.len() as u32).to_le_bytes());
    out[at + 4..at + 4 + after.len()].copy_from_slice(&after);
    out[at + 4 + after.len()..obj.start + obj.size].fill(0);

    let rebuilt = File::parse(&out, out.len(), false)?;
    if asset(&rebuilt, &out, name)?.is_none_or(|(_, _, value)| value != after) {
        return Err(format!("TextAsset failed readback: {name}"));
    }
    Ok(out)
}
