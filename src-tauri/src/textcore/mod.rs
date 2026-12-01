//! Native port of the AP Text Bridge string archive and interchange formats.
mod archive;
mod csv_check;
mod pool;
mod share;

pub use archive::{discover, scan, Pair};
pub use pool::{stage_main, PathPool};
pub use share::{
    bin_version, export_share, installed_version, load_share, Assets, Fonts, Share, Texts,
};

use indexmap::IndexMap;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub(crate) type Tables = IndexMap<String, IndexMap<u64, String>>;

pub(crate) fn previous_jp(
    pool: &std::path::Path,
    pool_hash: &str,
    index: &std::path::Path,
    index_hash: &str,
) -> Result<Tables> {
    let (_, raw, _) = archive::decode(pool, Some(pool_hash))?;
    let layout = pool::Layout::parse(&raw)?;
    let (_, table, _) = archive::decode(index, Some(index_hash))?;
    let langs = archive::locales(&table)?;
    let mut result = Tables::new();
    for (name, &pos) in langs.get("jp").ok_or("原始備份缺少日服文本。")? {
        let mut values = IndexMap::new();
        for row in archive::rows(&table, pos)? {
            values.insert(row.key, layout.string(&raw, row.id)?.to_owned());
        }
        result.insert(name.clone(), values);
    }
    Ok(result)
}

// Python str.strip includes the four ASCII information separators.
pub fn blank(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}
pub fn valid_text(s: &str) -> bool {
    !blank(s) && !s.chars().any(|c| matches!(c as u32, 0x1100..=0x11ff|0x3130..=0x318f|0xa960..=0xa97f|0xac00..=0xd7ff|0xffa0..=0xffdc))
}
