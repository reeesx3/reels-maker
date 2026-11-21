mod about;
mod commands;
mod hw;
mod jobs;
mod pipeline;
mod settings;
// TODO(этап 2, шаг 3): убрать allow, когда jobs начнёт пользоваться spawn().
#[allow(dead_code)]
mod sidecar;
#[cfg(test)]
mod test_util;

use tauri::Manager;

use hw::HwService;
use sidecar::Sidecars;

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // Job Object создаём до первого дочернего процесса (см. sidecar::kill_on_exit).
    sidecar::kill_on_exit::init();
    let sidecars = Sidecars::from_resource_dir(&app.path().resource_dir()?);
    let hw_cache = app.path().app_data_dir().ok().map(|d| d.join("hw.json"));
    let app_version = app.package_info().version.to_string();

    app.manage(sidecars.clone());
    app.manage(HwService::new(sidecars, hw_cache, app_version));

    // Определение железа в фоне: к моменту, когда UI спросит, оно уже идёт или готово.
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        handle.state::<HwService>().get(false).await;
    });
    Ok(())
}

/// Список команд; debug-сборка добавляет отладочные (`probe_file`).
macro_rules! handlers {
    ($($extra:path),* $(,)?) => {
        tauri::generate_handler![
            commands::get_hw_info,
            commands::get_about,
            commands::create_job,
            commands::get_job,
            commands::run_pipeline,
            commands::cancel_job,
            commands::update_clip,
            commands::save_track,
            commands::export_clips,
            commands::get_settings,
            commands::set_settings,
            $($extra),*
        ]
    };
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(setup);

    #[cfg(debug_assertions)]
    let builder = builder.invoke_handler(handlers![commands::probe_file]);
    #[cfg(not(debug_assertions))]
    let builder = builder.invoke_handler(handlers![]);

    builder
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
