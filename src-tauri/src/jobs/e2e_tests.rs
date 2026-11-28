//! Сквозной тест MVP: `Pipeline::standard` (настоящие ffmpeg и whisper-cli) + экспорт в
//! папку пользователя, затем «Повторить с AI» (с этапа `highlights`) и повторный экспорт
//! в ту же папку. Этап 9: правка текста и стиля первого ролика → перерендер только его →
//! копия в папке обновилась под тем же номером.
//!
//! Нужны бинарники (`scripts/fetch-ffmpeg.ps1`, `scripts/build-whisper.ps1`), модель
//! `REELS_TEST_MODEL` (по умолчанию `base`) в папке моделей приложения и эталон речи
//! `scripts/make-tts-fixture.ps1` (`REELS_TTS_FIXTURE_DIR`, по умолчанию
//! `src-tauri/target/tts-fixture`). Моменты выбирает эвристика (без сети).
//!
//! Запуск: `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --nocapture
//! --test-threads=1 jobs::e2e_tests`.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, Instant};

use super::events::MemEvents;
use super::rerender::ClipPhase;
use super::*;
use crate::clips::apply::{ApplyDeps, Rerenderer};
use crate::clips::normalize::{self, ClipPatch, EditCtx};
use crate::clips::text;
use crate::export::manifest;
use crate::hw::{HwInfo, HwProvider};
use crate::models::ModelManager;
use crate::pipeline::facetrack::model::{ClipCrop, FaceBox};
use crate::pipeline::facetrack::params::FacetrackParams;
use crate::pipeline::facetrack::source::fake::{Behavior, FakeFaceSource};
use crate::pipeline::facetrack::stage::{FacetrackDebug, FacetrackDeps};
use crate::pipeline::highlights::HighlightDeps;
use crate::pipeline::highlights::params::HighlightParams;
use crate::pipeline::highlights::run::{Force, LlmSettings, Session};
use crate::pipeline::highlights::select::ClipsFile;
use crate::pipeline::render::graph::Rate;
use crate::pipeline::render::params::RenderParams;
use crate::pipeline::render::verify::{VerifySpec, verify_file};
use crate::pipeline::render::{RenderDebug, RenderDeps};
use crate::pipeline::subtitles::SubtitleDeps;
use crate::pipeline::subtitles::params::SubtitleParams;
use crate::pipeline::transcribe::backend::GpuStateStore;
use crate::pipeline::transcribe::groq::TurboDeps;
use crate::pipeline::transcribe::tests::integration::fixture;
use crate::pipeline::transcribe::tests::turbo::{
    Fake, fake_groq, groq_json_from_truth, turbo_deps,
};
use crate::pipeline::transcribe::{
    BackendKind, TRANSCRIPT_FILE, TranscribeDeps, Transcript, WATCHDOG,
};
use crate::settings::TranscriptionMode;
use crate::settings::{ApiKeys, MemKeyStore};
use crate::sidecar::{RunOptions, Sidecar};
use crate::test_util::{TempDir, sidecars};

struct FixedHw(HwInfo);

impl HwProvider for FixedHw {
    fn hw(&self) -> Pin<Box<dyn Future<Output = (HwInfo, String)> + Send + '_>> {
        Box::pin(async move { (self.0.clone(), "e2e-test".to_owned()) })
    }
}

fn test_model() -> String {
    std::env::var("REELS_TEST_MODEL").unwrap_or_else(|_| "base".into())
}

fn fixture_wav() -> Option<PathBuf> {
    let wav = std::env::var_os("REELS_TTS_FIXTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tts-fixture"))
        .join("en")
        .join("fixture.wav");
    wav.is_file().then_some(wav)
}

/// mp4 из эталонной речи, повторённой трижды (~2,5 мин), на цветном фоне 1280×720.
async fn make_source(wav: &Path, out: &Path) {
    let args: Vec<std::ffi::OsString> = [
        "-hide_banner",
        "-nostdin",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "color=c=0x203040:s=1280x720:r=25",
        "-stream_loop",
        "2",
        "-i",
    ]
    .iter()
    .map(Into::into)
    .chain([wav.as_os_str().to_owned()])
    .chain(
        [
            "-shortest",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "96k",
        ]
        .iter()
        .map(Into::into),
    )
    .chain([out.as_os_str().to_owned()])
    .collect();
    let res = sidecars()
        .run(
            Sidecar::Ffmpeg,
            &args,
            &RunOptions::with_timeout(Duration::from_secs(180)),
        )
        .await
        .unwrap();
    assert!(res.success(), "{}", res.stderr_text());
}

async fn manager(
    tmp: &Path,
    export_root: PathBuf,
    turbo: Option<TurboDeps>,
) -> (JobManager, Arc<MemEvents>) {
    let mut hw = crate::hw::detect(&sidecars(), None, "test", false).await;
    hw.recommended_model = test_model();
    let hw: Arc<dyn HwProvider> = Arc::new(FixedHw(hw));
    let models_dir = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap())
        .join("com.reeesx3.reelsmaker")
        .join("models");
    let mut llm = LlmSettings::new(
        ApiKeys::new(Arc::new(MemKeyStore::default()), HashMap::new()),
        "reels-maker-e2e".into(),
        Arc::new(Session::default()),
    );
    llm.force = Some(Force::Heuristic);
    let fonts = crate::pipeline::subtitles::fonts::repo_fonts_dir();
    let render_deps = |hw: Arc<dyn HwProvider>| RenderDeps {
        hw,
        fonts_dir: fonts.clone(),
        params: RenderParams::default(),
        debug: RenderDebug::default(),
    };
    // «Лицо» слева от центра на всех кадрах: все клипы — трек.
    let faces = FakeFaceSource::new(
        Behavior::Answer,
        Arc::new(|_, _| {
            vec![FaceBox {
                x: 0.25,
                y: 0.2,
                w: 0.1,
                h: 0.18,
                score: 0.9,
            }]
        }),
    );
    let pipeline = Pipeline::standard(
        TranscribeDeps {
            hw: hw.clone(),
            models: Arc::new(ModelManager::new(
                models_dir,
                crate::models::DEFAULT_BASE_URLS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
                "test",
            )),
            gpu_state: GpuStateStore::new(Some(tmp.join("whisper-gpu.json"))),
            watchdog: WATCHDOG,
            use_vad: true,
            force_gpu: false,
            break_gpu: false,
            turbo,
        },
        HighlightDeps {
            llm,
            params: HighlightParams::default(),
        },
        FacetrackDeps {
            source: faces.clone(),
            params: Default::default(),
            debug: FacetrackDebug::default(),
        },
        SubtitleDeps {
            fonts_dir: fonts.clone(),
            params: SubtitleParams::default(),
        },
        render_deps(hw.clone()),
    );
    let rerenderer = Arc::new(Rerenderer::new(ApplyDeps {
        render: render_deps(hw),
        faces,
        facetrack: FacetrackParams::default(),
        facetrack_debug: FacetrackDebug::default(),
        subtitles: SubtitleParams::default(),
        debug: Default::default(),
    }));
    let events = Arc::new(MemEvents::default());
    let m = JobManager::with_hooks(
        JobStore::new(tmp.join("jobs")),
        sidecars(),
        events.clone(),
        pipeline,
        JobHooks {
            keep_awake: Arc::new(crate::power::SystemKeepAwake),
            export: Some(Arc::new(move || crate::export::ExportConfig {
                roots: vec![export_root.clone()],
                fail: false,
            })),
            run_info: None,
            rerender: Some(rerenderer),
            after_done: None,
        },
    );
    (m, events)
}

async fn wait_done(m: &JobManager, id: &str) -> JobState {
    let started = Instant::now();
    while m.is_running() {
        assert!(
            started.elapsed() < Duration::from_secs(900),
            "задача не закончилась за 15 мин"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    m.get_job(id).unwrap()
}

/// Ролики в папке экспорта: байт в байт как `out/`, проходят проверку этапа 6, согласованы
/// с `export.json` и `get_job_result`.
async fn check_export(m: &JobManager, id: &str) -> manifest::ExportInfo {
    let dir = m.job_dir(id).unwrap();
    let info = manifest::read(&dir).expect("export.json");
    assert_eq!(info.error, None, "{info:?}");
    let result = result::build(m.get_job(id).unwrap(), &dir);
    assert_eq!(result.export.as_ref(), Some(&info));
    let done: Vec<_> = result
        .items
        .iter()
        .filter(|i| i.status == result::ItemStatus::Done)
        .collect();
    assert!(!done.is_empty(), "ни одного ролика");
    assert_eq!(done.len(), info.files.len());
    let params = RenderParams::default();
    for item in done {
        let copy = item.exported.as_deref().expect("копия в папке экспорта");
        assert!(info.files.iter().any(|f| f.path == copy));
        let name = Path::new(copy).file_name().unwrap().to_string_lossy();
        assert!(
            name.starts_with(&format!("{:02} — ", item.index))
                || name == format!("{:02}.mp4", item.index),
            "{name}"
        );
        let file = item.file.as_deref().unwrap();
        assert_eq!(std::fs::read(file).unwrap(), std::fs::read(copy).unwrap());
        let rate = Rate::new(25, 1);
        let spec = VerifySpec {
            width: params.width,
            height: params.height,
            rate,
            len: item.end - item.start,
            min_sec: 15.0,
            max_sec: 30.0,
            max_bitrate: (f64::from(params.maxrate_for(rate.as_f64()) + params.audio_kbps)
                * 1000.0
                * 1.05) as u64,
            audio_rate: params.audio_rate,
            lang: crate::i18n::Lang::Ru,
        };
        verify_file(&sidecars(), Path::new(copy), &spec, None)
            .await
            .unwrap_or_else(|e| panic!("{copy}: {e:?}"));
    }
    info
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники, модель whisper и эталон make-tts-fixture.ps1"]
async fn standard_pipeline_with_export_and_reexport() {
    let Some(wav) = fixture_wav() else {
        panic!("нет эталона речи: запустите scripts/make-tts-fixture.ps1");
    };
    let tmp = TempDir::new("e2e");
    let src_dir = tmp.path().join("Мои видео");
    std::fs::create_dir_all(&src_dir).unwrap();
    let source = src_dir.join("Речь — тест.mp4");
    make_source(&wav, &source).await;
    let export_root = tmp
        .path()
        .join("Экспорт 'папка' с пробелами")
        .join("Reels Maker");
    let (m, _events) = manager(tmp.path(), export_root.clone(), None).await;

    // Первый прогон: drop → done, ролики в папке экспорта.
    let t0 = Instant::now();
    let job = m
        .create_job(&source.to_string_lossy(), JobOptions::default())
        .unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    let state = wait_done(&m, &job.job_id).await;
    assert_eq!(state.status, JobStatus::Done, "{:?}", state.error);
    eprintln!("первый прогон: {:.1} с", t0.elapsed().as_secs_f64());
    let first = check_export(&m, &job.job_id).await;
    assert_eq!(
        Path::new(&first.dir),
        export_root.join("Речь — тест"),
        "папка по имени исходника"
    );
    let log = std::fs::read_to_string(m.job_dir(&job.job_id).unwrap().join(log::LOG_FILE)).unwrap();
    assert!(log.contains("summary: done"), "{log}");
    assert!(log.contains("moments: heuristic"), "{log}");
    // Кадрирование: трек у каждого ролика.
    let result = result::build(
        m.get_job(&job.job_id).unwrap(),
        &m.job_dir(&job.job_id).unwrap(),
    );
    let render = result.render.expect("render.json");
    assert!(
        render.clips.iter().all(|c| c.crop == Some(ClipCrop::Track)),
        "{:?}
{}",
        render.clips.iter().map(|c| c.crop).collect::<Vec<_>>(),
        log.lines()
            .filter(|l| l.contains("[facetrack]") || l.contains("framing"))
            .filter(|l| !l.contains("$ ffmpeg"))
            .collect::<Vec<_>>()
            .join(
                "
"
            )
    );
    assert!(
        render.warnings.iter().all(|w| !w.contains("Кадрирование")),
        "{:?}",
        render.warnings
    );

    // Пользователь поправил первый ролик и положил свой файл.
    let edited = PathBuf::from(&first.files[0].path);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&edited)
        .unwrap()
        .write_all(b"user edit")
        .unwrap();
    let foreign = Path::new(&first.dir).join("мой монтаж.mp4");
    std::fs::write(&foreign, b"mine").unwrap();

    // «Повторить с AI»: с highlights, без транскрипции; экспорт в ту же папку.
    m.run_pipeline(&job.job_id, Some(Stage::Highlights))
        .unwrap();
    let state = wait_done(&m, &job.job_id).await;
    assert_eq!(state.status, JobStatus::Done, "{:?}", state.error);
    let log = std::fs::read_to_string(m.job_dir(&job.job_id).unwrap().join(log::LOG_FILE)).unwrap();
    let last_run = log.rsplit("run from stage").next().unwrap();
    assert!(
        !last_run.contains("[transcribe] start"),
        "транскрипция не повторяется"
    );
    let second = check_export(&m, &job.job_id).await;
    assert_eq!(second.dir, first.dir, "та же папка");
    assert!(edited.is_file(), "изменённый файл не тронут");
    assert!(
        std::fs::read(&edited).unwrap().ends_with(b"user edit"),
        "изменённый файл не перезаписан"
    );
    assert_eq!(std::fs::read(&foreign).unwrap(), b"mine");
    assert!(
        second.files.iter().all(|f| Path::new(&f.path) != edited),
        "изменённый файл больше не наш"
    );
    // Замена первого ролика получила суффикс.
    let stem = edited.file_stem().unwrap().to_string_lossy().into_owned();
    assert!(
        second
            .files
            .iter()
            .any(|f| f.path.ends_with(&format!("{stem} (2).mp4"))),
        "{:?}",
        second.files
    );

    // Этап 9: правка текста и стиля первого ролика — перерендер только его, копия
    // обновилась под тем же именем, остальные копии не тронуты.
    let dir = m.job_dir(&job.job_id).unwrap();
    let transcript: Transcript =
        serde_json::from_str(&std::fs::read_to_string(dir.join(TRANSCRIPT_FILE)).unwrap()).unwrap();
    let mtimes = |info: &manifest::ExportInfo| -> HashMap<String, std::time::SystemTime> {
        info.files
            .iter()
            .map(|f| {
                let t = std::fs::metadata(&f.path).unwrap().modified().unwrap();
                (f.clip_id.clone(), t)
            })
            .collect()
    };
    let before = mtimes(&second);
    let first_id = second.files[0].clip_id.clone();
    let t0 = Instant::now();
    m.edit_clips(&job.job_id, |_, job, clips| {
        let ctx = EditCtx {
            words: &transcript.words,
            duration: transcript.duration,
            job_style: &job.options.subtitle_style,
            job_crop: job.options.crop,
            max_x: 1280.0 - 404.0,
            params: &HighlightParams::default(),
        };
        let c = clips.clips.iter_mut().find(|c| c.id == first_id).unwrap();
        let mut w = text::from_transcript(&transcript.words, c.start_word, c.end_word);
        w[0].w = "ПРАВКА".into();
        let patch = ClipPatch {
            words: Some(w),
            subtitle_style: Some("box".into()),
            ..Default::default()
        };
        *c = normalize::apply(c, &patch, &ctx)?;
        Ok(())
    })
    .unwrap();
    m.rerender_clips(&job.job_id, vec![first_id.clone()])
        .unwrap();
    let state = wait_done(&m, &job.job_id).await;
    assert_eq!(state.status, JobStatus::Done);
    eprintln!(
        "перерендер одного ролика: {:.1} с",
        t0.elapsed().as_secs_f64()
    );
    assert_eq!(
        m.rerender_status(&job.job_id)
            .get(&first_id)
            .map(|e| e.phase),
        Some(ClipPhase::Done)
    );
    let clips: ClipsFile =
        serde_json::from_str(&std::fs::read_to_string(dir.join("clips.json")).unwrap()).unwrap();
    let edited_clip = clips.clips.iter().find(|c| c.id == first_id).unwrap();
    assert_eq!(edited_clip.rev, 1);
    let third = check_export(&m, &job.job_id).await;
    assert_eq!(third.dir, second.dir, "та же папка");
    let after = mtimes(&third);
    for f in &third.files {
        let path = second
            .files
            .iter()
            .find(|g| g.clip_id == f.clip_id)
            .map(|g| g.path.clone());
        assert_eq!(Some(f.path.clone()), path, "номер и имя копии не меняются");
        if f.clip_id == first_id {
            assert_eq!(f.rev, 1);
            assert_ne!(before[&f.clip_id], after[&f.clip_id], "копия обновилась");
        } else {
            assert_eq!(f.rev, 0);
            assert_eq!(
                before[&f.clip_id], after[&f.clip_id],
                "чужая копия не тронута"
            );
        }
    }
    let ass = std::fs::read_to_string(dir.join("subs").join(format!("{first_id}.ass"))).unwrap();
    assert!(ass.contains("ПРАВКА"), "текст правки в субтитрах");
}

// Этап 10: «Турбо» (Groq) в полном конвейере и язык задачи.

const E2E_GROQ_KEY: &str = "gsk_e2e_fake_key_0123456789abcdef";

/// Ответ фейкового Groq на исходник `make_source`: эталон, повторённый трижды.
fn groq_reply_for_source(lang: &str) -> String {
    let (wav, truth) = fixture(lang).expect("нет эталона: scripts/make-tts-fixture.ps1");
    let wav_secs = std::fs::metadata(&wav).unwrap().len() as f64 / 32_000.0;
    let all: Vec<(String, f64)> = (0..3)
        .flat_map(|k| {
            truth
                .iter()
                .map(move |(w, t)| (w.clone(), t + f64::from(k) * wav_secs))
        })
        .collect();
    groq_json_from_truth(&all, if lang == "en" { "English" } else { "Russian" })
}

fn read_transcript(m: &JobManager, id: &str) -> Transcript {
    let dir = m.job_dir(id).unwrap();
    serde_json::from_str(&std::fs::read_to_string(dir.join(TRANSCRIPT_FILE)).unwrap()).unwrap()
}

fn has_cyrillic(t: &str) -> bool {
    t.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

/// «Турбо» на фейковом Groq → ролики в папке; задача на английском: тексты задачи и
/// `job.log` без кириллицы (пути — латиницей).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники и эталон make-tts-fixture.ps1"]
async fn turbo_fake_groq_english_job_to_clips() {
    let Some(wav) = fixture_wav() else {
        panic!("нет эталона речи: запустите scripts/make-tts-fixture.ps1");
    };
    let tmp = TempDir::new("e2e-turbo");
    let source = tmp.path().join("videos").join("talk.mp4");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    make_source(&wav, &source).await;
    let export_root = tmp.path().join("export").join("Reels Maker");
    let (base, seen) = fake_groq(vec![Fake::Json(200, groq_reply_for_source("en"), vec![])]).await;
    let turbo = turbo_deps(&base, Some(E2E_GROQ_KEY));
    let (m, _events) = manager(tmp.path(), export_root.clone(), Some(turbo)).await;

    let t0 = Instant::now();
    let opts = JobOptions {
        transcription: TranscriptionMode::Turbo,
        ui_language: crate::i18n::Lang::En,
        ..JobOptions::default()
    };
    let job = m.create_job(&source.to_string_lossy(), opts).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    let state = wait_done(&m, &job.job_id).await;
    assert_eq!(state.status, JobStatus::Done, "{:?}", state.error);
    eprintln!("turbo e2e: {:.1} s", t0.elapsed().as_secs_f64());

    let tr = read_transcript(&m, &job.job_id);
    assert_eq!(tr.backend, BackendKind::Groq);
    assert_eq!(tr.fallback_reason, None);
    assert!(tr.words.len() > 100, "{}", tr.words.len());
    let requests = seen.lock().unwrap().clone();
    assert!(!requests.is_empty());
    assert!(
        requests[0]
            .to_lowercase()
            .contains(&format!("bearer {E2E_GROQ_KEY}")),
        "ключ в заголовке"
    );

    let info = check_export(&m, &job.job_id).await;
    assert_eq!(Path::new(&info.dir), export_root.join("talk"));
    let dir = m.job_dir(&job.job_id).unwrap();
    let result = result::build(m.get_job(&job.job_id).unwrap(), &dir);
    assert_eq!(result.transcript_fallback, None);

    let log = std::fs::read_to_string(dir.join(log::LOG_FILE)).unwrap();
    assert!(log.contains("(Groq)"), "{log}");
    assert!(log.contains("summary: done"), "{log}");
    assert!(!log.contains(E2E_GROQ_KEY), "ключа в журнале нет");
    let bad: Vec<_> = log.lines().filter(|l| has_cyrillic(l)).collect();
    assert!(
        bad.is_empty(),
        "кириллица в job.log английской задачи:\n{}",
        bad.join("\n")
    );
    // Тексты задачи (предупреждения рендера, причина выбора без AI) — на английском.
    let render = result.render.expect("render.json");
    assert!(
        render.warnings.iter().all(|w| !has_cyrillic(w)),
        "{:?}",
        render.warnings
    );
    if let Some(reason) = result
        .clips
        .as_ref()
        .and_then(|c| c.meta.fallback_reason.as_deref())
    {
        assert!(!has_cyrillic(reason), "{reason}");
    }
}

/// «Турбо» с неверным ключом → распознавание на компьютере, задача готова, причина
/// отката в `transcript.json` и в результате (на языке задачи).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники, модель whisper и эталон make-tts-fixture.ps1"]
async fn turbo_failure_falls_back_to_local_recognition() {
    let Some(wav) = fixture_wav() else {
        panic!("нет эталона речи: запустите scripts/make-tts-fixture.ps1");
    };
    let tmp = TempDir::new("e2e-turbo-fail");
    let source = tmp.path().join("Видео").join("Речь.mp4");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    make_source(&wav, &source).await;
    let (base, seen) = fake_groq(vec![Fake::Json(
        401,
        r#"{"error":{"message":"Invalid API Key"}}"#.into(),
        vec![],
    )])
    .await;
    let turbo = turbo_deps(&base, Some(E2E_GROQ_KEY));
    let (m, _events) = manager(tmp.path(), tmp.path().join("export"), Some(turbo)).await;

    let opts = JobOptions {
        transcription: TranscriptionMode::Turbo,
        ..JobOptions::default()
    };
    let job = m.create_job(&source.to_string_lossy(), opts).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    let state = wait_done(&m, &job.job_id).await;
    assert_eq!(state.status, JobStatus::Done, "{:?}", state.error);
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "неверный ключ не повторяется"
    );

    let tr = read_transcript(&m, &job.job_id);
    assert_ne!(tr.backend, BackendKind::Groq);
    let reason = tr.fallback_reason.clone().expect("причина отката");
    assert!(reason.starts_with("Турбо не сработал"), "{reason}");
    let dir = m.job_dir(&job.job_id).unwrap();
    let result = result::build(m.get_job(&job.job_id).unwrap(), &dir);
    assert_eq!(result.transcript_fallback.as_deref(), Some(reason.as_str()));
    check_export(&m, &job.job_id).await;
    let log = std::fs::read_to_string(dir.join(log::LOG_FILE)).unwrap();
    assert!(
        log.contains("turbo: fallback to local recognition"),
        "{log}"
    );
    assert!(!log.contains(E2E_GROQ_KEY));
}
