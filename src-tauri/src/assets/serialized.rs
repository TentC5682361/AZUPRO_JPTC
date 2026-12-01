use super::Result;
use std::collections::BTreeMap;
use std::ops::Range;

pub struct Reader<'a> {
    pub buf: &'a [u8],
    pub pos: usize,
}
impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or("Unity offset overflow")?;
        let data = self.buf.get(self.pos..end).ok_or("Truncated Unity data")?;
        self.pos = end;
        Ok(data)
    }
    pub fn align(&mut self) -> Result<()> {
        self.take((4 - self.pos % 4) % 4)?;
        Ok(())
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn count(&mut self, unit: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        if n > (self.buf.len() - self.pos) / unit {
            return Err("Invalid Unity count".into());
        }
        Ok(n)
    }
    pub fn string(&mut self) -> Result<&'a str> {
        let len = self.u32()? as usize;
        let s = std::str::from_utf8(self.take(len)?).map_err(|e| e.to_string())?;
        self.align()?;
        Ok(s)
    }
    fn cstr(&mut self) -> Result<&'a str> {
        let len = self.buf[self.pos..]
            .iter()
            .position(|b| *b == 0)
            .ok_or("Unterminated Unity string")?;
        let s = std::str::from_utf8(self.take(len)?).map_err(|e| e.to_string())?;
        self.take(1)?;
        Ok(s)
    }
}

fn flatten(
    node: unity_asset_binary::typetree::TypeTreeNode,
    nodes: &mut Vec<Node>,
    depth: usize,
) -> Result<()> {
    if depth > 128 {
        return Err("Unity type tree exceeds nesting limit".into());
    }
    let i = nodes.len();
    nodes.push(Node {
        name: node.name,
        ty: node.type_name,
        size: node.byte_size,
        aligned: node.meta_flags & 0x4000 != 0,
        end: 0,
    });
    for child in node.children {
        flatten(child, nodes, depth + 1)?;
    }
    nodes[i].end = nodes.len();
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub ty: String,
    pub size: i32,
    pub aligned: bool,
    pub end: usize,
}
#[derive(Clone, Debug)]
pub struct Object {
    pub id: i64,
    pub class: i32,
    pub ty: usize,
    pub start: usize,
    pub size: usize,
    pub size_at: usize,
}
pub struct File {
    pub objects: Vec<Object>,
    pub trees: Vec<Vec<Node>>,
    pub externals: Vec<String>,
}
pub fn header(raw: &[u8]) -> Result<(usize, usize)> {
    if raw.len() < 48 || u32::from_be_bytes(raw[8..12].try_into().unwrap()) != 22 || raw[16] != 0 {
        return Err("Unsupported Unity serialized file format".into());
    }
    let len = usize::try_from(u64::from_be_bytes(raw[24..32].try_into().unwrap()))
        .map_err(|e| e.to_string())?;
    let off = usize::try_from(u64::from_be_bytes(raw[32..40].try_into().unwrap()))
        .map_err(|e| e.to_string())?;
    if !(48..=len).contains(&off) {
        return Err("Invalid Unity serialized file size".into());
    }
    Ok((len, off))
}
impl File {
    pub fn parse(meta: &[u8], len: usize, object_trees: bool) -> Result<Self> {
        let (size, data) = header(meta)?;
        if size != len {
            return Err("Unity serialized file size mismatch".into());
        }
        let mut r = Reader::new(meta.get(..data).ok_or("Truncated Unity metadata")?);
        r.take(48)?;
        r.cstr()?;
        r.take(4)?;
        let tree = r.take(1)?[0] != 0;
        let n = r.count(23)?;
        let mut classes = Vec::with_capacity(n);
        let mut trees = Vec::with_capacity(n);
        for _ in 0..n {
            let start = r.pos;
            let class = r.u32()? as i32;
            r.take(if class == 114 { 35 } else { 19 })?;
            // A v22 type stores 32-byte nodes followed by its string and dependency tables.
            // Text and discovery use the object index without allocating any field trees.
            if tree {
                let count = r.count(32)?;
                let strings = r.u32()? as usize;
                r.take(count * 32)?;
                r.take(strings)?;
                let deps = r.count(4)?;
                r.take(deps * 4)?;
            }
            classes.push(class);
            let mut nodes = vec![];
            if object_trees && tree && matches!(class, 114 | 128) {
                let mut types = unity_asset_binary::reader::BinaryReader::new(
                    &r.buf[start..r.pos],
                    unity_asset_binary::reader::ByteOrder::Little,
                );
                let parsed = unity_asset_binary::asset::types::SerializedType::from_reader(
                    &mut types, 22, true, false,
                )
                .map_err(|e| e.to_string())?;
                for root in parsed.type_tree.nodes {
                    flatten(root, &mut nodes, 0)?;
                }
            }
            trees.push(nodes);
        }
        let n = r.count(24)?;
        let mut objects = Vec::with_capacity(n);
        for _ in 0..n {
            r.align()?;
            let id = r.i64()?;
            let relative = usize::try_from(r.i64()?).map_err(|e| e.to_string())?;
            let start = data
                .checked_add(relative)
                .ok_or("Invalid Unity object offset")?;
            let size_at = r.pos;
            let length = r.u32()? as usize;
            let ty = r.u32()? as usize;
            let class = *classes.get(ty).ok_or("Invalid Unity object type")?;
            if start > len || length > len - start {
                return Err("Invalid Unity object size".into());
            }
            objects.push(Object {
                id,
                class,
                ty,
                start,
                size: length,
                size_at,
            });
        }
        let scripts = r.count(12)?;
        for _ in 0..scripts {
            r.take(4)?;
            r.align()?;
            r.take(8)?;
        }
        let count = r.count(22)?;
        let mut externals = vec![];
        for _ in 0..count {
            r.cstr()?;
            r.take(20)?;
            externals.push(r.cstr()?.to_owned());
        }
        Ok(Self {
            objects,
            trees,
            externals,
        })
    }
}

pub fn container(raw: &[u8]) -> Result<Vec<(String, i64)>> {
    let mut r = Reader::new(raw);
    r.string()?;
    let n = r.count(12)?;
    r.take(n * 12)?;
    let n = r.count(24)?;
    let mut entries = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.string()?.to_ascii_lowercase();
        r.take(8)?;
        let file = r.u32()?;
        let ptr = r.i64()?;
        if file == 0 {
            entries.push((name, ptr));
        }
    }
    Ok(entries)
}

pub type Fields = BTreeMap<String, (usize, Range<usize>)>;

fn end_node(nodes: &[Node], i: usize, r: &mut Reader<'_>, depth: usize) -> Result<()> {
    if depth > 128 {
        return Err("Unity type tree exceeds nesting limit".into());
    }
    let n = &nodes[i];
    let mut aligned = n.aligned;
    if n.ty == "string" || n.ty == "TypelessData" {
        let len = r.u32()? as usize;
        r.take(len)?;
        aligned |= n.ty == "string";
    } else if n.ty == "Array" {
        let count = r.u32()? as usize;
        let elem = i + 2;
        let element = nodes
            .get(elem)
            .filter(|e| elem < n.end && e.end == n.end)
            .ok_or("Invalid serialized Unity array")?;
        if element.end == elem + 1
            && element.size > 0
            && (!element.aligned || element.size % 4 == 0)
        {
            let bytes = count
                .checked_mul(element.size as usize)
                .ok_or("Unity array too large")?;
            r.take(bytes)?;
        } else {
            if count > r.buf.len().saturating_add(1) {
                return Err("Invalid Unity array length".into());
            }
            for _ in 0..count {
                end_node(nodes, elem, r, depth + 1)?;
            }
        }
    } else if n.end == i + 1 && n.size >= 0 {
        r.take(n.size as usize)?;
    } else {
        if n.end == i + 1 {
            return Err(format!("Unknown variable Unity field {}", n.name));
        }
        let mut child = i + 1;
        while child < n.end {
            end_node(nodes, child, r, depth + 1)?;
            child = nodes[child].end;
        }
    }
    if aligned {
        r.align()?
    }
    Ok(())
}

pub fn fields(raw: &[u8], nodes: &[Node]) -> Result<Fields> {
    child_fields(raw, nodes, 0)
}
pub fn child_fields(raw: &[u8], nodes: &[Node], parent: usize) -> Result<Fields> {
    let root = nodes.get(parent).ok_or("Missing serialized type tree")?;
    let mut fields = Fields::new();
    let mut child = parent + 1;
    let mut r = Reader::new(raw);
    while child < root.end {
        let start = r.pos;
        end_node(nodes, child, &mut r, 0)?;
        fields.insert(nodes[child].name.clone(), (child, start..r.pos));
        child = nodes[child].end;
    }
    if root.aligned {
        r.align()?
    }
    if r.pos != raw.len() {
        return Err(format!(
            "Unity object size mismatch: {} / {}",
            r.pos,
            raw.len()
        ));
    }
    Ok(fields)
}

pub fn array_rows<'a>(raw: &'a [u8], nodes: &[Node], field: usize) -> Result<Vec<&'a [u8]>> {
    let array = field + 1;
    let elem = array + 2;
    if nodes.get(array).map(|n| n.ty.as_str()) != Some("Array") || elem >= nodes[array].end {
        return Err("Expected serialized Unity array".into());
    }
    let mut r = Reader::new(raw);
    let count = r.u32()? as usize;
    if count > raw.len() {
        return Err("Invalid Unity array size".into());
    }
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        let start = r.pos;
        end_node(nodes, elem, &mut r, 0)?;
        rows.push(&raw[start..r.pos]);
    }
    Ok(rows)
}
