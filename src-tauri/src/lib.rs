mod about;
mod clips;
mod commands;
mod export;
mod hw;
mod i18n;
mod jobs;
mod models;
mod net;
mod pipeline;
mod power;
mod run_info;
mod settings;
mod shell;
mod sidecar;
#[cfg(test)]
mod test_util;
mod update;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{Emitter, Manager};

use hw::HwService;
use jobs::events::TauriEvents;
use jobs::stages::Pipeline;
use jobs::store::JobStore;
use jobs::{JobHooks, JobManager};
use models::ModelManager;
use pipeline::facetrack::params::FacetrackParams;
use pipeline::facetrack::source::{FacetrackHub, WebviewFaceSource};
use pipeline::facetrack::stage::{FacetrackDebug, FacetrackDeps};
use pipeline::highlights::HighlightDeps;
use pipeline::highlights::params::HighlightParams;
use pipeline::highlights::run::{LlmSettings, Session};
use pipeline::render::params::RenderParams;
use pipeline::render::{RenderDebug, RenderDeps};
use pipeline::subtitles::SubtitleDeps;
use pipeline::subtitles::params::SubtitleParams;
use pipeline::transcribe::backend::{GPU_STATE_FILE, GpuStateStore};
use pipeline::transcribe::{TranscribeDeps, WATCHDOG};
use settings::{ApiKeys, SettingsStore};
use sidecar::Sidecars;

/// Только для `examples/highlights_eval.rs`: выбор моментов без Tauri (оценка
/// провайдеров, уровней размышления и версий промпта на эталонных видео).
#[doc(hidden)]
pub mod highlights_api {
    pub use crate::i18n::Lang;
    pub use crate::net::user_agent;
    pub use crate::pipeline::highlights::boundaries::{sentence_end_at, sentence_start_at};
    pub use crate::pipeline::highlights::choose_clips;
    pub use crate::pipeline::highlights::chunk::{build_lines, chunk_by_time};
    pub use crate::pipeline::highlights::params::{ClipSpan, HighlightParams};
    pub use crate::pipeline::highlights::prompt::PROMPT_VERSION;
    pub use crate::pipeline::highlights::run::{
        Event, Force, Gathered, Input, LlmSettings, Session, gather,
    };
    pub use crate::pipeline::highlights::schema::{first_words, parse_response};
    pub use crate::pipeline::highlights::select::{
        Candidate, Clip, ClipProvider, check_invariants,
    };
    pub use crate::pipeline::transcribe::Transcript;
    pub use crate::settings::ApiKeys;
    pub use crate::sidecar::CancellationToken;
}

/// Только для `tests/update_live.rs`: обновление программы против локального `latest.json`.
#[doc(hidden)]
pub mod update_api {
    pub use crate::i18n::Lang;
    pub use crate::update::{Block, NOTES_EN_MARKER, UpdateService};
}

/// Только для `examples/groq_asr_proto.rs`: прототип распознавания «Турбо» (Groq) без
/// Tauri — формат ответа, таймкоды, пунктуация.
#[doc(hidden)]
pub mod groq_asr_api {
    pub use crate::net::{describe_reqwest, http_client, user_agent};
    pub use crate::pipeline::transcribe::Transcript;
    pub use crate::pipeline::transcribe::words::Word;
    pub use crate::settings::{ApiKeys, LlmProvider, redact};
}

/// Только для `examples/render_args.rs`: аргументы ffmpeg рендера без Tauri (проверка
/// энкодеров на машинах без среды разработки, `scripts/render-check.ps1`).
#[doc(hidden)]
pub mod render_api {
    pub use crate::pipeline::probe::{ColorInfo, ColorRange, SourceInfo};
    pub use crate::pipeline::render::args::render_args;
    pub use crate::pipeline::render::encoder::{Encoder, video_args};
    pub use crate::pipeline::render::graph::{
        CropPlan, ToneMapper, VideoGraphIn, audio_graph, plan_frame, target_rate, video_graph,
    };
    pub use crate::pipeline::render::loudness::LoudnessPlan;
    pub use crate::pipeline::render::params::RenderParams;
}

/// Только для `examples/facetrack_eval.rs`: пересчёт треков по сохранённым рамкам лиц
/// (`track/<clipId>.faces.json`) без детекции — калибровка параметров траектории.
#[doc(hidden)]
pub mod facetrack_api {
    pub use crate::pipeline::facetrack::model::{FacesFile, TrackMode};
    pub use crate::pipeline::facetrack::params::TrackParams;
    pub use crate::pipeline::facetrack::track::{Geometry, TrackInput, compute_track};
}

/// Папка вшитых шрифтов субтитров (`<resource_dir>/fonts`) — для команд.
#[derive(Debug, Clone)]
pub struct FontsDir(pub std::path::PathBuf);

/// Сколько ждать остановки задачи при закрытии окна.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // Job Object создаём до первого дочернего процесса (см. sidecar::kill_on_exit).
    sidecar::kill_on_exit::init();
    let resource_dir = app.path().resource_dir()?;
    let sidecars = Sidecars::from_resource_dir(&resource_dir);
    let fonts_dir = pipeline::subtitles::fonts::fonts_dir(&resource_dir);
    let app_data = app.path().app_data_dir().ok();
    let hw_cache = app_data.as_ref().map(|d| d.join("hw.json"));
    let app_version = app.package_info().version.to_string();

    let local_data = app.path().app_local_data_dir()?;
    let data_dirs = settings::DataDirs {
        app_data: app_data.clone().unwrap_or_else(|| local_data.clone()),
        local_data: local_data.clone(),
        overridden: settings::env::data_dir_override().is_some(),
    };
    let mut override_lines = Vec::new();
    if data_dirs.overridden {
        override_lines.push(format!(
            "{}={} (app data: {}; local data: {})",
            settings::env::DATA_DIR_ENV,
            std::env::var(settings::env::DATA_DIR_ENV).unwrap_or_default(),
            data_dirs.app_data.display(),
            data_dirs.local_data.display()
        ));
    }
    if let Some(service) = settings::env::keyring_service_override() {
        override_lines.push(format!("{}={service}", settings::env::KEYRING_SERVICE_ENV));
    }
    for l in &override_lines {
        eprintln!("[settings] override: {l}");
    }
    let jobs_root = local_data.join("jobs");
    let hw = Arc::new(HwService::new(
        sidecars.clone(),
        hw_cache,
        app_version.clone(),
    ));
    let models = Arc::new(ModelManager::new(
        local_data.join("models"),
        models::base_urls_from_env(),
        &app_version,
    ));
    let gpu_state = GpuStateStore::new(app_data.as_ref().map(|d| d.join(GPU_STATE_FILE)));
    let (force_gpu, break_gpu) = TranscribeDeps::debug_flags_from_env();
    let api_keys = ApiKeys::system();
    // settings.json: первый запуск решает, показывать ли мастер (нет ни ключей, ни моделей).
    let (settings_store, opened) = SettingsStore::open(&data_dirs.app_data, || {
        let has_keys = api_keys
            .status()
            .map(|st| st.iter().any(|k| k.set))
            .unwrap_or(false);
        let has_models = models.list("").iter().any(|m| m.installed);
        settings::app::initial_settings(has_keys, has_models, settings::env::windows_ui_lang())
    });
    eprintln!("[settings] {}: {opened:?}", settings::app::SETTINGS_FILE);
    i18n::set_ui_lang(settings_store.get().ui_language);
    models.set_preference(&settings_store.get().transcription.model);
    models.set_sink({
        let app = app.handle().clone();
        Arc::new(move |e: models::shared::ModelEvent| {
            if let Err(err) = app.emit("model://progress", e) {
                eprintln!("[models] model://progress not sent: {err}");
            }
        })
    });
    let settings_store = Arc::new(settings_store);
    let llm = LlmSettings::new(
        api_keys.clone(),
        net::user_agent(&app_version),
        Arc::new(Session::default()),
    );

    let events = Arc::new(TauriEvents::new(app.handle().clone()));
    let facetrack_hub = Arc::new(FacetrackHub::default());
    let face_source: Arc<WebviewFaceSource> = Arc::new(WebviewFaceSource {
        hub: facetrack_hub.clone(),
        emit: {
            let app = app.handle().clone();
            Arc::new(move |name, payload| {
                if let Err(e) = app.emit(name, payload) {
                    eprintln!("[facetrack] {name}: {e}");
                }
            })
        },
    });
    // Перерендер отдельных клипов после правки (этап 9) — те же зависимости, что у этапов.
    let rerenderer = Arc::new(clips::apply::Rerenderer::new(clips::apply::ApplyDeps {
        render: RenderDeps {
            hw: hw.clone(),
            fonts_dir: fonts_dir.clone(),
            params: RenderParams::default(),
            debug: RenderDebug::from_env(),
        },
        faces: face_source.clone(),
        facetrack: FacetrackParams::default(),
        facetrack_debug: FacetrackDebug::from_env(),
        subtitles: SubtitleParams::default(),
        debug: clips::apply::ApplyDebug::from_env(),
    }));
    let jobs = JobManager::with_hooks(
        JobStore::new(jobs_root),
        sidecars.clone(),
        events.clone(),
        Pipeline::standard(
            TranscribeDeps {
                hw: hw.clone(),
                models: models.clone(),
                gpu_state: gpu_state.clone(),
                watchdog: WATCHDOG,
                use_vad: true,
                force_gpu,
                break_gpu,
                turbo: Some(pipeline::transcribe::groq::TurboDeps::from_env(llm.clone())),
            },
            HighlightDeps {
                llm: llm.clone(),
                params: HighlightParams::default(),
            },
            FacetrackDeps {
                source: face_source,
                params: FacetrackParams::default(),
                debug: FacetrackDebug::from_env(),
            },
            SubtitleDeps {
                fonts_dir: fonts_dir.clone(),
                params: SubtitleParams::default(),
            },
            RenderDeps {
                hw: hw.clone(),
                fonts_dir: fonts_dir.clone(),
                params: RenderParams::default(),
                debug: RenderDebug::from_env(),
            },
        ),
        JobHooks {
            keep_awake: Arc::new(power::SystemKeepAwake),
            export: Some({
                let store = settings_store.clone();
                Arc::new(move || export::ExportConfig::resolve(store.get().output_dir.as_deref()))
            }),
            run_info: Some(Arc::new(run_info::AppRunInfo {
                hw: hw.clone(),
                models: models.clone(),
                version: app_version.clone(),
                overrides: override_lines,
            })),
            rerender: Some(rerenderer),
            after_done: Some({
                let app = app.handle().clone();
                Arc::new(move |job_id: &str| {
                    let (app, job_id) = (app.clone(), job_id.to_owned());
                    tauri::async_runtime::spawn(async move {
                        let jobs = app.state::<JobManager>().inner().clone();
                        let sidecars = app.state::<Sidecars>().inner().clone();
                        let locks = app.state::<clips::proxy::ProxyLocks>();
                        clips::proxy::prefetch(&jobs, &sidecars, &locks, &job_id).await;
                    });
                })
            }),
        },
    );
    // Задачи, которые шли при падении приложения, → interrupted.
    let recovered = jobs.recover_on_startup();
    if recovered > 0 {
        eprintln!("[jobs] interrupted during the previous run: {recovered}");
    }

    app.manage(sidecars);
    app.manage(hw.clone());
    app.manage(models);
    app.manage(gpu_state);
    app.manage(jobs);
    app.manage(events);
    app.manage(api_keys);
    app.manage(settings_store);
    app.manage(data_dirs);
    app.manage(llm);
    app.manage(FontsDir(fonts_dir));
    app.manage(facetrack_hub);
    app.manage(clips::proxy::ProxyLocks::default());
    app.manage(clips::EditCache::default());

    // Обновления (этап 11): тихая проверка при запуске release-сборки.
    let updates = Arc::new(update::UpdateService::from_env());
    if let Some(ep) = updates.debug_endpoint() {
        eprintln!("[update] {}={ep}", update::ENDPOINT_ENV);
    }
    let auto_check = updates.enabled()
        && app
            .state::<Arc<settings::SettingsStore>>()
            .get()
            .updates
            .auto_check;
    app.manage(updates);
    if auto_check {
        let handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(update::AUTO_CHECK_DELAY).await;
            commands::auto_check_update(&handle).await;
        });
    }

    // Определение железа в фоне: к моменту, когда UI спросит, оно уже идёт или готово.
    tauri::async_runtime::spawn(async move {
        hw.get(false).await;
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
            commands::save_faces,
            commands::facetrack_progress,
            commands::facetrack_pending,
            commands::export_clips,
            commands::get_job_result,
            commands::open_path,
            commands::reveal_path,
            commands::open_url,
            commands::open_job_log,
            commands::get_settings,
            commands::open_output_dir,
            commands::set_settings,
            commands::list_models,
            commands::import_model,
            commands::download_model,
            commands::cancel_model_download,
            commands::delete_model,
            commands::get_api_keys,
            commands::set_api_key,
            commands::test_api_key,
            commands::list_subtitle_styles,
            commands::get_clip_editor,
            commands::ensure_proxy,
            commands::get_transcript,
            commands::snap_clip_bounds,
            commands::subtitle_layout,
            commands::update_clip,
            commands::add_clip,
            commands::set_clip_hidden,
            commands::reset_clip,
            commands::set_style_for_all,
            commands::rerender_clips,
            commands::cancel_rerender,
            commands::get_busy,
            commands::check_update,
            commands::install_update,
            commands::cancel_update,
            commands::get_update_state,
            commands::ensure_proxy_range,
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
    if let tauri::WindowEvent::Focused(true) = event {
        window.state::<Arc<TauriEvents>>().focused();
        return;
    }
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
            eprintln!("[jobs] the job didn't stop in {SHUTDOWN_TIMEOUT:?}, exiting");
        }
        app.exit(0);
    });
}

pub fn run() {
    let mut context = tauri::generate_context!();
    // Проверка «чистой установки»: все папки программы (и профиль WebView2) — в другом месте.
    if let Some(dir) = settings::env::data_dir_override() {
        context.config_mut().app.app_directories_override =
            Some(tauri::utils::config::AppDirectoriesOverride::Root(dir));
    }
    // Свой latest.json по http (локальный сервер для проверки потока, только debug).
    #[cfg(debug_assertions)]
    if std::env::var(update::ENDPOINT_ENV).is_ok_and(|v| v.trim_start().starts_with("http://"))
        && let Some(serde_json::Value::Object(o)) =
            context.config_mut().plugins.0.get_mut("updater")
    {
        o.insert("dangerousInsecureTransportProtocol".into(), true.into());
    }
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(setup)
        .on_window_event(on_window_event);

    #[cfg(debug_assertions)]
    let builder = builder.invoke_handler(handlers![
        commands::probe_file,
        commands::job_dir,
        commands::whisper_gpu_info,
        commands::reset_whisper_gpu,
        commands::export_transcript_srt,
        commands::export_clip_preview,
        commands::export_subtitle_preview,
        commands::subtitle_fonts_dir,
        commands::facetrack_extract,
        commands::get_track,
        commands::recompute_track,
        commands::export_track_preview,
    ]);
    #[cfg(not(debug_assertions))]
    let builder = builder.invoke_handler(handlers![]);

    builder
        .run(context)
        .expect("error while running tauri application");
}
