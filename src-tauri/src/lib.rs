mod assets;
mod bundle;
mod camera;
mod config;
mod discovery;
mod drift;
mod game;
mod history;
mod localize;
mod manifest;
pub mod picker;
mod restore;
mod rollback;
mod textcore;
mod transaction;
pub mod updates;

use game::{Region, Result};
use serde_json::{json, Value};
use std::path::Path;

const ASSET_OPERATIONS_DISABLED: &str = "此替代版已停用安裝、修復、資源提取與反虛化套用。";

/// Executes a desktop command and reports progress to the caller.
pub fn native(q: &Value, home: &Path, log: &dyn Fn(&str)) -> Result<Value> {
    let path = |key: &str| Path::new(q[key].as_str().unwrap_or_default());
    let action = q["action"].as_str().ok_or("無法辨識此操作")?;
    if matches!(action, "install" | "repair" | "export")
        || (action == "graphics" && q["camera"] == true)
    {
        return Err(ASSET_OPERATIONS_DISABLED.into());
    }
    match action {
        "status" | "detect" => return game::status(q, home),
        "program_update_schedule" => return config::schedule(home, time::OffsetDateTime::now_utc().unix_timestamp()),
        "set_program_update_frequency" => {
            config::set_frequency(home, q["frequency"].as_str().ok_or("缺少檢查頻率。")?)?;
            return Ok(json!({}));
        }
        "open" => {
            game::open_folder(path("path"))?;
            return Ok(json!({}));
        }
        "export" => {
            let root =
                game::data_directory(path("tw"), Region::Tw).ok_or("請選擇有效的遊戲資料夾")?;
            game::check_region(&root, Region::Tw)?;
            return localize::export(&root, path("output"), log);
        }
        "delete_backup" => {
            let root =
                game::data_directory(path("jp"), Region::Jp).ok_or("請選擇有效的日服資料夾。")?;
            game::check_region(&root, Region::Jp)?;
            game::migrate_backup(&root)?;
            let _lock = restore::lock(&root)?;
            history::delete(
                &root,
                q["slot"].as_u64().ok_or("缺少備份編號。")?,
                q["generation"].as_u64().ok_or("缺少備份序號。")?,
            )?;
            return Ok(json!({}));
        }
        "install" | "repair" | "restore" | "graphics" => (),
        _ => return Err("無法辨識此操作".into()),
    }
    let root = game::data_directory(path("jp"), Region::Jp).ok_or("請選擇有效的遊戲資料夾")?;
    game::check_region(&root, Region::Jp)?;
    let running = game::running()?;
    if !running.is_empty() {
        return Err(format!("請先關閉遊戲{}", running.join("與")).into());
    }
    game::migrate_backup(&root)?;
    run_jp(action, q, home, &root, log)
}

/// Adds plain-language advice to common Windows file and network errors.
pub fn friendly(error: &(dyn std::error::Error + 'static)) -> String {
    let text = error.to_string();
    let mut source = Some(error);
    while let Some(e) = source {
        let hint = if let Some(io) = e.downcast_ref::<std::io::Error>() {
            io.raw_os_error().and_then(hint)
        } else if let Some(net) = e.downcast_ref::<reqwest::Error>() {
            (net.is_connect() || net.is_timeout())
                .then_some("無法連線到更新伺服器，請檢查網路或稍後再試。")
        } else {
            None
        };
        if let Some(hint) = hint {
            return format!("{hint}\n\n詳細：{text}");
        }
        source = e.source();
    }
    text
}

fn hint(code: i32) -> Option<&'static str> {
    Some(match code {
        32 | 33 => "檔案正被其他程式使用。請關閉遊戲、啟動器，或等防毒軟體掃描結束後再試。",
        5 => "Windows 拒絕存取。請確認檔案不是唯讀、資料夾沒有在檔案總管中開著，必要時以系統管理員身分執行本工具。",
        39 | 112 => "磁碟空間不足，請清出空間後再試。",
        2 | 3 => "找不到需要的檔案或資料夾，可能已被移動或刪除。請重新選擇遊戲資料夾後再試。",
        23 | 1392 => "讀取磁碟失敗，檔案可能已損壞。請先用官方啟動器修復遊戲。",
        _ => return None,
    })
}

fn run_jp(action: &str, q: &Value, home: &Path, root: &Path, log: &dyn Fn(&str)) -> Result<Value> {
    let _lock = restore::lock(root)?;
    rollback::recover(root)?;
    let camera_enabled = q["camera"].as_bool().unwrap_or(false);
    let mut clean_legacy = false;
    let mut warnings = Vec::new();
    let mut rows = Vec::new();
    let mut output = crate::game::backup_dir(&root);
    let active = output.join("active");
    let installed = active.join("patch.json").is_file();
    if installed
        && (matches!(action, "install" | "repair")
            || (action == "restore" && q.get("slot").is_none()))
    {
        restore::recover(root, &active)?;
        if let Err(e) = history::import_legacy(root) {
            if action != "restore" {
                return Err(e);
            }
            warnings.push(format!("歷史清單未能讀取或建立：{e}"));
        }
    }
    let summary = match action {
        "install" | "repair" => {
            let share = q["share"].as_str().filter(|p| !p.is_empty()).map(Path::new);
            let repair = action == "repair";
            if !repair && share.is_none() {
                return Err("請選擇台服資源包".into());
            }
            let r = localize::apply(&root, share, repair, log)?;
            if r.unresolved.is_empty() {
                if let Err(e) = history::capture(root, !installed) {
                    warnings.push(format!("中文包已套用，歷史備份未完成：{e}"));
                }
            }
            clean_legacy = repair && r.unresolved.is_empty();
            output = r.backup;
            rows.extend(r.written.iter().map(|p| json!([p, "已寫入"])));
            rows.push(json!(["沿用現有檔案", r.retained]));
            rows.extend(r.notes.into_iter().map(|entry| json!(entry)));
            if !r.held.is_empty() {
                warnings.push(format!(
                    "{} 筆日服原文已變更，保留日文等待台服譯文更新。",
                    r.held.len()
                ));
                rows.extend(r.held.into_iter().map(|entry| json!(entry)));
            }
            rows.extend(r.unresolved.iter().map(|p| json!([p, "尚待修復"])));
            if !r.unresolved.is_empty() {
                warnings.push(format!("{} 個檔案尚待修復", r.unresolved.len()));
            }
            if repair && camera_enabled {
                match camera::apply(&root, log) {
                    Ok((n, existing)) => {
                        rows.push(json!(["鏡頭資產已更新", n]));
                        rows.extend(existing.iter().map(|p| json!([p, "已符合設定"])));
                    }
                    Err(e) => {
                        clean_legacy = false;
                        warnings.push(format!("畫面設定修復未完成：{e}"));
                    }
                }
            }
            if let Err(e) = config::remember(home, &root) {
                warnings.push(format!("無法儲存設定：{e}"));
            }
            format!("已核對 {} 個檔案，寫入 {} 個", r.checked, r.written.len())
        }
        "graphics" if camera_enabled => {
            let (n, existing) = camera::apply(&root, log)?;
            rows.push(json!(["已更新鏡頭資產", n]));
            rows.extend(existing.iter().map(|p| json!([p, "已符合設定"])));
            "畫面設定已套用".into()
        }
        "graphics" => {
            let (n, skipped) = restore::restore(&root, "deblur")?;
            clean_legacy = true;
            rows.extend([json!(["已還原鏡頭資產", n]), json!(["略過", skipped])]);
            "畫面設定已還原".into()
        }
        _ => {
            let rollback = q["crossVersion"].as_bool().unwrap_or(false);
            let (n, skipped) = match q.get("slot") {
                Some(slot) => history::restore_slot(
                    root,
                    slot.as_u64().ok_or("備份編號錯誤。")?,
                    q["generation"].as_u64().ok_or("缺少備份序號。")?,
                    rollback,
                )?,
                None if rollback => rollback::apply(root, rollback::from_active(&active)?)?,
                None => restore::restore(root, "active")?,
            };
            clean_legacy = true;
            rows.extend([json!(["已還原", n]), json!(["略過已更新或移除", skipped])]);
            if rollback {
                format!("跨版本還原完成：{n} 個檔案已核對為日服原檔，略過 {skipped} 個。請重新開啟官方啟動器檢查更新。")
            } else {
                format!("已還原 {n} 個檔案，略過 {skipped} 個")
            }
        }
    };
    if clean_legacy {
        match restore::clean_legacy_restores(root, &mut warnings) {
            Ok(0) => (),
            Ok(n) => rows.push(json!(["已清理舊還原資料夾", n])),
            Err(e) => warnings.push(format!("清理舊還原資料夾時發生錯誤：{e}")),
        }
    }
    Ok(json!({"summary":summary,"rows":rows,"output":output,"warnings":warnings}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn disabled_asset_commands_return_before_resolving_game_paths() {
        for action in ["install", "repair", "export", "graphics"] {
            let request = serde_json::json!({"action": action, "camera": true});
            let error = super::native(&request, std::path::Path::new(""), &|_| {}).unwrap_err();
            assert_eq!(error.to_string(), super::ASSET_OPERATIONS_DISABLED);
        }
    }

    #[test]
    fn friendly_errors_explain_common_windows_failures() {
        let busy: Box<dyn std::error::Error> = std::io::Error::from_raw_os_error(32).into();
        let text = super::friendly(&*busy);
        assert!(text.starts_with("檔案正被其他程式使用") && text.contains("os error 32"));
        let other: Box<dyn std::error::Error> = "請選擇台服資源包".into();
        assert_eq!(super::friendly(&*other), "請選擇台服資源包");
    }
}
