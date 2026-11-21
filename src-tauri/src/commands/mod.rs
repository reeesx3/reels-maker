//! Tauri-команды — тонкий слой между фронтендом и логикой.
//!
//! Здесь только разбор аргументов и вызов модулей (`hw`, `jobs`, `pipeline`, `settings`).
//! Имена аргументов JS передаёт в camelCase (`jobId`), Tauri сам переводит их в snake_case.
//! Типы аргументов-объектов пока `serde_json::Value`: настоящие структуры появятся
//! вместе с реализацией команды на соответствующем этапе.

use serde_json::Value;
use tauri::{AppHandle, Manager, State};

use crate::about::AboutInfo;
use crate::hw::{HwInfo, HwService};
use crate::sidecar::Sidecars;

type CmdResult<T> = Result<T, String>;

fn not_implemented<T>(stage: &str) -> CmdResult<T> {
    Err(format!("not implemented (stage {stage})"))
}

/// Сведения о железе. По умолчанию — кэш или результат идущего фонового определения;
/// `refresh: true` — проверить заново (секунды: пробное кодирование энкодерами).
#[tauri::command]
pub async fn get_hw_info(hw: State<'_, HwService>, refresh: Option<bool>) -> CmdResult<HwInfo> {
    Ok(hw.get(refresh.unwrap_or(false)).await)
}

/// Окно «О программе»: версии, лицензии, ссылки на исходники.
#[tauri::command]
pub fn get_about(app: AppHandle, sidecars: State<'_, Sidecars>) -> CmdResult<AboutInfo> {
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    let version = app.package_info().version.to_string();
    Ok(crate::about::about(version, &resource_dir, &sidecars))
}

/// Только debug-сборка: метаданные файла через ffprobe (dev-панель). В пайплайне
/// probe появится на этапе 2 вместе с `source.json`.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn probe_file(
    sidecars: State<'_, Sidecars>,
    path: String,
) -> CmdResult<crate::pipeline::probe::SourceInfo> {
    crate::pipeline::probe::probe(&sidecars, std::path::Path::new(&path))
        .await
        .map_err(|e| e.to_string())
}

// Этап 2: задачи и пайплайн.

#[tauri::command]
pub fn create_job(path: String, options: Value) -> CmdResult<Value> {
    let _ = (path, options);
    not_implemented("2")
}

#[tauri::command]
pub fn get_job(job_id: String) -> CmdResult<Value> {
    let _ = job_id;
    not_implemented("2")
}

#[tauri::command]
pub fn run_pipeline(job_id: String, from_stage: Option<String>) -> CmdResult<()> {
    let _ = (job_id, from_stage);
    not_implemented("2")
}

#[tauri::command]
pub fn cancel_job(job_id: String) -> CmdResult<()> {
    let _ = job_id;
    not_implemented("2")
}

// Этапы 8–9: редактирование клипов и трека кадрирования.

#[tauri::command]
pub fn update_clip(job_id: String, clip: Value) -> CmdResult<()> {
    let _ = (job_id, clip);
    not_implemented("8-9")
}

#[tauri::command]
pub fn save_track(job_id: String, track: Value) -> CmdResult<()> {
    let _ = (job_id, track);
    not_implemented("8-9")
}

// Этап 7: экспорт.

#[tauri::command]
pub fn export_clips(job_id: String, clip_ids: Vec<String>) -> CmdResult<()> {
    let _ = (job_id, clip_ids);
    not_implemented("7")
}

// Этап 10: настройки.

#[tauri::command]
pub fn get_settings() -> CmdResult<Value> {
    not_implemented("10")
}

#[tauri::command]
pub fn set_settings(settings: Value) -> CmdResult<()> {
    let _ = settings;
    not_implemented("10")
}
