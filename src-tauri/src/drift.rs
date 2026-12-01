use crate::{
    discovery::Notes,
    textcore::{self, Share, Tables},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// For each held translation, retain the Japanese text it was last applied to.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pending(BTreeMap<String, BTreeMap<String, [String; 2]>>);

impl Pending {
    pub fn notes(&self) -> Notes {
        self.0
            .iter()
            .flat_map(|(table, keys)| {
                keys.keys().map(move |key| {
                    (
                        format!("{table}/{key}"),
                        "日服原文已變更，保留日文，等待台服譯文更新".to_owned(),
                    )
                })
            })
            .collect()
    }
    fn hold(
        &mut self,
        table: &str,
        key: &str,
        jp: &str,
        tw: &str,
        old_jp: Option<&str>,
        old_tw: Option<&str>,
    ) -> bool {
        if let Some(keys) = self.0.get_mut(table) {
            if let Some([accepted, stale]) = keys.get(key) {
                if jp != tw && jp != accepted && tw == stale {
                    return true;
                }
                keys.remove(key);
                if keys.is_empty() {
                    self.0.remove(table);
                }
                return false;
            }
        }
        if let Some(previous) = old_jp.filter(|old| *old != jp && jp != tw && Some(tw) == old_tw) {
            self.0
                .entry(table.to_owned())
                .or_default()
                .insert(key.to_owned(), [previous.to_owned(), tw.to_owned()]);
            return true;
        }
        false
    }
    pub fn main(
        &mut self,
        name: &str,
        key: u64,
        jp: &str,
        tw: &str,
        old: Option<&Tables>,
        previous: &Share,
    ) -> bool {
        if old.is_none() && self.0.is_empty() {
            return false;
        }
        self.hold(
            &format!("main/{name}"),
            &format!("{key:016X}"),
            jp,
            tw,
            old.and_then(|t| t.get(name)?.get(&key)).map(String::as_str),
            previous
                .tables
                .get(name)
                .and_then(|t| t.get(&key))
                .map(String::as_str),
        )
    }
    pub fn edits(
        &mut self,
        slot: &str,
        jp: &textcore::Texts,
        tw: Option<&textcore::Texts>,
        old: Option<&textcore::Texts>,
        previous: Option<&textcore::Texts>,
    ) -> textcore::Texts {
        let mut result = textcore::Texts::new();
        for (key, translation) in tw.into_iter().flatten() {
            let Some(original) = jp.get(key) else {
                continue;
            };
            if textcore::valid_text(translation)
                && !self.hold(
                    slot,
                    key,
                    original,
                    translation,
                    old.and_then(|t| t.get(key)).map(String::as_str),
                    previous.and_then(|t| t.get(key)).map(String::as_str),
                )
                && translation != original
            {
                result.insert(key.clone(), translation.clone());
            }
        }
        result
    }
}
