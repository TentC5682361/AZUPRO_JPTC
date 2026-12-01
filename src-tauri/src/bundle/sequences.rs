use super::Result;
use std::collections::HashMap;

#[derive(Copy, Clone, Debug)]
pub(super) struct Seq {
    pub start: usize,
    pub literals: usize,
    pub offset: usize,
    pub length: usize,
}
fn seq(start: usize, literals: usize, offset: usize, length: usize) -> Seq {
    Seq {
        start,
        literals,
        offset,
        length,
    }
}
fn extension(n: usize) -> usize {
    if n < 15 {
        0
    } else {
        1 + (n - 15) / 255
    }
}
fn cost(lit: usize, ml: usize) -> usize {
    1 + lit + extension(lit) + if ml > 0 { 2 + extension(ml - 4) } else { 0 }
}
fn size(seqs: &[Seq]) -> usize {
    seqs.iter().map(|s| cost(s.literals, s.length)).sum()
}

pub(super) fn parse(src: &[u8], plain: usize) -> Result<Vec<Seq>> {
    let mut at = 0;
    let mut start = 0;
    let mut result = Vec::new();
    let read_len = |pos: &mut usize, n: usize| -> Result<usize> {
        let mut len = n;
        if len == 15 {
            loop {
                let byte = *src.get(*pos).ok_or("Bad LZ4 data.")?;
                *pos += 1;
                len += byte as usize;
                if byte != 255 {
                    break;
                }
            }
        }
        Ok(len)
    };
    while at < src.len() {
        let token = src[at];
        at += 1;
        let lit = read_len(&mut at, (token >> 4) as usize)?;
        at += lit;
        if at > src.len() {
            return Err("Bad LZ4 data.".into());
        }
        if at == src.len() {
            result.push(seq(start, lit, 0, 0));
            start += lit;
            break;
        }
        let off = u16::from_le_bytes(
            src.get(at..at + 2)
                .ok_or("Bad LZ4 data.")?
                .try_into()
                .unwrap(),
        ) as usize;
        at += 2;
        let ml = read_len(&mut at, (token & 15) as usize)? + 4;
        if off == 0 || off > start + lit {
            return Err("Bad LZ4 data.".into());
        }
        result.push(seq(start, lit, off, ml));
        start += lit + ml;
    }
    if start != plain {
        return Err("Bad LZ4 data.".into());
    }
    Ok(result)
}
fn emit_length(out: &mut Vec<u8>, n: usize) {
    if n >= 15 {
        let rem = n - 15;
        out.resize(out.len() + rem / 255, 255);
        out.push((rem % 255) as u8)
    }
}
fn encode(seqs: &[Seq], plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(size(seqs));
    for s in seqs {
        let m = s.length.saturating_sub(4);
        out.push(((s.literals.min(15) << 4) | m.min(15)) as u8);
        emit_length(&mut out, s.literals);
        out.extend_from_slice(&plain[s.start..s.start + s.literals]);
        if s.length > 0 {
            out.extend_from_slice(&(s.offset as u16).to_le_bytes());
            emit_length(&mut out, m);
        }
    }
    out
}

pub(super) fn pack(mut seqs: Vec<Seq>, plain: &[u8], target: Option<usize>) -> Result<Vec<u8>> {
    if let Some(target) = target {
        let mut current = size(&seqs);
        if current > target {
            return Err(format!(
                "壓縮後需要 {current} 位元組，原區塊容量為 {target} 位元組。"
            ));
        }
        let mut order: Vec<_> = (0..seqs.len()).filter(|&i| seqs[i].length > 4).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(seqs[i].length));
        for i in order {
            let need = target - current;
            if need == 0 {
                break;
            }
            let s = &mut seqs[i];
            let before = cost(s.literals, s.length);
            for take in (1..=(need + 2).min(s.length - 4)).rev() {
                let after = cost(s.literals + take, s.length - take);
                if after <= before + need {
                    current = current + after - before;
                    s.literals += take;
                    s.length -= take;
                    break;
                }
            }
        }
        if current != target {
            return Err(format!(
                "無法將壓縮區塊調整為原本的 {target} 位元組（目前為 {current}）。"
            ));
        }
    }
    Ok(encode(&seqs, plain))
}

fn match_length(plain: &[u8], before: usize, pos: usize, limit: usize) -> usize {
    let a = &plain[before..before + limit];
    let b = &plain[pos..pos + limit];
    let mut n = 0;
    while n + 32 <= limit && a[n..n + 32] == b[n..n + 32] {
        n += 32
    }
    while n < limit && a[n] == b[n] {
        n += 1
    }
    n
}

struct Chains<'a> {
    plain: &'a [u8],
    head: HashMap<u32, usize>,
    prev: Vec<usize>,
    base: usize,
}
impl<'a> Chains<'a> {
    fn new(plain: &'a [u8], start: usize, end: usize) -> Self {
        let base = start.saturating_sub(65535);
        let mut c = Self {
            plain,
            head: HashMap::new(),
            prev: vec![usize::MAX; end - base],
            base,
        };
        for p in base..start {
            c.insert(p)
        }
        c
    }
    fn key(&self, p: usize) -> Option<u32> {
        Some(u32::from_le_bytes(
            self.plain.get(p..p + 4)?.try_into().unwrap(),
        ))
    }
    fn insert(&mut self, p: usize) {
        if let Some(key) = self.key(p) {
            self.prev[p - self.base] = self.head.insert(key, p).unwrap_or(usize::MAX);
        }
    }
    fn matches(
        &self,
        p: usize,
        limit: usize,
        depth: usize,
        min: usize,
        mut record: impl FnMut(usize, usize),
    ) {
        let Some(mut r) = self.key(p).and_then(|k| self.head.get(&k).copied()) else {
            return;
        };
        let mut best = min;
        for _ in 0..depth {
            if r == usize::MAX || p - r > 65535 {
                break;
            }
            let len = match_length(self.plain, r, p, limit);
            if len > best {
                record(len, p - r);
                best = len;
                if len == limit {
                    break;
                }
            }
            r = self.prev[r - self.base];
        }
    }
    fn best(&self, p: usize, stop: usize, limit: usize) -> (usize, usize) {
        let mut pair = (0, 0);
        if p < stop {
            self.matches(p, limit - p, 64, 0, |ml, off| pair = (ml, off));
        }
        pair
    }
}

fn limits(plain_len: usize, end: usize) -> (usize, usize) {
    if end == plain_len {
        (end.saturating_sub(12), end.saturating_sub(5))
    } else {
        (end.saturating_sub(4), end)
    }
}
fn compress_gap(plain: &[u8], start: usize, end: usize, out: &mut Vec<Seq>) -> usize {
    let (stop, limit) = limits(plain.len(), end);
    if start >= stop {
        return start;
    }
    let mut chains = Chains::new(plain, start, end);
    let mut anchor = start;
    let mut p = start;
    let mut found = chains.best(p, stop, limit);
    while p < stop {
        let (ml, off) = found;
        chains.insert(p);
        if ml >= 4 {
            let next = chains.best(p + 1, stop, limit);
            if next.0 > ml + 1 {
                p += 1;
                found = next;
                continue;
            }
            out.push(seq(anchor, p - anchor, off, ml));
            for q in p + 1..(p + ml).min(stop) {
                chains.insert(q)
            }
            p += ml;
            anchor = p;
        } else {
            p += 1
        }
        found = chains.best(p, stop, limit);
    }
    anchor
}
fn reuse(kept: &[Seq], plain: &[u8]) -> Vec<Seq> {
    let mut out = Vec::new();
    let mut pos = 0;
    for k in kept {
        if k.start < pos {
            continue;
        }
        let anchor = if k.start == pos {
            pos
        } else {
            compress_gap(plain, pos, k.start, &mut out)
        };
        let lit = k.start + k.literals - anchor;
        out.push(seq(anchor, lit, k.offset, k.length));
        pos = anchor + lit + k.length;
    }
    if pos < plain.len() {
        let tail = compress_gap(plain, pos, plain.len(), &mut out);
        out.push(seq(tail, plain.len() - tail, 0, 0))
    }
    out
}

fn optimal(plain: &[u8], kept: &[Seq]) -> Vec<Seq> {
    let n = plain.len();
    let (stop, limit) = limits(n, n);
    let mut chains = Chains::new(plain, 0, n);
    let mut found = vec![Vec::<(usize, usize)>::new(); n];
    let mut skip = 0;
    for (p, matches) in found.iter_mut().enumerate().take(stop) {
        if p >= skip {
            chains.matches(p, limit - p, 4096, 3, |ml, off| matches.push((ml, off)));
            if let Some((ml, _)) = matches.last() {
                if *ml >= 256 {
                    skip = p + ml
                }
            }
        }
        chains.insert(p);
    }
    for k in kept {
        let p = k.start + k.literals;
        if p >= stop {
            continue;
        }
        let matches = &mut found[p];
        matches.push((k.length.min(limit - p), k.offset));
        matches.sort_unstable();
        matches.dedup_by_key(|(ml, _)| *ml);
    }
    let mut costs = vec![usize::MAX; n + 1];
    let mut literals = vec![0; n + 1];
    let mut via = vec![None; n + 1];
    costs[0] = 0;
    for i in 0..n {
        let c = costs[i];
        let run = literals[i] + 1;
        let lc = c + 1 + usize::from(run >= 15 && (run - 15) % 255 == 0);
        if lc < costs[i + 1] {
            costs[i + 1] = lc;
            literals[i + 1] = run;
            via[i + 1] = None
        }
        let base = c + 3 + usize::from(literals[i] >= 15);
        let mut lo = 4;
        for &(ml, off) in &found[i] {
            let top = 64.min(ml);
            for l in (lo..=top).chain((ml > 64).then_some(ml)) {
                let j = i + l;
                let mc = base + extension(l - 4);
                if mc < costs[j] {
                    costs[j] = mc;
                    literals[j] = 0;
                    via[j] = Some((l, off))
                }
            }
            lo = top + 1;
        }
    }
    let mut i = n;
    while i > 0 && via[i].is_none() && literals[i] > 0 {
        i -= literals[i]
    }
    let mut out = vec![seq(i, n - i, 0, 0)];
    while i > 0 {
        let (length, off) = via[i].expect("reachable optimal LZ4 path");
        let m = i - length;
        let start = m - literals[m];
        out.push(seq(start, literals[m], off, length));
        i = start;
    }
    out.reverse();
    out
}
pub(super) fn rewrite(kept: &[Seq], plain: &[u8], target: Option<usize>) -> Result<Vec<u8>> {
    let reused = reuse(kept, plain);
    if target.is_some_and(|t| size(&reused) <= t) {
        return pack(reused, plain, target);
    }
    let best = optimal(plain, kept);
    if size(&reused) <= size(&best) {
        pack(reused, plain, target)
    } else {
        pack(best, plain, target)
    }
}

pub(super) type Span = (usize, usize, usize);
pub(super) fn common(old: &[u8], new: &[u8]) -> Vec<Span> {
    let Some(a) = old.iter().zip(new).position(|(a, b)| a != b) else {
        return vec![(0, 0, old.len())];
    };
    let b = old.iter().zip(new).rposition(|(a, b)| a != b).unwrap() + 1;
    vec![(0, 0, a), (b, b, old.len() - b)]
}
pub(super) struct Moved {
    start: usize,
    lit: usize,
    offset: usize,
    alt: Option<usize>,
    ml: usize,
}
pub(super) fn moved(chunks: &[(usize, Vec<Seq>)], segs: &[Span]) -> Vec<Moved> {
    let place = |g: usize| -> Option<(usize, usize)> {
        let j = segs.partition_point(|s| s.0 <= g).checked_sub(1)?;
        let (old, new, len) = segs[j];
        (g < old + len).then(|| (new + g - old, old + len))
    };
    let mut base = 0;
    let mut out = Vec::new();
    for (size, seqs) in chunks {
        for q in seqs.iter().filter(|q| q.length > 0) {
            let mut g = base + q.start;
            let mut lit = q.literals;
            let mut shifted = place(g).filter(|(_, end)| g + lit + q.length <= *end);
            if shifted.is_none() {
                g += lit;
                lit = 0;
                shifted = place(g).filter(|(_, end)| g + q.length <= *end)
            }
            if let Some((start, _)) = shifted {
                let alt = place(g + lit - q.offset)
                    .and_then(|(src, _)| (src < start + lit).then(|| start + lit - src));
                out.push(Moved {
                    start,
                    lit,
                    offset: q.offset,
                    alt,
                    ml: q.length,
                });
            }
        }
        base += size;
    }
    out
}
pub(super) fn kept(moved: &[Moved], plain: &[u8], pos: usize) -> Vec<Seq> {
    let n = plain.len();
    let mut kept = Vec::new();
    for m in moved {
        if m.start < pos {
            continue;
        }
        let s = m.start - pos;
        let at = s + m.lit;
        if at + m.ml + 5 > n || at + 12 > n {
            continue;
        }
        for off in std::iter::once(m.offset).chain(m.alt) {
            if off <= 65535 && off <= at && plain[at - off..at - off + m.ml] == plain[at..at + m.ml]
            {
                kept.push(seq(s, m.lit, off, m.ml));
                break;
            }
        }
    }
    kept
}
