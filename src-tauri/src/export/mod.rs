//! Экспорт: копирование готовых роликов в папку пользователя.
//!
//! Не этап конвейера: его запускает `JobManager` сразу после успешного `render` (под тем
//! же токеном отмены) и команда `export_clips`. Ошибка экспорта не делает задачу `error`:
//! она записывается в `export.json`, ролики остаются в `out/`.
//!
//! - [`names`] — имена файлов и папок (чистые функции);
//! - [`plan`] — повторный экспорт: что удалить, какие имена занять (чистые функции);
//! - [`folders`] — «Видео» → «Документы» → нет (ролики остаются в `out/`);
//! - [`copy`] — копирование через `.part` + rename с отменой;
//! - [`manifest`] — `export.json`.

pub mod copy;
pub mod folders;
pub mod manifest;
pub mod names;
pub mod plan;

use std::path::{Path, PathBuf};

use crate::jobs::clock::now_ms;
use crate::jobs::log::JobLog;
use crate::pipeline::highlights::select::{CLIPS_FILE, ClipsFile};
use crate::pipeline::render::report::{ClipStatus, OUT_DIR, RenderReport};
use crate::sidecar::CancellationToken;
use manifest::{ExportError, ExportErrorCode, ExportFile, ExportInfo, SCHEMA_VERSION};
use plan::{Existing, Want};

/// Запас свободного места сверх размера роликов.
const SPACE_MARGIN: u64 = 16 * 1024 * 1024;
const LOG_TAG: &str = "export";

pub const NOTHING_TO_COPY: &str = "Нет готовых роликов для копирования";
pub const CANCELLED: &str = "Копирование отменено — ролики остались в папке программы";
pub const NO_FOLDERS: &str =
    "Папки «Видео» и «Документы» недоступны — ролики остались в папке программы";

/// Настройки экспорта. В приложении читаются заново при каждом экспорте
/// ([`ExportConfig::from_env`]), тесты задают напрямую.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportConfig {
    /// Корни по порядку (уже с `\Reels Maker`).
    pub roots: Vec<PathBuf>,
    /// Только debug: экспорт падает (`REELS_EXPORT_FAIL=1`).
    pub fail: bool,
}

impl ExportConfig {
    /// Корни экспорта: debug `REELS_EXPORT_DIR` → папка из настроек (`output_dir`, подпапка
    /// исходника — прямо в ней) → `<Видео>\Reels Maker`; запасной — `<Документы>\Reels Maker`
    /// (ролики остаются в `out/`, если недоступны все). Читается при каждом экспорте.
    pub fn resolve(output_dir: Option<&str>) -> Self {
        let fail = cfg!(debug_assertions)
            && std::env::var("REELS_EXPORT_FAIL").is_ok_and(|v| v.trim() == "1");
        if let Some(dir) = debug_export_dir() {
            return Self {
                roots: vec![dir],
                fail,
            };
        }
        let roots = match output_dir.map(str::trim).filter(|d| !d.is_empty()) {
            Some(dir) => {
                let mut r = vec![PathBuf::from(dir)];
                r.extend(folders::documents_root());
                r
            }
            None => folders::known_roots(),
        };
        Self { roots, fail }
    }
}

/// Только debug: `REELS_EXPORT_DIR` — корень экспорта вместо всего остального.
pub fn debug_export_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("REELS_EXPORT_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Что экспортировать.
#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub job_dir: PathBuf,
    /// Папка всех задач: папка экспорта внутри неё — это откат в `out/`, а не своя папка.
    pub jobs_root: PathBuf,
    pub source_path: String,
    /// `None` — все готовые ролики; иначе только эти клипы (этап 9).
    pub selection: Option<Vec<String>>,
}

/// Готовый ролик для копирования.
struct Ready {
    want: Want,
    src: PathBuf,
    size: u64,
    rev: u32,
}

fn ready_clips(job_dir: &Path, selection: Option<&[String]>) -> Result<Vec<Ready>, String> {
    let clips: ClipsFile = std::fs::read_to_string(job_dir.join(CLIPS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| format!("нет или повреждён {CLIPS_FILE}"))?;
    let report: RenderReport = crate::pipeline::render::read_report(job_dir)?;
    let mut out = Vec::new();
    for (i, clip) in clips.clips.iter().enumerate() {
        // Скрытые не копируются (их прошлая копия удаляется как заменяемая).
        if clip.hidden || selection.is_some_and(|s| !s.iter().any(|id| id == &clip.id)) {
            continue;
        }
        let Some(r) = report
            .clips
            .iter()
            .find(|r| r.id == clip.id && r.status == ClipStatus::Done)
        else {
            continue;
        };
        let Some(file) = r.file.as_deref() else {
            continue;
        };
        let src = job_dir.join(file);
        let Ok(meta) = std::fs::metadata(&src) else {
            continue;
        };
        out.push(Ready {
            want: Want {
                clip_id: clip.id.clone(),
                index: i + 1,
                title: clip.title.clone(),
            },
            src,
            size: meta.len(),
            rev: r.rev,
        });
    }
    Ok(out)
}

fn list_dir(dir: &Path) -> Vec<Existing> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            Some(Existing {
                name: e.file_name().to_string_lossy().into_owned(),
                size: meta.len(),
                mtime_ms: meta.modified().map(crate::jobs::clock::to_ms).unwrap_or(0),
            })
        })
        .collect()
}

fn drive_label(dir: &Path) -> String {
    dir.components()
        .next()
        .map(|c| {
            c.as_os_str()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_owned()
        })
        .unwrap_or_default()
}

/// Скопировать ролики задачи. Всегда возвращает итог (ошибка — внутри) и пишет его в
/// `export.json`. Блокирующая — вызывать из `spawn_blocking`. `progress(pct, текст)`.
pub fn export(
    cfg: &ExportConfig,
    req: &ExportRequest,
    cancel: &CancellationToken,
    log: &JobLog,
    progress: &(dyn Fn(f64, Option<&str>) + Sync),
) -> ExportInfo {
    let prev = manifest::read(&req.job_dir);
    let mut info = run(cfg, req, prev.as_ref(), cancel, log, progress);
    info.at = now_ms();
    match &info.error {
        None => log.write_tag(
            LOG_TAG,
            &format!("скопировано {} в {}", info.files.len(), info.dir),
        ),
        Some(e) => log.write_tag(LOG_TAG, &format!("ошибка: {}", e.message)),
    }
    if let Err(e) = manifest::write(&req.job_dir, &info) {
        log.write_tag(LOG_TAG, &format!("не записан export.json: {e}"));
    }
    info
}

/// Итог с ошибкой, без скопированных файлов.
pub fn failure(dir: String, message: impl Into<String>) -> ExportInfo {
    failed(dir, Vec::new(), message)
}

fn failed(dir: String, files: Vec<ExportFile>, message: impl Into<String>) -> ExportInfo {
    ExportInfo {
        schema_version: SCHEMA_VERSION,
        dir,
        at: 0,
        files,
        error: Some(ExportError {
            message: message.into(),
            code: None,
        }),
    }
}

fn run(
    cfg: &ExportConfig,
    req: &ExportRequest,
    prev: Option<&ExportInfo>,
    cancel: &CancellationToken,
    log: &JobLog,
    progress: &(dyn Fn(f64, Option<&str>) + Sync),
) -> ExportInfo {
    let out_dir = req.job_dir.join(OUT_DIR).display().to_string();
    let prev_files = prev.map(|p| p.files.clone()).unwrap_or_default();
    let ready = match ready_clips(&req.job_dir, req.selection.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            log.write_tag(LOG_TAG, &e);
            return failed(out_dir, prev_files, NOTHING_TO_COPY);
        }
    };
    // Выбранные клипы скрыты (или без ролика): копировать нечего, но их прошлые копии
    // удаляются — в папке экспорта, где они лежат.
    let only_remove = ready.is_empty() && req.selection.is_some();
    if ready.is_empty() && !only_remove {
        return failed(out_dir, prev_files, NOTHING_TO_COPY);
    }
    if only_remove && prev.is_none() {
        return ExportInfo {
            schema_version: SCHEMA_VERSION,
            dir: out_dir,
            at: 0,
            files: Vec::new(),
            error: None,
        };
    }
    if cfg.fail {
        let dir = prev.map_or(out_dir, |p| p.dir.clone());
        return failed(
            dir,
            prev_files,
            "Тестовый сбой копирования (REELS_EXPORT_FAIL)",
        );
    }

    let stem = Path::new(&req.source_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prev_dir = prev.map(|p| PathBuf::from(&p.dir));
    let Some(dir) = folders::choose_dir(&cfg.roots, prev_dir.as_deref(), &req.jobs_root, &stem)
    else {
        log.write_tag(
            LOG_TAG,
            &format!("недоступны корни экспорта: {:?}", cfg.roots),
        );
        return failed(out_dir, Vec::new(), NO_FOLDERS);
    };
    let dir_text = dir.display().to_string();

    // Повторный экспорт: наши неизменённые файлы заменяемых клипов удаляются.
    let selection = req.selection.as_deref();
    let replaced = |id: &str| selection.is_none_or(|s| s.iter().any(|x| x == id));
    let existing = list_dir(&dir);
    let del = plan::deletions(&dir, &prev_files, &existing, replaced);
    let freed: u64 = existing
        .iter()
        .filter(|e| {
            del.delete
                .iter()
                .any(|d| names::name_key(d) == names::name_key(&e.name))
        })
        .map(|e| e.size)
        .sum();

    let total: u64 = ready.iter().map(|r| r.size).sum();
    let need = total + SPACE_MARGIN;
    if let Some(free) = crate::models::disk::free_bytes(&dir)
        && free + freed < need
    {
        let mut info = failed(
            dir_text,
            del.keep,
            format!(
                "Не хватает места на диске {} — нужно {}, свободно {}. Ролики остались в папке программы",
                drive_label(&dir),
                crate::models::human_mb(need),
                crate::models::human_mb(free + freed)
            ),
        );
        if let Some(e) = info.error.as_mut() {
            e.code = Some(ExportErrorCode::DiskFull);
        }
        return info;
    }

    for name in &del.delete {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => log.write_tag(LOG_TAG, &format!("удалён прошлый экспорт: {name}")),
            Err(e) => log.write_tag(
                LOG_TAG,
                &format!("не удалён прошлый экспорт {name} (оставлен): {e}"),
            ),
        }
    }
    let existing = list_dir(&dir);
    let wants: Vec<Want> = ready.iter().map(|r| r.want.clone()).collect();
    let targets = match plan::assign_names(&dir, &existing, &wants) {
        Ok(t) => t,
        Err(e) => {
            log.write_tag(LOG_TAG, &e);
            return failed(
                dir_text,
                del.keep,
                "Слишком длинный путь к папке роликов — ролики остались в папке программы",
            );
        }
    };

    let mut files = del.keep;
    let mut done_bytes = 0u64;
    let n = ready.len();
    for (k, (r, (_, name))) in ready.iter().zip(&targets).enumerate() {
        let text = format!("Копирование в папку — {} из {n}", k + 1);
        progress(pct(done_bytes, total), Some(&text));
        let dst = dir.join(name);
        let res = copy::copy_file(&r.src, &dst, cancel, &mut |b| {
            done_bytes += b;
            progress(pct(done_bytes, total), Some(&text));
        });
        match res {
            Ok(()) => {
                let meta = std::fs::metadata(&dst).ok();
                files.push(ExportFile {
                    clip_id: r.want.clip_id.clone(),
                    path: dst.display().to_string(),
                    size_bytes: meta.as_ref().map_or(r.size, |m| m.len()),
                    mtime_ms: meta
                        .and_then(|m| m.modified().ok())
                        .map(crate::jobs::clock::to_ms)
                        .unwrap_or(0),
                    rev: r.rev,
                });
            }
            Err(copy::CopyError::Cancelled) => return failed(dir_text, files, CANCELLED),
            Err(copy::CopyError::Io(e)) => {
                log.write_tag(
                    LOG_TAG,
                    &format!("{} → {}: {e}", r.src.display(), dst.display()),
                );
                return failed(
                    dir_text,
                    files,
                    format!("Не удалось скопировать ролики в папку: {e}"),
                );
            }
        }
    }
    if n > 0 {
        progress(100.0, Some(&format!("Скопировано {n} из {n}")));
    }
    ExportInfo {
        schema_version: SCHEMA_VERSION,
        dir: dir_text,
        at: 0,
        files,
        error: None,
    }
}

fn pct(done: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (done as f64 / total as f64 * 100.0).min(99.9)
    }
}

#[cfg(test)]
mod tests;
