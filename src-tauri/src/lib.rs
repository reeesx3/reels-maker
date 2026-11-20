mod commands;
mod hw;
mod jobs;
mod pipeline;
mod settings;
mod sidecar;
#[cfg(test)]
mod test_util;

use tauri::Manager;

use hw::HwService;
use sidecar::Sidecars;

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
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

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(setup)
        .invoke_handler(tauri::generate_handler![
            commands::get_hw_info,
            commands::create_job,
            commands::get_job,
            commands::run_pipeline,
            commands::cancel_job,
            commands::update_clip,
            commands::save_track,
            commands::export_clips,
            commands::get_settings,
            commands::set_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
