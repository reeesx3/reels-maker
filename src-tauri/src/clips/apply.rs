//! Мини-конвейер одного клипа после правки («Применить», этап 9):
//! [кадры и лица — только если границы вышли за кадры, где лица уже искали] → трек по
//! `faces.json` со сдвигом шкалы → ASS клипа → `render_clip` → запись клипа в
//! `out/render.json`. Копию в папке пользователя обновляет очередь ([`crate::jobs`]).
//! Остальные клипы, их файлы и записи не трогаются.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::crop::{needs_detection, plan_for_clip, rebase_faces};
use super::editor::JobData;
use super::layout::input_words;
use super::normalize::{effective_crop, effective_style};
use crate::jobs::fsio::{remove_any, write_output};
use crate::jobs::log::LogScope;
use crate::jobs::model::CropMode;
use crate::jobs::rerender::{
    BoxFut, ClipPhase, ClipRerenderer, RerenderCtx, RerenderFail, RerenderOk,
};
use crate::pipeline::facetrack::model::{FacesFile, TrackFile};
use crate::pipeline::facetrack::params::FacetrackParams;
use crate::pipeline::facetrack::source::{ClipRequest, FaceSource, SourceEvent};
use crate::pipeline::facetrack::stage::{FacetrackDebug, Forced, save_clip};
use crate::pipeline::facetrack::track::{Geometry, TrackInput, compute_track};
use crate::pipeline::facetrack::{
    ClipSource, ExtractEnv, FRAMES_DIR, TRACK_DIR, crops_for_render, extract_clip, geometry,
};
use crate::pipeline::highlights::select::{CLIPS_FILE, Clip, ClipsFile};
use crate::pipeline::render::RenderDeps;
use crate::pipeline::render::clip::{ClipFailed, ClipSpec, render_clip};
use crate::pipeline::render::single;
use crate::pipeline::subtitles::SUBS_DIR;
use crate::pipeline::subtitles::ass::generate;
use crate::pipeline::subtitles::params::SubtitleParams;
use crate::pipeline::subtitles::styles::preset;

const SCOPE: LogScope = LogScope::Tag("edit");

/// Отладочные подмены (только debug).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApplyDebug {
    /// `REELS_RERENDER_FAIL=<clipId>` — перерендер этого клипа падает.
    pub fail_clip: Option<String>,
    /// `REELS_RERENDER_DELAY=<сек>` — пауза перед рендером (закрытие окна, отмена).
    pub delay: Option<Duration>,
}

impl ApplyDebug {
    pub fn from_env() -> Self {
        if !cfg!(debug_assertions) {
            return Self::default();
        }
        let var = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            fail_clip: var("REELS_RERENDER_FAIL"),
            delay: var("REELS_RERENDER_DELAY")
                .and_then(|v| v.replace(',', ".").parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s > 0.0)
                .map(Duration::from_secs_f64),
        }
    }
}

/// Зависимости мини-конвейера.
pub struct ApplyDeps {
    pub render: RenderDeps,
    pub faces: Arc<dyn FaceSource>,
    pub facetrack: FacetrackParams,
    pub facetrack_debug: FacetrackDebug,
    pub subtitles: SubtitleParams,
    pub debug: ApplyDebug,
}

pub struct Rerenderer {
    deps: ApplyDeps,
    /// Детектор в WebView один — поиск лиц по одному клипу за раз.
    detect: tokio::sync::Mutex<()>,
    /// `render.json` пишут клипы пула по очереди.
    report: tokio::sync::Mutex<()>,
    runs: AtomicU64,
}

impl Rerenderer {
    pub fn new(deps: ApplyDeps) -> Self {
        Self {
            deps,
            detect: tokio::sync::Mutex::new(()),
            report: tokio::sync::Mutex::new(()),
            runs: AtomicU64::new(1),
        }
    }
}

impl ClipRerenderer for Rerenderer {
    fn pool_size(&self) -> BoxFut<'_, usize> {
        Box::pin(async move { single::pool_size(&self.deps.render).await })
    }

    fn rerender<'a>(
        &'a self,
        ctx: &'a RerenderCtx,
    ) -> BoxFut<'a, Result<RerenderOk, RerenderFail>> {
        Box::pin(async move { self.run(ctx).await })
    }
}

/// Поиск лиц не удался — дальше без него, с предупреждением у карточки.
enum Detect {
    Cancelled,
    Warn(String),
}

fn read_clip(dir: &Path, clip_id: &str) -> Result<Clip, RerenderFail> {
    let clips: ClipsFile = std::fs::read_to_string(dir.join(CLIPS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| RerenderFail::Failed("Список клипов не читается".into()))?;
    clips
        .clips
        .into_iter()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| RerenderFail::Failed(format!("Клипа {clip_id} нет в задаче")))
}

fn read_faces(dir: &Path, clip_id: &str) -> Option<FacesFile> {
    let text =
        std::fs::read_to_string(dir.join(TRACK_DIR).join(format!("{clip_id}.faces.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Трек клипа по уже найденным лицам: шкала `faces.json` → новое начало клипа.
fn track_from_faces(
    dir: &Path,
    clip: &Clip,
    faces: &FacesFile,
    geom: Geometry,
    p: &FacetrackParams,
) -> Result<(), String> {
    let len = clip.end - clip.start;
    let fs = faces.start.unwrap_or_else(|| clip.base().start);
    let (frames, cuts) = rebase_faces(&faces.frames, &faces.cuts, fs, clip.start, len);
    let mut track: TrackFile = compute_track(
        &TrackInput {
            clip_id: &clip.id,
            len,
            frames: &frames,
            cuts: &cuts,
            geom,
        },
        &p.track,
    )
    .track;
    track.start = Some(clip.start);
    let json = serde_json::to_vec_pretty(&track).map_err(|e| e.to_string())?;
    write_output(
        &dir.join(TRACK_DIR).join(format!("{}.json", clip.id)),
        &json,
    )
    .map_err(|e| e.to_string())
}

impl Rerenderer {
    async fn run(&self, ctx: &RerenderCtx) -> Result<RerenderOk, RerenderFail> {
        let t0 = Instant::now();
        let log = |t: &str| ctx.log.write_scope(SCOPE, &format!("{}: {t}", ctx.clip_id));
        let dir = &ctx.dir;
        let clip = read_clip(dir, &ctx.clip_id)?;
        let data = JobData::load(dir).map_err(RerenderFail::Failed)?;
        let job = &ctx.job;
        log(&format!(
            "rev {}, {:.2}–{:.2} с ({:.1} с), слова {}–{}{}{}{}",
            clip.rev,
            clip.start,
            clip.end,
            clip.end - clip.start,
            clip.start_word,
            clip.end_word,
            clip.words
                .as_ref()
                .map(|_| ", текст правлен")
                .unwrap_or_default(),
            clip.subtitle_style
                .as_deref()
                .map(|s| format!(", стиль {s}"))
                .unwrap_or_default(),
            if clip.crop_overrides.is_empty() && clip.crop_x.is_none() {
                String::new()
            } else {
                format!(
                    ", ручной кроп ({} сцен{})",
                    clip.crop_overrides.len(),
                    if clip.crop_x.is_some() {
                        ", весь клип"
                    } else {
                        ""
                    }
                )
            },
        ));

        // 1. Лица и трек.
        let mut warning = None;
        let mode = effective_crop(&clip, job.options.crop);
        let geom = geometry(&data.source);
        let t_faces = Instant::now();
        if mode == CropMode::Auto && geom.can_move() {
            let faces = read_faces(dir, &clip.id);
            let base = clip.base();
            let range = faces.as_ref().map(|f| {
                (
                    f.start.unwrap_or(base.start),
                    f.len.unwrap_or(base.end - base.start),
                )
            });
            if needs_detection(mode, range, clip.start, clip.end) {
                match self.detect(ctx, &clip, &data, geom).await {
                    Ok(()) => log(&format!(
                        "лица найдены заново за {:.1} с",
                        t_faces.elapsed().as_secs_f64()
                    )),
                    Err(Detect::Cancelled) => return Err(RerenderFail::Cancelled),
                    Err(Detect::Warn(w)) => {
                        log(&format!("лица не найдены: {w}"));
                        if let Some(f) = &faces {
                            let _ = track_from_faces(dir, &clip, f, geom, &self.deps.facetrack);
                        }
                        warning = Some(format!(
                            "Лицо на новом куске не искалось: {w} — там кадр по центру"
                        ));
                    }
                }
            } else if let Some(f) = &faces {
                track_from_faces(dir, &clip, f, geom, &self.deps.facetrack).map_err(|e| {
                    RerenderFail::Failed(format!("Не удалось пересчитать кадр: {e}"))
                })?;
                log("трек пересчитан по найденным лицам");
            }
        }
        if ctx.cancel.is_cancelled() {
            return Err(RerenderFail::Cancelled);
        }

        // 2. Субтитры.
        let ass = dir.join(SUBS_DIR).join(format!("{}.ass", clip.id));
        let style = effective_style(&clip, &job.options.subtitle_style);
        let ass = match style {
            None => {
                let _ = remove_any(&ass);
                None
            }
            Some(st) => {
                let fonts = crate::pipeline::subtitles::load_fonts(&self.deps.render.fonts_dir)
                    .map_err(|e| RerenderFail::Failed(super::editor::stage_msg(e)))?;
                let words = data.clip_words(&clip);
                let doc = generate(
                    &input_words(&words, clip.start),
                    clip.end - clip.start,
                    &preset(st),
                    &fonts,
                    &self.deps.subtitles,
                );
                std::fs::create_dir_all(dir.join(SUBS_DIR))
                    .and_then(|()| write_output(&ass, doc.text.as_bytes()))
                    .map_err(|e| {
                        RerenderFail::Failed(format!("Не удалось записать субтитры: {e}"))
                    })?;
                Some(ass)
            }
        };

        // 3. Рендер.
        if let Some(d) = self.deps.debug.delay {
            log(&format!(
                "REELS_RERENDER_DELAY: пауза {:.1} с",
                d.as_secs_f64()
            ));
            tokio::select! {
                () = tokio::time::sleep(d) => {}
                () = ctx.cancel.cancelled() => return Err(RerenderFail::Cancelled),
            }
        }
        if self.deps.debug.fail_clip.as_deref() == Some(clip.id.as_str()) {
            return Err(RerenderFail::Failed(
                "Тестовый сбой перерендера (REELS_RERENDER_FAIL)".into(),
            ));
        }
        (ctx.progress)(ClipPhase::Render, 0.0);
        let senv = single::prepare(
            &ctx.sidecars,
            ctx.log.clone(),
            SCOPE,
            dir,
            job,
            &self.deps.render,
            &ctx.cancel,
        )
        .await
        .map_err(RerenderFail::Failed)?;
        let plan = crops_for_render(
            dir,
            std::slice::from_ref(&clip.id),
            &[clip.start],
            &senv.frame,
        )
        .plans
        .into_iter()
        .next()
        .unwrap_or(crate::pipeline::render::graph::CropPlan::Center);
        let spec = ClipSpec {
            id: clip.id.clone(),
            start: clip.start,
            len: clip.end - clip.start,
            ass,
            crop: plan_for_clip(plan, &clip, job.options.crop, &senv.frame),
        };
        let progress = ctx.progress.clone();
        let report = move |f: f64| progress(ClipPhase::Render, f);
        let t_render = Instant::now();
        let done = match render_clip(&senv.env, &spec, &senv.encoders, &ctx.cancel, &report).await {
            Ok(d) => d,
            Err(ClipFailed::Cancelled) => return Err(RerenderFail::Cancelled),
            Err(ClipFailed::Error { message, .. }) => return Err(RerenderFail::Failed(message)),
        };
        {
            let _one = self.report.lock().await;
            single::upsert(
                dir,
                single::done_report(&clip.id, &done, senv.hdr, spec.crop.kind(), clip.rev),
                senv.chosen,
            )
            .map_err(RerenderFail::Failed)?;
        }
        log(&format!(
            "готово: лица/трек {:.1} с, рендер {:.1} с ({}), всего {:.1} с",
            t_render.duration_since(t_faces).as_secs_f64(),
            t_render.elapsed().as_secs_f64(),
            done.encoder,
            t0.elapsed().as_secs_f64()
        ));
        Ok(RerenderOk {
            rev: clip.rev,
            warning,
        })
    }

    /// Кадры и склейки всего клипа → детектор в WebView → `faces.json` + `track.json`.
    async fn detect(
        &self,
        ctx: &RerenderCtx,
        clip: &Clip,
        data: &JobData,
        geom: Geometry,
    ) -> Result<(), Detect> {
        let _one = self.detect.lock().await;
        let dbg = &self.deps.facetrack_debug;
        if dbg.forced == Some(Forced::Off) {
            return Err(Detect::Warn(
                "распознавание лиц отключено (REELS_FACETRACK=off)".into(),
            ));
        }
        let len = clip.end - clip.start;
        (ctx.progress)(ClipPhase::Frames, 0.0);
        let env = ExtractEnv {
            sidecars: ctx.sidecars.clone(),
            log: ctx.log.clone(),
            source_path: PathBuf::from(&ctx.job.source_path),
            square: data.frame.square,
            params: self.deps.facetrack.extract.clone(),
        };
        let frames_dir = ctx.dir.join(FRAMES_DIR).join(&clip.id);
        let progress = ctx.progress.clone();
        let ex = match extract_clip(
            &env,
            &ClipSource {
                id: clip.id.clone(),
                start: clip.start,
                len,
            },
            &frames_dir,
            &ctx.cancel,
            &move |f| progress(ClipPhase::Frames, f),
        )
        .await
        {
            Ok(ex) => ex,
            Err(crate::jobs::ffmpeg_run::FfmpegError::Cancelled) => return Err(Detect::Cancelled),
            Err(e) => {
                return Err(Detect::Warn(format!(
                    "кадры не извлеклись ({})",
                    crate::jobs::log::tail_lines(&e.stderr(), 1)
                )));
            }
        };
        if ex.frames.is_empty() {
            return Err(Detect::Warn("нет кадров".into()));
        }
        (ctx.progress)(ClipPhase::Faces, 0.0);
        let job_id = ctx.job.job_id.clone();
        let run_id = format!(
            "edit-{}-{}",
            clip.id,
            self.runs.fetch_add(1, Ordering::Relaxed)
        );
        let source = &self.deps.faces;
        let mut rx = source.open(&job_id, &run_id);
        source.request(
            &job_id,
            &run_id,
            ClipRequest {
                clip_id: clip.id.clone(),
                frame_w: ex.frame_w,
                frame_h: ex.frame_h,
                frames: ex.frames.clone(),
            },
        );
        let total = ex.frames.len().max(1) as f64;
        let mut wait = dbg.start_timeout;
        let res = loop {
            let ev = tokio::select! {
                ev = tokio::time::timeout(wait, rx.recv()) => ev,
                () = ctx.cancel.cancelled() => break Err(Detect::Cancelled),
            };
            wait = dbg.stall_timeout;
            match ev {
                Err(_) => {
                    break Err(Detect::Warn(format!(
                        "распознавание лиц не ответило за {:.0} с",
                        wait.as_secs_f64()
                    )));
                }
                Ok(None) => break Err(Detect::Warn("распознавание лиц прервано".into())),
                Ok(Some(SourceEvent::Progress { done, .. })) => {
                    (ctx.progress)(ClipPhase::Faces, f64::from(done) / total);
                }
                Ok(Some(SourceEvent::Failed { reason })) => break Err(Detect::Warn(reason)),
                Ok(Some(SourceEvent::Faces { faces, .. })) => {
                    break save_clip(
                        &ctx.dir,
                        &clip.id,
                        clip.start,
                        len,
                        &ex,
                        faces,
                        geom,
                        &self.deps.facetrack,
                    )
                    .map(|_| ())
                    .map_err(Detect::Warn);
                }
            }
        };
        source.close(&job_id, &run_id);
        res
    }
}
