//! Этапы пайплайна: трейт [`StageRunner`], контекст [`StageCtx`] и заглушки.
//!
//! Каждый этап можно безопасно перезапустить: перед стартом раннер удаляет его выходы
//! ([`StageRunner::outputs`]) и их `*.part`; этап пишет во временные имена и в конце
//! атомарно переименовывает их ([`super::fsio::write_output`]). Возобновления с середины
//! этапа нет.
//!
//! Заметки на будущее:
//! - `facetrack` (этап 8) считается в WebView, а не в Rust. Его раннер будет ждать, пока
//!   фронтенд пришлёт `save_track` по всем клипам: `run` возвращает future, которая может
//!   ждать внешнего сигнала (например, `tokio::sync::Notify`/`watch` в состоянии этапа)
//!   вместе с `ctx.cancel`. Поэтому `run` — future без ограничений по времени, а отмена
//!   приходит через токен.
//! - `render` (этап 6) запустит несколько ffmpeg параллельно под одним `ctx.cancel`
//!   (дочерние токены), у каждого клипа будет свой прогресс.

use std::ffi::OsString;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use super::events::Progress;
use super::fsio::write_output;
use super::log::JobLog;
use super::model::{FailureCode, JobState, Stage};
use crate::pipeline::audio::AudioStage;
use crate::pipeline::highlights::{HighlightDeps, HighlightStage};
use crate::pipeline::probe::ProbeStage;
use crate::pipeline::progress::ProgressParser;
use crate::pipeline::subtitles::{SubtitleDeps, SubtitleStage};
use crate::pipeline::transcribe::{TranscribeDeps, TranscribeStage};
use crate::sidecar::{CancellationToken, Output, Sidecar, SidecarError, Sidecars, SpawnOptions};

/// Ошибка этапа.
#[derive(Debug)]
pub enum StageError {
    /// Сработал токен отмены.
    Cancelled,
    /// Этап не удался. `message` — по-русски, для пользователя (`state.json`);
    /// `detail` — технические подробности для `job.log`.
    Failed {
        message: String,
        detail: Option<String>,
        /// Код для UI (кнопки «Указать файл модели…» и т. п.).
        code: Option<FailureCode>,
    },
}

impl StageError {
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed {
            message: message.into(),
            detail: None,
            code: None,
        }
    }

    pub fn with_detail(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::Failed {
            message: message.into(),
            detail: Some(detail.into()),
            code: None,
        }
    }

    /// Добавить код ошибки (для `Cancelled` ничего не меняет).
    pub fn with_code(self, code: FailureCode) -> Self {
        match self {
            Self::Failed {
                message, detail, ..
            } => Self::Failed {
                message,
                detail,
                code: Some(code),
            },
            other => other,
        }
    }
}

pub type StageFuture<'a> = Pin<Box<dyn Future<Output = Result<(), StageError>> + Send + 'a>>;

/// Этап пайплайна.
///
/// `run` возвращает упакованную future, а не `async fn`: так этапы хранятся как
/// `dyn StageRunner` без крейта `async-trait`.
pub trait StageRunner: Send + Sync {
    fn stage(&self) -> Stage;

    /// Выходы этапа — имена файлов или папок в папке задачи. Удаляются (вместе с
    /// `*.part`) перед запуском этапа, при сбросе с более раннего этапа и при отмене.
    fn outputs(&self) -> Vec<String>;

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a>;
}

/// Всё, что нужно этапу.
pub struct StageCtx {
    pub stage: Stage,
    /// Папка задачи.
    pub dir: PathBuf,
    /// Снимок состояния на момент старта этапа (исходник, опции).
    pub job: JobState,
    pub sidecars: Sidecars,
    pub cancel: CancellationToken,
    pub progress: Progress,
    pub log: Arc<JobLog>,
}

impl StageCtx {
    /// Запустить ffmpeg с `-progress pipe:1` и транслировать прогресс.
    ///
    /// `expected_sec` — ожидаемая длительность выхода (для процента). `on_progress`
    /// вызывается с процентом на каждом блоке; `Err` прерывает процесс с этой ошибкой.
    /// Команда, код возврата, длительность и хвост stderr пишутся в `job.log`.
    /// Ненулевой код возврата → [`StageError::Failed`] с общим текстом
    /// «Не удалось выполнить этап …».
    pub async fn run_ffmpeg(
        &self,
        args: &[OsString],
        expected_sec: f64,
        mut on_progress: impl FnMut(f64) -> Result<(), StageError> + Send,
    ) -> Result<Output, StageError> {
        self.log
            .command(self.stage, Sidecar::Ffmpeg.exe_name(), args);
        let mut proc = self
            .sidecars
            .spawn(
                Sidecar::Ffmpeg,
                args,
                SpawnOptions {
                    timeout: None,
                    cancel: Some(self.cancel.clone()),
                    ..Default::default()
                },
            )
            .map_err(|e| self.sidecar_error(e))?;
        self.log
            .write(Some(self.stage), &format!("pid {}", proc.pid()));

        let mut aborted = None;
        if let Some(mut lines) = proc.stdout_lines() {
            let mut parser = ProgressParser::new();
            while let Some(line) = lines.next_line().await {
                let Some(pct) = parser.feed(&line).and_then(|p| p.percent(expected_sec)) else {
                    continue;
                };
                self.progress.report(pct, None);
                if let Err(e) = on_progress(pct) {
                    aborted = Some(e);
                    break;
                }
            }
        }
        if let Some(err) = aborted {
            let _ = proc.kill().await;
            self.log
                .write(Some(self.stage), "процесс остановлен этапом");
            return Err(err);
        }

        match proc.wait().await {
            Ok(out) => {
                self.log.exit(
                    self.stage,
                    out.status.code(),
                    out.elapsed,
                    &out.stderr_text(),
                );
                if out.success() {
                    Ok(out)
                } else {
                    Err(StageError::failed(format!(
                        "Не удалось выполнить этап «{}». Подробности — в job.log",
                        self.stage.label()
                    )))
                }
            }
            Err(e) => Err(self.sidecar_error(e)),
        }
    }

    /// Ошибка запуска внешней программы → ошибка этапа.
    pub fn sidecar_error(&self, e: SidecarError) -> StageError {
        match e {
            SidecarError::Cancelled { .. } => {
                self.log.write(Some(self.stage), "процесс убит: отмена");
                StageError::Cancelled
            }
            SidecarError::NotFound { sidecar, .. } => StageError::with_detail(
                format!("Не найден {} — переустановите приложение", sidecar.label()),
                e.to_string(),
            ),
            other => StageError::with_detail(
                format!("Не удалось выполнить этап «{}»", self.stage.label()),
                other.to_string(),
            ),
        }
    }
}

/// Настройки заглушек. Читаются из окружения один раз при старте; тесты передают их
/// напрямую (переменные окружения в параллельных тестах мешали бы друг другу).
#[derive(Debug, Clone, PartialEq)]
pub struct StubConfig {
    /// Длительность одного этапа-заглушки (`REELS_STUB_SEC`, по умолчанию 4).
    pub sec: f64,
    /// Только debug: этап, который падает на середине (`REELS_STUB_FAIL=<stage>`).
    pub fail: Option<Stage>,
}

impl Default for StubConfig {
    fn default() -> Self {
        Self {
            sec: 4.0,
            fail: None,
        }
    }
}

impl StubConfig {
    pub fn from_env() -> Self {
        let sec = std::env::var("REELS_STUB_SEC")
            .ok()
            .and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(4.0);
        #[cfg(debug_assertions)]
        let fail = std::env::var("REELS_STUB_FAIL")
            .ok()
            .and_then(|v| Stage::parse(v.trim()));
        #[cfg(not(debug_assertions))]
        let fail = None;
        Self { sec, fail }
    }
}

/// Заглушка этапа: настоящий ffmpeg генерирует тестовый сигнал `sec` секунд и никуда
/// его не пишет (`-f null`), прогресс идёт в событие. Фильтр `realtime` держит
/// генерацию в реальном времени: без него `testsrc2` считается в ~150 раз быстрее, а
/// `-re` с lavfi делает начальный рывок на ~0,5 с. `-stats_period 0.25` — 4 обновления
/// прогресса в секунду. В конце атомарно пишется маркер `stub-<stage>.txt`.
pub struct StubStage {
    stage: Stage,
    cfg: StubConfig,
}

impl StubStage {
    pub fn new(stage: Stage, cfg: StubConfig) -> Self {
        Self { stage, cfg }
    }

    fn marker(&self) -> String {
        format!("stub-{}.txt", self.stage)
    }

    pub fn args(sec: f64) -> Vec<OsString> {
        [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=30,realtime",
            "-t",
            &format!("{sec}"),
            "-f",
            "null",
            "-",
            "-stats_period",
            "0.25",
            "-progress",
            "pipe:1",
            "-nostats",
        ]
        .into_iter()
        .map(OsString::from)
        .collect()
    }
}

impl StageRunner for StubStage {
    fn stage(&self) -> Stage {
        self.stage
    }

    fn outputs(&self) -> Vec<String> {
        vec![self.marker()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            let fail = self.cfg.fail == Some(self.stage);
            let stage = self.stage;
            ctx.run_ffmpeg(&Self::args(self.cfg.sec), self.cfg.sec, |pct| {
                if fail && pct >= 50.0 {
                    Err(StageError::with_detail(
                        format!("Тестовый сбой этапа «{}» (REELS_STUB_FAIL)", stage.label()),
                        format!("REELS_STUB_FAIL={stage}: этап остановлен на {pct:.0} %"),
                    ))
                } else {
                    Ok(())
                }
            })
            .await?;
            write_output(&ctx.dir.join(self.marker()), b"stub\n").map_err(|e| {
                StageError::with_detail("Не удалось записать результат этапа", e.to_string())
            })
        })
    }
}

/// Набор этапов по порядку [`Stage::ALL`].
pub struct Pipeline {
    runners: Vec<Arc<dyn StageRunner>>,
}

impl Pipeline {
    pub fn new(runners: Vec<Arc<dyn StageRunner>>) -> Self {
        assert_eq!(runners.len(), Stage::ALL.len());
        for (r, s) in runners.iter().zip(Stage::ALL) {
            assert_eq!(r.stage(), s, "этапы не по порядку");
        }
        Self { runners }
    }

    /// Пайплайн приложения: настоящие probe, audio, transcribe, highlights и subtitles,
    /// остальные этапы — заглушки.
    pub fn standard(
        cfg: &StubConfig,
        transcribe: TranscribeDeps,
        highlights: HighlightDeps,
        subtitles: SubtitleDeps,
    ) -> Self {
        let mut transcribe = Some(transcribe);
        let mut highlights = Some(highlights);
        let mut subtitles = Some(subtitles);
        Self::new(
            Stage::ALL
                .into_iter()
                .map(|s| match s {
                    Stage::Probe => Arc::new(ProbeStage) as Arc<dyn StageRunner>,
                    Stage::Audio => Arc::new(AudioStage),
                    Stage::Transcribe => Arc::new(TranscribeStage::new(
                        transcribe.take().expect("один этап transcribe"),
                    )),
                    Stage::Highlights => Arc::new(HighlightStage::new(
                        highlights.take().expect("один этап highlights"),
                    )),
                    Stage::Subtitles => Arc::new(SubtitleStage::new(
                        subtitles.take().expect("один этап subtitles"),
                    )),
                    _ => Arc::new(StubStage::new(s, cfg.clone())),
                })
                .collect(),
        )
    }

    /// Настоящий probe, все остальные этапы — заглушки (тесты механики задач).
    #[cfg(test)]
    pub fn probe_and_stubs(cfg: &StubConfig) -> Self {
        Self::new(
            Stage::ALL
                .into_iter()
                .map(|s| match s {
                    Stage::Probe => Arc::new(ProbeStage) as Arc<dyn StageRunner>,
                    _ => Arc::new(StubStage::new(s, cfg.clone())),
                })
                .collect(),
        )
    }

    pub fn get(&self, stage: Stage) -> &Arc<dyn StageRunner> {
        &self.runners[Stage::ALL.iter().position(|s| *s == stage).unwrap_or(0)]
    }
}
