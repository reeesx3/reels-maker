//! Раннер этапа `facetrack`.
//!
//! Кадры и склейки клипов извлекаются параллельно (пул), кадры каждого клипа сразу уходят
//! источнику рамок (WebView), ответы по клипам превращаются в `track/<clipId>.faces.json`
//! и `track/<clipId>.json`. Отмена — сразу `Cancelled`, не дожидаясь фронтенда. Фронтенд не
//! ответил (нет первого «пульса» `start_timeout`, затих на `stall_timeout`, сообщил об
//! ошибке) — **не ошибка задачи**: клипы без трека рендерятся по центру, причина — в
//! `track/index.json` (предупреждение рендера) и `job.log`.

use crate::i18n::facetrack as m;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::extract::Extracted;
use super::model::{
    ClipCrop, FacesFile, INDEX_FILE, IndexClip, IndexFile, SCHEMA_VERSION, TrackFile, TrackMode,
};
use super::params::FacetrackParams;
use super::source::{ClipRequest, FaceSource, FacesPayload, SourceEvent};
use super::track::{Geometry, TrackInput, compute_track};
use super::{ClipSource, ExtractEnv, FRAMES_DIR, TRACK_DIR, extract_clip, geometry};
use crate::jobs::ffmpeg_run::FfmpegError;
use crate::jobs::fsio::write_output;
use crate::jobs::model::{CropMode, Stage};
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::pipeline::render::graph::plan_frame;
use crate::pipeline::render::{read_clips, read_source};
use crate::sidecar::CancellationToken;

/// Только debug: принудительный режим (`REELS_FACETRACK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forced {
    /// Все клипы по центру, детекции нет.
    Center,
    /// Все клипы — размытый фон.
    Blur,
    /// Фронтенд не вызывается: проверка пути «нет ответа» → центр с предупреждением.
    Off,
}

/// Ожидание фронтенда и отладочные подмены.
#[derive(Debug, Clone, PartialEq)]
pub struct FacetrackDebug {
    pub forced: Option<Forced>,
    /// Ждать первого ответа фронтенда (загрузка MediaPipe входит сюда).
    pub start_timeout: Duration,
    /// Ждать следующего ответа во время детекции.
    pub stall_timeout: Duration,
}

impl Default for FacetrackDebug {
    fn default() -> Self {
        Self {
            forced: None,
            start_timeout: Duration::from_secs(30),
            stall_timeout: Duration::from_secs(15),
        }
    }
}

impl FacetrackDebug {
    /// `REELS_FACETRACK=center|blur|off`, `REELS_FACETRACK_TIMEOUT=<сек>` (оба ожидания);
    /// в release — значения по умолчанию.
    pub fn from_env() -> Self {
        let mut d = Self::default();
        if cfg!(debug_assertions) {
            d.forced = match std::env::var("REELS_FACETRACK")
                .ok()
                .as_deref()
                .map(str::trim)
            {
                Some("center") => Some(Forced::Center),
                Some("blur") => Some(Forced::Blur),
                Some("off") => Some(Forced::Off),
                _ => None,
            };
            if let Some(sec) = std::env::var("REELS_FACETRACK_TIMEOUT")
                .ok()
                .and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s > 0.0)
            {
                d.start_timeout = Duration::from_secs_f64(sec);
                d.stall_timeout = Duration::from_secs_f64(sec);
            }
        }
        d
    }
}

/// Зависимости этапа.
pub struct FacetrackDeps {
    pub source: Arc<dyn FaceSource>,
    pub params: FacetrackParams,
    pub debug: FacetrackDebug,
}

pub struct FacetrackStage {
    deps: FacetrackDeps,
}

impl FacetrackStage {
    pub fn new(deps: FacetrackDeps) -> Self {
        Self { deps }
    }
}

impl StageRunner for FacetrackStage {
    fn stage(&self) -> Stage {
        Stage::Facetrack
    }

    fn outputs(&self) -> Vec<String> {
        vec![FRAMES_DIR.into(), TRACK_DIR.into()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move { self.run_stage(ctx).await })
    }
}

/// `runId`: время запуска и наносекунды — разные у каждого запуска этапа.
fn new_run_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}-{:04x}", now.as_millis(), now.subsec_nanos() & 0xffff)
}

fn io_error(what: &str, e: impl std::fmt::Display) -> StageError {
    StageError::with_detail(
        m::save_failed(crate::i18n::Lang::En),
        format!("{what}: {e}"),
    )
}

fn write_json<T: serde::Serialize>(path: &std::path::Path, v: &T) -> Result<(), StageError> {
    let json = serde_json::to_vec_pretty(v).map_err(|e| io_error("json", e))?;
    write_output(path, &json).map_err(|e| io_error(&path.display().to_string(), e))
}

/// Сохранить рамки клипа и посчитать трек.
#[allow(clippy::too_many_arguments)]
pub fn save_clip(
    dir: &std::path::Path,
    clip_id: &str,
    start: f64,
    len: f64,
    ex: &Extracted,
    faces: FacesPayload,
    geom: Geometry,
    p: &FacetrackParams,
) -> Result<TrackFile, String> {
    if faces.frames.len() != ex.frames.len() {
        return Err(format!(
            "the detector returned {} frames of {}",
            faces.frames.len(),
            ex.frames.len()
        ));
    }
    let file = FacesFile {
        schema_version: SCHEMA_VERSION,
        clip_id: clip_id.to_owned(),
        frame_w: faces.frame_w,
        frame_h: faces.frame_h,
        src_w: geom.src_w,
        src_h: geom.src_h,
        model: faces.model,
        delegate: faces.delegate,
        cuts: ex.cuts.clone(),
        frames: faces.frames,
        start: Some(start),
        len: Some(len),
    };
    let mut track = compute_track(
        &TrackInput {
            clip_id,
            len,
            frames: &file.frames,
            cuts: &file.cuts,
            geom,
        },
        &p.track,
    )
    .track;
    track.start = Some(start);
    let tdir = dir.join(TRACK_DIR);
    write_json(&tdir.join(format!("{clip_id}.faces.json")), &file).map_err(|e| format!("{e:?}"))?;
    write_json(&tdir.join(format!("{clip_id}.json")), &track).map_err(|e| format!("{e:?}"))?;
    Ok(track)
}

/// Как идёт клип.
#[derive(Default)]
struct ClipState {
    extracted: Option<Extracted>,
    /// Кадров обработано детектором.
    detected: u32,
    result: Option<IndexClip>,
}

impl FacetrackStage {
    async fn run_stage(&self, ctx: &StageCtx) -> Result<(), StageError> {
        let log = |t: &str| ctx.log.write(Some(Stage::Facetrack), t);
        let deps = &self.deps;
        let p = &deps.params;
        let l = ctx.lang();
        ctx.progress.report(0.0, Some(&m::preparing(l)));
        let clips = read_clips(&ctx.dir, ctx.lang())?;
        let source = read_source(&ctx.dir, ctx.lang())?;
        let geom = geometry(&source);
        let job_id = ctx.job.job_id.clone();
        let run_id = new_run_id();
        let track_dir = ctx.dir.join(TRACK_DIR);
        std::fs::create_dir_all(&track_dir).map_err(|e| io_error("track/", e))?;
        let ids: Vec<String> = clips.clips.iter().map(|c| c.id.clone()).collect();
        let mut index = IndexFile {
            schema_version: SCHEMA_VERSION,
            run_id: run_id.clone(),
            model: None,
            delegate: None,
            fallback_reason: None,
            clips: Vec::new(),
        };
        let all_center = |index: &mut IndexFile, reason: &str| {
            index.clips = ids
                .iter()
                .map(|id| IndexClip {
                    clip_id: id.clone(),
                    mode: ClipCrop::Center,
                    reason: Some(reason.to_owned()),
                })
                .collect();
        };

        if !geom.can_move() {
            log(&format!(
                "frame {}×{}, crop {}×{}: the source is already vertical — all clips centered",
                geom.src_w, geom.src_h, geom.crop_w, geom.crop_h
            ));
            all_center(&mut index, "the source is already vertical");
            write_json(&track_dir.join(INDEX_FILE), &index)?;
            ctx.progress
                .report(100.0, Some(&m::video_already_vertical(l)));
            return Ok(());
        }
        // Опция задачи «По центру» / «Размытый фон» — как отладочное REELS_FACETRACK.
        let (forced, why) = match (deps.debug.forced, ctx.job.options.crop) {
            (Some(f), _) => (Some(f), None),
            (None, CropMode::Center) => (Some(Forced::Center), Some("crop option \"center\"")),
            (None, CropMode::Blur) => (Some(Forced::Blur), Some("crop option \"blur\"")),
            (None, CropMode::Auto) => (None, None),
        };
        match forced {
            Some(Forced::Center) => {
                let why = why.unwrap_or("REELS_FACETRACK=center");
                log(&format!("{why}: all clips centered"));
                all_center(&mut index, why);
                write_json(&track_dir.join(INDEX_FILE), &index)?;
                ctx.progress.report(100.0, None);
                return Ok(());
            }
            Some(Forced::Blur) => {
                let why = why.unwrap_or("REELS_FACETRACK=blur");
                log(&format!("{why}: all clips with a blurred background"));
                for c in &clips.clips {
                    let t = TrackFile {
                        schema_version: SCHEMA_VERSION,
                        clip_id: c.id.clone(),
                        src_w: geom.src_w,
                        src_h: geom.src_h,
                        crop_w: geom.crop_w,
                        crop_h: geom.crop_h,
                        mode: TrackMode::Blur,
                        keyframes: Vec::new(),
                        face_share: 0.0,
                        cuts: Vec::new(),
                        start: Some(c.start),
                    };
                    write_json(&track_dir.join(format!("{}.json", c.id)), &t)?;
                    index.clips.push(IndexClip {
                        clip_id: c.id.clone(),
                        mode: ClipCrop::Blur,
                        reason: Some(why.into()),
                    });
                }
                write_json(&track_dir.join(INDEX_FILE), &index)?;
                ctx.progress.report(100.0, None);
                return Ok(());
            }
            _ => {}
        }

        // Извлечение кадров и склеек — пул под дочерними токенами.
        let env = Arc::new(ExtractEnv {
            sidecars: ctx.sidecars.clone(),
            log: ctx.log.clone(),
            source_path: std::path::PathBuf::from(&ctx.job.source_path),
            square: plan_frame(&source).square,
            params: p.extract.clone(),
        });
        let lens: Vec<f64> = clips.clips.iter().map(|c| c.end - c.start).collect();
        let starts: Vec<f64> = clips.clips.iter().map(|c| c.start).collect();
        let ext_frac: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(vec![0.0; ids.len()]));
        let sem = Arc::new(tokio::sync::Semaphore::new(p.extract.parallel.max(1)));
        let mut set = tokio::task::JoinSet::new();
        let started = Instant::now();
        for (i, c) in clips.clips.iter().enumerate() {
            let clip = ClipSource {
                id: c.id.clone(),
                start: c.start,
                len: lens[i],
            };
            let frames_dir = ctx.dir.join(FRAMES_DIR).join(&c.id);
            let (env, sem, frac) = (env.clone(), sem.clone(), ext_frac.clone());
            let cancel: CancellationToken = ctx.cancel.child_token();
            set.spawn(async move {
                let _permit = sem.acquire_owned().await;
                let progress = move |f: f64| {
                    if let Ok(mut v) = frac.lock() {
                        v[i] = f.clamp(0.0, 1.0);
                    }
                };
                let r = extract_clip(&env, &clip, &frames_dir, &cancel, &progress).await;
                (i, r)
            });
        }

        let mut states: Vec<ClipState> = (0..ids.len()).map(|_| ClipState::default()).collect();
        let mut rx = (forced != Some(Forced::Off)).then(|| deps.source.open(&job_id, &run_id));
        if rx.is_none() {
            index.fallback_reason = Some(m::detector_off(l));
        }
        let mut extraction_left = ids.len();
        let mut extract_secs = 0.0;
        let mut detect_started: Option<Instant> = None;
        let mut detect_secs = 0.0;
        let mut deadline: Option<tokio::time::Instant> = None;
        let mut answered = false;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let far = tokio::time::Instant::now() + Duration::from_secs(86_400 * 365);

        let waiting = |states: &[ClipState]| {
            states
                .iter()
                .any(|s| s.extracted.is_some() && s.result.is_none())
        };
        loop {
            if extraction_left == 0 && (index.fallback_reason.is_some() || !waiting(&states)) {
                break;
            }
            let detecting = index.fallback_reason.is_none() && waiting(&states);
            tokio::select! {
                _ = ctx.cancel.cancelled() => {
                    if rx.is_some() {
                        deps.source.close(&job_id, &run_id);
                    }
                    set.abort_all();
                    return Err(StageError::Cancelled);
                }
                Some(res) = set.join_next(), if extraction_left > 0 => {
                    extraction_left -= 1;
                    if extraction_left == 0 {
                        extract_secs = started.elapsed().as_secs_f64();
                    }
                    let (i, r) = match res {
                        Ok(v) => v,
                        Err(e) => {
                            log(&format!("frame extraction task crashed: {e}"));
                            continue;
                        }
                    };
                    let id = &ids[i];
                    match r {
                        Ok(ex) if !ex.frames.is_empty() => {
                            log(&format!(
                                "{id}: frames {} ({}×{}), cuts {} {:?}, {:.2} s",
                                ex.frames.len(), ex.frame_w, ex.frame_h, ex.cuts.len(), ex.cuts,
                                ex.ms as f64 / 1000.0
                            ));
                            if rx.is_some() && index.fallback_reason.is_none() {
                                deps.source.request(&job_id, &run_id, ClipRequest {
                                    clip_id: id.clone(),
                                    frame_w: ex.frame_w,
                                    frame_h: ex.frame_h,
                                    frames: ex.frames.clone(),
                                });
                                detect_started.get_or_insert_with(Instant::now);
                                if deadline.is_none() {
                                    deadline = Some(tokio::time::Instant::now() + deps.debug.start_timeout);
                                }
                            }
                            states[i].extracted = Some(ex);
                        }
                        Ok(_) => {
                            log(&format!("{id}: frames not extracted — centered"));
                            states[i].result = Some(IndexClip {
                                clip_id: id.clone(),
                                mode: ClipCrop::Center,
                                reason: Some("couldn't extract frames".into()),
                            });
                        }
                        Err(FfmpegError::Cancelled) => {
                            if rx.is_some() {
                                deps.source.close(&job_id, &run_id);
                            }
                            set.abort_all();
                            return Err(StageError::Cancelled);
                        }
                        Err(e) => {
                            log(&format!("{id}: frame extraction failed — centered: {}", e.stderr().lines().last().unwrap_or("")));
                            states[i].result = Some(IndexClip {
                                clip_id: id.clone(),
                                mode: ClipCrop::Center,
                                reason: Some("couldn't extract frames".into()),
                            });
                        }
                    }
                }
                ev = async { rx.as_mut().expect("the channel exists").recv().await }, if rx.is_some() && index.fallback_reason.is_none() => {
                    let Some(ev) = ev else {
                        index.fallback_reason = Some(m::detector_closed(l));
                        continue;
                    };
                    answered = true;
                    deadline = Some(tokio::time::Instant::now() + deps.debug.stall_timeout);
                    match ev {
                        SourceEvent::Progress { clip_id, done } => {
                            if let Some(i) = ids.iter().position(|x| *x == clip_id) {
                                states[i].detected = done;
                            }
                        }
                        SourceEvent::Faces { clip_id, faces } => {
                            let Some(i) = ids.iter().position(|x| *x == clip_id) else {
                                log(&format!("boxes for unknown clip {clip_id} — skipped"));
                                continue;
                            };
                            let Some(ex) = states[i].extracted.as_ref() else { continue };
                            if index.model.is_none() {
                                index.model = Some(faces.model.clone());
                                index.delegate = Some(faces.delegate);
                            }
                            let boxes: usize = faces.frames.iter().map(|f| f.faces.len()).sum();
                            let n = ex.frames.len() as u32;
                            let saved = save_clip(&ctx.dir, &clip_id, starts[i], lens[i], ex, faces, geom, p);
                            states[i].detected = n;
                            states[i].result = Some(match saved {
                                Ok(t) => {
                                    log(&format!(
                                        "{clip_id}: boxes {boxes}, face share {:.2} → {}",
                                        t.face_share,
                                        match t.mode {
                                            TrackMode::Track => format!("track ({} points)", t.keyframes.len()),
                                            TrackMode::Blur => "blurred background".into(),
                                        }
                                    ));
                                    IndexClip {
                                        clip_id: clip_id.clone(),
                                        mode: match t.mode {
                                            TrackMode::Track => ClipCrop::Track,
                                            TrackMode::Blur => ClipCrop::Blur,
                                        },
                                        reason: None,
                                    }
                                }
                                Err(e) => {
                                    log(&format!("{clip_id}: boxes rejected ({e}) — centered"));
                                    IndexClip {
                                        clip_id: clip_id.clone(),
                                        mode: ClipCrop::Center,
                                        reason: Some("the detector's answer didn't fit".into()),
                                    }
                                }
                            });
                            if !waiting(&states)
                                && let Some(s) = detect_started
                            {
                                detect_secs = s.elapsed().as_secs_f64();
                            }
                        }
                        SourceEvent::Failed { reason } => {
                            log(&format!("the detector reported an error: {reason}"));
                            index.fallback_reason = Some(reason);
                        }
                    }
                }
                _ = tokio::time::sleep_until(deadline.unwrap_or(far)), if detecting && deadline.is_some() => {
                    let reason = if answered {
                        m::detector_stopped(l)
                    } else {
                        m::detector_silent(l)
                    };
                    let waited = if answered { deps.debug.stall_timeout } else { deps.debug.start_timeout };
                    // job.log — по-английски; причина для интерфейса — на языке задачи.
                    let why_en = if answered {
                        m::detector_stopped(crate::i18n::Lang::En)
                    } else {
                        m::detector_silent(crate::i18n::Lang::En)
                    };
                    log(&format!("{why_en} in {:.0} s", waited.as_secs_f64()));
                    index.fallback_reason = Some(reason);
                }
                _ = tick.tick() => {
                    let ext = ext_frac.lock().map(|v| v.iter().sum::<f64>() / v.len().max(1) as f64).unwrap_or(0.0);
                    let done: u32 = states.iter().map(|s| s.detected).sum();
                    let total: f64 = states.iter().zip(&lens).map(|(s, l)| {
                        s.extracted.as_ref().map_or(l * p.extract.fps, |e| e.frames.len() as f64)
                    }).sum::<f64>().max(1.0);
                    let det = f64::from(done) / total;
                    let msg = if done > 0 {
                        m::searching(l, u64::from(done), total as u64)
                    } else {
                        m::preparing_frames(l)
                    };
                    ctx.progress.report(25.0 * ext + 75.0 * det.min(1.0), Some(&msg));
                }
            }
        }
        if rx.is_some() {
            deps.source.close(&job_id, &run_id);
        }
        if detect_secs == 0.0
            && let Some(s) = detect_started
        {
            detect_secs = s.elapsed().as_secs_f64();
        }

        let frames_total: usize = states
            .iter()
            .filter_map(|s| s.extracted.as_ref())
            .map(|e| e.frames.len())
            .sum();
        index.clips = ids
            .iter()
            .zip(states)
            .map(|(id, s)| {
                s.result.unwrap_or(IndexClip {
                    clip_id: id.clone(),
                    mode: ClipCrop::Center,
                    reason: None,
                })
            })
            .collect();
        let tracked: usize = index
            .clips
            .iter()
            .filter(|c| c.mode != ClipCrop::Center)
            .count();
        log(&format!(
            "frame extraction {extract_secs:.1} s ({frames_total} frames, pool {}); detection {detect_secs:.1} s \
             ({}); model {}, delegate {}; clips: {}",
            p.extract.parallel,
            if frames_total > 0 && detect_secs > 0.0 {
                format!("{:.1} ms/frame", detect_secs * 1000.0 / frames_total as f64)
            } else {
                "—".into()
            },
            index.model.as_deref().unwrap_or("—"),
            index
                .delegate
                .map_or("—".to_owned(), |d| format!("{d:?}").to_lowercase()),
            index
                .clips
                .iter()
                .map(|c| format!("{} {:?}", c.clip_id, c.mode).to_lowercase())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if let Some(r) = &index.fallback_reason {
            log(&format!(
                "centered framing for clips without a track: {r} (with a track {tracked} of {})",
                index.clips.len()
            ));
        }
        write_json(&track_dir.join(INDEX_FILE), &index)?;
        let msg = match &index.fallback_reason {
            Some(_) => m::no_faces(l),
            None => m::done_clips(l, index.clips.len()),
        };
        ctx.progress.report(100.0, Some(&msg));
        Ok(())
    }
}
