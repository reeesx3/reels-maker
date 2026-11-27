//! `get_job_result`: всё для экрана результатов одним вызовом — состояние задачи,
//! `clips.json`, `out/render.json`, `export.json` и сведённый список роликов.
//!
//! Чтение без побочных эффектов; отсутствующие или повреждённые файлы → `null`
//! (старая задача без `render.json` открывается, а не падает).

use std::path::Path;

use serde::Serialize;

use super::model::CropMode;
use super::model::JobState;
use crate::export::manifest::{self, ExportInfo};
use crate::pipeline::highlights::select::{CLIPS_FILE, ClipOrigin, ClipProvider, ClipsFile};
use crate::pipeline::render::report::{ClipStatus, RenderReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    Done,
    Error,
}

/// Ролик на экране результатов.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultItem {
    pub id: String,
    /// Номер в `clips.json`: 1, 2, …
    pub index: usize,
    pub title: String,
    pub hook: String,
    pub start: f64,
    pub end: f64,
    /// У своих клипов нет.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u32>,
    pub provider: ClipProvider,
    pub status: ItemStatus,
    /// Абсолютный путь `out/<id>.mp4` (превью, «Открыть»).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Абсолютный путь копии в папке пользователя.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exported: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_sec: Option<f64>,
    /// Кадрирование ролика (этап 8): центр, трек лица, размытый фон.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<crate::pipeline::facetrack::model::ClipCrop>,
    /// По-русски.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    // --- Правка (этап 9) ---
    pub origin: ClipOrigin,
    pub hidden: bool,
    /// Клип отличается от предложенного.
    pub edited: bool,
    /// Номер правки клипа, ролика и скопированного ролика.
    pub rev: u32,
    pub rendered_rev: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exported_rev: Option<u32>,
    /// Копии нет, она старее ролика или названа по старому заголовку.
    pub copy_stale: bool,
    /// Выбранный режим кадра (клипа или задачи).
    pub crop_mode: CropMode,
    /// Стиль субтитров клипа (`"none"` — без субтитров).
    pub style: String,
    /// Последнее состояние перерендера (очередь, идёт, ошибка) — заполняет команда.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rerender: Option<super::rerender::ClipEvent>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
    pub job: JobState,
    pub clips: Option<ClipsFile>,
    pub render: Option<RenderReport>,
    pub export: Option<ExportInfo>,
    /// Пусто, если нет `clips.json` или `render.json`. Все клипы, включая скрытые.
    pub items: Vec<ResultItem>,
    /// Исходник пропал или изменился (язык интерфейса): править ролики нельзя.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_problem: Option<String>,
    /// Этап 10: «Турбо» не сработал — речь распознана на компьютере
    /// (`transcript.json.fallbackReason`, язык задачи).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_fallback: Option<String>,
}

/// Копия названа по текущему заголовку (без учёта « (2)» при совпадении имён).
fn copy_name_matches(path: &str, index: usize, title: &str) -> bool {
    let Some(want) = crate::export::names::clip_file_name(index, title, 400) else {
        return true;
    };
    let want = want.trim_end_matches(".mp4").to_lowercase();
    let name = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name == want || name.starts_with(&format!("{want} ("))
}

/// Собрать результат задачи из файлов её папки.
pub fn build(job: JobState, dir: &Path) -> JobResult {
    // Тексты строятся сейчас, для экрана — на языке интерфейса.
    let l = crate::i18n::ui_lang();
    use crate::i18n::jobs as m;
    let clips: Option<ClipsFile> = std::fs::read_to_string(dir.join(CLIPS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let render = crate::pipeline::render::read_report(dir).ok();
    let export = manifest::read(dir);

    let mut items = Vec::new();
    if let (Some(clips), Some(render)) = (&clips, &render) {
        for (i, clip) in clips.clips.iter().enumerate() {
            let report = render.clips.iter().find(|r| r.id == clip.id);
            let file = report
                .and_then(|r| r.file.as_deref())
                .map(|f| dir.join(f))
                .filter(|p| p.is_file());
            let (status, error) = match report {
                Some(r) if r.status == ClipStatus::Done && file.is_some() => {
                    (ItemStatus::Done, None)
                }
                Some(r) if r.status == ClipStatus::Done => {
                    (ItemStatus::Error, Some(m::clip_file_missing(l)))
                }
                Some(r) => (
                    ItemStatus::Error,
                    Some(r.error.clone().unwrap_or_else(|| m::clip_not_rendered(l))),
                ),
                None => (ItemStatus::Error, Some(m::clip_not_rendered(l))),
            };
            let done = status == ItemStatus::Done;
            let copy = export
                .as_ref()
                .and_then(|e| e.files.iter().find(|f| f.clip_id == clip.id))
                .filter(|f| done && Path::new(&f.path).is_file());
            let exported = copy.map(|f| f.path.clone());
            let rendered_rev = report.map_or(0, |r| r.rev);
            let copy_stale = done
                && !clip.hidden
                && copy.is_none_or(|f| {
                    f.rev < rendered_rev || !copy_name_matches(&f.path, i + 1, &clip.title)
                });
            items.push(ResultItem {
                id: clip.id.clone(),
                index: i + 1,
                title: clip.title.clone(),
                hook: clip.hook.clone(),
                start: clip.start,
                end: clip.end,
                score: clip.score,
                provider: clip.provider,
                status,
                file: file.filter(|_| done).map(|p| p.display().to_string()),
                exported,
                size_bytes: report.and_then(|r| r.size_bytes).filter(|_| done),
                duration_sec: report.and_then(|r| r.duration_sec).filter(|_| done),
                crop: report.and_then(|r| r.crop).filter(|_| done),
                error,
                origin: clip.origin,
                hidden: clip.hidden,
                edited: clip.edited(),
                rev: clip.rev,
                rendered_rev,
                exported_rev: copy.map(|f| f.rev),
                copy_stale,
                crop_mode: clip.crop.unwrap_or(job.options.crop),
                style: clip
                    .subtitle_style
                    .clone()
                    .unwrap_or_else(|| job.options.subtitle_style.clone()),
                rerender: None,
            });
        }
    }
    let source_problem = super::store::edit_source_problem(&job, crate::i18n::ui_lang());
    let transcript_fallback =
        std::fs::read_to_string(dir.join(crate::pipeline::transcribe::TRANSCRIPT_FILE))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("fallbackReason")?.as_str().map(str::to_owned));
    JobResult {
        job,
        clips,
        render,
        export,
        items,
        source_problem,
        transcript_fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::model::{JobOptions, SourceFingerprint};
    use crate::test_util::TempDir;

    fn job() -> JobState {
        JobState::new(
            "20261123-000000-abcd".into(),
            "C:\\v.mp4".into(),
            SourceFingerprint {
                size_bytes: 1,
                mtime_ms: 1,
            },
            JobOptions::default(),
            1,
        )
    }

    fn write_job(dir: &Path, render: bool) {
        std::fs::create_dir_all(dir.join("out")).unwrap();
        std::fs::write(
            dir.join("clips.json"),
            r#"{"schemaVersion":1,"meta":{"providers":["gemini","heuristic"],"models":["m"],"promptVersion":"4.2","chunks":2,"fallbackReason":"почему","createdAt":1},"clips":[
{"id":"c01","startWord":0,"endWord":1,"start":1.0,"end":21.0,"title":"Первый","hook":"хук","score":90,"reason":"r","provider":"gemini","status":"candidate"},
{"id":"c02","startWord":2,"endWord":3,"start":30.0,"end":50.0,"title":"Второй","hook":"h","score":50,"reason":"r","provider":"heuristic","status":"candidate"},
{"id":"c03","startWord":4,"endWord":5,"start":60.0,"end":80.0,"title":"Третий","hook":"h","score":45,"reason":"r","provider":"heuristic","status":"candidate"}]}"#,
        )
        .unwrap();
        if render {
            std::fs::write(dir.join("out/c01.mp4"), b"x").unwrap();
            std::fs::write(
                dir.join("out/render.json"),
                r#"{"schemaVersion":1,"createdAt":1,"encoder":"h264_amf","parallel":3,"warnings":["Готово 1 из 3 — 2 не удалось"],"clips":[
{"id":"c01","status":"done","file":"out/c01.mp4","durationSec":20.0,"sizeBytes":1,"hdr":null,"ms":5},
{"id":"c02","status":"error","hdr":null,"ms":5,"error":"Не удалось закодировать ролик"},
{"id":"c03","status":"done","file":"out/c03.mp4","durationSec":20.0,"sizeBytes":1,"hdr":null,"ms":5}]}"#,
            )
            .unwrap();
        }
    }

    #[test]
    fn partial_success_without_export() {
        let tmp = TempDir::new("result-partial");
        write_job(tmp.path(), true);
        let r = build(job(), tmp.path());
        assert!(r.clips.is_some() && r.render.is_some() && r.export.is_none());
        assert_eq!(r.items.len(), 3);
        let [a, b, c] = &r.items[..] else { panic!() };
        assert_eq!((a.index, a.status), (1, ItemStatus::Done));
        assert_eq!(
            a.file.as_deref(),
            Some(
                tmp.path()
                    .join("out/c01.mp4")
                    .display()
                    .to_string()
                    .as_str()
            )
        );
        assert_eq!(a.exported, None);
        assert_eq!(a.provider, ClipProvider::Gemini);
        assert_eq!(b.status, ItemStatus::Error);
        assert_eq!(b.error.as_deref(), Some("Не удалось закодировать ролик"));
        assert_eq!(b.file, None);
        // render.json говорит done, а файла нет.
        assert_eq!(c.status, ItemStatus::Error);
        assert_eq!(
            c.error.as_deref(),
            Some(crate::i18n::jobs::clip_file_missing(crate::i18n::Lang::Ru).as_str())
        );
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["items"][0]["durationSec"], 20.0);
        assert_eq!(v["clips"]["meta"]["fallbackReason"], "почему");
        assert_eq!(v["job"]["jobId"], "20261123-000000-abcd");
        assert!(v["export"].is_null());
    }

    #[test]
    fn no_render_report() {
        let tmp = TempDir::new("result-norender");
        write_job(tmp.path(), false);
        let r = build(job(), tmp.path());
        assert!(r.clips.is_some());
        assert!(r.render.is_none());
        assert!(r.items.is_empty());
        let r = build(job(), &tmp.path().join("нет"));
        assert!(r.clips.is_none() && r.items.is_empty());
    }

    #[test]
    fn exported_only_if_copy_exists() {
        let tmp = TempDir::new("result-export");
        write_job(tmp.path(), true);
        let copy = tmp.path().join("01 — Первый.mp4");
        std::fs::write(&copy, b"x").unwrap();
        let info = ExportInfo {
            schema_version: 1,
            dir: tmp.path().display().to_string(),
            at: 1,
            files: vec![
                manifest::ExportFile {
                    clip_id: "c01".into(),
                    path: copy.display().to_string(),
                    size_bytes: 1,
                    mtime_ms: 1,
                    rev: 0,
                },
                manifest::ExportFile {
                    clip_id: "c03".into(),
                    path: tmp.path().join("удалён.mp4").display().to_string(),
                    size_bytes: 1,
                    mtime_ms: 1,
                    rev: 0,
                },
            ],
            error: None,
        };
        manifest::write(tmp.path(), &info).unwrap();
        let r = build(job(), tmp.path());
        assert_eq!(r.export, Some(info));
        assert_eq!(r.items[0].exported, Some(copy.display().to_string()));
        assert_eq!(r.items[2].exported, None);
    }
}
