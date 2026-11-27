//! Интеграционные тесты правки клипов (этап 9) с настоящим ffmpeg: синтетический
//! исходник, транскрипт и клипы без whisper и сети; конвейер с этапа `facetrack`
//! (фейковый детектор лиц) → рендер → копия в папку. Потом правка и перерендер одного клипа.
//!
//! Запуск: `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --test-threads=1
//! jobs::edit_tests`.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, Instant, SystemTime};

use super::events::MemEvents;
use super::rerender::ClipPhase;
use super::*;
use crate::clips::apply::{ApplyDebug, ApplyDeps, Rerenderer};
use crate::clips::normalize::{self, ClipPatch, EditCtx};
use crate::clips::text;
use crate::export::manifest;
use crate::hw::{HwInfo, HwProvider};
use crate::models::ModelManager;
use crate::pipeline::facetrack::model::{FaceBox, FacesFile, TrackFile};
use crate::pipeline::facetrack::params::FacetrackParams;
use crate::pipeline::facetrack::source::fake::{Behavior, FakeFaceSource};
use crate::pipeline::facetrack::stage::{FacetrackDebug, FacetrackDeps};
use crate::pipeline::highlights::HighlightDeps;
use crate::pipeline::highlights::boundaries::pad;
use crate::pipeline::highlights::params::HighlightParams;
use crate::pipeline::highlights::run::{Force, LlmSettings, Session};
use crate::pipeline::highlights::select::{Clip, ClipProvider, ClipsMeta};
use crate::pipeline::render::encoder::Encoder;
use crate::pipeline::render::params::RenderParams;
use crate::pipeline::render::report::{ClipStatus, RenderReport};
use crate::pipeline::render::tests::make_source;
use crate::pipeline::render::{RenderDebug, RenderDeps, read_report};
use crate::pipeline::subtitles::SubtitleDeps;
use crate::pipeline::subtitles::params::SubtitleParams;
use crate::pipeline::transcribe::backend::GpuStateStore;
use crate::pipeline::transcribe::words::Word;
use crate::pipeline::transcribe::{TranscribeDeps, WATCHDOG};
use crate::settings::{ApiKeys, MemKeyStore};
use crate::test_util::{TempDir, hw_info, run_probe, sidecars};

struct FixedHw(HwInfo);

impl HwProvider for FixedHw {
    fn hw(&self) -> Pin<Box<dyn Future<Output = (HwInfo, String)> + Send + '_>> {
        Box::pin(async move { (self.0.clone(), "edit-test".to_owned()) })
    }
}

/// Слова по 0,5 с, предложение — каждые 8 слов.
fn words(dur: f64) -> Vec<Word> {
    let mut out = Vec::new();
    let mut t = 1.0;
    let mut i = 0;
    while t + 0.4 < dur - 1.0 {
        out.push(Word {
            i,
            w: if i % 8 == 7 {
                format!("w{i}.")
            } else {
                format!("w{i}")
            },
            start: t,
            end: t + 0.4,
            p: 0.9,
        });
        t += 0.5;
        i += 1;
    }
    out
}

struct Fx {
    _tmp: TempDir,
    m: JobManager,
    events: Arc<MemEvents>,
    faces: Arc<FakeFaceSource>,
    job: String,
    dir: PathBuf,
    words: Vec<Word>,
    duration: f64,
}

const DUR: f64 = 90.0;

async fn fixture(tag: &str, debug: ApplyDebug) -> Fx {
    let tmp = TempDir::new(tag);
    let src = tmp.path().join("Исходник «тест».mp4");
    make_source(
        &src,
        &format!("testsrc2=s=1280x720:r=25:d={DUR}"),
        &format!("sine=frequency=300:duration={DUR}"),
        &[],
    )
    .await;
    let export_root = tmp.path().join("Видео").join("Reels Maker");
    let hw: Arc<dyn HwProvider> = Arc::new(FixedHw(hw_info()));
    let fonts = crate::pipeline::subtitles::fonts::repo_fonts_dir();
    // «Лицо» плывёт вправо: трек меняется со временем.
    let faces = FakeFaceSource::new(
        Behavior::Answer,
        Arc::new(|_, t| {
            vec![FaceBox {
                x: 0.15 + 0.004 * t,
                y: 0.2,
                w: 0.1,
                h: 0.18,
                score: 0.9,
            }]
        }),
    );
    let render_deps = || RenderDeps {
        hw: hw.clone(),
        fonts_dir: fonts.clone(),
        params: RenderParams::default(),
        debug: RenderDebug {
            encoder: Some(Encoder::X264),
            ..RenderDebug::default()
        },
    };
    let mut llm = LlmSettings::new(
        ApiKeys::new(Arc::new(MemKeyStore::default()), HashMap::new()),
        "reels-maker-edit-test".into(),
        Arc::new(Session::default()),
    );
    llm.force = Some(Force::Heuristic);
    let pipeline = Pipeline::standard(
        TranscribeDeps {
            hw: hw.clone(),
            models: Arc::new(ModelManager::new(tmp.path().join("models"), vec![], "test")),
            gpu_state: GpuStateStore::new(None),
            watchdog: WATCHDOG,
            use_vad: true,
            force_gpu: false,
            break_gpu: false,
            turbo: None,
        },
        HighlightDeps {
            llm,
            params: HighlightParams::default(),
        },
        FacetrackDeps {
            source: faces.clone(),
            params: FacetrackParams::default(),
            debug: FacetrackDebug::default(),
        },
        SubtitleDeps {
            fonts_dir: fonts.clone(),
            params: SubtitleParams::default(),
        },
        render_deps(),
    );
    let rerenderer = Arc::new(Rerenderer::new(ApplyDeps {
        render: render_deps(),
        faces: faces.clone(),
        facetrack: FacetrackParams::default(),
        facetrack_debug: FacetrackDebug::default(),
        subtitles: SubtitleParams::default(),
        debug,
    }));
    let events = Arc::new(MemEvents::default());
    let root = export_root.clone();
    let m = JobManager::with_hooks(
        JobStore::new(tmp.path().join("jobs")),
        sidecars(),
        events.clone(),
        pipeline,
        JobHooks {
            keep_awake: Arc::new(crate::power::NoKeepAwake),
            export: Some(Arc::new(move || crate::export::ExportConfig {
                roots: vec![root.clone()],
                fail: false,
            })),
            run_info: None,
            rerender: Some(rerenderer),
            after_done: None,
        },
    );

    let job = m
        .create_job(&src.to_string_lossy(), JobOptions::default())
        .unwrap();
    let dir = m.job_dir(&job.job_id).unwrap();
    run_probe(&dir, &src).await;
    let ws = words(DUR);
    let tr = serde_json::json!({
        "language": "en", "duration": DUR, "model": "test", "backend": "cpu", "words": ws,
    });
    std::fs::write(dir.join("transcript.json"), tr.to_string()).unwrap();
    let p = HighlightParams::default();
    let clip = |id: &str, s: usize, e: usize, score: u32| {
        let (a, b) = pad(&ws, s, e, DUR, &p);
        Clip::proposed(
            id.into(),
            s,
            e,
            a,
            b,
            format!("Клип {id}"),
            String::new(),
            score,
            String::new(),
            ClipProvider::Heuristic,
        )
    };
    let clips = ClipsFile {
        schema_version: 1,
        meta: ClipsMeta {
            providers: vec![ClipProvider::Heuristic],
            models: vec![],
            prompt_version: "t".into(),
            chunks: 1,
            fallback_reason: None,
            created_at: 0,
        },
        clips: vec![
            clip("c01", 24, 63, 60),
            clip("c02", 72, 111, 50),
            clip("c03", 112, 143, 40),
        ],
    };
    std::fs::write(dir.join(CLIPS_FILE), serde_json::to_vec(&clips).unwrap()).unwrap();
    let mut state = m.get_job(&job.job_id).unwrap();
    for s in [
        Stage::Probe,
        Stage::Audio,
        Stage::Transcribe,
        Stage::Highlights,
    ] {
        state.stages.set(s, model::StageStatus::Done);
    }
    m.inner.store.save(&state).unwrap();
    m.run_pipeline(&job.job_id, Some(Stage::Facetrack)).unwrap();
    wait_idle(&m).await;
    let state = m.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done, "{:?}", state.error);
    Fx {
        _tmp: tmp,
        m,
        events,
        faces,
        job: job.job_id,
        dir,
        words: ws,
        duration: DUR,
    }
}

async fn wait_idle(m: &JobManager) {
    let t0 = Instant::now();
    while m.is_running() {
        assert!(
            t0.elapsed() < Duration::from_secs(300),
            "не закончилось за 5 мин"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

impl Fx {
    /// Правка через ту же функцию, что у команды `update_clip`.
    fn edit(&self, clip_id: &str, patch: ClipPatch) -> Clip {
        self.m
            .edit_clips(&self.job, |_, job, clips| {
                let ctx = EditCtx {
                    words: &self.words,
                    duration: self.duration,
                    job_style: &job.options.subtitle_style,
                    job_crop: job.options.crop,
                    max_x: 1280.0 - 404.0,
                    params: &HighlightParams::default(),
                };
                let c = clips.clips.iter_mut().find(|c| c.id == clip_id).unwrap();
                *c = normalize::apply(c, &patch, &ctx)?;
                Ok(c.clone())
            })
            .unwrap()
    }

    fn report(&self) -> RenderReport {
        read_report(&self.dir).unwrap()
    }

    fn export(&self) -> manifest::ExportInfo {
        manifest::read(&self.dir).unwrap()
    }

    fn copy_of(&self, clip_id: &str) -> Option<manifest::ExportFile> {
        self.export()
            .files
            .into_iter()
            .find(|f| f.clip_id == clip_id)
    }

    /// mtime всех файлов задачи и папки экспорта, кроме журналов и прокси.
    fn snapshot(&self) -> HashMap<PathBuf, SystemTime> {
        let mut out = HashMap::new();
        let mut dirs = vec![
            self.dir.join("out"),
            self.dir.join("subs"),
            self.dir.join("track"),
        ];
        dirs.push(PathBuf::from(self.export().dir));
        for d in dirs {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    out.insert(e.path(), m);
                }
            }
        }
        out
    }

    async fn rerender(&self, ids: &[&str]) {
        self.m
            .rerender_clips(&self.job, ids.iter().map(|s| (*s).to_owned()).collect())
            .unwrap();
        wait_idle(&self.m).await;
    }

    fn phase(&self, clip_id: &str) -> Option<ClipPhase> {
        self.m
            .rerender_status(&self.job)
            .get(clip_id)
            .map(|e| e.phase)
    }
}

fn changed<'a>(
    before: &'a HashMap<PathBuf, SystemTime>,
    after: &'a HashMap<PathBuf, SystemTime>,
) -> Vec<&'a Path> {
    let mut v: Vec<&Path> = after
        .iter()
        .filter(|(p, t)| before.get(*p) != Some(*t))
        .map(|(p, _)| p.as_path())
        .collect();
    v.extend(
        before
            .keys()
            .filter(|p| !after.contains_key(*p))
            .map(PathBuf::as_path),
    );
    v.sort();
    v
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

/// Правка текста и стиля одного клипа перерендеривает только его: файлы, копии и записи
/// остальных не меняются; копия этого клипа обновилась (тот же номер, новый rev).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn rerender_touches_only_this_clip() {
    let fx = fixture("edit-one", ApplyDebug::default()).await;
    let before = fx.snapshot();
    let rep0 = fx.report();
    let copy0 = fx.copy_of("c02").unwrap();

    let c = fx.dir.join("clips.json");
    let clip = serde_json::from_str::<ClipsFile>(&std::fs::read_to_string(&c).unwrap())
        .unwrap()
        .clips[1]
        .clone();
    let mut w = text::from_transcript(&fx.words, clip.start_word, clip.end_word);
    w[2].w = "ИСПРАВЛЕНО".into();
    let edited = fx.edit(
        "c02",
        ClipPatch {
            words: Some(w),
            subtitle_style: Some("box".into()),
            ..Default::default()
        },
    );
    assert_eq!(edited.rev, 1);
    fx.rerender(&["c02"]).await;
    assert_eq!(fx.phase("c02"), Some(ClipPhase::Done));

    let after = fx.snapshot();
    let ch: Vec<String> = changed(&before, &after).iter().map(|p| name(p)).collect();
    assert!(ch.iter().any(|n| n == "c02.mp4"), "{ch:?}");
    assert!(ch.iter().any(|n| n == "c02.ass"), "{ch:?}");
    assert!(ch.iter().any(|n| n == "render.json"), "{ch:?}");
    assert!(
        ch.iter().any(|n| n.starts_with("02 — ")),
        "копия обновилась: {ch:?}"
    );
    for n in &ch {
        assert!(
            n.contains("c02") || n.starts_with("02 — ") || n == "render.json",
            "изменился чужой файл {n}: {ch:?}"
        );
    }
    let rep = fx.report();
    assert_eq!(rep.clips[0], rep0.clips[0]);
    assert_eq!(rep.clips[2], rep0.clips[2]);
    assert_eq!(
        (rep.clips[1].status, rep.clips[1].rev),
        (ClipStatus::Done, 1)
    );
    let copy = fx.copy_of("c02").unwrap();
    assert_eq!(copy.rev, 1);
    assert_eq!(name(Path::new(&copy.path)), name(Path::new(&copy0.path)));
    assert_eq!(
        std::fs::read(&copy.path).unwrap(),
        std::fs::read(fx.dir.join("out").join("c02.mp4")).unwrap()
    );
    let log = std::fs::read_to_string(fx.dir.join("job.log")).unwrap();
    assert!(log.contains("[edit] c02: применение правки"), "{log}");
    assert!(log.contains("[edit] c02: готово"), "{log}");
    // Без субтитров: ASS удалён, ролик есть.
    fx.edit(
        "c02",
        ClipPatch {
            subtitle_style: Some("none".into()),
            ..Default::default()
        },
    );
    fx.rerender(&["c02"]).await;
    assert_eq!(fx.phase("c02"), Some(ClipPhase::Done));
    assert!(!fx.dir.join("subs").join("c02.ass").exists());
    assert_eq!(fx.report().clips[1].rev, 2);
    let ev = fx.events.clips.lock().unwrap();
    assert!(ev.iter().any(|e| e.phase == ClipPhase::Render));
    assert!(ev.iter().any(|e| e.phase == ClipPhase::Export));
}

/// Расширение границ за кадры, где искали лица: кадры и детекция всего клипа заново,
/// трек и `faces.json` от нового начала, ролик новой длины. Сужение — без детекции.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn extended_bounds_detect_again() {
    let fx = fixture("edit-extend", ApplyDebug::default()).await;
    let closed0 = *fx.faces.closed.lock().unwrap();
    let c01 = fx.edit(
        "c01",
        ClipPatch {
            start_word: Some(10),
            ..Default::default()
        },
    );
    assert!(c01.start < c01.original.as_ref().unwrap().start - 5.0);
    fx.rerender(&["c01"]).await;
    assert_eq!(fx.phase("c01"), Some(ClipPhase::Done));
    assert_eq!(
        *fx.faces.closed.lock().unwrap(),
        closed0 + 1,
        "детекция была"
    );
    let read = |n: &str| std::fs::read_to_string(fx.dir.join("track").join(n)).unwrap();
    let faces: FacesFile = serde_json::from_str(&read("c01.faces.json")).unwrap();
    let track: TrackFile = serde_json::from_str(&read("c01.json")).unwrap();
    assert_eq!(faces.start, Some(c01.start));
    assert_eq!(track.start, Some(c01.start));
    assert!(track.keyframes.len() >= 2, "трек есть: {track:?}");
    let rep = fx.report();
    let d = rep.clips[0].duration_sec.unwrap();
    assert!((d - (c01.end - c01.start)).abs() < 0.1, "{d}");

    // Сужение внутри найденного: без детекции, трек пересчитан от нового начала.
    let c01 = fx.edit(
        "c01",
        ClipPatch {
            start_word: Some(20),
            ..Default::default()
        },
    );
    fx.rerender(&["c01"]).await;
    assert_eq!(
        *fx.faces.closed.lock().unwrap(),
        closed0 + 1,
        "без детекции"
    );
    let track: TrackFile = serde_json::from_str(&read("c01.json")).unwrap();
    assert_eq!(track.start, Some(c01.start));
}

/// Свой клип: от добавления до копии в папке (следующий номер); скрытие удаляет копию,
/// «Вернуть» копирует снова; номера чужих копий не меняются.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn user_clip_hide_and_restore() {
    let fx = fixture("edit-user", ApplyDebug::default()).await;
    let u =
        fx.m.edit_clips(&fx.job, |_, job, clips| {
            let ctx = EditCtx {
                words: &fx.words,
                duration: fx.duration,
                job_style: &job.options.subtitle_style,
                job_crop: job.options.crop,
                max_x: 876.0,
                params: &HighlightParams::default(),
            };
            let u = normalize::new_user_clip(&clips.clips, 30, 70, Some("Мой клип"), &ctx)?;
            clips.clips.push(u.clone());
            Ok(u)
        })
        .unwrap();
    assert_eq!(u.id, "u01");
    fx.rerender(&["u01"]).await;
    assert_eq!(fx.phase("u01"), Some(ClipPhase::Done));
    let copy = fx.copy_of("u01").expect("копия своего клипа");
    assert_eq!(name(Path::new(&copy.path)), "04 — Мой клип.mp4");
    let names = |fx: &Fx| -> Vec<String> {
        let mut v: Vec<String> = fx
            .export()
            .files
            .iter()
            .map(|f| name(Path::new(&f.path)))
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        names(&fx),
        [
            "01 — Клип c01.mp4",
            "02 — Клип c02.mp4",
            "03 — Клип c03.mp4",
            "04 — Мой клип.mp4"
        ]
    );

    // Скрыть c02: копия удалена, out/ остаётся; номера других — прежние.
    let c02_copy = fx.copy_of("c02").unwrap().path;
    fx.m.edit_clips(&fx.job, |_, _, clips| {
        clips.clips[1].hidden = true;
        Ok(())
    })
    .unwrap();
    fx.m.export_clips(&fx.job, Some(vec!["c02".into()]))
        .await
        .unwrap();
    assert!(!Path::new(&c02_copy).exists());
    assert!(fx.dir.join("out").join("c02.mp4").is_file());
    assert_eq!(
        names(&fx),
        [
            "01 — Клип c01.mp4",
            "03 — Клип c03.mp4",
            "04 — Мой клип.mp4"
        ]
    );
    // «Скопировать снова» (все) скрытый не копирует.
    fx.m.export_clips(&fx.job, None).await.unwrap();
    assert_eq!(
        names(&fx),
        [
            "01 — Клип c01.mp4",
            "03 — Клип c03.mp4",
            "04 — Мой клип.mp4"
        ]
    );
    // Вернуть — копия снова под своим номером.
    fx.m.edit_clips(&fx.job, |_, _, clips| {
        clips.clips[1].hidden = false;
        Ok(())
    })
    .unwrap();
    fx.m.export_clips(&fx.job, Some(vec!["c02".into()]))
        .await
        .unwrap();
    assert_eq!(
        names(&fx),
        [
            "01 — Клип c01.mp4",
            "02 — Клип c02.mp4",
            "03 — Клип c03.mp4",
            "04 — Мой клип.mp4"
        ]
    );
    // Новый заголовок — копия переименована.
    fx.edit(
        "c03",
        ClipPatch {
            title: Some("Новое имя".into()),
            ..Default::default()
        },
    );
    fx.m.export_clips(&fx.job, Some(vec!["c03".into()]))
        .await
        .unwrap();
    assert!(
        names(&fx).contains(&"03 — Новое имя.mp4".to_owned()),
        "{:?}",
        names(&fx)
    );
    assert!(!names(&fx).contains(&"03 — Клип c03.mp4".to_owned()));
}

/// Отмена перерендера: прежний ролик и копия на месте; ошибка рендера — тоже; конвейер и
/// перерендер не идут одновременно.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn cancel_failure_and_blocking() {
    let fx = fixture(
        "edit-cancel",
        ApplyDebug {
            fail_clip: Some("c01".into()),
            delay: Some(Duration::from_secs(3)),
        },
    )
    .await;
    let before = fx.snapshot();
    fx.edit(
        "c03",
        ClipPatch {
            title: Some("x".into()),
            subtitle_style: Some("minimal".into()),
            ..Default::default()
        },
    );
    fx.m.rerender_clips(&fx.job, vec!["c03".into()]).unwrap();
    // Пока идёт перерендер — конвейер (новая задача, «Повторить с AI») отказ.
    let err =
        fx.m.run_pipeline(&fx.job, Some(Stage::Highlights))
            .unwrap_err();
    assert!(err.contains("Обновляются ролики"), "{err}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    fx.m.cancel_rerender(&fx.job, Some("c03"));
    wait_idle(&fx.m).await;
    assert_eq!(fx.phase("c03"), Some(ClipPhase::Cancelled));
    // Ролики и копии прежние (ASS и трек уже по сохранённой правке — как `clips.json`).
    let after = fx.snapshot();
    let ch: Vec<&Path> = changed(&before, &after)
        .into_iter()
        .filter(|p| !p.starts_with(fx.dir.join("subs")) && !p.starts_with(fx.dir.join("track")))
        .collect();
    assert!(ch.is_empty(), "{ch:?}");

    // Ошибка рендера (REELS_RERENDER_FAIL): прежний ролик и запись на месте.
    let rep0 = fx.report();
    fx.edit(
        "c01",
        ClipPatch {
            subtitle_style: Some("box".into()),
            ..Default::default()
        },
    );
    fx.rerender(&["c01"]).await;
    let ev = fx.m.rerender_status(&fx.job).get("c01").cloned().unwrap();
    assert_eq!(ev.phase, ClipPhase::Error);
    assert!(ev.error.unwrap().contains("REELS_RERENDER_FAIL"));
    assert_eq!(fx.report().clips[0], rep0.clips[0]);

    // Идёт конвейер — «Применить» отказ.
    fx.m.run_pipeline(&fx.job, Some(Stage::Render)).unwrap();
    let err =
        fx.m.rerender_clips(&fx.job, vec!["c02".into()])
            .unwrap_err();
    assert!(err.contains("Идёт обработка"), "{err}");
    let err = fx.m.edit_clips(&fx.job, |_, _, _| Ok(())).unwrap_err();
    assert!(err.contains("обрабатывается"), "{err}");
    wait_idle(&fx.m).await;
    // Обычный прогон учёл правки: у c01 стиль «Плашка», rev в render.json.
    let rep = fx.report();
    assert_eq!(rep.clips[0].rev, 1);
    assert_eq!(rep.clips[0].status, ClipStatus::Done);
}
