//! Рендер одного клипа — общий для этапа `render` и перерендера одного клипа (этап 9).
//!
//! Замер громкости (лёгкий проход по звуку) → основной проход с откатом энкодера →
//! проверка файла (`verify`) → атомарное переименование `<id>.mp4.part` → `<id>.mp4`.
//! Доли прогресса: замер 10 %, кодирование 85 %, проверка 5 %.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::args::{measure_args, render_args};
use super::encoder::{Encoder, EncoderFailure, classify_failure, video_args};
use super::fallback::{AttemptError, EncoderState, encode_with_fallback};
use super::graph::{CropPlan, FramePlan, Rate, ToneMapper, VideoGraphIn, audio_graph, video_graph};
use super::loudness::{LoudnessPlan, LoudnessReport, LoudnormStats, parse_loudnorm};
use super::params::RenderParams;
use super::verify::{VerifyReport, VerifySpec, verify_file};
use crate::hw::encoders::summarize_error;
use crate::i18n::{Lang, render as m};
use crate::jobs::ffmpeg_run::{FfmpegError, FfmpegRun};
use crate::jobs::fsio::{PART_SUFFIX, rename_with_retry, with_suffix};
use crate::jobs::log::{JobLog, LogScope};
use crate::pipeline::probe::SourceInfo;
use crate::sidecar::{CancellationToken, Sidecars};

const MEASURE_SHARE: f64 = 0.10;
const ENCODE_SHARE: f64 = 0.85;

/// Всё, что общее у клипов задачи (одно на пул, за `Arc`).
pub struct ClipEnv {
    pub sidecars: Sidecars,
    pub log: Arc<JobLog>,
    pub stage: LogScope,
    pub source_path: PathBuf,
    pub source: SourceInfo,
    pub fonts_dir: PathBuf,
    pub out_dir: PathBuf,
    pub params: RenderParams,
    pub frame: FramePlan,
    pub rate: Rate,
    pub mapper: ToneMapper,
    pub min_sec: f64,
    pub max_sec: f64,
    /// Потоки libx264 на процесс (пул делит ядра).
    pub x264_threads: u32,
    /// Только debug/тесты: аппаратный энкодер получает неверную опцию.
    pub break_hw: bool,
    /// Только debug/тесты: этот клип падает на любом энкодере.
    pub fail_clip: Option<String>,
    /// Язык задачи (ошибки клипов в `render.json`).
    pub lang: Lang,
}

/// Входы одного клипа.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSpec {
    pub id: String,
    /// Начало на шкале видео, с.
    pub start: f64,
    pub len: f64,
    /// `subs/<id>.ass`; `None` — ролик без субтитров.
    pub ass: Option<PathBuf>,
    /// Кадрирование (этап 8): центр, трек лица или размытый фон.
    pub crop: CropPlan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipDone {
    pub encoder: Encoder,
    pub file: PathBuf,
    pub verify: VerifyReport,
    pub loudness: LoudnessReport,
    pub tonemapped: bool,
    /// Откаты и прочее для лога и предупреждений.
    pub notes: Vec<String>,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClipFailed {
    Cancelled,
    Error {
        /// По-русски, для `render.json`.
        message: String,
        notes: Vec<String>,
        ms: u64,
    },
}

impl ClipEnv {
    fn run<'a>(&'a self, tag: &'a str, cancel: &CancellationToken) -> FfmpegRun<'a> {
        FfmpegRun {
            sidecars: &self.sidecars,
            log: &self.log,
            stage: self.stage,
            tag: Some(tag),
            cancel: cancel.clone(),
            stall: Some(self.params.stall_timeout),
            low_priority: false,
        }
    }

    fn note(&self, tag: &str, text: &str) {
        self.log.write_scope(self.stage, &format!("{tag}: {text}"));
    }

    pub fn out_file(&self, id: &str) -> PathBuf {
        self.out_dir.join(format!("{id}.mp4"))
    }

    fn verify_spec(&self, len: f64) -> VerifySpec {
        let p = &self.params;
        let kbps = p.maxrate_for(self.rate.as_f64()) + p.audio_kbps;
        VerifySpec {
            width: p.width,
            height: p.height,
            rate: self.rate,
            len,
            min_sec: self.min_sec,
            max_sec: self.max_sec,
            // Потолок — средний битрейт файла; +5 % на контейнер.
            max_bitrate: (f64::from(kbps) * 1000.0 * 1.05) as u64,
            audio_rate: p.audio_rate,
            lang: self.lang,
        }
    }

    /// Проход 1: замер громкости. `None` — не удалось (тогда однопроходный режим).
    async fn measure(
        &self,
        clip: &ClipSpec,
        stream: u32,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Option<LoudnormStats>, ClipFailed> {
        let tag = format!("{} loudness", clip.id);
        let args = measure_args(
            &self.source_path,
            clip.start,
            clip.len,
            stream,
            &self.params,
        );
        let res = self
            .run(&tag, cancel)
            .run(&args, clip.len, |pct| {
                progress(MEASURE_SHARE * pct / 100.0);
                Ok(())
            })
            .await;
        match res {
            Ok(out) => {
                let stats = parse_loudnorm(&out.stderr_text());
                if stats.is_none() {
                    self.note(
                        &clip.id,
                        "loudness measurement: no loudnorm JSON in the output",
                    );
                }
                Ok(stats)
            }
            Err(FfmpegError::Cancelled) => Err(ClipFailed::Cancelled),
            Err(e) => {
                self.note(
                    &clip.id,
                    &format!(
                        "loudness measurement failed ({}) — single-pass loudnorm",
                        crate::jobs::log::tail_lines(&e.stderr(), 2)
                    ),
                );
                Ok(None)
            }
        }
    }
}

/// Отрендерить клип в `out/<id>.mp4`.
pub async fn render_clip(
    env: &ClipEnv,
    clip: &ClipSpec,
    encoders: &EncoderState,
    cancel: &CancellationToken,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<ClipDone, ClipFailed> {
    let started = Instant::now();
    let ms = || started.elapsed().as_millis() as u64;
    let Some(audio) = env.source.audio.as_ref() else {
        return Err(ClipFailed::Error {
            message: m::no_audio_track_short(env.lang),
            notes: vec![],
            ms: ms(),
        });
    };
    let p = &env.params;

    let measured = env
        .measure(clip, audio.stream_index, cancel, progress)
        .await?;
    let measured_i = measured.as_ref().and_then(|s| s.input_i);
    let plan = LoudnessPlan::from_measure(measured, &p.loudness);
    match &plan {
        LoudnessPlan::Skip => env.note(&clip.id, "near silence — loudness isn't normalized"),
        LoudnessPlan::SinglePass => env.note(&clip.id, "loudness: single-pass loudnorm"),
        LoudnessPlan::Measured(s) => env.note(
            &clip.id,
            &format!(
                "loudness before: {:.1} LUFS, peak {:.1} dBTP",
                s.input_i.unwrap_or(f64::NAN),
                s.input_tp.unwrap_or(f64::NAN)
            ),
        ),
    }

    let (vgraph, tonemapped) = video_graph(
        &VideoGraphIn {
            src: &env.source,
            frame: env.frame,
            crop: &clip.crop,
            rate: env.rate,
            mapper: env.mapper,
            ass: clip.ass.as_deref(),
            fonts_dir: &env.fonts_dir,
        },
        p,
    );
    let agraph = audio_graph(
        audio.stream_index,
        clip.len,
        plan.filter(&p.loudness).as_deref(),
        p,
    );
    let out = env.out_file(&clip.id);
    let part = with_suffix(&out, PART_SUFFIX);
    let spec = env.verify_spec(clip.len);
    let failing = env.fail_clip.as_deref() == Some(clip.id.as_str());
    // Текст для пользователя о последней неудаче (ffmpeg или проверка).
    let last_message: Mutex<Option<String>> = Mutex::new(None);

    let attempt = |enc: Encoder| {
        let (vgraph, agraph, part, spec, last_message) =
            (&vgraph, &agraph, &part, &spec, &last_message);
        async move {
            let _ = std::fs::remove_file(part);
            let mut venc = video_args(enc, env.rate, p, Some(env.x264_threads), env.break_hw);
            if failing {
                venc.push("-reels_fail_clip".into());
                venc.push("1".into());
            }
            let args = render_args(
                &env.source_path,
                clip.start,
                clip.len,
                vgraph,
                agraph,
                &venc,
                p,
                part,
            );
            env.note(&clip.id, &format!("encoding: {enc}"));
            let res = env
                .run(&clip.id, cancel)
                .run(&args, clip.len, |pct| {
                    progress(MEASURE_SHARE + ENCODE_SHARE * pct / 100.0);
                    Ok(())
                })
                .await;
            let out = match res {
                Ok(out) => out,
                Err(FfmpegError::Cancelled) => {
                    let _ = std::fs::remove_file(part);
                    return Err(AttemptError::Cancelled);
                }
                Err(e) => {
                    let _ = std::fs::remove_file(part);
                    let (kind, detail, message) = match &e {
                        FfmpegError::Stalled { after, .. } => (
                            EncoderFailure::Failed,
                            format!("stalled: {:.0} s without progress", after.as_secs_f64()),
                            m::encoder_stalled(env.lang),
                        ),
                        FfmpegError::Exit(o) => {
                            let s = o.stderr_text();
                            let d = summarize_error(enc.name(), &s, o.status.code());
                            (
                                classify_failure(&s),
                                d.clone(),
                                m::encode_failed(env.lang, &d),
                            )
                        }
                        other => (
                            EncoderFailure::Failed,
                            format!("{other:?}"),
                            m::ffmpeg_start_failed(env.lang),
                        ),
                    };
                    *last_message.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
                    return Err(AttemptError::Failed { kind, detail });
                }
            };
            progress(MEASURE_SHARE + ENCODE_SHARE);
            match verify_file(&env.sidecars, part, spec, Some(cancel.clone())).await {
                Ok(v) => Ok((v, parse_loudnorm(&out.stderr_text()))),
                Err(_) if cancel.is_cancelled() => {
                    let _ = std::fs::remove_file(part);
                    Err(AttemptError::Cancelled)
                }
                Err(e) => {
                    let _ = std::fs::remove_file(part);
                    env.note(
                        &clip.id,
                        &format!("{enc}: check failed: {} ({})", e.reason, e.detail),
                    );
                    *last_message.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(e.reason.clone());
                    Err(AttemptError::Failed {
                        kind: EncoderFailure::Failed,
                        detail: e.reason,
                    })
                }
            }
        }
    };

    let res = encode_with_fallback(encoders, cancel, attempt).await;
    let encoded = match res {
        Ok(e) => e,
        Err(not) => {
            for n in &not.notes {
                env.note(&clip.id, n);
            }
            return Err(match not.error {
                AttemptError::Cancelled => ClipFailed::Cancelled,
                AttemptError::Failed { .. } => ClipFailed::Error {
                    message: last_message
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                        .unwrap_or_else(|| m::clip_failed(env.lang)),
                    notes: not.notes,
                    ms: ms(),
                },
            });
        }
    };
    for n in &encoded.notes {
        env.note(&clip.id, n);
    }
    if let Err(e) = rename_with_retry(&part, &out) {
        let _ = std::fs::remove_file(&part);
        return Err(ClipFailed::Error {
            message: m::clip_save_failed(env.lang),
            notes: vec![e.to_string()],
            ms: ms(),
        });
    }
    progress(1.0);
    let (verify, pass2) = encoded.value;
    let loudness = LoudnessReport::new(&plan, measured_i, pass2.as_ref());
    let done = ClipDone {
        encoder: encoded.encoder,
        file: out,
        verify,
        loudness,
        tonemapped,
        notes: encoded.notes,
        ms: ms(),
    };
    env.note(
        &clip.id,
        &format!(
            "ready: {}, {:.1} s, {:.1} MB, {:.2} Mbps, loudness {:?} → {:?} LUFS ({:?}), peak {:?} dBTP{}",
            done.encoder,
            done.ms as f64 / 1000.0,
            done.verify.size_bytes as f64 / 1e6,
            done.verify.bitrate as f64 / 1e6,
            done.loudness.input_i,
            done.loudness.output_i,
            done.loudness.mode,
            done.loudness.true_peak,
            if done.verify.edit_lists { ", edit list" } else { "" }
        ),
    );
    Ok(done)
}
