//! Команды правки клипов (этап 9). Тяжёлое (разбор транскрипта, раскладка) — в
//! `spawn_blocking`; запись `clips.json` — через [`JobManager::edit_clips`].

use crate::i18n::{edit as m, ui_lang};
use serde::Serialize;
use tauri::State;

use super::CmdResult;
use crate::FontsDir;
use crate::clips::EditCache;
use crate::clips::bounds::{self, Handle, Snapped};
use crate::clips::editor::{self, ClipEditorData, LayoutDraft};
use crate::clips::layout::SubtitleLayout;
use crate::clips::normalize::{self, ClipPatch, effective_style, parse_style};
use crate::jobs::JobManager;
use crate::pipeline::highlights::select::{CLIPS_FILE, Clip, ClipsFile};
use crate::pipeline::transcribe::Transcript;

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

fn read_clips(dir: &std::path::Path) -> CmdResult<ClipsFile> {
    let text = std::fs::read_to_string(dir.join(CLIPS_FILE))
        .map_err(|_| crate::i18n::jobs::no_clips_list(ui_lang()))?;
    serde_json::from_str(&text).map_err(|_| crate::i18n::jobs::clips_list_corrupt(ui_lang()))
}

/// Правка не должна добавить нарушений инвариантов `clips.json` (старые задачи могут уже
/// содержать свои — их не считаем).
fn guard(before: &[String], clips: &ClipsFile) -> CmdResult<()> {
    let new: Vec<String> = normalize::check_invariants(&clips.clips)
        .into_iter()
        .filter(|e| !before.contains(e))
        .collect();
    if new.is_empty() {
        Ok(())
    } else {
        Err(m::edit_breaks_list(ui_lang(), &new.join("; ")))
    }
}

fn find<'a>(clips: &'a mut ClipsFile, clip_id: &str) -> CmdResult<&'a mut Clip> {
    clips
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| crate::i18n::common::clip_not_in_job(ui_lang(), clip_id))
}

/// Транскрипт задачи (панель «Добавить клип»; постоянная с этапа 9).
#[tauri::command]
pub async fn get_transcript(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    job_id: String,
) -> CmdResult<Transcript> {
    let dir = jobs.job_dir(&job_id)?;
    Ok(cache.job_data(&dir)?.transcript.clone())
}

/// Всё для редактора клипа одним вызовом.
#[tauri::command]
pub async fn get_clip_editor(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    fonts: State<'_, FontsDir>,
    job_id: String,
    clip_id: String,
) -> CmdResult<ClipEditorData> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    let data = cache.job_data(&dir)?;
    let set = cache.fonts(&fonts.0)?;
    let fonts_dir = fonts.0.clone();
    blocking(move || {
        let clips = read_clips(&dir)?;
        editor::build(&dir, &job, &clips, &clip_id, &data, &set, &fonts_dir)
    })
    .await
}

/// Ручки обрезки → границы по словам с отступами и пределами; пересечения с другими.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapResult {
    #[serde(flatten)]
    pub snapped: Snapped,
    pub overlaps: Vec<Overlap>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlap {
    pub clip_id: String,
    pub sec: f64,
}

#[tauri::command]
pub async fn snap_clip_bounds(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    job_id: String,
    clip_id: String,
    start: f64,
    end: f64,
    handle: Option<Handle>,
) -> CmdResult<SnapResult> {
    let dir = jobs.job_dir(&job_id)?;
    let data = cache.job_data(&dir)?;
    blocking(move || {
        let mut clips = read_clips(&dir)?;
        let clip = find(&mut clips, &clip_id)?.clone();
        let lim = normalize::limits_of(&clip, data.duration());
        let snapped = bounds::snap(
            &data.transcript.words,
            data.duration(),
            (clip.start_word, clip.end_word),
            (start, end),
            handle.unwrap_or_default(),
            &lim,
            &data.params,
        )
        .ok_or_else(|| m::transcript_empty(ui_lang()))?;
        let overlaps = bounds::overlaps(snapped.start, snapped.end, &clip.id, &clips.clips)
            .into_iter()
            .map(|(id, sec)| Overlap {
                clip_id: id.to_owned(),
                sec,
            })
            .collect();
        Ok(SnapResult { snapped, overlaps })
    })
    .await
}

/// Раскладка субтитров черновика (превью и правка строки).
#[tauri::command]
pub async fn subtitle_layout(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    fonts: State<'_, FontsDir>,
    job_id: String,
    draft: LayoutDraft,
) -> CmdResult<SubtitleLayout> {
    let job = jobs.get_job(&job_id)?;
    let dir = jobs.job_dir(&job_id)?;
    let data = cache.job_data(&dir)?;
    let set = cache.fonts(&fonts.0)?;
    let fonts_dir = fonts.0.clone();
    blocking(move || editor::draft_layout(&draft, &data.ctx(&job), &set, &fonts_dir)).await
}

/// Проверить, нормализовать и сохранить правку (без рендера).
#[tauri::command]
pub async fn update_clip(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    job_id: String,
    clip_id: String,
    patch: ClipPatch,
) -> CmdResult<Clip> {
    let dir = jobs.job_dir(&job_id)?;
    let data = cache.job_data(&dir)?;
    let manager = jobs.inner().clone();
    let (job, clip) = (job_id.clone(), clip_id.clone());
    let (prev, next) = blocking(move || {
        manager.edit_clips(&job, |_, job, clips| {
            let before = normalize::check_invariants(&clips.clips);
            let clip = find(clips, &clip)?;
            let prev = clip.clone();
            let next = normalize::apply(clip, &patch, &data.ctx(job))?;
            *clip = next.clone();
            guard(&before, clips)?;
            Ok((prev, next))
        })
    })
    .await?;
    // Только заголовок: ролик тот же — копия в папке переименовывается сразу.
    if next.title != prev.title && next.rev == prev.rev && !next.hidden {
        let _ = jobs.export_clips(&job_id, Some(vec![clip_id])).await;
    }
    Ok(next)
}

/// Свой клип по словам транскрипта (в конец списка).
#[tauri::command]
pub async fn add_clip(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    job_id: String,
    start_word: usize,
    end_word: usize,
    title: Option<String>,
) -> CmdResult<Clip> {
    let dir = jobs.job_dir(&job_id)?;
    let data = cache.job_data(&dir)?;
    let jobs = jobs.inner().clone();
    blocking(move || {
        jobs.edit_clips(&job_id, |_, job, clips| {
            let before = normalize::check_invariants(&clips.clips);
            let clip = normalize::new_user_clip(
                &clips.clips,
                start_word,
                end_word,
                title.as_deref(),
                &data.ctx(job),
            )?;
            clips.clips.push(clip.clone());
            guard(&before, clips)?;
            Ok(clip)
        })
    })
    .await
}

/// Скрыть клип или вернуть.
#[tauri::command]
pub async fn set_clip_hidden(
    jobs: State<'_, JobManager>,
    job_id: String,
    clip_id: String,
    hidden: bool,
) -> CmdResult<Clip> {
    let manager = jobs.inner().clone();
    let (job, id) = (job_id.clone(), clip_id.clone());
    let clip = blocking(move || {
        manager.edit_clips(&job, |_, _, clips| {
            let clip = find(clips, &id)?;
            clip.hidden = hidden;
            Ok(clip.clone())
        })
    })
    .await?;
    // Скрыт — копия удаляется (если её не меняли); вернули — копируется снова.
    let _ = jobs.export_clips(&job_id, Some(vec![clip_id])).await;
    Ok(clip)
}

/// «Вернуть как предложил AI».
#[tauri::command]
pub async fn reset_clip(
    jobs: State<'_, JobManager>,
    job_id: String,
    clip_id: String,
) -> CmdResult<Clip> {
    let jobs = jobs.inner().clone();
    blocking(move || {
        jobs.edit_clips(&job_id, |_, _, clips| {
            let clip = find(clips, &clip_id)?;
            *clip = normalize::reset(clip);
            Ok(clip.clone())
        })
    })
    .await
}

/// «Стиль для всех»: стиль задачи = `style`, переопределения у клипов снимаются. Возвращает
/// видимые клипы, у которых стиль изменился (их нужно перерендерить).
#[tauri::command]
pub async fn set_style_for_all(
    jobs: State<'_, JobManager>,
    job_id: String,
    style: String,
) -> CmdResult<Vec<String>> {
    parse_style(&style)?;
    let jobs = jobs.inner().clone();
    blocking(move || {
        jobs.edit_clips(&job_id, |_, job, clips| {
            let old_job_style = job.options.subtitle_style.clone();
            job.options.subtitle_style = style.clone();
            let mut changed = Vec::new();
            for c in &mut clips.clips {
                let before = effective_style(c, &old_job_style);
                c.subtitle_style = None;
                if effective_style(c, &style) != before {
                    c.rev += 1;
                    if !c.hidden {
                        changed.push(c.id.clone());
                    }
                }
            }
            Ok(changed)
        })
    })
    .await
}

/// Перерендерить клипы (после `update_clip` / `add_clip` / «Стиль для всех»). Идёт
/// обработка другой задачи — отказ с понятным текстом.
#[tauri::command]
pub fn rerender_clips(
    jobs: State<'_, JobManager>,
    updates: State<'_, std::sync::Arc<crate::update::UpdateService>>,
    job_id: String,
    clip_ids: Vec<String>,
) -> CmdResult<()> {
    updates.guard(crate::i18n::ui_lang())?;
    jobs.rerender_clips(&job_id, clip_ids)
}

/// Отменить перерендер клипа (`clipId: null` — всей очереди задачи).
#[tauri::command]
pub fn cancel_rerender(jobs: State<'_, JobManager>, job_id: String, clip_id: Option<String>) {
    jobs.cancel_rerender(&job_id, clip_id.as_deref());
}

/// Что сейчас обрабатывается (обработка задачи или обновление роликов); `null` — ничего.
#[tauri::command]
pub fn get_busy(jobs: State<'_, JobManager>) -> Option<crate::jobs::Busy> {
    jobs.busy()
}

/// Превью куска для «Добавить клип»: прокси окна выбора (`proxy/_add.mp4`) и геометрия кадра.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RangePreview {
    pub proxy: crate::clips::proxy::ProxyInfo,
    pub source: crate::clips::editor::SourceGeom,
}

#[tauri::command]
pub async fn ensure_proxy_range(
    jobs: State<'_, JobManager>,
    cache: State<'_, EditCache>,
    sidecars: State<'_, crate::sidecar::Sidecars>,
    locks: State<'_, crate::clips::proxy::ProxyLocks>,
    job_id: String,
    start: f64,
    end: f64,
) -> CmdResult<RangePreview> {
    use crate::clips::proxy::{ProxyJob, ProxyParams, ensure};
    if !(start.is_finite() && end.is_finite() && end > start) {
        return Err(m::bad_range(ui_lang()));
    }
    let job = jobs.get_job(&job_id)?;
    crate::jobs::store::check_source(&job, crate::i18n::ui_lang())?;
    let dir = jobs.job_dir(&job_id)?;
    let data = cache.job_data(&dir)?;
    let log = crate::jobs::log::JobLog::open(&dir);
    let params = ProxyParams {
        margin_sec: 2.0,
        ..ProxyParams::default()
    };
    let source_path = std::path::PathBuf::from(&job.source_path);
    let pj = ProxyJob {
        sidecars: &sidecars,
        log: &log,
        job_dir: &dir,
        source_path: &source_path,
        source: &data.source,
        fingerprint: job.source,
        clip_id: "_add",
        base: (start, end),
        params: &params,
        cancel: crate::sidecar::CancellationToken::new(),
        low_priority: false,
    };
    let proxy = ensure(&locks, &job_id, &pj)
        .await
        .map_err(|e| e.to_string())?;
    let f = &data.frame;
    Ok(RangePreview {
        proxy,
        source: crate::clips::editor::SourceGeom {
            duration_sec: data.duration(),
            src_w: f.src_w,
            src_h: f.src_h,
            crop_w: f.crop_w,
            crop_h: f.crop_h,
            center_x: f64::from(f.crop_x),
            max_x: data.max_x(),
        },
    })
}
