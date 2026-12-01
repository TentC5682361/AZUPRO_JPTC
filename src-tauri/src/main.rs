#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use aptext_jptc::updates::DownloadProgress;
use serde_json::Value;
use std::{
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::ipc::{Channel, JavaScriptChannelId};
use tauri::{AppHandle, Emitter, Manager};

static RUNNING: AtomicBool = AtomicBool::new(false);
struct Job;
impl Drop for Job {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release);
    }
}

#[tauri::command]
async fn run_core(
    app: AppHandle,
    webview: tauri::Webview,
    request: Value,
    on_download: Option<JavaScriptChannelId>,
) -> Result<Value, String> {
    let on_download = on_download.map(|id| id.channel_on(webview));
    let job = if matches!(
        request["action"].as_str(),
        Some("check_update" | "program_update_schedule" | "set_program_update_frequency")
    ) {
        None
    } else if RUNNING.swap(true, Ordering::AcqRel) {
        return Err("作業進行中".into());
    } else {
        Some(Job)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _job = job;
        run_worker(app, request, on_download).map_err(|e| aptext_jptc::friendly(&*e))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn run_worker(
    app: AppHandle,
    request: Value,
    on_download: Option<Channel<DownloadProgress>>,
) -> Result<Value, Box<dyn std::error::Error>> {
    let tool = std::env::current_exe()?;
    let home = tool.parent().ok_or("無法辨識工具目錄")?;
    let progress = |message: &str| {
        let _ = app.emit_to("main", "core-progress", message);
    };
    if matches!(
        request["action"].as_str(),
        Some("check_update" | "download_update")
    ) {
        let result = aptext_jptc::updates::run(&request, &tool, &progress, &|event| {
            if let Some(channel) = &on_download {
                let _ = channel.send(event);
            }
        })?;
        if result["restart"] == true {
            app.exit(0);
        }
        return Ok(result);
    }
    aptext_jptc::native(&request, home, &progress)
}

#[tauri::command]
async fn browse_path(
    action: String,
    mode: String,
    base: String,
    input: String,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        aptext_jptc::picker::browse(&action, &mode, &base, &input)
            .map_err(|e| aptext_jptc::friendly(&*e))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_project_page() -> Result<(), String> {
    let explorer =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("無法定位 Windows")?)
            .join("explorer.exe");
    Command::new(explorer)
        .arg("https://github.com/TentC5682361/AZUPRO_JPTC/")
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if RUNNING.load(Ordering::Acquire) {
                    api.prevent_close();
                    let _ = window.app_handle().emit_to(
                        "main",
                        "core-progress",
                        "請等候目前作業完成後再關閉。",
                    );
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            run_core,
            browse_path,
            open_project_page
        ])
        .run(tauri::generate_context!())
        .expect("啟動失敗");
}
