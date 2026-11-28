//! Этап `render`: `clips.json` + `source.json` + `subs/<clipId>.ass` → `out/<clipId>.mp4`
//! (1080×1920 H.264 High, AAC 48 кГц стерео, −14 LUFS) и отчёт `out/render.json`.
//!
//! Этап только готовит входы всех клипов, запускает пул ([`pool`]) и пишет отчёт; сам
//! рендер клипа — [`clip::render_clip`] (его же вызовет перерендер одного клипа на
//! этапе 9). Частичный успех: клип, который не получился даже на libx264, помечается
//! `error`, остальные остаются; этап падает, только если не готов ни один ролик.

pub mod args;
pub mod clip;
pub mod encoder;
pub mod fallback;
pub mod graph;
pub mod loudness;
pub mod params;
pub mod pool;
pub mod report;
pub mod single;
pub mod verify;

#[cfg(test)]
pub(crate) mod tests;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clip::{ClipDone, ClipEnv, ClipFailed, ClipSpec, render_clip};
use encoder::Encoder;
use fallback::EncoderState;
use graph::{CropPlan, FilterCaps, ToneMapper, plan_frame, target_rate};
use params::RenderParams;
use pool::{ClipJob, ClipProgress, run_pool};
use report::{ClipReport, ClipStatus, OUT_DIR, REPORT_FILE, REPORT_SCHEMA_VERSION, RenderReport};

use crate::hw::HwProvider;
use crate::i18n::{Lang, render as m};
use crate::jobs::fsio::write_output;
use crate::jobs::model::{FailureCode, Stage};
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::pipeline::highlights::select::{CLIPS_FILE, ClipsFile};
use crate::pipeline::probe::{SOURCE_FILE, SourceInfo, probe_with_cancel};
use crate::pipeline::subtitles::SUBS_DIR;
use crate::pipeline::subtitles::fonts::missing_fonts;
use crate::sidecar::{CancellationToken, RunOptions, Sidecar, Sidecars};

/// Только debug (и тесты): подмены для проверки отката и частичного успеха.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RenderDebug {
    /// `REELS_RENDER_ENCODER` — энкодер вместо выбранного по `hw`.
    pub encoder: Option<Encoder>,
    /// `REELS_RENDER_PARALLEL` — размер пула.
    pub parallel: Option<usize>,
    /// `REELS_RENDER_BREAK_HW=1` — аппаратный энкодер получает неверную опцию.
    pub break_hw: bool,
    /// `REELS_RENDER_FAIL=<clipId>` — этот клип падает и на libx264.
    pub fail_clip: Option<String>,
}

impl RenderDebug {
    #[cfg(debug_assertions)]
    pub fn from_env() -> Self {
        let var = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            encoder: var("REELS_RENDER_ENCODER").and_then(|v| Encoder::parse(&v)),
            parallel: var("REELS_RENDER_PARALLEL")
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| *n > 0),
            break_hw: var("REELS_RENDER_BREAK_HW").as_deref() == Some("1"),
            fail_clip: var("REELS_RENDER_FAIL"),
        }
    }

    #[cfg(not(debug_assertions))]
    pub fn from_env() -> Self {
        Self::default()
    }
}

/// Зависимости этапа.
pub struct RenderDeps {
    pub hw: Arc<dyn HwProvider>,
    /// `<resource_dir>/fonts`.
    pub fonts_dir: PathBuf,
    pub params: RenderParams,
    pub debug: RenderDebug,
}

pub struct RenderStage {
    deps: RenderDeps,
}

impl RenderStage {
    pub fn new(deps: RenderDeps) -> Self {
        Self { deps }
    }
}

/// Работа пула: клипы задачи.
struct PoolJob {
    env: ClipEnv,
    clips: Vec<ClipSpec>,
    encoders: EncoderState,
}

impl ClipJob for PoolJob {
    type Output = Result<ClipDone, ClipFailed>;

    fn run(
        self: Arc<Self>,
        idx: usize,
        cancel: CancellationToken,
        progress: ClipProgress,
    ) -> Pin<Box<dyn Future<Output = Self::Output> + Send>> {
        Box::pin(async move {
            let report = move |f: f64| progress.report(f);
            render_clip(
                &self.env,
                &self.clips[idx],
                &self.encoders,
                &cancel,
                &report,
            )
            .await
        })
    }
}

pub(crate) fn read_clips(dir: &Path, l: Lang) -> Result<ClipsFile, StageError> {
    let text = std::fs::read_to_string(dir.join(CLIPS_FILE)).map_err(|e| {
        StageError::with_detail(
            crate::i18n::jobs::no_clips_list(l),
            format!("{CLIPS_FILE}: {e}"),
        )
    })?;
    let clips: ClipsFile = serde_json::from_str(&text).map_err(|e| {
        StageError::with_detail(
            crate::i18n::jobs::clips_list_corrupt(l),
            format!("{CLIPS_FILE}: {e}"),
        )
    })?;
    if clips.clips.is_empty() {
        return Err(StageError::failed(m::clips_list_empty(l)));
    }
    Ok(clips)
}

pub(crate) fn read_source(dir: &Path, l: Lang) -> Result<SourceInfo, StageError> {
    let text = std::fs::read_to_string(dir.join(SOURCE_FILE)).map_err(|e| {
        StageError::with_detail(
            crate::i18n::media::no_video_info(l),
            format!("{SOURCE_FILE}: {e}"),
        )
    })?;
    serde_json::from_str(&text).map_err(|e| {
        StageError::with_detail(m::video_info_corrupt(l), format!("{SOURCE_FILE}: {e}"))
    })
}

/// Какие фильтры есть в сборке ffmpeg (`-filters`, ~50 мс).
pub(crate) async fn filter_caps(sidecars: &Sidecars) -> FilterCaps {
    match sidecars
        .run(
            Sidecar::Ffmpeg,
            ["-hide_banner", "-filters"],
            &RunOptions::with_timeout(Duration::from_secs(15)),
        )
        .await
    {
        Ok(out) if out.success() => FilterCaps::from_filters_list(&out.stdout_text()),
        _ => FilterCaps::default(),
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.0}", bytes as f64 / 1e6)
}

impl StageRunner for RenderStage {
    fn stage(&self) -> Stage {
        Stage::Render
    }

    fn outputs(&self) -> Vec<String> {
        vec![OUT_DIR.into()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move { self.run_stage(ctx).await })
    }
}

impl RenderStage {
    async fn run_stage(&self, ctx: &StageCtx) -> Result<(), StageError> {
        let log = |t: &str| ctx.log.write(Some(Stage::Render), t);
        let deps = &self.deps;
        let p = &deps.params;
        let l = ctx.lang();
        ctx.progress.report(0.0, Some(&m::preparing(l)));

        let clips = read_clips(&ctx.dir, l)?;
        let mut source = read_source(&ctx.dir, ctx.lang())?;
        let source_path = PathBuf::from(&ctx.job.source_path);
        if source.lacks_render_fields() {
            // source.json задачи до этапа 6: цвет и частоты дробью — коротким ffprobe.
            match probe_with_cancel(&ctx.sidecars, &source_path, Some(ctx.cancel.clone())).await {
                Ok(fresh) => {
                    source.merge_render_fields(&fresh);
                    log("source.json has no color info — read with ffprobe");
                }
                Err(e) if ctx.cancel.is_cancelled() => {
                    let _ = e;
                    return Err(StageError::Cancelled);
                }
                Err(e) => log(&format!(
                    "ffprobe for color info failed ({e}) — treating the video as SDR"
                )),
            }
        }
        if source.audio.is_none() {
            return Err(StageError::failed(m::no_audio_track(l)));
        }

        let subs = ctx.dir.join(SUBS_DIR);
        let mut specs = Vec::with_capacity(clips.clips.len());
        let job_style = &ctx.job.options.subtitle_style;
        for c in &clips.clips {
            let ass = subs.join(format!("{}.ass", c.id));
            let with_subs = crate::clips::normalize::effective_style(c, job_style).is_some();
            if with_subs && !ass.is_file() {
                return Err(StageError::with_detail(
                    m::no_subs_for_clip(l, &c.id),
                    format!("no file {}", ass.display()),
                ));
            }
            specs.push(ClipSpec {
                id: c.id.clone(),
                start: c.start,
                len: c.end - c.start,
                ass: with_subs.then_some(ass),
                crop: CropPlan::Center,
            });
        }
        let missing = missing_fonts(&deps.fonts_dir);
        if !missing.is_empty() {
            return Err(StageError::with_detail(
                m::fonts_missing(l),
                format!(
                    "missing in {}: {}",
                    deps.fonts_dir.display(),
                    missing.join(", ")
                ),
            ));
        }

        let (hw, _) = deps.hw.hw().await;
        let chosen = deps.debug.encoder.unwrap_or_else(|| {
            hw.best_encoder
                .as_deref()
                .and_then(Encoder::parse)
                .unwrap_or(Encoder::X264)
        });
        let caps = filter_caps(&ctx.sidecars).await;
        let rate = target_rate(&source, p);
        let frame = plan_frame(&source);
        let ids: Vec<String> = specs.iter().map(|c| c.id.clone()).collect();
        let starts: Vec<f64> = clips.clips.iter().map(|c| c.start).collect();
        let crops =
            crate::pipeline::facetrack::crops_for_render(&ctx.dir, &ids, &starts, &frame, l);
        for ((spec, plan), clip) in specs.iter_mut().zip(crops.plans).zip(&clips.clips) {
            spec.crop = crate::clips::crop::plan_for_clip(plan, clip, ctx.job.options.crop, &frame);
        }
        let pool = p.pool(&hw, chosen, specs.len());
        let parallel = deps.debug.parallel.unwrap_or(pool.size);
        let x264_threads = deps.debug.parallel.map_or(pool.x264_threads, |n| {
            (hw.cpu.logical_cores / n).max(1) as u32
        });

        let mut warnings = Vec::new();
        let hdr = source.color.as_ref().and_then(|c| c.hdr);
        let mapper = caps.tone_mapper();
        if hdr.is_some() && mapper == ToneMapper::Unavailable {
            warnings.push(m::hdr_no_tonemap(l));
        }
        warnings.extend(crops.warnings);
        if frame.upscaled(p) && specs.iter().any(|c| c.crop != CropPlan::Blur) {
            warnings.push(m::upscaled(
                l,
                source.display_width,
                source.display_height,
                frame.crop_w,
                frame.crop_h,
                p.width,
                p.height,
            ));
        }
        if rate.raised {
            warnings.push(m::fps_raised(l, rate.source_fps, &rate.rate.to_string()));
        }
        log(&format!(
            "encoder {chosen}{}, pool {parallel}, libx264 threads per process {x264_threads}; \
             frame {}×{} → crop {}×{} @{},{} → {}×{}; rate {} (source {:.3}{}{}); HDR {:?}, \
             tonemapping {:?}",
            if deps.debug.encoder.is_some() {
                " (REELS_RENDER_ENCODER)"
            } else {
                ""
            },
            frame.src_w,
            frame.src_h,
            frame.crop_w,
            frame.crop_h,
            frame.crop_x,
            frame.crop_y,
            p.width,
            p.height,
            rate.rate,
            rate.source_fps,
            if rate.vfr { ", variable" } else { "" },
            if rate.reduced { ", reduced" } else { "" },
            hdr,
            if hdr.is_some() { Some(mapper) } else { None },
        ));
        for n in &crops.notes {
            log(n);
        }
        for w in &warnings {
            log(&format!("warning: {w}"));
        }

        let lens: Vec<f64> = specs.iter().map(|c| c.len).collect();
        let need = p.disk_estimate(&lens, rate.rate.as_f64());
        if let Some(free) = crate::models::disk::free_bytes(&ctx.dir)
            && free < need
        {
            return Err(StageError::with_detail(
                m::disk_full(
                    l,
                    &crate::models::disk::drive_label(&ctx.dir),
                    &mb(need),
                    &mb(free),
                ),
                format!("need {need} bytes, {free} free"),
            )
            .with_code(FailureCode::DiskFull));
        }
        let out_dir = ctx.dir.join(OUT_DIR);
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| StageError::with_detail(m::out_dir_failed(l), e.to_string()))?;

        let job = Arc::new(PoolJob {
            env: ClipEnv {
                sidecars: ctx.sidecars.clone(),
                log: ctx.log.clone(),
                stage: Stage::Render.into(),
                source_path,
                source,
                fonts_dir: deps.fonts_dir.clone(),
                out_dir,
                params: p.clone(),
                frame,
                rate: rate.rate,
                mapper,
                // Правленые и свои клипы — 15–60 с (этап 9).
                min_sec: ctx.job.options.min_sec.min(crate::clips::bounds::MIN_LEN),
                max_sec: ctx.job.options.max_sec.max(crate::clips::bounds::MAX_LEN),
                x264_threads,
                break_hw: deps.debug.break_hw,
                fail_clip: deps.debug.fail_clip.clone(),
                lang: l,
            },
            clips: specs,
            encoders: EncoderState::new(chosen, p.hw_failures_to_fallback, p.slot_wait),
        });
        let started = Instant::now();
        let total = job.clips.len();
        ctx.progress.new_phase();
        let results = run_pool(job.clone(), lens, parallel, &ctx.cancel, |pct, done, n| {
            ctx.progress.report(pct, Some(&m::done_of(l, done, n)));
        })
        .await;
        if ctx.cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }

        let mut clip_reports = Vec::with_capacity(total);
        for ((spec, res), clip) in job.clips.iter().zip(results).zip(&clips.clips) {
            clip_reports.push(match res {
                Some(Ok(d)) => ClipReport {
                    rev: clip.rev,
                    id: spec.id.clone(),
                    status: ClipStatus::Done,
                    file: Some(format!("{OUT_DIR}/{}.mp4", spec.id)),
                    encoder: Some(d.encoder),
                    width: Some(d.verify.width),
                    height: Some(d.verify.height),
                    fps: Some(d.verify.fps.clone()),
                    duration_sec: Some(d.verify.duration_sec),
                    size_bytes: Some(d.verify.size_bytes),
                    bitrate: Some(d.verify.bitrate),
                    loudness: Some(d.loudness.clone()),
                    hdr,
                    tonemapped: Some(d.tonemapped),
                    crop: Some(spec.crop.kind()),
                    ms: d.ms,
                    error: None,
                },
                Some(Err(ClipFailed::Error { message, ms, .. })) => {
                    log(&format!("{}: error: {message}", spec.id));
                    ClipReport::error(&spec.id, message, ms)
                }
                Some(Err(ClipFailed::Cancelled)) => return Err(StageError::Cancelled),
                None => {
                    log(&format!("{}: clip task didn't finish", spec.id));
                    ClipReport::error(&spec.id, m::clip_failed(l), 0)
                }
            });
        }
        let done = clip_reports
            .iter()
            .filter(|c| c.status == ClipStatus::Done)
            .count();
        let fell_back = clip_reports
            .iter()
            .filter(|c| c.encoder.is_some_and(|e| e != chosen))
            .count();
        if fell_back > 0 {
            warnings.push(m::fell_back(l, fell_back, total, &chosen.to_string()));
        }
        let failed = total - done;
        if failed > 0 {
            warnings.push(m::some_failed(l, failed, total));
        }
        let report = RenderReport {
            schema_version: REPORT_SCHEMA_VERSION,
            created_at: crate::jobs::clock::now_ms(),
            encoder: chosen,
            parallel,
            warnings,
            clips: clip_reports,
        };
        let secs = started.elapsed().as_secs_f64();
        let media: f64 = job.clips.iter().map(|c| c.len).sum();
        log(&format!(
            "done {done} of {total} in {secs:.1} s ({:.1}× real time)",
            if secs > 0.0 { media / secs } else { 0.0 }
        ));
        if done == 0 {
            return Err(StageError::failed(m::no_clips_done(l)));
        }
        let json = serde_json::to_vec_pretty(&report)
            .map_err(|e| StageError::with_detail(m::report_save_failed(l), e.to_string()))?;
        write_output(&ctx.dir.join(OUT_DIR).join(REPORT_FILE), &json)
            .map_err(|e| StageError::with_detail(m::report_save_failed(l), e.to_string()))?;
        let msg = if failed > 0 {
            m::done_of_failed(l, done, total, failed)
        } else {
            m::done_of(l, done, total)
        };
        ctx.progress.report(100.0, Some(&msg));
        Ok(())
    }
}

/// Прочитать `out/render.json` задачи (этапы 7 и 9).
pub fn read_report(job_dir: &Path) -> Result<RenderReport, String> {
    let path = job_dir.join(OUT_DIR).join(REPORT_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}
