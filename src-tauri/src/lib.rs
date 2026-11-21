mod about;
mod commands;
mod hw;
mod jobs;
mod models;
mod pipeline;
mod settings;
mod sidecar;
#[cfg(test)]
mod test_util;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::Manager;

use hw::HwService;
use jobs::JobManager;
use jobs::events::TauriEvents;
use jobs::stages::{Pipeline, StubConfig};
use jobs::store::JobStore;
use sidecar::Sidecars;

/// Сколько ждать остановки задачи при закрытии окна.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // Job Object создаём до первого дочернего процесса (см. sidecar::kill_on_exit).
    sidecar::kill_on_exit::init();
    let sidecars = Sidecars::from_resource_dir(&app.path().resource_dir()?);
    let hw_cache = app.path().app_data_dir().ok().map(|d| d.join("hw.json"));
    let app_version = app.package_info().version.to_string();

    let jobs_root = app.path().app_local_data_dir()?.join("jobs");

    let jobs = JobManager::new(
        JobStore::new(jobs_root),
        sidecars.clone(),
        Arc::new(TauriEvents(app.handle().clone())),
        Pipeline::standard(&StubConfig::from_env()),
    );
    // Задачи, которые шли при падении приложения, → interrupted.
    let recovered = jobs.recover_on_startup();
    if recovered > 0 {
        eprintln!("[jobs] прервано при прошлом запуске: {recovered}");
    }

    app.manage(sidecars.clone());
    app.manage(HwService::new(sidecars, hw_cache, app_version));
    app.manage(jobs);

    // Определение железа в фоне: к моменту, когда UI спросит, оно уже идёт или готово.
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        handle.state::<HwService>().get(false).await;
    });
    Ok(())
}

/// Список команд; debug-сборка добавляет отладочные (`probe_file`, `job_dir`).
macro_rules! handlers {
    ($($extra:path),* $(,)?) => {
        tauri::generate_handler![
            commands::get_hw_info,
            commands::get_about,
            commands::create_job,
            commands::get_job,
            commands::run_pipeline,
            commands::cancel_job,
            commands::list_jobs,
            commands::delete_job,
            commands::update_clip,
            commands::save_track,
            commands::export_clips,
            commands::get_settings,
            commands::set_settings,
            $($extra),*
        ]
    };
}

/// Закрытие окна во время обработки: задача останавливается со статусом `interrupted`
/// (процессы убиты, `state.json` записан), затем приложение выходит. Если остановка
/// зависла, через [`SHUTDOWN_TIMEOUT`] выходим всё равно — дочерние процессы добьёт
/// Job Object, а `running` в `state.json` исправит восстановление при следующем старте.
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    static CLOSING: AtomicBool = AtomicBool::new(false);
    let tauri::WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let jobs = window.state::<JobManager>().inner().clone();
    if !jobs.is_running() {
        return;
    }
    api.prevent_close();
    if CLOSING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, jobs.shutdown())
            .await
            .is_err()
        {
            eprintln!("[jobs] задача не остановилась за {SHUTDOWN_TIMEOUT:?}, выходим");
        }
        app.exit(0);
    });
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(setup)
        .on_window_event(on_window_event);

    #[cfg(debug_assertions)]
    let builder = builder.invoke_handler(handlers![commands::probe_file, commands::job_dir]);
    #[cfg(not(debug_assertions))]
    let builder = builder.invoke_handler(handlers![]);

    builder
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
