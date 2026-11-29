//! Этап `transcribe`: `audio.wav` → whisper-cli → `whisper.json` (сырой вывод) →
//! слова → `transcript.json`.
//!
//! Порядок:
//! 1. модель — `HwInfo.recommendedModel` (или `REELS_WHISPER_MODEL`); если её нет,
//!    скачивается здесь же (фаза 1 прогресса: «Скачивание модели small — 120 из 465 МБ»);
//! 2. бэкенд — [`backend::choose`]: дискретная видеокарта через Vulkan или процессор;
//! 3. whisper-cli: `-ojf -pp -dtw <пресет> -nfa --vad`; прогресс (фаза 2) — по `-pp` и
//!    по таймкодам сегментов в stdout; сторож — 3 минуты без единой строки;
//! 4. разбор вывода ([`words`]), фильтр «галлюцинаций» ([`filter`]), атомарная запись.
//!
//! Откат на CPU: whisper на GPU упал (ненулевой код, `DeviceLost`/`OutOfMemory`), завис
//! или по stderr видно, что карта не подхватилась (веса модели не в видеопамяти,
//! другое устройство, неверный индекс). Тогда — запись в `job.log`, повторный запуск на
//! CPU с той же моделью и сообщение «Видеокарта недоступна — распознаём на процессоре,
//! это дольше». Для пользователя это не ошибка. Если упавшая карта работала с матричными
//! ядрами, сначала один повтор на ней же без них (`GGML_VK_DISABLE_COOPMAT*`: так
//! падает, например, AMD 780M с KHR_coopmat). Итог запоминается в `whisper-gpu.json`.
//!
//! `-nfa` обязателен: в whisper.cpp v1.9.5 DTW несовместим с flash attention (при обоих
//! включённых DTW молча отключается), а flash attention включён по умолчанию.

pub mod backend;
pub mod filter;
pub mod groq;
pub mod languages;
#[cfg(any(debug_assertions, test))]
pub mod srt;
pub mod stderr;
pub mod words;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::hw::{HwInfo, HwProvider};
use crate::i18n::{models as mm, transcribe as m};
use crate::jobs::fsio::{remove_any, rename_with_retry, write_output};
use crate::jobs::log::{format_args, tail_lines};
use crate::jobs::model::{FailureCode, Stage};
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::models::{
    DownloadEvent, EnsureEvent, ModelError, ModelManager, ModelSpec, human_mb, mib,
};
use crate::pipeline::audio::{AUDIO_FILE, read_source};
use crate::sidecar::{Sidecar, SidecarError, SpawnOptions};
use backend::{
    BREAK_GPU_ENV, BROKEN_DEVICE_INDEX, Backend, FORCE_GPU_ENV, GpuMode, GpuRecord, GpuStateStore,
    cpu_threads, debug_flag, gpu_threads, names_match, record_key,
};
use stderr::{StderrEvent, StderrSummary};
use words::{Word, parse_whisper_json, words_from_whisper};

pub const WHISPER_FILE: &str = "whisper.json";
pub const TRANSCRIPT_FILE: &str = "transcript.json";
/// `-of` без расширения: whisper-cli допишет `.json`.
const WHISPER_TMP_BASE: &str = "whisper.part";
const WHISPER_TMP_FILE: &str = "whisper.part.json";

/// Модель Silero VAD рядом с whisper-cli (`binaries/whisper/`, в установщике `bin/whisper/`).
pub const VAD_MODEL_FILE: &str = "ggml-silero-v6.2.0.bin";

/// Сторож: столько без единой строки в stdout/stderr — процесс завис.
pub const WATCHDOG: Duration = Duration::from_secs(180);

/// `backend` в `transcript.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Vulkan,
    Cpu,
    /// «Турбо»: Groq `whisper-large-v3-turbo` в облаке (этап 10).
    Groq,
}

/// `transcript.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub language: String,
    pub duration: f64,
    pub model: String,
    pub backend: BackendKind,
    pub words: Vec<Word>,
    /// Этап 10: почему «Турбо» не сработал и речь распознана на компьютере (язык задачи).
    #[serde(
        default,
        rename = "fallbackReason",
        skip_serializing_if = "Option::is_none"
    )]
    pub fallback_reason: Option<String>,
}

/// Зависимости этапа (подменяются в тестах).
pub struct TranscribeDeps {
    pub hw: Arc<dyn HwProvider>,
    pub models: Arc<ModelManager>,
    pub gpu_state: GpuStateStore,
    pub watchdog: Duration,
    /// Silero VAD (если файл модели на месте).
    pub use_vad: bool,
    /// Только debug (`REELS_WHISPER_GPU=1`): GPU даже на встроенной графике.
    pub force_gpu: bool,
    /// Только debug (`REELS_WHISPER_BREAK_GPU=1`): заведомо неверное устройство.
    pub break_gpu: bool,
    /// «Турбо» (Groq); `None` — недоступен (откат «нет ключа»).
    pub turbo: Option<groq::TurboDeps>,
}

impl TranscribeDeps {
    /// Отладочные флаги из окружения (в release — всегда выключены).
    pub fn debug_flags_from_env() -> (bool, bool) {
        (debug_flag(FORCE_GPU_ENV), debug_flag(BREAK_GPU_ENV))
    }
}

pub struct TranscribeStage {
    deps: TranscribeDeps,
}

impl TranscribeStage {
    pub fn new(deps: TranscribeDeps) -> Self {
        Self { deps }
    }
}

/// На чём запускать whisper-cli.
#[derive(Debug, Clone)]
enum Device {
    Gpu {
        index: u32,
        name: String,
        no_coopmat: bool,
    },
    Cpu,
}

/// Аргументы whisper-cli (каждый флаг сверен с `whisper-cli --help` v1.9.5).
pub struct WhisperArgs<'a> {
    pub model: &'a Path,
    pub wav: &'a Path,
    /// Путь без расширения.
    pub out_base: &'a Path,
    pub language: &'a str,
    pub threads: usize,
    pub dtw: &'a str,
    pub vad_model: Option<&'a Path>,
    pub gpu: bool,
}

pub fn whisper_args(a: &WhisperArgs) -> Vec<OsString> {
    let mut v: Vec<OsString> = Vec::new();
    let mut push = |x: &OsStr| v.push(x.to_owned());
    push("-m".as_ref());
    push(a.model.as_os_str());
    push("-f".as_ref());
    push(a.wav.as_os_str());
    push("-l".as_ref());
    push(a.language.as_ref());
    push("-t".as_ref());
    push(a.threads.max(1).to_string().as_ref());
    push("-ojf".as_ref());
    push("-of".as_ref());
    push(a.out_base.as_os_str());
    push("-pp".as_ref());
    push("-dtw".as_ref());
    push(a.dtw.as_ref());
    push("-nfa".as_ref());
    if let Some(vad) = a.vad_model {
        push("--vad".as_ref());
        push("-vm".as_ref());
        push(vad.as_os_str());
    }
    if !a.gpu {
        push("-ng".as_ref());
    }
    v
}

/// Окружение whisper-cli для устройства.
fn device_env(device: &Device) -> Vec<(OsString, OsString)> {
    match device {
        Device::Cpu => Vec::new(),
        Device::Gpu {
            index, no_coopmat, ..
        } => {
            let mut env = vec![("GGML_VK_VISIBLE_DEVICES".into(), index.to_string().into())];
            if *no_coopmat {
                env.push(("GGML_VK_DISABLE_COOPMAT".into(), "1".into()));
                env.push(("GGML_VK_DISABLE_COOPMAT2".into(), "1".into()));
            }
            env
        }
    }
}

/// `[00:01:02.340 --> 00:01:05.120]  текст` → конец сегмента, с.
pub fn segment_end_from_stdout(line: &str) -> Option<f64> {
    let inner = line.trim_start().strip_prefix('[')?;
    let (_, rest) = inner.split_once("-->")?;
    let end = rest.trim_start().split(']').next()?.trim();
    let mut parts = end.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    let h: f64 = h.parse().ok()?;
    let m: f64 = m.parse().ok()?;
    let s: f64 = s.replace(',', ".").parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// Удачный запуск.
struct RunOk {
    summary: StderrSummary,
    elapsed: Duration,
}

/// Неудачный запуск.
enum RunErr {
    Cancelled,
    /// Проблема GPU — повод откатиться на CPU. `crashed` — процесс упал сам (а не мы
    /// остановили его, увидев чужое устройство или CPU).
    Gpu {
        reason: String,
        summary: Box<StderrSummary>,
        crashed: bool,
    },
    Failed(StageError),
}

fn model_error(e: ModelError, l: crate::i18n::Lang) -> StageError {
    let text = e.message(l);
    match e {
        ModelError::Cancelled => StageError::Cancelled,
        ModelError::Download(d) => {
            StageError::with_detail(text, d).with_code(FailureCode::ModelDownload)
        }
        ModelError::Corrupt(d) => {
            StageError::with_detail(text, d).with_code(FailureCode::ModelCorrupt)
        }
        ModelError::DiskFull { .. } => StageError::failed(text).with_code(FailureCode::DiskFull),
        other => StageError::with_detail(text, format!("{other:?}")),
    }
}

fn exit_code_text(code: Option<i32>) -> String {
    match code {
        Some(c) if !(0..=0xFFFF).contains(&c) => format!("0x{:08X}", c as u32),
        Some(c) => c.to_string(),
        None => "none".into(),
    }
}

impl TranscribeStage {
    /// Фаза 1: найти модель или скачать.
    async fn ensure_model(
        &self,
        ctx: &StageCtx,
        spec: &'static ModelSpec,
    ) -> Result<PathBuf, StageError> {
        let models = &self.deps.models;
        if models.installed(spec) && models.verified(spec) {
            ctx.log.write(
                Some(Stage::Transcribe),
                &format!(
                    "model {} is in place: {}",
                    spec.id,
                    models.path(spec).display()
                ),
            );
            return Ok(models.path(spec));
        }
        let started = Instant::now();
        let verifying = AtomicBool::new(false);
        let l = ctx.lang();
        let total_mb = human_mb(l, spec.size);
        let on_event = |e: EnsureEvent| match e {
            EnsureEvent::Waiting => ctx
                .progress
                .report(0.0, Some(&mm::waiting_other_download(l))),
            EnsureEvent::Download(DownloadEvent::Started { host, from }) => ctx.log.write(
                Some(Stage::Transcribe),
                &format!(
                    "downloading model {} from {host}, from byte {from}",
                    spec.id
                ),
            ),
            EnsureEvent::Download(DownloadEvent::Retry { attempt, error }) => ctx.log.write(
                Some(Stage::Transcribe),
                &format!("download: attempt {attempt} after error: {error}"),
            ),
            EnsureEvent::Download(DownloadEvent::Progress { done, total }) => {
                let pct = done as f64 * 100.0 / total.max(1) as f64;
                let msg = mm::downloading(l, spec.id, &mib(done).to_string(), &total_mb);
                ctx.progress.report(pct.min(99.9), Some(&msg));
            }
            EnsureEvent::Verifying { done, total } => {
                if !verifying.swap(true, Ordering::Relaxed) {
                    ctx.progress.new_phase();
                }
                let pct = done as f64 * 100.0 / total.max(1) as f64;
                ctx.progress
                    .report(pct.min(99.9), Some(&mm::verifying(l, spec.id)));
            }
        };
        ctx.progress
            .report(0.0, Some(&mm::downloading(l, spec.id, "0", &total_mb)));
        // Общая загрузка: если модель уже качается (из мастера или настроек), подхватываем её.
        let path = models
            .ensure_shared(spec, &ctx.cancel, &on_event)
            .await
            .map_err(|e| model_error(e, l))?;
        ctx.log.write(
            Some(Stage::Transcribe),
            &format!(
                "model {} ready in {:.1} s: {}",
                spec.id,
                started.elapsed().as_secs_f64(),
                path.display()
            ),
        );
        ctx.progress.new_phase();
        Ok(path)
    }

    /// Один запуск whisper-cli.
    #[allow(clippy::too_many_arguments)]
    async fn run_whisper(
        &self,
        ctx: &StageCtx,
        spec: &ModelSpec,
        model: &Path,
        device: &Device,
        threads: usize,
        vad_model: Option<&Path>,
        duration: f64,
        message: &str,
    ) -> Result<RunOk, RunErr> {
        let tmp = ctx.dir.join(WHISPER_TMP_FILE);
        let _ = remove_any(&tmp);
        let gpu = matches!(device, Device::Gpu { .. });
        let args = whisper_args(&WhisperArgs {
            model,
            wav: &ctx.dir.join(AUDIO_FILE),
            out_base: &ctx.dir.join(WHISPER_TMP_BASE),
            language: &ctx.job.options.language,
            threads,
            dtw: spec.dtw,
            vad_model,
            gpu,
        });
        let env = device_env(device);
        let env_text: String = env
            .iter()
            .map(|(k, v)| format!("{}={} ", k.to_string_lossy(), v.to_string_lossy()))
            .collect();
        ctx.log.write(
            Some(Stage::Transcribe),
            &format!(
                "$ {env_text}{} {}",
                Sidecar::WhisperCli.exe_name(),
                format_args(&args)
            ),
        );

        let mut proc = ctx
            .sidecars
            .spawn(
                Sidecar::WhisperCli,
                &args,
                SpawnOptions {
                    timeout: None,
                    cancel: Some(ctx.cancel.clone()),
                    env,
                    ..Default::default()
                },
            )
            .map_err(|e| RunErr::Failed(ctx.sidecar_error(e)))?;
        ctx.log
            .write(Some(Stage::Transcribe), &format!("pid {}", proc.pid()));
        ctx.progress.report(0.0, Some(message));

        let mut out = proc.stdout_lines();
        let mut err = proc.stderr_lines();
        let mut out_done = out.is_none();
        let mut err_done = false;
        let mut summary = StderrSummary::default();
        let mut pct = 0.0f64;
        let mut problem: Option<String> = None;
        let mut hung = false;
        let mut deadline = tokio::time::Instant::now() + self.deps.watchdog;
        let expected_name = match device {
            Device::Gpu { name, .. } => Some(name.clone()),
            Device::Cpu => None,
        };

        while !(out_done && err_done) {
            tokio::select! {
                line = async { out.as_mut().expect("stdout").next_line().await }, if !out_done => {
                    match line {
                        Some(line) => {
                            deadline = tokio::time::Instant::now() + self.deps.watchdog;
                            if let Some(end) = segment_end_from_stdout(&line)
                                && duration > 0.0
                            {
                                pct = pct.max((end / duration * 100.0).min(99.0));
                                ctx.progress.report(pct, Some(message));
                            }
                        }
                        None => out_done = true,
                    }
                }
                line = err.next_line(), if !err_done => {
                    let Some(line) = line else {
                        err_done = true;
                        continue;
                    };
                    deadline = tokio::time::Instant::now() + self.deps.watchdog;
                    let Some(event) = stderr::parse_line(&line) else {
                        continue;
                    };
                    match &event {
                        StderrEvent::Progress(p) => {
                            pct = pct.max((*p as f64).min(99.0));
                            ctx.progress.report(pct, Some(message));
                        }
                        StderrEvent::VkDevice { name, .. } if gpu => {
                            if let Some(want) = &expected_name
                                && !names_match(want, name)
                            {
                                problem = Some(format!(
                                    "ggml picked another device: \"{name}\" instead of \"{want}\""
                                ));
                            }
                        }
                        StderrEvent::InvalidDevice if gpu => {
                            problem = Some("invalid Vulkan device index".into());
                        }
                        StderrEvent::ModelBuffer(b) if gpu && !b.starts_with("Vulkan") => {
                            problem = Some(format!(
                                "the GPU wasn't used: the model was loaded into {b}"
                            ));
                        }
                        StderrEvent::DeviceError(e) if gpu => {
                            problem = Some(format!("device failure: {e}"));
                        }
                        _ => {}
                    }
                    summary.feed(event);
                    if problem.is_some() {
                        break;
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    hung = true;
                    break;
                }
            }
        }

        if problem.is_some() || hung {
            let _ = proc.kill().await;
            let out = proc.wait().await;
            if let Ok(o) = &out {
                ctx.log.exit(
                    Stage::Transcribe,
                    o.status.code(),
                    o.elapsed,
                    &o.stderr_text(),
                );
            }
            if ctx.cancel.is_cancelled() {
                return Err(RunErr::Cancelled);
            }
            let secs = self.deps.watchdog.as_secs();
            let reason = problem.unwrap_or_else(|| format!("no output for {secs} s — hung"));
            ctx.log.write(
                Some(Stage::Transcribe),
                &format!("whisper-cli stopped: {reason}"),
            );
            return Err(if gpu {
                RunErr::Gpu {
                    reason,
                    summary: Box::new(summary),
                    crashed: false,
                }
            } else {
                RunErr::Failed(StageError::with_detail(m::hung(ctx.lang()), reason))
            });
        }

        let output = match proc.wait().await {
            Ok(o) => o,
            Err(SidecarError::Cancelled { .. }) => {
                ctx.log
                    .write(Some(Stage::Transcribe), "process killed: cancelled");
                return Err(RunErr::Cancelled);
            }
            Err(e) => return Err(RunErr::Failed(ctx.sidecar_error(e))),
        };
        if ctx.cancel.is_cancelled() {
            return Err(RunErr::Cancelled);
        }
        let stderr_text = output.stderr_text();
        ctx.log.exit(
            Stage::Transcribe,
            output.status.code(),
            output.elapsed,
            &stderr_text,
        );
        if !output.success() {
            let reason = format!(
                "whisper-cli exited with code {}",
                exit_code_text(output.status.code())
            );
            return Err(if gpu {
                RunErr::Gpu {
                    reason,
                    summary: Box::new(summary),
                    crashed: true,
                }
            } else {
                RunErr::Failed(StageError::with_detail(
                    m::failed(ctx.lang()),
                    format!("{reason}\n{}", tail_lines(&stderr_text, 20)),
                ))
            });
        }
        if gpu && summary.model_on_cpu() != Some(false) {
            return Err(RunErr::Gpu {
                reason: "the GPU wasn't used (no model load into Vulkan)".into(),
                summary: Box::new(summary),
                crashed: false,
            });
        }
        if summary.dtw_disabled {
            ctx.log.write(
                Some(Stage::Transcribe),
                "warning: DTW disabled (flash attention) — word timestamps are coarser",
            );
        }
        if !tmp.is_file() {
            return Err(RunErr::Failed(StageError::with_detail(
                m::failed(ctx.lang()),
                format!("whisper-cli didn't write {WHISPER_TMP_FILE}"),
            )));
        }
        rename_with_retry(&tmp, &ctx.dir.join(WHISPER_FILE)).map_err(|e| {
            RunErr::Failed(StageError::with_detail(
                m::save_failed(ctx.lang()),
                e.to_string(),
            ))
        })?;
        Ok(RunOk {
            summary,
            elapsed: output.elapsed,
        })
    }

    fn save_gpu_record(&self, ctx: &StageCtx, key: &str, mode: GpuMode, reason: &str) {
        let record = GpuRecord {
            key: key.to_owned(),
            mode,
            reason: reason.to_owned(),
            at_ms: crate::jobs::clock::now_ms(),
        };
        let res = self.deps.gpu_state.save(&record);
        ctx.log.write(
            Some(Stage::Transcribe),
            &match res {
                Ok(()) => format!(
                    "written to {}: {mode:?} ({reason})",
                    backend::GPU_STATE_FILE
                ),
                Err(e) => format!("couldn't write {}: {e}", backend::GPU_STATE_FILE),
            },
        );
    }

    /// Фаза 2: распознавание с откатом на CPU. Возвращает запуск, бэкенд и устройство.
    #[allow(clippy::too_many_arguments)]
    async fn recognize(
        &self,
        ctx: &StageCtx,
        hw: &HwInfo,
        spec: &'static ModelSpec,
        model: &Path,
        plan: Backend,
        gpu_key: &str,
        vad: Option<&Path>,
        duration: f64,
    ) -> Result<(RunOk, BackendKind, String), StageError> {
        let cpu_device = format!("CPU ({})", hw.cpu.name);
        let run_cpu = |message: String| {
            let cpu_device = cpu_device.clone();
            async move {
                match self
                    .run_whisper(
                        ctx,
                        spec,
                        model,
                        &Device::Cpu,
                        cpu_threads(hw),
                        vad,
                        duration,
                        &message,
                    )
                    .await
                {
                    Ok(r) => Ok((r, BackendKind::Cpu, cpu_device)),
                    Err(RunErr::Cancelled) => Err(StageError::Cancelled),
                    Err(RunErr::Failed(e)) => Err(e),
                    Err(RunErr::Gpu { reason, .. }) => {
                        Err(StageError::with_detail(m::failed(ctx.lang()), reason))
                    }
                }
            }
        };

        let (device, no_coopmat) = match plan {
            Backend::Cpu { .. } => {
                return run_cpu(m::on_cpu(ctx.lang())).await;
            }
            Backend::Gpu {
                device, no_coopmat, ..
            } => (device, no_coopmat),
        };
        let index = if self.deps.break_gpu {
            ctx.log.write(
                Some(Stage::Transcribe),
                &format!("{BREAK_GPU_ENV}=1: device index {BROKEN_DEVICE_INDEX}"),
            );
            BROKEN_DEVICE_INDEX
        } else {
            device.index
        };
        let gpu_message = m::on_device(ctx.lang(), &device.name);
        let attempt = |no_coopmat: bool| {
            let dev = Device::Gpu {
                index,
                name: device.name.clone(),
                no_coopmat,
            };
            let msg = gpu_message.clone();
            async move {
                self.run_whisper(ctx, spec, model, &dev, gpu_threads(hw), vad, duration, &msg)
                    .await
            }
        };

        let mut reason = match attempt(no_coopmat).await {
            Ok(r) => return Ok((r, BackendKind::Vulkan, device.name.clone())),
            Err(RunErr::Cancelled) => return Err(StageError::Cancelled),
            Err(RunErr::Failed(e)) => return Err(e),
            Err(RunErr::Gpu {
                reason,
                summary,
                crashed,
            }) => {
                let coop = summary
                    .matrix_cores()
                    .is_some_and(|m| !m.eq_ignore_ascii_case("none"));
                if !(crashed && coop && !no_coopmat) {
                    reason
                } else {
                    ctx.log.write(
                        Some(Stage::Transcribe),
                        &format!(
                            "GPU crashed ({reason}) with matrix cores {} — retrying without them",
                            summary.matrix_cores().unwrap_or("?")
                        ),
                    );
                    ctx.progress.new_phase();
                    match attempt(true).await {
                        Ok(r) => {
                            self.save_gpu_record(ctx, gpu_key, GpuMode::NoCoopmat, &reason);
                            return Ok((r, BackendKind::Vulkan, device.name.clone()));
                        }
                        Err(RunErr::Cancelled) => return Err(StageError::Cancelled),
                        Err(RunErr::Failed(e)) => return Err(e),
                        Err(RunErr::Gpu { reason: r2, .. }) => {
                            format!("{reason}; without matrix cores: {r2}")
                        }
                    }
                }
            }
        };
        if reason.is_empty() {
            reason = "unknown reason".into();
        }
        ctx.log.write(
            Some(Stage::Transcribe),
            &format!("fallback to CPU: {reason}"),
        );
        self.save_gpu_record(ctx, gpu_key, GpuMode::Cpu, &reason);
        ctx.progress.new_phase();
        run_cpu(m::gpu_fallback(ctx.lang())).await
    }
}

impl StageRunner for TranscribeStage {
    fn stage(&self) -> Stage {
        Stage::Transcribe
    }

    fn outputs(&self) -> Vec<String> {
        vec![
            WHISPER_FILE.into(),
            TRANSCRIPT_FILE.into(),
            groq::RAW_FILE.into(),
            groq::TURBO_DIR.into(),
        ]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            // Недописанный вывод прошлого запуска (он не в outputs: имя задаёт whisper-cli).
            let tmp = ctx.dir.join(WHISPER_TMP_FILE);
            let _ = remove_any(&tmp);
            let result = self.run_inner(ctx).await;
            let _ = remove_any(&tmp);
            result
        })
    }
}

impl TranscribeStage {
    /// «Турбо». `Ok(None)` — готово, `transcript.json` записан; `Ok(Some(причина))` —
    /// распознавать локально.
    async fn turbo(&self, ctx: &StageCtx, duration: f64) -> Result<Option<String>, StageError> {
        let l = ctx.lang();
        let log = |text: &str| ctx.log.write(Some(Stage::Transcribe), text);
        let started = Instant::now();
        let outcome = match &self.deps.turbo {
            Some(t) => groq::run(ctx, t, duration).await,
            None => groq::Outcome::Fallback {
                why: crate::i18n::transcribe::TurboWhy::NoKey,
                detail: "turbo isn't configured".into(),
            },
        };
        match outcome {
            groq::Outcome::Cancelled => Err(StageError::Cancelled),
            groq::Outcome::Fallback { why, detail } => {
                let reason = crate::i18n::transcribe::turbo_fallback(l, why);
                log(&format!(
                    "turbo: fallback to local recognition after {:.1} s — {why:?}: {detail}",
                    started.elapsed().as_secs_f64()
                ));
                Ok(Some(reason))
            }
            groq::Outcome::Done {
                words,
                language,
                parts,
                bytes,
            } => {
                let auto = ctx.job.options.language.trim().eq_ignore_ascii_case("auto");
                let language = if auto {
                    language.unwrap_or_else(|| "auto".into())
                } else {
                    ctx.job.options.language.trim().to_owned()
                };
                log(&format!(
                    "result: model {} (Groq), language {language}, audio {duration:.1} s, \
                     recognition {:.1} s, parts {parts}, sent {bytes} bytes, words {}",
                    groq::MODEL_ID,
                    started.elapsed().as_secs_f64(),
                    words.len()
                ));
                let transcript = Transcript {
                    language,
                    duration: (duration * 1000.0).round() / 1000.0,
                    model: groq::MODEL_ID.to_owned(),
                    backend: BackendKind::Groq,
                    words,
                    fallback_reason: None,
                };
                let json = serde_json::to_vec_pretty(&transcript).map_err(|e| {
                    StageError::with_detail(m::transcript_save_failed(l), e.to_string())
                })?;
                write_output(&ctx.dir.join(TRANSCRIPT_FILE), &json).map_err(|e| {
                    StageError::with_detail(m::transcript_save_failed(l), e.to_string())
                })?;
                ctx.progress.report(100.0, Some(&m::turbo_parsing(l)));
                Ok(None)
            }
        }
    }

    async fn run_inner(&self, ctx: &StageCtx) -> Result<(), StageError> {
        let log = |text: &str| ctx.log.write(Some(Stage::Transcribe), text);
        let source = read_source(&ctx.dir, ctx.lang())?;
        let duration = source.duration_sec;
        if !ctx.dir.join(AUDIO_FILE).is_file() {
            return Err(StageError::failed(m::no_audio_file(ctx.lang())));
        }

        // «Турбо»: Groq в облаке; любой сбой — локально, с причиной в transcript.json.
        let mut fallback_reason = None;
        if ctx.job.options.transcription == crate::settings::TranscriptionMode::Turbo {
            match self.turbo(ctx, duration).await? {
                Some(reason) => {
                    fallback_reason = Some(reason);
                    let _ = remove_any(&ctx.dir.join(groq::TURBO_DIR));
                    ctx.progress.new_phase();
                }
                None => return Ok(()),
            }
        }

        let (hw, hw_key) = self.deps.hw.hw().await;
        let spec = self.deps.models.choose(&hw.recommended_model);
        // Модель нужна этой задаче: удалить её и отменить её загрузку из настроек нельзя.
        let _in_use = self.deps.models.mark_in_use(spec);
        log(&format!(
            "model {} (recommended {}: {})",
            spec.id, hw.recommended_model, hw.model_reason
        ));
        let model = self.ensure_model(ctx, spec).await?;

        let gpu_key = record_key(&hw_key, spec.id);
        let record = self.deps.gpu_state.load(&gpu_key);
        let plan = backend::choose(&hw, record.as_ref(), self.deps.force_gpu);
        match &plan {
            Backend::Gpu {
                device,
                matched,
                no_coopmat,
            } => log(&format!(
                "backend: Vulkan, device {} \"{}\" (matched by {}){}",
                device.index,
                device.name,
                matched.label(),
                if *no_coopmat {
                    ", without matrix cores"
                } else {
                    ""
                }
            )),
            Backend::Cpu { reason } => log(&format!("backend: CPU — {reason}")),
        }

        let vad_path = ctx.sidecars.dir(Sidecar::WhisperCli).join(VAD_MODEL_FILE);
        let vad = if !self.deps.use_vad {
            None
        } else if vad_path.is_file() {
            Some(vad_path.as_path())
        } else {
            log(&format!(
                "no VAD model ({}) — without VAD; run scripts/build-whisper.ps1",
                vad_path.display()
            ));
            None
        };

        let started = Instant::now();
        let (run, backend_kind, device_name) = self
            .recognize(ctx, &hw, spec, &model, plan, &gpu_key, vad, duration)
            .await?;
        let elapsed = started.elapsed().as_secs_f64();

        let raw_text = std::fs::read_to_string(ctx.dir.join(WHISPER_FILE))
            .map_err(|e| StageError::with_detail(m::read_failed(ctx.lang()), e.to_string()))?;
        let raw = parse_whisper_json(&raw_text)
            .map_err(|e| StageError::with_detail(m::parse_failed(ctx.lang()), e))?;
        let vad_segments = if vad.is_some() {
            &run.summary.vad[..]
        } else {
            &[]
        };
        let parsed = words_from_whisper(&raw, vad_segments, duration);
        for line in parsed.filter.log_lines() {
            log(&line);
        }

        let auto = ctx.job.options.language.trim().eq_ignore_ascii_case("auto");
        let language = if auto {
            parsed
                .language
                .clone()
                .or_else(|| run.summary.language.as_ref().map(|l| l.0.clone()))
                .unwrap_or_else(|| "auto".into())
        } else {
            ctx.job.options.language.trim().to_owned()
        };
        let lang_p = run
            .summary
            .language
            .as_ref()
            .map(|(_, p)| format!(" (probability {p:.3})"))
            .unwrap_or_default();
        let rtf = if duration > 0.0 {
            elapsed / duration
        } else {
            0.0
        };
        log(&format!(
            "result: model {}, backend {:?}, device \"{device_name}\", language {language}{lang_p}, \
             audio {duration:.1} s, recognition {elapsed:.1} s (whisper-cli {:.1} s), RTF {rtf:.3}, \
             words {}, removed by the filter {}",
            spec.id,
            backend_kind,
            run.elapsed.as_secs_f64(),
            parsed.words.len(),
            parsed.filter.removed.len()
        ));

        if parsed.words.is_empty() {
            return Err(StageError::failed(m::no_speech(ctx.lang())));
        }
        let transcript = Transcript {
            language,
            duration: (duration * 1000.0).round() / 1000.0,
            model: spec.id.to_owned(),
            backend: backend_kind,
            words: parsed.words,
            fallback_reason,
        };
        let json = serde_json::to_vec_pretty(&transcript).map_err(|e| {
            StageError::with_detail(m::transcript_save_failed(ctx.lang()), e.to_string())
        })?;
        write_output(&ctx.dir.join(TRANSCRIPT_FILE), &json).map_err(|e| {
            StageError::with_detail(m::transcript_save_failed(ctx.lang()), e.to_string())
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
