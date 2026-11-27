//! Этапы пайплайна: трейт [`StageRunner`], контекст [`StageCtx`] и заглушки.
//!
//! Каждый этап можно безопасно перезапустить: перед стартом раннер удаляет его выходы
//! ([`StageRunner::outputs`]) и их `*.part`; этап пишет во временные имена и в конце
//! атомарно переименовывает их ([`super::fsio::write_output`]). Возобновления с середины
//! этапа нет.
//!
//! Заметки на будущее:
//! - `facetrack` (этап 8): детекция лиц идёт в WebView, раннер ждёт ответы фронтенда
//!   (`pipeline::facetrack::source`) вместе с `ctx.cancel` и таймаутом; `run` — future без
//!   ограничений по времени, отмена приходит через токен.
//! - `render` (этап 6) запустит несколько ffmpeg параллельно под одним `ctx.cancel`
//!   (дочерние токены), у каждого клипа будет свой прогресс.

use std::ffi::OsString;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use super::events::Progress;
use super::ffmpeg_run::{FfmpegError, FfmpegRun};
#[cfg(test)]
use super::fsio::write_output;
use super::log::JobLog;
use super::model::{FailureCode, JobState, Stage};
use crate::pipeline::audio::AudioStage;
use crate::pipeline::facetrack::stage::{FacetrackDeps, FacetrackStage};
use crate::pipeline::highlights::{HighlightDeps, HighlightStage};
use crate::pipeline::probe::ProbeStage;
use crate::pipeline::render::{RenderDeps, RenderStage};
use crate::pipeline::subtitles::{SubtitleDeps, SubtitleStage};
use crate::pipeline::transcribe::{TranscribeDeps, TranscribeStage};
use crate::sidecar::{CancellationToken, Output, SidecarError, Sidecars};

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
    /// Язык текстов задачи (ошибки, предупреждения, `reason` клипов).
    pub fn lang(&self) -> crate::i18n::Lang {
        self.job.options.ui_language
    }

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
        let run = FfmpegRun {
            sidecars: &self.sidecars,
            log: &self.log,
            stage: self.stage.into(),
            tag: None,
            cancel: self.cancel.clone(),
            stall: None,
            low_priority: false,
        };
        let res = run
            .run(args, expected_sec, |pct| {
                self.progress.report(pct, None);
                on_progress(pct)
            })
            .await;
        match res {
            Ok(out) => Ok(out),
            Err(FfmpegError::Cancelled) => Err(StageError::Cancelled),
            Err(FfmpegError::Aborted(e)) => Err(e),
            Err(FfmpegError::Sidecar(e)) => Err(self.sidecar_error(e)),
            Err(FfmpegError::Exit(_) | FfmpegError::Stalled { .. }) => Err(StageError::failed(
                crate::i18n::jobs::stage_failed_see_log(self.lang(), self.stage),
            )),
        }
    }

    /// Ошибка запуска внешней программы → ошибка этапа.
    pub fn sidecar_error(&self, e: SidecarError) -> StageError {
        match e {
            SidecarError::Cancelled { .. } => {
                self.log
                    .write(Some(self.stage), "process killed: cancelled");
                StageError::Cancelled
            }
            SidecarError::NotFound { sidecar, .. } => StageError::with_detail(
                crate::i18n::jobs::program_missing(self.lang(), sidecar.label()),
                e.to_string(),
            ),
            other => StageError::with_detail(
                crate::i18n::jobs::stage_failed(self.lang(), self.stage),
                other.to_string(),
            ),
        }
    }
}

/// Настройки заглушек (только тесты механики задач).
#[cfg(test)]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StubConfig {
    /// Длительность одного этапа-заглушки. `None` (по умолчанию) — заглушка проходит
    /// мгновенно: только пишет маркер, без ffmpeg.
    pub sec: Option<f64>,
    /// Этап, который падает на середине.
    pub fail: Option<Stage>,
}

/// Заглушка этапа. Без `sec` — мгновенно пишет маркер (так `facetrack` проходит в
/// обычной работе до этапа 8). С `sec` настоящий ffmpeg генерирует тестовый сигнал
/// `sec` секунд и никуда его не пишет (`-f null`), прогресс идёт в событие. Фильтр `realtime` держит
/// генерацию в реальном времени: без него `testsrc2` считается в ~150 раз быстрее, а
/// `-re` с lavfi делает начальный рывок на ~0,5 с. `-stats_period 0.25` — 4 обновления
/// прогресса в секунду. В конце атомарно пишется маркер `stub-<stage>.txt`.
#[cfg(test)]
pub struct StubStage {
    stage: Stage,
    cfg: StubConfig,
}

#[cfg(test)]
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

#[cfg(test)]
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
            let Some(sec) = self.cfg.sec else {
                if fail {
                    return Err(StageError::with_detail(
                        crate::i18n::jobs::stub_failure(crate::i18n::Lang::Ru, stage),
                        format!("REELS_STUB_FAIL={stage}"),
                    ));
                }
                return write_output(&ctx.dir.join(self.marker()), b"stub\n").map_err(|e| {
                    StageError::with_detail("Не удалось записать результат этапа", e.to_string())
                });
            };
            ctx.run_ffmpeg(&Self::args(sec), sec, |pct| {
                if fail && pct >= 50.0 {
                    Err(StageError::with_detail(
                        crate::i18n::jobs::stub_failure(crate::i18n::Lang::Ru, stage),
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
            assert_eq!(r.stage(), s, "stages out of order");
        }
        Self { runners }
    }

    /// Пайплайн приложения: все этапы настоящие (заглушки — только в тестах механики).
    pub fn standard(
        transcribe: TranscribeDeps,
        highlights: HighlightDeps,
        facetrack: FacetrackDeps,
        subtitles: SubtitleDeps,
        render: RenderDeps,
    ) -> Self {
        let mut transcribe = Some(transcribe);
        let mut highlights = Some(highlights);
        let mut facetrack = Some(facetrack);
        let mut subtitles = Some(subtitles);
        let mut render = Some(render);
        Self::new(
            Stage::ALL
                .into_iter()
                .map(|s| match s {
                    Stage::Probe => Arc::new(ProbeStage) as Arc<dyn StageRunner>,
                    Stage::Audio => Arc::new(AudioStage),
                    Stage::Transcribe => Arc::new(TranscribeStage::new(
                        transcribe.take().expect("one transcribe stage"),
                    )),
                    Stage::Highlights => Arc::new(HighlightStage::new(
                        highlights.take().expect("one highlights stage"),
                    )),
                    Stage::Facetrack => Arc::new(FacetrackStage::new(
                        facetrack.take().expect("one facetrack stage"),
                    )),
                    Stage::Subtitles => Arc::new(SubtitleStage::new(
                        subtitles.take().expect("one subtitles stage"),
                    )),
                    Stage::Render => {
                        Arc::new(RenderStage::new(render.take().expect("one render stage")))
                    }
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
