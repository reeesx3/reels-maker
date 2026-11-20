mod commands;
mod hw;
mod jobs;
mod pipeline;
mod settings;
mod sidecar;
#[cfg(test)]
mod test_util;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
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
