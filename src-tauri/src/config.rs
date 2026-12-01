use crate::game::Result;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

const FILE: &str = "APTextBridge.cfg";
const PROGRAM: &str = "ProgramUpdate";
const DEFAULT: &str = "startup";

fn load(home: &Path) -> io::Result<String> {
    match fs::read_to_string(home.join(FILE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

fn section(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix('[')?
        .strip_suffix(']')
        .map(str::trim)
}

fn option<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (name, value) = line.split_once(['=', ':'])?;
    name.trim().eq_ignore_ascii_case(key).then(|| value.trim())
}

fn get<'a>(data: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let mut in_group = false;
    for line in data.trim_start_matches('\u{feff}').lines() {
        if let Some(name) = section(line) {
            in_group = name.eq_ignore_ascii_case(group);
        } else if in_group {
            if let Some(value) = option(line, key) {
                return Some(value);
            }
        }
    }
    None
}

fn set(data: &mut Vec<String>, group: &str, key: &str, value: &str) {
    let entry = format!("{key} = {value}");
    if let Some(start) = data
        .iter()
        .position(|line| section(line).is_some_and(|s| s.eq_ignore_ascii_case(group)))
    {
        let start = start + 1;
        let end = data[start..]
            .iter()
            .position(|line| section(line).is_some())
            .map_or(data.len(), |n| start + n);
        if let Some(line) = data[start..end]
            .iter_mut()
            .find(|line| option(line, key).is_some())
        {
            *line = entry;
        } else {
            data.insert(start, entry);
        }
    } else {
        if data.last().is_some_and(|s| !s.is_empty()) {
            data.push(String::new());
        }
        data.extend([format!("[{group}]"), entry]);
    }
}

fn edit(home: &Path, apply: impl FnOnce(&mut Vec<String>)) -> Result<()> {
    // Keep a stable lock across atomic cfg replacements, including writes from another instance.
    let full = dunce::canonicalize(home)?;
    let id = Sha256::digest(full.to_string_lossy().to_lowercase().as_bytes());
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(std::env::temp_dir().join(format!("aptext-cfg-{id:x}.lock")))?;
    lock.lock()?;
    let old = load(home)?;
    let mut lines = old
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::to_owned)
        .collect();
    apply(&mut lines);
    let mut out = tempfile::NamedTempFile::new_in(home)?;
    if old.starts_with('\u{feff}') {
        out.write_all("\u{feff}".as_bytes())?;
    }
    for line in lines {
        write!(out, "{line}\r\n")?;
    }
    out.as_file().sync_all()?;
    out.persist(home.join(FILE))?;
    Ok(())
}

pub fn remember(home: &Path, root: &Path) -> Result<()> {
    edit(home, |data| {
        set(data, "Paths", "jp_game", &root.to_string_lossy())
    })
}

fn interval(value: &str) -> Result<Option<i64>> {
    Ok(match value {
        "startup" => Some(0),
        "daily" => Some(86_400),
        "three_days" => Some(3 * 86_400),
        "weekly" => Some(7 * 86_400),
        "never" => None,
        _ => return Err("無法辨識程式更新檢查頻率。".into()),
    })
}

pub fn schedule(home: &Path, now: i64) -> Result<Value> {
    let data = load(home)?;
    let frequency = get(&data, PROGRAM, "frequency")
        .filter(|v| interval(v).is_ok())
        .unwrap_or(DEFAULT);
    let last = get(&data, PROGRAM, "last_checked")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    let due = interval(frequency)?
        .is_some_and(|seconds| last <= 0 || last > now || now.saturating_sub(last) >= seconds);
    Ok(json!({"frequency": frequency, "due": due}))
}

pub fn set_frequency(home: &Path, frequency: &str) -> Result<()> {
    interval(frequency)?;
    edit(home, |data| set(data, PROGRAM, "frequency", frequency))
}

pub fn checked(home: &Path, now: i64) -> Result<()> {
    edit(home, |data| {
        if get(&data.join("\n"), PROGRAM, "frequency").is_none() {
            set(data, PROGRAM, "frequency", DEFAULT);
        }
        set(data, PROGRAM, "last_checked", &now.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_intervals_and_cfg_fields_survive_other_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let now = 1_800_000_000;
        fs::write(
            home.join(FILE),
            "\u{feff}[Paths]\r\njp_game: D:\\舊版\r\n# note\r\n[Other]\r\nkeep=原樣\r\n",
        )?;
        assert_eq!(
            schedule(home, now)?,
            json!({"frequency":"startup","due":true})
        );
        checked(home, now)?;
        for (freq, days) in [("daily", 1), ("three_days", 3), ("weekly", 7)] {
            set_frequency(home, freq)?;
            assert_eq!(schedule(home, now + days * 86400 - 1)?["due"], false);
            assert_eq!(schedule(home, now + days * 86400)?["due"], true);
            assert_eq!(schedule(home, now - 1)?["due"], true);
        }
        set_frequency(home, "never")?;
        remember(home, Path::new("D:\\遊戲"))?;
        checked(home, now + 1)?;
        assert_eq!(
            schedule(home, now + 1_000_000)?,
            json!({"frequency":"never","due":false})
        );
        let data = load(home)?;
        assert_eq!(get(&data, "Paths", "jp_game"), Some("D:\\遊戲"));
        assert!(
            data.starts_with('\u{feff}') && data.contains("# note") && data.contains("keep=原樣")
        );
        set_frequency(home, "startup")?;
        assert_eq!(schedule(home, now + 1)?["due"], true);
        assert!(set_frequency(home, "invalid").is_err());
        Ok(())
    }
}
