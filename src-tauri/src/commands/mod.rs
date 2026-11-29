//! Tauri-команды — тонкий слой между фронтендом и логикой.
//!
//! Здесь только разбор аргументов и вызов модулей (`hw`, `jobs`, `pipeline`, `settings`).
//! Имена аргументов JS передаёт в camelCase (`jobId`), Tauri сам переводит их в snake_case.
//! Аргументы-объекты ещё не реализованных команд пока `serde_json::Value`: настоящие
//! структуры появятся вместе с реализацией команды на соответствующем этапе.

use std::sync::Arc;

use serde_json::Value;
use tauri::{AppHandle, Manager, State};

use crate::about::AboutInfo;
use crate::hw::{HwInfo, HwService};
use crate::jobs::JobManager;
use crate::jobs::model::{JobOptions, JobState, Stage};
use crate::models::{ModelError, ModelInfo, ModelManager, ModelSpec};
use crate::pipeline::facetrack::source::{FacesPayload, FacetrackHub, RequestEvent, SourceEvent};
use crate::pipeline::highlights::run::LlmSettings;
#[cfg(debug_assertions)]
use crate::pipeline::transcribe::backend::{GpuRecord, GpuStateStore};
#[cfg(debug_assertions)]
use crate::pipeline::transcribe::{TRANSCRIPT_FILE, Transcript};
use crate::settings::{ApiKeyCheck, ApiKeyStatus, ApiKeys, LlmProvider};
use crate::sidecar::Sidecars;

mod edit;
mod update;
pub use edit::*;
pub use update::*;

type CmdResult<T> = Result<T, String>;

/// Сведения о железе. По умолчанию — кэш или результат идущего фонового определения;
/// `refresh: true` — проверить заново (секунды: пробное кодирование энкодерами).
#[tauri::command]
pub async fn get_hw_info(
    hw: State<'_, Arc<HwService>>,
    refresh: Option<bool>,
) -> CmdResult<HwInfo> {
    let mut info = hw.get(refresh.unwrap_or(false)).await;
    info.model_reason = crate::hw::model::reason_for(&info, crate::i18n::ui_lang());
    Ok(info)
}

/// Окно «О программе»: версии, лицензии, ссылки на исходники.
#[tauri::command]
pub fn get_about(app: AppHandle, sidecars: State<'_, Sidecars>) -> CmdResult<AboutInfo> {
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    let version = app.package_info().version.to_string();
    Ok(crate::about::about(
        version,
        &resource_dir,
        &sidecars,
        crate::i18n::ui_lang(),
    ))
}

/// Только debug-сборка: метаданные файла через ffprobe (dev-панель). В пайплайне probe
/// — первый этап задачи, он пишет `source.json`.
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

// Этап 2: задачи и пайплайн. Команды async: Tauri выполняет синхронные команды в
// главном потоке, а здесь есть файловые операции.

/// Новая задача. Язык текстов задачи и режим распознавания фиксируются здесь — из
/// языка интерфейса и настроек (фронтенд их не передаёт): «Продолжить» и «Повторить»
/// пойдут тем же путём и на том же языке, даже если настройки потом поменяют.
#[tauri::command]
pub async fn create_job(
    jobs: State<'_, JobManager>,
    store: State<'_, Arc<crate::settings::SettingsStore>>,
    path: String,
    mut options: JobOptions,
) -> CmdResult<JobState> {
    options.ui_language = crate::i18n::ui_lang();
    options.transcription = store.get().transcription.mode;
    jobs.create_job(&path, options)
}

#[tauri::command]
pub async fn get_job(jobs: State<'_, JobManager>, job_id: String) -> CmdResult<JobState> {
    jobs.get_job(&job_id)
}

/// Все задачи, новые сверху; повреждённые пропускаются.
#[tauri::command]
pub async fn list_jobs(jobs: State<'_, JobManager>) -> CmdResult<Vec<JobState>> {
    Ok(jobs.list_jobs())
}

#[tauri::command]
pub async fn delete_job(jobs: State<'_, JobManager>, job_id: String) -> CmdResult<()> {
    jobs.delete_job(&job_id)
}

/// Не блокирует: возвращается после старта, дальше — события `job://state` и
/// `job://progress`.
#[tauri::command]
pub async fn run_pipeline(
    jobs: State<'_, JobManager>,
    updates: State<'_, Arc<crate::update::UpdateService>>,
    job_id: String,
    from_stage: Option<Stage>,
) -> CmdResult<()> {
    updates.guard(crate::i18n::ui_lang())?;
    jobs.run_pipeline(&job_id, from_stage)
}

/// Возвращается, когда процессы убиты и состояние записано. Повторный вызов безопасен.
#[tauri::command]
pub async fn cancel_job(jobs: State<'_, JobManager>, job_id: String) -> CmdResult<()> {
    jobs.cancel_job(&job_id).await;
    Ok(())
}

/// Только debug-сборка: путь к папке задачи (dev-режим экрана прогресса).
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn job_dir(jobs: State<'_, JobManager>, job_id: String) -> CmdResult<String> {
    jobs.job_dir(&job_id).map(|p| p.display().to_string())
}

// Модели whisper (этап 3; загрузка, отмена и удаление — постоянные с этапа 10).

fn model_spec(model_id: &str) -> CmdResult<&'static ModelSpec> {
    crate::models::spec(model_id)
        .ok_or_else(|| ModelError::UnknownModel(model_id.into()).message(crate::i18n::ui_lang()))
}

/// Рекомендованная по железу модель.
async fn recommended_model(hw: &HwService) -> String {
    hw.get(false).await.recommended_model
}

/// Модели из таблицы: установлена ли, размер, рекомендована по железу, её возьмёт следующая
/// задача, выбрана в настройках, нужна идущей задаче, идёт ли загрузка.
#[tauri::command]
pub async fn list_models(
    models: State<'_, Arc<ModelManager>>,
    hw: State<'_, Arc<HwService>>,
) -> CmdResult<Vec<ModelInfo>> {
    let recommended = recommended_model(&hw).await;
    Ok(models.list(&recommended))
}

/// «Указать файл модели…»: проверить размер и SHA256 и скопировать в папку моделей.
/// Исходный файл не трогается. Чужой файл → «Это не файл модели <id>».
#[tauri::command]
pub async fn import_model(
    models: State<'_, Arc<ModelManager>>,
    hw: State<'_, Arc<HwService>>,
    model_id: String,
    path: String,
) -> CmdResult<ModelInfo> {
    let spec = model_spec(&model_id)?;
    models
        .import(spec, std::path::Path::new(&path))
        .await
        .map_err(|e| e.message(crate::i18n::ui_lang()))?;
    let recommended = recommended_model(&hw).await;
    Ok(models.info(spec, &recommended))
}

/// Скачать модель (мастер, настройки). Общая загрузка: если модель уже качается (в том
/// числе задачей), ждём ту же. Ход — событие `model://progress` (всех загрузок).
/// Отмена — `cancel_model_download`.
#[tauri::command]
pub async fn download_model(
    models: State<'_, Arc<ModelManager>>,
    hw: State<'_, Arc<HwService>>,
    updates: State<'_, Arc<crate::update::UpdateService>>,
    model_id: String,
) -> CmdResult<ModelInfo> {
    updates.guard(crate::i18n::ui_lang())?;
    let spec = model_spec(&model_id)?;
    let models = models.inner().clone();
    // Свой токен этого вызова никто не отменяет: загрузку останавливает явная отмена.
    let never = crate::sidecar::CancellationToken::new();
    models
        .ensure_shared(spec, &never, &|_| {})
        .await
        .map_err(|e| e.message(crate::i18n::ui_lang()))?;
    let recommended = recommended_model(&hw).await;
    Ok(models.info(spec, &recommended))
}

/// Отменить загрузку модели; `.part` остаётся для докачки. Модель нужна идущей задаче —
/// отказ.
#[tauri::command]
pub async fn cancel_model_download(
    models: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> CmdResult<()> {
    let spec = model_spec(&model_id)?;
    models.cancel_download(spec)
}

/// Удалить модель (файл, отметку о хэше, недокачанный `.part`). Нельзя, пока модель нужна
/// идущей задаче или скачивается.
#[tauri::command]
pub async fn delete_model(models: State<'_, Arc<ModelManager>>, model_id: String) -> CmdResult<()> {
    let spec = model_spec(&model_id)?;
    models
        .delete(spec)
        .await
        .map_err(|e| e.message(crate::i18n::ui_lang()))
}

/// Состояние выбора GPU для dev-панели.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperGpuInfo {
    /// Модель, для которой считается выбор.
    model: String,
    /// Что выберет этап сейчас: `"Vulkan: <устройство> (по LUID)"` или `"CPU: <причина>"`.
    choice: String,
    /// Индекс выбранного устройства Vulkan.
    device_index: Option<u32>,
    /// Файл `whisper-gpu.json`.
    state_path: Option<String>,
    /// Запись как есть.
    record: Option<GpuRecord>,
    /// Запись относится к текущему железу и модели (иначе не действует).
    record_applies: bool,
}

/// Только debug: какое устройство выберет whisper и что записано в `whisper-gpu.json`.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn whisper_gpu_info(
    hw: State<'_, Arc<HwService>>,
    models: State<'_, Arc<ModelManager>>,
    gpu_state: State<'_, GpuStateStore>,
) -> CmdResult<WhisperGpuInfo> {
    use crate::pipeline::transcribe::TranscribeDeps;
    use crate::pipeline::transcribe::backend::{self, Backend};

    let info = hw.get(false).await;
    let spec = models.choose(&info.recommended_model);
    let key = backend::record_key(&hw.cache_key(&info), spec.id);
    let record = gpu_state.raw();
    let applies = record.as_ref().is_some_and(|r| r.key == key);
    let (force_gpu, _) = TranscribeDeps::debug_flags_from_env();
    let plan = backend::choose(&info, record.as_ref().filter(|_| applies), force_gpu);
    let (choice, device_index) = match &plan {
        Backend::Gpu {
            device,
            matched,
            no_coopmat,
        } => (
            format!(
                "Vulkan: {} (by {}){}",
                device.name,
                matched.label(),
                if *no_coopmat {
                    ", without matrix cores"
                } else {
                    ""
                }
            ),
            Some(device.index),
        ),
        Backend::Cpu { reason } => (format!("CPU: {reason}"), None),
    };
    Ok(WhisperGpuInfo {
        model: spec.id.to_owned(),
        choice,
        device_index,
        state_path: gpu_state.path().map(|p| p.display().to_string()),
        record,
        record_applies: applies,
    })
}

/// Только debug: «Перепроверить GPU» — удалить `whisper-gpu.json`.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn reset_whisper_gpu(gpu_state: State<'_, GpuStateStore>) -> CmdResult<()> {
    gpu_state.reset().map_err(|e| e.to_string())
}

#[cfg(debug_assertions)]
fn read_transcript(jobs: &JobManager, job_id: &str) -> CmdResult<(std::path::PathBuf, Transcript)> {
    let dir = jobs.job_dir(job_id)?;
    let text = std::fs::read_to_string(dir.join(TRANSCRIPT_FILE))
        .map_err(|e| format!("no {TRANSCRIPT_FILE}: {e}"))?;
    let t = serde_json::from_str(&text).map_err(|e| format!("{TRANSCRIPT_FILE}: {e}"))?;
    Ok((dir, t))
}

/// Только debug: SRT «одно слово — одна реплика» рядом с `transcript.json`; возвращает путь.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn export_transcript_srt(
    jobs: State<'_, JobManager>,
    job_id: String,
) -> CmdResult<String> {
    use crate::pipeline::transcribe::srt::{WORDS_SRT_FILE, words_to_srt};
    let (dir, t) = read_transcript(&jobs, &job_id)?;
    let path = dir.join(WORDS_SRT_FILE);
    crate::jobs::fsio::write_atomic(&path, words_to_srt(&t.words).as_bytes(), ".tmp")
        .map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

/// Только debug: быстрое превью клипа (360p, без кропа и субтитров) в
/// `preview/<clipId>.mp4`; возвращает путь.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn export_clip_preview(
    jobs: State<'_, JobManager>,
    sidecars: State<'_, Sidecars>,
    job_id: String,
    clip_id: String,
) -> CmdResult<String> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    crate::pipeline::highlights::preview::export_preview(
        &sidecars,
        &dir,
        std::path::Path::new(&job.source_path),
        &clip_id,
    )
    .await
    .map(|p| p.display().to_string())
}

/// Только debug: извлечь кадры всех клипов задачи шириной `width` в
/// `frames/<clipId><suffix>/` (замеры моделей и размеров кадра на этапе 8).
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn facetrack_extract(
    jobs: State<'_, JobManager>,
    sidecars: State<'_, Sidecars>,
    job_id: String,
    width: u32,
    suffix: Option<String>,
) -> CmdResult<Vec<crate::pipeline::facetrack::extract::Extracted>> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    let suffix = suffix.unwrap_or_default();
    if suffix.contains(['/', '\\', '.']) {
        return Err("invalid suffix".into());
    }
    crate::pipeline::facetrack::debug_extract(
        &sidecars,
        &dir,
        std::path::Path::new(&job.source_path),
        width,
        &suffix,
    )
    .await
}

/// Стиль субтитров для выбора: пресеты и «Без субтитров».
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleOption {
    /// `"classic" | "box" | "minimal" | "none"`.
    pub id: String,
    pub name: String,
    pub is_default: bool,
    /// Шрифт и цвет акцента; у «Без субтитров» — пусто.
    pub font: String,
    pub accent: String,
    /// Для образца в CSS; у «Без субтитров» — нет.
    pub preview: Option<crate::clips::layout::PreviewStyle>,
}

/// Стили субтитров (экран Import, редактор): пресеты с образцом и «Без субтитров».
#[tauri::command]
pub async fn list_subtitle_styles(
    cache: State<'_, crate::clips::EditCache>,
    fonts: State<'_, crate::FontsDir>,
) -> CmdResult<Vec<StyleOption>> {
    use crate::pipeline::subtitles::params::SubtitleParams;
    use crate::pipeline::subtitles::styles::{SubtitleStyleId, list, preset};
    let set = cache.fonts(&fonts.0).ok();
    let p = SubtitleParams::default();
    let mut out: Vec<StyleOption> = list(crate::i18n::ui_lang())
        .into_iter()
        .map(|i| StyleOption {
            id: i.id.as_str().to_owned(),
            name: i.name,
            is_default: i.is_default,
            font: i.font,
            accent: i.accent,
            preview: set
                .as_ref()
                .map(|f| crate::clips::layout::preview_style(&preset(i.id), f, &p, &fonts.0)),
        })
        .collect();
    out.push(StyleOption {
        id: "none".into(),
        name: crate::i18n::common::no_subtitles(crate::i18n::ui_lang()),
        is_default: false,
        font: String::new(),
        accent: String::new(),
        preview: None,
    });
    let _ = SubtitleStyleId::DEFAULT;
    Ok(out)
}

/// Только debug: превью субтитров клипа выбранным стилем (`None` — стиль задачи): ASS в
/// `preview/`, кроп 9:16 540×960 без субтитров и с вшитыми субтитрами.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn export_subtitle_preview(
    jobs: State<'_, JobManager>,
    sidecars: State<'_, Sidecars>,
    fonts: State<'_, crate::FontsDir>,
    job_id: String,
    clip_id: String,
    style_id: Option<String>,
) -> CmdResult<crate::pipeline::subtitles::preview::SubtitlePreview> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    crate::pipeline::subtitles::preview::export_subtitle_preview(
        &sidecars,
        &dir,
        std::path::Path::new(&job.source_path),
        &fonts.0,
        &job.options.subtitle_style,
        &clip_id,
        style_id.as_deref(),
    )
    .await
}

/// Только debug: папка шрифтов субтитров (для команды mpv `--sub-fonts-dir`).
#[cfg(debug_assertions)]
#[tauri::command]
pub fn subtitle_fonts_dir(fonts: State<'_, crate::FontsDir>) -> String {
    crate::sidecar::strip_verbatim(&fonts.0)
        .display()
        .to_string()
}

// Этап 9: редактор клипа.

/// Прокси клипа для превью: готовый или создать (ждёт готовности; параллельный вызов для
/// того же клипа ждёт первый).
#[tauri::command]
pub async fn ensure_proxy(
    jobs: State<'_, JobManager>,
    sidecars: State<'_, Sidecars>,
    locks: State<'_, crate::clips::proxy::ProxyLocks>,
    job_id: String,
    clip_id: String,
) -> CmdResult<crate::clips::proxy::ProxyInfo> {
    use crate::clips::editor::{base_bounds, stage_msg};
    use crate::clips::proxy::{ProxyJob, ProxyParams, ensure};

    let job = jobs.get_job(&job_id)?;
    crate::jobs::store::check_source(&job, crate::i18n::ui_lang())?;
    let dir = jobs.job_dir(&job_id)?;
    let clips =
        crate::pipeline::render::read_clips(&dir, crate::i18n::ui_lang()).map_err(stage_msg)?;
    let clip = clips
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| crate::i18n::common::clip_not_in_job(crate::i18n::ui_lang(), &clip_id))?;
    let source =
        crate::pipeline::render::read_source(&dir, crate::i18n::ui_lang()).map_err(stage_msg)?;
    let log = crate::jobs::log::JobLog::open(&dir);
    let params = ProxyParams::default();
    let source_path = std::path::PathBuf::from(&job.source_path);
    let pjob = ProxyJob {
        sidecars: &sidecars,
        log: &log,
        job_dir: &dir,
        source_path: &source_path,
        source: &source,
        fingerprint: job.source,
        clip_id: &clip.id,
        base: base_bounds(clip),
        params: &params,
        cancel: crate::sidecar::CancellationToken::new(),
        low_priority: false,
    };
    ensure(&locks, &job_id, &pjob)
        .await
        .map_err(|e| e.to_string())
}

// Этапы 8–9: редактирование клипов и трека кадрирования.

/// Рамки лиц клипа от детектора (этап `facetrack`). Ответ устаревшего запуска (чужой
/// `runId`) — ошибка «Устаревший запуск…», фронтенд её игнорирует.
#[tauri::command]
pub fn save_faces(
    hub: State<'_, Arc<FacetrackHub>>,
    job_id: String,
    run_id: String,
    clip_id: String,
    faces: FacesPayload,
) -> CmdResult<()> {
    hub.deliver(&job_id, &run_id, SourceEvent::Faces { clip_id, faces })
}

/// Прогресс детекции клипа (и «пульс» для таймаута этапа) или ошибка детектора
/// (`error` по-русски: дальше этап не ждёт, клипы без трека — по центру).
#[tauri::command]
pub fn facetrack_progress(
    hub: State<'_, Arc<FacetrackHub>>,
    job_id: String,
    run_id: String,
    clip_id: String,
    done: u32,
    error: Option<String>,
) -> CmdResult<()> {
    let ev = match error {
        Some(reason) => SourceEvent::Failed { reason },
        None => SourceEvent::Progress { clip_id, done },
    };
    hub.deliver(&job_id, &run_id, ev)
}

/// Необработанные запросы текущего сеанса детекции (`null` — этап не ждёт фронтенд).
#[tauri::command]
pub fn facetrack_pending(hub: State<'_, Arc<FacetrackHub>>) -> Option<RequestEvent> {
    hub.pending()
}

/// Только debug: трек, сырые рамки и кадры клипа (`FacetrackDev`).
#[cfg(debug_assertions)]
#[tauri::command]
pub fn get_track(
    jobs: State<'_, JobManager>,
    job_id: String,
    clip_id: String,
) -> CmdResult<crate::pipeline::facetrack::debug::TrackView> {
    let dir = jobs.job_dir(&job_id)?;
    crate::pipeline::facetrack::debug::get_track(&dir, &clip_id)
}

/// Только debug: пересчитать трек по сохранённым рамкам (без детекции) с подменой
/// параметров и записать `track/<clipId>.json`.
#[cfg(debug_assertions)]
#[tauri::command]
pub fn recompute_track(
    jobs: State<'_, JobManager>,
    job_id: String,
    clip_id: String,
    params: Option<crate::pipeline::facetrack::debug::TrackParamsPatch>,
) -> CmdResult<crate::pipeline::facetrack::debug::TrackView> {
    if jobs.is_running() {
        return Err("Processing is running — recompute the track after it".into());
    }
    let dir = jobs.job_dir(&job_id)?;
    crate::pipeline::facetrack::debug::recompute_track(&dir, &clip_id, &params.unwrap_or_default())
}

/// Только debug: превью 360p с рамкой кропа поверх полного кадра → путь. Файл сразу
/// добавляется в область asset protocol (только в debug-сборке).
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn export_track_preview(
    app: AppHandle,
    jobs: State<'_, JobManager>,
    sidecars: State<'_, Sidecars>,
    job_id: String,
    clip_id: String,
) -> CmdResult<String> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    let path = crate::pipeline::facetrack::debug::export_track_preview(
        &sidecars,
        &dir,
        std::path::Path::new(&job.source_path),
        &clip_id,
    )
    .await?;
    app.asset_protocol_scope()
        .allow_file(&path)
        .map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

// Этап 7: результаты, экспорт, Проводник и браузер.

/// Всё для экрана результатов: состояние, `clips.json`, `render.json`, `export.json` и
/// сведённый список роликов.
#[tauri::command]
pub async fn get_job_result(
    jobs: State<'_, JobManager>,
    job_id: String,
) -> CmdResult<crate::jobs::result::JobResult> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    let status = jobs.rerender_status(&job_id);
    let mut res = tokio::task::spawn_blocking(move || crate::jobs::result::build(job, &dir))
        .await
        .map_err(|e| e.to_string())?;
    for item in &mut res.items {
        item.rerender = status.get(&item.id).cloned();
    }
    Ok(res)
}

/// Скопировать готовые ролики в папку пользователя (`clipIds: null` — все готовые;
/// выбранные — этап 9). Ошибка копирования — внутри `ExportInfo.error`.
#[tauri::command]
pub async fn export_clips(
    jobs: State<'_, JobManager>,
    job_id: String,
    clip_ids: Option<Vec<String>>,
) -> CmdResult<crate::export::manifest::ExportInfo> {
    jobs.export_clips(&job_id, clip_ids).await
}

/// Разрешённые для открытия места: папка задач и папки роликов из всех `export.json`.
fn allowed_roots(jobs: &JobManager) -> Vec<std::path::PathBuf> {
    let mut roots = vec![jobs.jobs_root().to_owned()];
    for job in jobs.list_jobs() {
        if let Ok(dir) = jobs.job_dir(&job.job_id)
            && let Some(info) = crate::export::manifest::read(&dir)
        {
            roots.push(info.dir.into());
        }
    }
    roots
}

/// Открыть файл или папку в программе по умолчанию (только ролики и папки программы).
#[tauri::command]
pub async fn open_path(jobs: State<'_, JobManager>, path: String) -> CmdResult<()> {
    let jobs = jobs.inner().clone();
    tokio::task::spawn_blocking(move || {
        let p = crate::shell::allowed(std::path::Path::new(&path), &allowed_roots(&jobs))?;
        crate::shell::open(&p)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Показать файл в Проводнике с выделением (только ролики и папки программы).
#[tauri::command]
pub async fn reveal_path(jobs: State<'_, JobManager>, path: String) -> CmdResult<()> {
    let jobs = jobs.inner().clone();
    tokio::task::spawn_blocking(move || {
        let p = crate::shell::allowed(std::path::Path::new(&path), &allowed_roots(&jobs))?;
        crate::shell::reveal(&p)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Открыть `job.log` задачи в программе по умолчанию.
#[tauri::command]
pub async fn open_job_log(jobs: State<'_, JobManager>, job_id: String) -> CmdResult<()> {
    let path = jobs.job_dir(&job_id)?.join(crate::jobs::log::LOG_FILE);
    if !path.is_file() {
        return Err(crate::i18n::jobs::job_log_missing(crate::i18n::ui_lang()));
    }
    tokio::task::spawn_blocking(move || crate::shell::open(&path))
        .await
        .map_err(|e| e.to_string())?
}

/// Открыть ссылку в браузере (только страницы получения ключей AI).
#[tauri::command]
pub async fn open_url(url: String) -> CmdResult<()> {
    tokio::task::spawn_blocking(move || crate::shell::open_url(&url))
        .await
        .map_err(|e| e.to_string())?
}

// Этап 4: ключи AI (dev-панель; онбординг и экран настроек этапа 10 используют их же).

/// Состояние ключей: задан ли, маска, взят ли из окружения. Полный ключ не отдаётся.
#[tauri::command]
pub async fn get_api_keys(keys: State<'_, ApiKeys>) -> CmdResult<Vec<ApiKeyStatus>> {
    let keys = keys.inner().clone();
    tokio::task::spawn_blocking(move || keys.status())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Сохранить ключ в Credential Manager; `key: null` — удалить. Запомненный в этом
/// сеансе сбой источника (неверный ключ, регион) снимается: новый ключ пробуем заново.
#[tauri::command]
pub async fn set_api_key(
    keys: State<'_, ApiKeys>,
    llm: State<'_, LlmSettings>,
    store: State<'_, Arc<crate::settings::SettingsStore>>,
    provider: LlmProvider,
    key: Option<String>,
) -> CmdResult<()> {
    let keys = keys.inner().clone();
    let keys_after_is_none = key.is_none();
    tokio::task::spawn_blocking(move || keys.set(provider, key.as_deref()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    llm.session.unblock(provider);
    // Без ключа Groq Турбо работать не может — выключаем, согласие сохраняется.
    if provider == LlmProvider::Groq && keys_after_is_none {
        let _ = store.update(crate::i18n::ui_lang(), |cur| {
            let mut s = cur.clone();
            s.transcription.mode = crate::settings::TranscriptionMode::Local;
            Ok(s)
        });
    }
    Ok(())
}

/// Проверить ключ лёгким запросом (Gemini — `models/<model>`, Groq — `/models`):
/// различает неверный ключ, регион, квоту и отсутствие сети.
#[tauri::command]
pub async fn test_api_key(
    llm: State<'_, LlmSettings>,
    provider: LlmProvider,
) -> CmdResult<ApiKeyCheck> {
    Ok(crate::pipeline::highlights::run::check_key(llm.inner(), provider).await)
}

// Этап 10: настройки.

/// Настройки + итоговые значения + подмены переменными окружения.
fn settings_view(
    store: &crate::settings::SettingsStore,
    keys: &ApiKeys,
    dirs: &crate::settings::DataDirs,
) -> crate::settings::SettingsView {
    use crate::settings::{Overrides, Resolved, SettingsView};
    let settings = store.get();
    let overrides = Overrides {
        model: std::env::var(crate::models::MODEL_ENV)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| crate::models::spec(v).is_some()),
        output_dir: crate::export::debug_export_dir().map(|p| p.display().to_string()),
        data_dir: dirs
            .overridden
            .then(|| dirs.local_data.display().to_string()),
        keyring_service: crate::settings::env::keyring_service_override(),
    };
    let default_root = crate::export::folders::known_roots()
        .into_iter()
        .next()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let output_dir = overrides
        .output_dir
        .clone()
        .or_else(|| settings.output_dir.clone())
        .unwrap_or(default_root);
    SettingsView {
        resolved: Resolved {
            output_dir,
            output_dir_is_default: settings.output_dir.is_none(),
            groq_key: keys.key(LlmProvider::Groq).is_some(),
        },
        settings,
        overrides,
    }
}

/// Настройки (`SettingsView`): `settings.json` + итоговая папка роликов, ключ Groq, подмены.
#[tauri::command]
pub async fn get_settings(
    store: State<'_, Arc<crate::settings::SettingsStore>>,
    keys: State<'_, ApiKeys>,
    dirs: State<'_, crate::settings::DataDirs>,
) -> CmdResult<crate::settings::SettingsView> {
    let (store, keys, dirs) = (
        store.inner().clone(),
        keys.inner().clone(),
        dirs.inner().clone(),
    );
    tokio::task::spawn_blocking(move || settings_view(&store, &keys, &dirs))
        .await
        .map_err(|e| e.to_string())
}

/// Открыть папку роликов следующей задачи (из настроек); нет — создать.
#[tauri::command]
pub async fn open_output_dir(
    store: State<'_, Arc<crate::settings::SettingsStore>>,
    keys: State<'_, ApiKeys>,
    dirs: State<'_, crate::settings::DataDirs>,
) -> CmdResult<()> {
    let (store, keys, dirs) = (
        store.inner().clone(),
        keys.inner().clone(),
        dirs.inner().clone(),
    );
    tokio::task::spawn_blocking(move || {
        let dir = std::path::PathBuf::from(settings_view(&store, &keys, &dirs).resolved.output_dir);
        if dir.as_os_str().is_empty() {
            return Err(crate::i18n::settings::folder_unavailable(
                crate::i18n::ui_lang(),
            ));
        }
        std::fs::create_dir_all(&dir).map_err(|e| {
            crate::i18n::settings::folder_create_failed(crate::i18n::ui_lang(), &e.to_string())
        })?;
        crate::shell::open(&dir)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Изменить настройки патчем (часть полей). Проверка и нормализация — в Rust, отказ — на
/// текущем языке интерфейса. Смена языка интерфейса действует сразу.
#[tauri::command]
pub async fn set_settings(
    store: State<'_, Arc<crate::settings::SettingsStore>>,
    keys: State<'_, ApiKeys>,
    dirs: State<'_, crate::settings::DataDirs>,
    models: State<'_, Arc<ModelManager>>,
    patch: Value,
) -> CmdResult<crate::settings::SettingsView> {
    use crate::settings::app::{PatchCtx, apply_patch, now_ms};
    let (store, keys, dirs) = (
        store.inner().clone(),
        keys.inner().clone(),
        dirs.inner().clone(),
    );
    let models = models.inner().clone();
    tokio::task::spawn_blocking(move || {
        let lang = crate::i18n::ui_lang();
        let forbidden = dirs.forbidden();
        let ctx = PatchCtx {
            lang,
            groq_key: keys.key(LlmProvider::Groq).is_some(),
            forbidden: &forbidden,
            now_ms: now_ms(),
        };
        let next = store.update(lang, |cur| apply_patch(cur, &patch, &ctx))?;
        crate::i18n::set_ui_lang(next.ui_language);
        models.set_preference(&next.transcription.model);
        Ok(settings_view(&store, &keys, &dirs))
    })
    .await
    .map_err(|e| e.to_string())?
}
