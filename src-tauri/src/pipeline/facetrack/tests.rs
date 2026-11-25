//! Этап `facetrack` с настоящим ffmpeg (`#[ignore]`) и фейковым источником рамок:
//! синтетический исходник — белый прямоугольник («лицо») медленно едет по серому фону,
//! на 6,0 с склейка на синий фон с прямоугольником в другом месте.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::model::{ClipCrop, FaceBox, INDEX_FILE, IndexFile, TrackFile, TrackMode};
use super::params::ExtractParams;
use super::source::FaceSource;
use super::source::fake::{Behavior, FakeFaceSource};
use super::stage::{FacetrackDebug, FacetrackDeps, FacetrackStage, Forced};
use super::{ClipSource, ExtractEnv, FRAMES_DIR, TRACK_DIR, extract_clip};
use crate::jobs::JobManager;
use crate::jobs::events::MemEvents;
use crate::jobs::fsio::write_output;
use crate::jobs::log::JobLog;
use crate::jobs::model::{JobOptions, JobStatus, Stage, StageStatus};
use crate::jobs::stages::{
    Pipeline, StageCtx, StageError, StageFuture, StageRunner, StubConfig, StubStage,
};
use crate::jobs::store::JobStore;
use crate::pipeline::probe::ProbeStage;
use crate::pipeline::render::RenderStage;
use crate::pipeline::render::report::{ClipStatus, OUT_DIR, RenderReport};
use crate::pipeline::render::tests::{
    ASS_HEAD, clips_json, deps as render_deps, frames, make_job, make_source, options, render, x264,
};
use crate::pipeline::subtitles::SUBS_DIR;
use crate::sidecar::CancellationToken;
use crate::test_util::{TempDir, sidecars, stage_ctx};

const W: f64 = 1920.0;
const H: f64 = 1080.0;
const CUT: f64 = 6.0;

/// Видео 12 с, 25 к/с: до 6 с прямоугольник 120×200 едет от x 500 вправо на 50 px/с,
/// после склейки — стоит в x 1400 на другом фоне. Движение — `overlay` с `eval=frame`
/// (`drawbox` не годится: его выражения не зависят от времени, `t` там — толщина рамки).
const LAVFI: &str = "color=c=0x303030:s=1920x1080:r=25:d=6[g];color=c=white:s=120x200:r=25:d=6[o];\
    [g][o]overlay=x='500+50*t':y=300:eval=frame,format=yuv420p[a];\
    color=c=0x5070a0:s=1920x1080:r=25:d=6,format=yuv420p,\
    drawbox=x=1400:y=300:w=120:h=200:color=white:t=fill[b];[a][b]concat=n=2:v=1:a=0[out0]";

/// Рамка «лица» в момент `t` — та же, что рисует lavfi.
fn object_box(t: f64) -> FaceBox {
    let x = if t < CUT { 500.0 + 50.0 * t } else { 1400.0 };
    FaceBox {
        x: x / W,
        y: 300.0 / H,
        w: 120.0 / W,
        h: 200.0 / H,
        score: 0.9,
    }
}

fn fake(behavior: Behavior) -> Arc<FakeFaceSource> {
    FakeFaceSource::new(behavior, Arc::new(|_, t| vec![object_box(t)]))
}

fn facetrack_deps(source: Arc<dyn FaceSource>, debug: FacetrackDebug) -> FacetrackDeps {
    FacetrackDeps {
        source,
        params: Default::default(),
        debug,
    }
}

async fn source(tmp: &TempDir) -> PathBuf {
    let path = tmp.path().join("лицо и склейка.mp4");
    make_source(
        &path,
        LAVFI,
        "sine=frequency=440:sample_rate=48000:duration=12",
        &[],
    )
    .await;
    path
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn extraction_finds_cut_to_the_frame() {
    let tmp = TempDir::new("ft-extract");
    let src = source(&tmp).await;
    let dir = tmp.path().join("job");
    std::fs::create_dir_all(&dir).unwrap();
    let env = ExtractEnv {
        sidecars: sidecars(),
        log: Arc::new(JobLog::open(&dir)),
        source_path: src,
        square: None,
        params: ExtractParams::default(),
    };
    // Клип с 1,0 с: шкала от начала клипа, склейка на 5,0 с.
    let clip = ClipSource {
        id: "c01".into(),
        start: 1.0,
        len: 10.0,
    };
    let ex = extract_clip(
        &env,
        &clip,
        &dir.join("frames/c01"),
        &CancellationToken::new(),
        &|_| {},
    )
    .await
    .unwrap();
    assert_eq!((ex.frame_w, ex.frame_h), (320, 180));
    assert_eq!(ex.frames.len(), 40, "4 к/с × 10 с");
    assert_eq!(ex.frames[1].t, 0.25);
    assert_eq!(ex.cuts.len(), 1, "{:?}", ex.cuts);
    assert!(
        (ex.cuts[0] - (CUT - 1.0)).abs() < 0.021,
        "склейка {:?}",
        ex.cuts
    );
    // Клип без склеек (одна сцена): кадры есть, склеек нет, ffmpeg не падает.
    let calm = ClipSource {
        id: "c02".into(),
        start: 0.5,
        len: 4.0,
    };
    let ex = extract_clip(
        &env,
        &calm,
        &dir.join("frames/c02"),
        &CancellationToken::new(),
        &|_| {},
    )
    .await
    .unwrap_or_else(|e| panic!("клип без склеек: {}", e.stderr()));
    assert_eq!(ex.frames.len(), 16);
    assert!(ex.cuts.is_empty(), "{:?}", ex.cuts);
}

/// Центр белого прямоугольника по строке `row` кадра шириной `w` (серые байты).
fn object_cx(frame: &[u8], w: usize, row: usize) -> Option<f64> {
    let line = &frame[row * w..(row + 1) * w];
    let xs: Vec<usize> = (0..w).filter(|&x| line[x] > 200).collect();
    (!xs.is_empty()).then(|| xs.iter().sum::<usize>() as f64 / xs.len() as f64)
}

async fn stage_with(dir: &Path, src: &Path, d: FacetrackDeps) -> Result<(), StageError> {
    let (ctx, _) = stage_ctx(dir, Stage::Facetrack, src, options());
    FacetrackStage::new(d).run(&ctx).await
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn track_follows_object_and_jumps_at_cut() {
    let tmp = TempDir::new("ft-track");
    let src = source(&tmp).await;
    let dir = tmp.path().join("job");
    make_job(&dir, &src, &[("c01", 0.0, 12.0)], ASS_HEAD).await;
    let src_fake = fake(Behavior::Answer);
    stage_with(
        &dir,
        &src,
        facetrack_deps(src_fake.clone(), FacetrackDebug::default()),
    )
    .await
    .unwrap();
    assert!(*src_fake.closed.lock().unwrap() >= 1, "сеанс закрыт");
    let track: TrackFile =
        serde_json::from_slice(&std::fs::read(dir.join(TRACK_DIR).join("c01.json")).unwrap())
            .unwrap();
    assert_eq!(track.mode, TrackMode::Track);
    assert_eq!(track.cuts.len(), 1);
    assert!(dir.join(TRACK_DIR).join("c01.faces.json").is_file());
    let index: IndexFile =
        serde_json::from_slice(&std::fs::read(dir.join(TRACK_DIR).join(INDEX_FILE)).unwrap())
            .unwrap();
    assert_eq!(index.clips[0].mode, ClipCrop::Track);
    assert_eq!(index.fallback_reason, None);

    let (res, _) = render(&dir, &src, render_deps(x264())).await;
    res.unwrap();
    let report: RenderReport =
        serde_json::from_slice(&std::fs::read(dir.join(OUT_DIR).join("render.json")).unwrap())
            .unwrap();
    assert_eq!(report.clips[0].crop, Some(ClipCrop::Track));
    // Прямоугольник по высоте: 300–500 px исходника → ×1,78 в ролике; строка 700.
    let out = dir.join(OUT_DIR).join("c01.mp4");
    let raw = frames(&out, "format=gray", "gray", None).await;
    let (w, h) = (1080usize, 1920usize);
    let n = raw.len() / (w * h);
    assert_eq!(n, 300);
    let cx: Vec<Option<f64>> = (0..n)
        .map(|i| object_cx(&raw[i * w * h..(i + 1) * w * h], w, 700))
        .collect();
    let dead = 0.15 * 1080.0 + 25.0;
    for (i, c) in cx.iter().enumerate() {
        let c = c.unwrap_or_else(|| panic!("кадр {i}: объекта нет в кадре"));
        assert!((c - 540.0).abs() < dead, "кадр {i}: центр объекта {c:.0}");
    }
    // Склейка — кадр 150: сразу по центру (прыжок без промежуточных кадров).
    let jump = cx[150].unwrap();
    assert!((jump - 540.0).abs() < 25.0, "кадр склейки: {jump:.0}");
    let before = cx[149].unwrap();
    assert!((before - jump).abs() > 1.0 || (before - 540.0).abs() < dead);
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn blur_renders_and_passes_verify() {
    let tmp = TempDir::new("ft-blur");
    let src = source(&tmp).await;
    let dir = tmp.path().join("job");
    make_job(&dir, &src, &[("c01", 0.0, 12.0)], ASS_HEAD).await;
    let debug = FacetrackDebug {
        forced: Some(Forced::Blur),
        ..FacetrackDebug::default()
    };
    stage_with(&dir, &src, facetrack_deps(fake(Behavior::Answer), debug))
        .await
        .unwrap();
    let (res, _) = render(&dir, &src, render_deps(x264())).await;
    res.unwrap();
    let report: RenderReport =
        serde_json::from_slice(&std::fs::read(dir.join(OUT_DIR).join("render.json")).unwrap())
            .unwrap();
    let c = &report.clips[0];
    assert_eq!(c.status, ClipStatus::Done, "{:?}", c.error);
    assert_eq!(c.crop, Some(ClipCrop::Blur));
    assert_eq!((c.width, c.height), (Some(1080), Some(1920)));
    // Кадр целиком: оба положения прямоугольника по ширине уложены в 1080 (500→1080×500/1920).
    let out = dir.join(OUT_DIR).join("c01.mp4");
    let raw = frames(&out, "format=gray", "gray", Some(1)).await;
    let row = 434 + (400.0 * 1080.0 / 1920.0) as usize;
    let c = object_cx(&raw, 1080, row).expect("объект в кадре");
    assert!((c - (560.0 * 1080.0 / 1920.0)).abs() < 10.0, "{c}");
}

// --- Жизненный цикл через JobManager ---

/// `highlights`: готовый `clips.json` (12 с, один клип).
struct ClipsStage;
impl StageRunner for ClipsStage {
    fn stage(&self) -> Stage {
        Stage::Highlights
    }
    fn outputs(&self) -> Vec<String> {
        vec!["clips.json".into()]
    }
    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            write_output(
                &ctx.dir.join("clips.json"),
                clips_json(&[("c01", 0.0, 12.0)]).as_bytes(),
            )
            .map_err(|e| StageError::failed(e.to_string()))
        })
    }
}

/// `subtitles`: пустой ASS.
struct AssStage;
impl StageRunner for AssStage {
    fn stage(&self) -> Stage {
        Stage::Subtitles
    }
    fn outputs(&self) -> Vec<String> {
        vec![SUBS_DIR.into()]
    }
    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            std::fs::create_dir_all(ctx.dir.join(SUBS_DIR)).unwrap();
            write_output(&ctx.dir.join(SUBS_DIR).join("c01.ass"), ASS_HEAD.as_bytes())
                .map_err(|e| StageError::failed(e.to_string()))
        })
    }
}

fn manager(tmp: &TempDir, face: Arc<FakeFaceSource>, debug: FacetrackDebug) -> JobManager {
    let stub = |s| Arc::new(StubStage::new(s, StubConfig::default())) as Arc<dyn StageRunner>;
    JobManager::new(
        JobStore::new(tmp.path().join("jobs")),
        sidecars(),
        Arc::new(MemEvents::default()),
        Pipeline::new(vec![
            Arc::new(ProbeStage),
            stub(Stage::Audio),
            stub(Stage::Transcribe),
            Arc::new(ClipsStage),
            Arc::new(FacetrackStage::new(facetrack_deps(face, debug))),
            Arc::new(AssStage),
            Arc::new(RenderStage::new(render_deps(x264()))),
        ]),
    )
}

async fn wait_idle(m: &JobManager, limit: Duration) {
    let t = Instant::now();
    while m.is_running() {
        assert!(t.elapsed() < limit, "задача не закончилась за {limit:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn opts() -> JobOptions {
    JobOptions {
        min_sec: 1.0,
        ..JobOptions::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn cancel_while_waiting_for_frontend() {
    let tmp = TempDir::new("ft-cancel");
    let src = source(&tmp).await;
    let face = fake(Behavior::Silent);
    let m = manager(&tmp, face.clone(), FacetrackDebug::default());
    let job = m.create_job(&src.to_string_lossy(), opts()).unwrap();
    let dir = m.job_dir(&job.job_id).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    // Ждём, пока кадры извлечены и запрос ушёл (фронтенд молчит).
    let t = Instant::now();
    while face.hub.pending().is_none_or(|p| p.clips.is_empty()) {
        assert!(t.elapsed() < Duration::from_secs(60), "запрос не ушёл");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(dir.join(FRAMES_DIR).join("c01").is_dir());
    let t = Instant::now();
    m.cancel_job(&job.job_id).await;
    assert!(
        t.elapsed() < Duration::from_secs(3),
        "отмена {:?}",
        t.elapsed()
    );
    wait_idle(&m, Duration::from_secs(5)).await;
    let s = m.get_job(&job.job_id).unwrap();
    assert_eq!(s.status, JobStatus::Cancelled);
    assert_eq!(s.stages.get(Stage::Facetrack), StageStatus::Pending);
    assert!(!dir.join(FRAMES_DIR).exists(), "frames/ удалена");
    assert!(!dir.join(TRACK_DIR).exists(), "track/ удалена");
    assert!(face.hub.pending().is_none(), "сеанс закрыт");
    assert!(*face.closed.lock().unwrap() >= 1);
}

async fn run_to_done(
    face: Arc<FakeFaceSource>,
    debug: FacetrackDebug,
    tag: &str,
) -> (PathBuf, TempDir) {
    let tmp = TempDir::new(tag);
    let src = source(&tmp).await;
    let m = manager(&tmp, face, debug);
    let job = m.create_job(&src.to_string_lossy(), opts()).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    wait_idle(&m, Duration::from_secs(180)).await;
    let s = m.get_job(&job.job_id).unwrap();
    assert_eq!(s.status, JobStatus::Done, "{:?}", s.error);
    (m.job_dir(&job.job_id).unwrap(), tmp)
}

fn report(dir: &Path) -> RenderReport {
    serde_json::from_slice(&std::fs::read(dir.join(OUT_DIR).join("render.json")).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn frontend_timeout_renders_center_with_warning() {
    let debug = FacetrackDebug {
        start_timeout: Duration::from_secs(2),
        stall_timeout: Duration::from_secs(2),
        ..FacetrackDebug::default()
    };
    let (dir, _tmp) = run_to_done(fake(Behavior::Silent), debug, "ft-timeout").await;
    let r = report(&dir);
    assert_eq!(r.clips[0].crop, Some(ClipCrop::Center));
    assert!(
        r.warnings.iter().any(|w| w
            == "Кадрирование по центру: не удалось найти лица — модуль распознавания лиц не ответил (1 из 1 роликов)"),
        "{:?}",
        r.warnings
    );
    let log = std::fs::read_to_string(dir.join("job.log")).unwrap();
    assert!(
        log.contains("модуль распознавания лиц не ответил за 2 с"),
        "{log}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn detector_failure_falls_back_without_waiting() {
    let t = Instant::now();
    let (dir, _tmp) = run_to_done(fake(Behavior::Fail), FacetrackDebug::default(), "ft-fail").await;
    // Не ждали 30 с таймаута.
    assert!(t.elapsed() < Duration::from_secs(25), "{:?}", t.elapsed());
    let r = report(&dir);
    assert_eq!(r.clips[0].crop, Some(ClipCrop::Center));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("детектор лиц не запустился (тест)")),
        "{:?}",
        r.warnings
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn off_mode_skips_frontend() {
    let debug = FacetrackDebug {
        forced: Some(Forced::Off),
        ..FacetrackDebug::default()
    };
    let face = fake(Behavior::Answer);
    let (dir, _tmp) = run_to_done(face.clone(), debug, "ft-off").await;
    assert_eq!(*face.closed.lock().unwrap(), 0, "фронтенд не вызывался");
    let r = report(&dir);
    assert_eq!(r.clips[0].crop, Some(ClipCrop::Center));
    assert!(
        r.warnings.iter().any(|w| w.contains("REELS_FACETRACK=off")),
        "{:?}",
        r.warnings
    );
}
