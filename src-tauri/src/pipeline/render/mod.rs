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
use crate::jobs::fsio::write_output;
use crate::jobs::model::{FailureCode, Stage};
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::pipeline::highlights::select::{CLIPS_FILE, ClipsFile};
use crate::pipeline::probe::{SOURCE_FILE, SourceInfo, probe_with_cancel};
use crate::pipeline::subtitles::SUBS_DIR;
use crate::pipeline::subtitles::fonts::{FONTS_MISSING, missing_fonts};
use crate::sidecar::{CancellationToken, RunOptions, Sidecar, Sidecars};

pub const NO_CLIPS_DONE: &str = "Не удалось сделать ни одного ролика. Подробности — в job.log";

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

pub(crate) fn read_clips(dir: &Path) -> Result<ClipsFile, StageError> {
    let text = std::fs::read_to_string(dir.join(CLIPS_FILE)).map_err(|e| {
        StageError::with_detail(
            "Нет списка клипов — сначала нужно выбрать моменты",
            format!("{CLIPS_FILE}: {e}"),
        )
    })?;
    let clips: ClipsFile = serde_json::from_str(&text).map_err(|e| {
        StageError::with_detail(
            "Список клипов повреждён — перезапустите выбор моментов",
            format!("{CLIPS_FILE}: {e}"),
        )
    })?;
    if clips.clips.is_empty() {
        return Err(StageError::failed("Список клипов пуст — рендерить нечего"));
    }
    Ok(clips)
}

pub(crate) fn read_source(dir: &Path) -> Result<SourceInfo, StageError> {
    let text = std::fs::read_to_string(dir.join(SOURCE_FILE)).map_err(|e| {
        StageError::with_detail(
            "Нет сведений о видео — перезапустите обработку с начала",
            format!("{SOURCE_FILE}: {e}"),
        )
    })?;
    serde_json::from_str(&text).map_err(|e| {
        StageError::with_detail(
            "Сведения о видео повреждены — перезапустите обработку с начала",
            format!("{SOURCE_FILE}: {e}"),
        )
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
        ctx.progress.report(0.0, Some("Подготовка"));

        let clips = read_clips(&ctx.dir)?;
        let mut source = read_source(&ctx.dir)?;
        let source_path = PathBuf::from(&ctx.job.source_path);
        if source.lacks_render_fields() {
            // source.json задачи до этапа 6: цвет и частоты дробью — коротким ffprobe.
            match probe_with_cancel(&ctx.sidecars, &source_path, Some(ctx.cancel.clone())).await {
                Ok(fresh) => {
                    source.merge_render_fields(&fresh);
                    log("source.json без сведений о цвете — прочитаны ffprobe");
                }
                Err(e) if ctx.cancel.is_cancelled() => {
                    let _ = e;
                    return Err(StageError::Cancelled);
                }
                Err(e) => log(&format!(
                    "ffprobe для сведений о цвете не удался ({e}) — считаем видео SDR"
                )),
            }
        }
        if source.audio.is_none() {
            return Err(StageError::failed(
                "В видео нет звуковой дорожки — ролики со звуком сделать нельзя",
            ));
        }

        let subs = ctx.dir.join(SUBS_DIR);
        let mut specs = Vec::with_capacity(clips.clips.len());
        let job_style = &ctx.job.options.subtitle_style;
        for c in &clips.clips {
            let ass = subs.join(format!("{}.ass", c.id));
            let with_subs = crate::clips::normalize::effective_style(c, job_style).is_some();
            if with_subs && !ass.is_file() {
                return Err(StageError::with_detail(
                    format!(
                        "Нет субтитров для клипа {} — перезапустите обработку с этапа субтитров",
                        c.id
                    ),
                    format!("нет файла {}", ass.display()),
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
                FONTS_MISSING,
                format!("нет в {}: {}", deps.fonts_dir.display(), missing.join(", ")),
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
        let crops = crate::pipeline::facetrack::crops_for_render(&ctx.dir, &ids, &starts, &frame);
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
            warnings.push(
                "Видео в HDR, а перевести его в обычный цвет нечем — цвета могут быть бледными"
                    .to_owned(),
            );
        }
        warnings.extend(crops.warnings);
        if frame.upscaled(p) && specs.iter().any(|c| c.crop != CropPlan::Blur) {
            warnings.push(format!(
                "Исходник {}×{}: кадр 9:16 — {}×{}, ролики растянуты до {}×{} и могут быть мягкими",
                source.display_width,
                source.display_height,
                frame.crop_w,
                frame.crop_h,
                p.width,
                p.height
            ));
        }
        if rate.raised {
            warnings.push(format!(
                "Частота исходника {:.1} к/с ниже минимума платформ — кадры повторены до {}",
                rate.source_fps, rate.rate
            ));
        }
        log(&format!(
            "энкодер {chosen}{}, пул {parallel}, потоков libx264 на процесс {x264_threads}; \
             кадр {}×{} → кроп {}×{} @{},{} → {}×{}; частота {} (исходник {:.3}{}{}); HDR {:?}, \
             тонмаппинг {:?}",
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
            if rate.vfr {
                ", переменная"
            } else {
                ""
            },
            if rate.reduced { ", снижена" } else { "" },
            hdr,
            if hdr.is_some() { Some(mapper) } else { None },
        ));
        for n in &crops.notes {
            log(n);
        }
        for w in &warnings {
            log(&format!("предупреждение: {w}"));
        }

        let lens: Vec<f64> = specs.iter().map(|c| c.len).collect();
        let need = p.disk_estimate(&lens, rate.rate.as_f64());
        if let Some(free) = crate::models::disk::free_bytes(&ctx.dir)
            && free < need
        {
            return Err(StageError::with_detail(
                format!(
                    "Не хватает места на диске {} — нужно около {} МБ, свободно {} МБ",
                    crate::models::disk::drive_label(&ctx.dir),
                    mb(need),
                    mb(free)
                ),
                format!("нужно {need} байт, свободно {free}"),
            )
            .with_code(FailureCode::DiskFull));
        }
        let out_dir = ctx.dir.join(OUT_DIR);
        std::fs::create_dir_all(&out_dir).map_err(|e| {
            StageError::with_detail("Не удалось создать папку для роликов", e.to_string())
        })?;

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
            },
            clips: specs,
            encoders: EncoderState::new(chosen, p.hw_failures_to_fallback, p.slot_wait),
        });
        let started = Instant::now();
        let total = job.clips.len();
        ctx.progress.new_phase();
        let results = run_pool(job.clone(), lens, parallel, &ctx.cancel, |pct, done, n| {
            ctx.progress
                .report(pct, Some(&format!("Готово {done} из {n}")));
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
                    log(&format!("{}: ошибка: {message}", spec.id));
                    ClipReport::error(&spec.id, message, ms)
                }
                Some(Err(ClipFailed::Cancelled)) => return Err(StageError::Cancelled),
                None => {
                    log(&format!("{}: задача клипа не завершилась", spec.id));
                    ClipReport::error(&spec.id, "Не удалось сделать ролик", 0)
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
            warnings.push(format!(
                "{fell_back} из {total} роликов сделаны на libx264: {chosen} не справился"
            ));
        }
        let failed = total - done;
        if failed > 0 {
            warnings.push(format!(
                "Не удалось сделать {failed} из {total} роликов — подробности в job.log"
            ));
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
            "готово {done} из {total} за {secs:.1} с ({:.1}× реального времени)",
            if secs > 0.0 { media / secs } else { 0.0 }
        ));
        if done == 0 {
            return Err(StageError::failed(NO_CLIPS_DONE));
        }
        let json = serde_json::to_vec_pretty(&report).map_err(|e| {
            StageError::with_detail("Не удалось сохранить отчёт рендера", e.to_string())
        })?;
        write_output(&ctx.dir.join(OUT_DIR).join(REPORT_FILE), &json).map_err(|e| {
            StageError::with_detail("Не удалось сохранить отчёт рендера", e.to_string())
        })?;
        let msg = if failed > 0 {
            format!("Готово {done} из {total} — {failed} не удалось")
        } else {
            format!("Готово {done} из {total}")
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
