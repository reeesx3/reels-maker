//! Экспорт на настоящей файловой системе (без ffmpeg): задача с `clips.json`,
//! `out/render.json` и «роликами» — просто байтами.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;
use crate::test_util::TempDir;

struct Env {
    tmp: TempDir,
    job_dir: PathBuf,
    jobs_root: PathBuf,
    root: PathBuf,
    log: JobLog,
}

const TITLES: [&str; 3] = ["Как говорить: громко?", "Second", ""];

impl Env {
    /// Задача с тремя клипами; `errors` — клипы с ошибкой рендера.
    fn new(tag: &str, errors: &[&str]) -> Self {
        let tmp = TempDir::new(tag);
        let jobs_root = tmp.path().join("jobs");
        let job_dir = jobs_root.join("20261123-000000-abcd");
        std::fs::create_dir_all(job_dir.join("out")).unwrap();
        // Путь с кириллицей, пробелами и апострофом.
        let root = tmp.path().join("Тест экспорт 'папка'").join("Reels Maker");

        let clips: Vec<String> = TITLES
            .iter()
            .enumerate()
            .map(|(i, t)| {
                format!(
                    r#"{{"id":"c0{n}","startWord":0,"endWord":1,"start":{s},"end":{e},"title":"{t}","hook":"h","score":{sc},"reason":"r","provider":"heuristic","status":"candidate"}}"#,
                    n = i + 1,
                    s = i * 30,
                    e = i * 30 + 20,
                    sc = 60 - i
                )
            })
            .collect();
        std::fs::write(
            job_dir.join("clips.json"),
            format!(
                r#"{{"schemaVersion":1,"meta":{{"providers":["heuristic"],"models":[],"promptVersion":"4.2","chunks":1,"createdAt":1}},"clips":[{}]}}"#,
                clips.join(",")
            ),
        )
        .unwrap();
        let reports: Vec<String> = (1..=3)
            .map(|n| {
                let id = format!("c0{n}");
                if errors.contains(&id.as_str()) {
                    format!(r#"{{"id":"{id}","status":"error","hdr":null,"ms":5,"error":"Не удалось закодировать ролик"}}"#)
                } else {
                    std::fs::write(job_dir.join(format!("out/{id}.mp4")), vec![n as u8; 1000 * n]).unwrap();
                    format!(r#"{{"id":"{id}","status":"done","file":"out/{id}.mp4","durationSec":20.0,"sizeBytes":{},"hdr":null,"ms":5}}"#, 1000 * n)
                }
            })
            .collect();
        std::fs::write(
            job_dir.join("out/render.json"),
            format!(
                r#"{{"schemaVersion":1,"createdAt":1,"encoder":"libx264","parallel":2,"warnings":[],"clips":[{}]}}"#,
                reports.join(",")
            ),
        )
        .unwrap();
        let log = JobLog::open(&job_dir);
        Self {
            tmp,
            job_dir,
            jobs_root,
            root,
            log,
        }
    }

    fn cfg(&self) -> ExportConfig {
        ExportConfig {
            roots: vec![self.root.clone()],
            fail: false,
        }
    }

    fn req(&self, selection: Option<Vec<String>>) -> ExportRequest {
        ExportRequest {
            lang: crate::i18n::Lang::Ru,
            job_dir: self.job_dir.clone(),
            jobs_root: self.jobs_root.clone(),
            source_path: self.tmp.path().join("Мой ролик.mp4").display().to_string(),
            selection,
        }
    }

    fn export(&self, cfg: &ExportConfig, selection: Option<Vec<String>>) -> ExportInfo {
        let pcts = Mutex::new(Vec::new());
        let info = export(
            cfg,
            &self.req(selection),
            &CancellationToken::new(),
            &self.log,
            &|p, _| pcts.lock().unwrap().push(p),
        );
        let pcts = pcts.into_inner().unwrap();
        assert!(pcts.windows(2).all(|w| w[0] <= w[1]), "{pcts:?}");
        info
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn first_export_names_and_manifest() {
    let env = Env::new("export-first", &[]);
    let info = env.export(&env.cfg(), None);
    assert_eq!(info.error, None);
    let dir = env.root.join("Мой ролик");
    assert_eq!(info.dir, dir.display().to_string());
    assert_eq!(
        names_in(&dir),
        ["01 — Как говорить громко.mp4", "02 — Second.mp4", "03.mp4"]
    );
    assert_eq!(info.files.len(), 3);
    assert_eq!(std::fs::read(&info.files[1].path).unwrap(), vec![2u8; 2000]);
    assert_eq!(info.files[1].size_bytes, 2000);
    assert!(info.at > 0);
    assert_eq!(manifest::read(&env.job_dir), Some(info));
}

#[test]
fn partial_render_skips_error_clips_but_keeps_numbers() {
    let env = Env::new("export-partial", &["c02"]);
    let info = env.export(&env.cfg(), None);
    assert_eq!(info.error, None);
    assert_eq!(
        names_in(Path::new(&info.dir)),
        ["01 — Как говорить громко.mp4", "03.mp4"]
    );
    assert!(info.files.iter().all(|f| f.clip_id != "c02"));
}

#[test]
fn reexport_replaces_ours_and_keeps_changed_and_foreign() {
    let env = Env::new("export-again", &[]);
    let first = env.export(&env.cfg(), None);
    let dir = PathBuf::from(&first.dir);
    // Пользователь поправил второй ролик и положил свой файл.
    std::fs::write(&first.files[1].path, b"edited by user").unwrap();
    std::fs::write(dir.join("мой монтаж.mp4"), b"mine").unwrap();
    // Новый рендер: другие байты первого клипа.
    std::fs::write(env.job_dir.join("out/c01.mp4"), vec![9u8; 1500]).unwrap();

    let second = env.export(&env.cfg(), None);
    assert_eq!(second.error, None);
    assert_eq!(second.dir, first.dir, "та же папка");
    assert_eq!(
        names_in(&dir),
        [
            "01 — Как говорить громко.mp4",
            "02 — Second (2).mp4",
            "02 — Second.mp4",
            "03.mp4",
            "мой монтаж.mp4"
        ]
    );
    assert_eq!(
        std::fs::read(dir.join("02 — Second.mp4")).unwrap(),
        b"edited by user"
    );
    assert_eq!(std::fs::read(dir.join("мой монтаж.mp4")).unwrap(), b"mine");
    assert_eq!(
        std::fs::read(&second.files[0].path).unwrap(),
        vec![9u8; 1500]
    );
    assert_eq!(second.files.len(), 3);
    assert!(
        second
            .files
            .iter()
            .all(|f| !f.path.ends_with("02 — Second.mp4"))
    );
}

#[test]
fn selection_touches_only_selected_clips() {
    let env = Env::new("export-selection", &[]);
    let first = env.export(&env.cfg(), None);
    let info = env.export(&env.cfg(), Some(vec!["c02".into()]));
    assert_eq!(info.error, None);
    assert_eq!(info.files.len(), 3, "записи c01 и c03 остались");
    let kept: Vec<&str> = info.files.iter().map(|f| f.path.as_str()).collect();
    assert!(kept.contains(&first.files[0].path.as_str()));
    assert!(kept.contains(&first.files[2].path.as_str()));
    assert_eq!(names_in(Path::new(&info.dir)).len(), 3);
}

#[test]
fn fail_flag_then_success() {
    let env = Env::new("export-fail", &[]);
    let mut cfg = env.cfg();
    cfg.fail = true;
    let info = env.export(&cfg, None);
    assert!(
        info.error
            .as_ref()
            .unwrap()
            .message
            .contains("REELS_EXPORT_FAIL")
    );
    assert!(info.files.is_empty());
    assert!(!env.root.exists());
    let info = env.export(&env.cfg(), None);
    assert_eq!(info.error, None);
    assert_eq!(info.files.len(), 3);
}

#[test]
fn cancelled_leaves_no_parts() {
    let env = Env::new("export-cancel", &[]);
    let token = CancellationToken::new();
    token.cancel();
    let info = export(&env.cfg(), &env.req(None), &token, &env.log, &|_, _| {});
    assert_eq!(
        info.error.unwrap().message,
        crate::i18n::export::cancelled(crate::i18n::Lang::Ru)
    );
    let dir = env.root.join("Мой ролик");
    assert!(names_in(&dir).is_empty(), "{:?}", names_in(&dir));
}

#[test]
fn no_folders_falls_back_to_out() {
    let env = Env::new("export-nofolders", &[]);
    let blocked = env.tmp.path().join("файл");
    std::fs::write(&blocked, b"x").unwrap();
    let cfg = ExportConfig {
        roots: vec![blocked.join("Reels Maker")],
        fail: false,
    };
    let info = env.export(&cfg, None);
    assert_eq!(
        info.error.unwrap().message,
        crate::i18n::export::no_folders(crate::i18n::Lang::Ru)
    );
    assert_eq!(info.dir, env.job_dir.join("out").display().to_string());
    // Следующий экспорт (корень снова доступен) ищет папку заново, а не берёт out/.
    let info = env.export(&env.cfg(), None);
    assert_eq!(info.error, None);
    assert_eq!(info.dir, env.root.join("Мой ролик").display().to_string());
}

#[test]
fn no_render_report_is_nothing_to_copy() {
    let env = Env::new("export-norender", &[]);
    std::fs::remove_file(env.job_dir.join("out/render.json")).unwrap();
    let info = env.export(&env.cfg(), None);
    assert_eq!(
        info.error.unwrap().message,
        crate::i18n::export::nothing_to_copy(crate::i18n::Lang::Ru)
    );
}

#[test]
fn foreign_folder_with_same_name_gets_suffix() {
    let env = Env::new("export-foreign-dir", &[]);
    std::fs::create_dir_all(env.root.join("Мой ролик")).unwrap();
    let info = env.export(&env.cfg(), None);
    assert_eq!(
        info.dir,
        env.root.join("Мой ролик (2)").display().to_string()
    );
}
