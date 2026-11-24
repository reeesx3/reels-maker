//! `get_job_result`: всё для экрана результатов одним вызовом — состояние задачи,
//! `clips.json`, `out/render.json`, `export.json` и сведённый список роликов.
//!
//! Чтение без побочных эффектов; отсутствующие или повреждённые файлы → `null`
//! (старая задача без `render.json` открывается, а не падает).

use std::path::Path;

use serde::Serialize;

use super::model::JobState;
use crate::export::manifest::{self, ExportInfo};
use crate::pipeline::highlights::select::{CLIPS_FILE, ClipProvider, ClipsFile};
use crate::pipeline::render::report::{ClipStatus, RenderReport};

pub const FILE_MISSING: &str = "Файл ролика не найден — повторите создание роликов";
pub const NOT_RENDERED: &str = "Ролик не создан";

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
    pub score: u32,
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
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
    pub job: JobState,
    pub clips: Option<ClipsFile>,
    pub render: Option<RenderReport>,
    pub export: Option<ExportInfo>,
    /// Пусто, если нет `clips.json` или `render.json`.
    pub items: Vec<ResultItem>,
}

/// Собрать результат задачи из файлов её папки.
pub fn build(job: JobState, dir: &Path) -> JobResult {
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
                    (ItemStatus::Error, Some(FILE_MISSING.to_owned()))
                }
                Some(r) => (
                    ItemStatus::Error,
                    Some(r.error.clone().unwrap_or_else(|| NOT_RENDERED.into())),
                ),
                None => (ItemStatus::Error, Some(NOT_RENDERED.to_owned())),
            };
            let done = status == ItemStatus::Done;
            let exported = export
                .as_ref()
                .and_then(|e| e.files.iter().find(|f| f.clip_id == clip.id))
                .map(|f| f.path.clone())
                .filter(|p| done && Path::new(p).is_file());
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
            });
        }
    }
    JobResult {
        job,
        clips,
        render,
        export,
        items,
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
        assert_eq!(c.error.as_deref(), Some(FILE_MISSING));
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
                },
                manifest::ExportFile {
                    clip_id: "c03".into(),
                    path: tmp.path().join("удалён.mp4").display().to_string(),
                    size_bytes: 1,
                    mtime_ms: 1,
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
