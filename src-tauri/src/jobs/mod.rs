//! Задачи обработки: создание, состояние (`state.json`), запуск и отмена пайплайна,
//! события `job://state` и `job://progress`.
//!
//! Папка задачи — `<app_local_data_dir>/jobs/<jobId>/` (`%LOCALAPPDATA%`: wav и кадры
//! весят сотни МБ, им не место в Roaming):
//! ```text
//! state.json   состояние (пишет только JobManager)
//! source.json  SourceInfo исходника (этап probe)
//! job.log      лог задачи
//! ...          выходы этапов
//! ```
//!
//! Правила (согласованы на этапе 2):
//! - одновременно обрабатывается одна задача; `create_job` можно вызывать всегда;
//! - `run_pipeline` возвращается сразу после старта, дальше всё идёт событиями;
//! - отмена убивает процессы этапа, этап → `pending`, задача → `cancelled`;
//! - закрытие окна во время обработки → то же, но `interrupted`;
//! - после падения приложения задачи `running` при старте становятся `interrupted`;
//! - после успешного `render` в этом же запуске ролики копируются в папку пользователя
//!   (экспорт, [`crate::export`]): задача остаётся `running` (все этапы `done`), прогресс
//!   идёт событием со `stage: "export"`; ошибка или отмена копирования не делает задачу
//!   `error`/`cancelled` — она `done`, итог в `export.json`;
//! - пока задача идёт, Windows не уходит в сон ([`crate::power`]);
//! - `job.log` начинается сведениями о системе и опциях и кончается итогом запуска.

pub mod clock;
pub mod events;
pub mod ffmpeg_run;
pub mod fsio;
pub mod log;
pub mod model;
pub mod result;
pub mod stages;
pub mod store;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use crate::export::manifest::ExportInfo;
use crate::export::{ExportConfig, ExportRequest};
use crate::power::{KeepAwake, NoKeepAwake};
use crate::sidecar::{CancellationToken, Sidecars};
use events::{JobEvents, Progress, ProgressStage};
use fsio::{PART_SUFFIX, remove_any};
use log::JobLog;
use model::{JobOptions, JobState, JobStatus, Stage, StopReason};
use stages::{Pipeline, StageCtx, StageError};
use store::{JobStore, source_problem};

/// Сведения о системе для начала `job.log` (версия, ОС, железо, энкодер, модель).
pub trait RunInfo: Send + Sync {
    fn header<'a>(
        &'a self,
        job: &'a JobState,
    ) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + 'a>>;
}

/// Настройки экспорта; вызывается перед каждым экспортом (отладочные переменные
/// окружения действуют без перезапуска).
pub type ExportConfigFn = Arc<dyn Fn() -> ExportConfig + Send + Sync>;

/// Внешние службы раннера. По умолчанию (тесты механики задач) — без экспорта, без
/// запроса питания и без сведений о системе.
pub struct JobHooks {
    pub keep_awake: Arc<dyn KeepAwake>,
    /// `None` — ролики не копируются.
    pub export: Option<ExportConfigFn>,
    pub run_info: Option<Arc<dyn RunInfo>>,
}

impl Default for JobHooks {
    fn default() -> Self {
        Self {
            keep_awake: Arc::new(NoKeepAwake),
            export: None,
            run_info: None,
        }
    }
}

/// Менеджер задач; хранится в состоянии Tauri. Дёшево клонируется.
#[derive(Clone)]
pub struct JobManager {
    inner: Arc<Inner>,
}

struct Inner {
    store: JobStore,
    sidecars: Sidecars,
    events: Arc<dyn JobEvents>,
    pipeline: Pipeline,
    hooks: JobHooks,
    /// Сериализует запись `state.json`.
    write_lock: Mutex<()>,
    /// Запущенная задача (не больше одной).
    running: Mutex<Option<Running>>,
}

struct Running {
    job_id: String,
    file_name: String,
    token: CancellationToken,
    reason: Arc<Mutex<StopReason>>,
    /// `true`, когда раннер записал итоговое состояние и освободил слот.
    done: watch::Receiver<bool>,
}

impl JobManager {
    /// Без экспорта, запроса питания и сведений о системе (тесты механики задач).
    #[cfg(test)]
    pub fn new(
        store: JobStore,
        sidecars: Sidecars,
        events: Arc<dyn JobEvents>,
        pipeline: Pipeline,
    ) -> Self {
        Self::with_hooks(store, sidecars, events, pipeline, JobHooks::default())
    }

    pub fn with_hooks(
        store: JobStore,
        sidecars: Sidecars,
        events: Arc<dyn JobEvents>,
        pipeline: Pipeline,
        hooks: JobHooks,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                sidecars,
                events,
                pipeline,
                hooks,
                write_lock: Mutex::new(()),
                running: Mutex::new(None),
            }),
        }
    }

    pub fn create_job(&self, path: &str, options: JobOptions) -> Result<JobState, String> {
        self.inner.store.create(path, options)
    }

    pub fn get_job(&self, job_id: &str) -> Result<JobState, String> {
        self.inner.store.load(job_id)
    }

    /// Все задачи, новые сверху.
    pub fn list_jobs(&self) -> Vec<JobState> {
        self.inner.store.list()
    }

    pub fn job_dir(&self, job_id: &str) -> Result<PathBuf, String> {
        self.inner.store.job_dir(job_id)
    }

    /// Папка всех задач.
    pub fn jobs_root(&self) -> &Path {
        self.inner.store.root()
    }

    /// «Скопировать снова» / экспорт выбранных клипов (этап 9): `selection: None` — все
    /// готовые ролики. Для идущей задачи — ошибка.
    pub async fn export_clips(
        &self,
        job_id: &str,
        selection: Option<Vec<String>>,
    ) -> Result<ExportInfo, String> {
        if self.running_id().as_deref() == Some(job_id) {
            return Err("Задача ещё обрабатывается — дождитесь окончания".into());
        }
        let state = self.inner.store.load(job_id)?;
        let cfg = self
            .inner
            .hooks
            .export
            .as_ref()
            .map(|f| f())
            .ok_or("Копирование недоступно")?;
        let dir = self.inner.store.job_dir(job_id)?;
        let log = Arc::new(JobLog::open(&dir));
        log.write_tag("export", "копирование по кнопке");
        let progress = Arc::new(Progress::new(
            job_id.to_owned(),
            ProgressStage::Export,
            self.inner.events.clone(),
        ));
        let req = ExportRequest {
            job_dir: dir,
            jobs_root: self.inner.store.root().to_owned(),
            source_path: state.source_path,
            selection,
        };
        let info = run_export(cfg, req, CancellationToken::new(), log, progress.clone()).await;
        progress.finish();
        Ok(info)
    }

    pub fn delete_job(&self, job_id: &str) -> Result<(), String> {
        if self.running_id().as_deref() == Some(job_id) {
            return Err("Нельзя удалить задачу во время обработки — сначала отмените её".into());
        }
        self.inner.store.delete(job_id)
    }

    pub fn is_running(&self) -> bool {
        self.running_id().is_some()
    }

    fn running_id(&self) -> Option<String> {
        lock(&self.inner.running).as_ref().map(|r| r.job_id.clone())
    }

    /// Запустить обработку. Возвращается сразу после старта.
    pub fn run_pipeline(&self, job_id: &str, from: Option<Stage>) -> Result<(), String> {
        let mut slot = lock(&self.inner.running);
        if let Some(r) = slot.as_ref() {
            return Err(if r.job_id == job_id {
                "Эта задача уже обрабатывается".into()
            } else {
                format!("Уже идёт обработка «{}»", r.file_name)
            });
        }

        let mut state = self.inner.store.load(job_id)?;
        let dir = self.inner.store.job_dir(job_id)?;
        let log = Arc::new(JobLog::open(&dir));

        if let Some((message, code)) = source_problem(&state) {
            let stage = from
                .or_else(|| state.first_unfinished())
                .unwrap_or(Stage::Probe);
            log.write(
                Some(stage),
                &format!(
                    "исходник не прошёл проверку ({code:?}): {}",
                    state.source_path
                ),
            );
            state.stage_failed(stage, message.clone(), Some(code));
            self.save(&mut state);
            return Err(message);
        }

        let Some(first) = state.start(from) else {
            // Все этапы уже готовы.
            self.save(&mut state);
            return Ok(());
        };
        for stage in first.and_after() {
            self.clear_outputs(&dir, stage);
        }
        log.write(
            None,
            &format!(
                "запуск с этапа {first}{}; исходник: {}",
                if from.is_some() {
                    " (выбран вручную)"
                } else {
                    ""
                },
                state.source_path
            ),
        );
        self.save(&mut state);

        let token = CancellationToken::new();
        let reason = Arc::new(Mutex::new(StopReason::Cancelled));
        let (done_tx, done_rx) = watch::channel(false);
        *slot = Some(Running {
            job_id: job_id.to_owned(),
            file_name: file_name(&state.source_path),
            token: token.clone(),
            reason: reason.clone(),
            done: done_rx,
        });
        drop(slot);

        let guard = RunGuard {
            manager: self.clone(),
            done: done_tx,
            _awake: self.inner.hooks.keep_awake.acquire(),
        };
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            manager
                .run_stages(state, dir, log, first, token, reason)
                .await;
            drop(guard);
        });
        Ok(())
    }

    /// Отменить обработку. Возвращается, когда процессы убиты и состояние записано.
    /// Для незапущенной задачи ничего не делает; повторный вызов безопасен.
    pub async fn cancel_job(&self, job_id: &str) {
        self.stop(Some(job_id), StopReason::Cancelled).await;
    }

    /// Закрытие окна: остановить идущую задачу со статусом `interrupted`.
    /// `true`, если что-то шло.
    pub async fn shutdown(&self) -> bool {
        self.stop(None, StopReason::Interrupted).await
    }

    async fn stop(&self, job_id: Option<&str>, why: StopReason) -> bool {
        let (token, mut done) = {
            let slot = lock(&self.inner.running);
            match slot.as_ref() {
                Some(r) if job_id.is_none_or(|id| id == r.job_id) => {
                    *lock(&r.reason) = why;
                    (r.token.clone(), r.done.clone())
                }
                _ => return false,
            }
        };
        token.cancel();
        let _ = done.wait_for(|d| *d).await;
        true
    }

    /// При старте приложения: задачи, оставшиеся `running`, → `interrupted`; их
    /// `running`-этап → `pending`, недописанные файлы этапа удаляются. Возвращает число
    /// восстановленных задач.
    pub fn recover_on_startup(&self) -> usize {
        let mut count = 0;
        for mut state in self.inner.store.list() {
            let was = state.status;
            let Some(stage) = state.recover() else {
                if state.status != was {
                    // Упали во время копирования: этапы готовы, задача → done.
                    if let Ok(dir) = self.inner.store.job_dir(&state.job_id) {
                        JobLog::open(&dir).write(
                            None,
                            "приложение было закрыто во время копирования в папку — ролики готовы, \
                             копирование можно повторить",
                        );
                    }
                    self.save(&mut state);
                    count += 1;
                }
                continue;
            };
            let Ok(dir) = self.inner.store.job_dir(&state.job_id) else {
                continue;
            };
            self.clear_outputs(&dir, stage);
            JobLog::open(&dir).write(
                Some(stage),
                "приложение было закрыто во время обработки — задача прервана",
            );
            self.save(&mut state);
            count += 1;
        }
        count
    }

    async fn run_stages(
        &self,
        mut state: JobState,
        dir: PathBuf,
        log: Arc<JobLog>,
        first: Stage,
        token: CancellationToken,
        reason: Arc<Mutex<StopReason>>,
    ) {
        let started_all = Instant::now();
        if let Some(info) = &self.inner.hooks.run_info {
            for line in info.header(&state).await {
                log.write(None, &line);
            }
        }
        let mut times: Vec<(&'static str, f64)> = Vec::new();
        let mut ran_render = false;

        for stage in first.and_after() {
            if token.is_cancelled() {
                break;
            }
            let runner = self.inner.pipeline.get(stage).clone();
            self.clear_outputs(&dir, stage);
            state.stage_started(stage);
            self.save(&mut state);
            log.write(Some(stage), "старт");

            let ctx = StageCtx {
                stage,
                dir: dir.clone(),
                job: state.clone(),
                sidecars: self.inner.sidecars.clone(),
                cancel: token.child_token(),
                progress: Progress::new(state.job_id.clone(), stage, self.inner.events.clone()),
                log: log.clone(),
            };
            ctx.progress.report(0.0, None);
            let started = Instant::now();
            let result = runner.run(&ctx).await;
            let secs = started.elapsed().as_secs_f64();
            times.push((stage.as_str(), secs));

            match result {
                Ok(()) => {
                    ctx.progress.finish();
                    state.stage_done(stage);
                    self.save(&mut state);
                    log.write(Some(stage), &format!("готово за {secs:.1} с"));
                    ran_render |= stage == Stage::Render;
                }
                Err(StageError::Cancelled) => {
                    self.clear_outputs(&dir, stage);
                    break;
                }
                Err(StageError::Failed {
                    message,
                    detail,
                    code,
                }) => {
                    self.clear_outputs(&dir, stage);
                    let mut text = format!("ошибка через {secs:.1} с: {message}");
                    if let Some(d) = detail {
                        text.push('\n');
                        text.push_str(&d);
                    }
                    log.write(Some(stage), &text);
                    // Этап упал из-за исходника (удалён, флешка отключена, изменён) —
                    // пользователю важна эта причина, а не общий текст этапа.
                    let (message, code) = match source_problem(&state) {
                        Some((m, c)) => {
                            log.write(Some(stage), &format!("причина — исходник: {m}"));
                            (m, Some(c))
                        }
                        None => (message, code),
                    };
                    state.stage_failed(stage, message, code);
                    self.save(&mut state);
                    write_summary(&log, &dir, &state, &times, started_all.elapsed(), None);
                    return;
                }
            }
        }

        let mut export = None;
        if state.status == JobStatus::Done {
            if ran_render && let Some(cfg) = &self.inner.hooks.export {
                let t = Instant::now();
                export = Some(self.export_phase(&mut state, &dir, &log, &token, cfg).await);
                times.push(("export", t.elapsed().as_secs_f64()));
            }
            log.write(None, "задача завершена");
        } else {
            let why = *lock(&reason);
            state.stop(why);
            self.save(&mut state);
            log.write(
                Some(state.stage),
                match why {
                    StopReason::Cancelled => "отменено пользователем",
                    StopReason::Interrupted => "прервано: окно закрыто",
                },
            );
        }
        write_summary(
            &log,
            &dir,
            &state,
            &times,
            started_all.elapsed(),
            export.as_ref(),
        );
    }

    /// Копирование в папку пользователя сразу после рендера: задача на это время снова
    /// `running` (все этапы `done`), затем `done` при любом исходе копирования.
    async fn export_phase(
        &self,
        state: &mut JobState,
        dir: &Path,
        log: &Arc<JobLog>,
        token: &CancellationToken,
        cfg: &ExportConfigFn,
    ) -> ExportInfo {
        state.status = JobStatus::Running;
        self.save(state);
        let cfg = cfg();
        let progress = Arc::new(Progress::new(
            state.job_id.clone(),
            ProgressStage::Export,
            self.inner.events.clone(),
        ));
        progress.report(0.0, Some("Копирование в папку"));
        let req = ExportRequest {
            job_dir: dir.to_owned(),
            jobs_root: self.inner.store.root().to_owned(),
            source_path: state.source_path.clone(),
            selection: None,
        };
        let info = run_export(cfg, req, token.child_token(), log.clone(), progress.clone()).await;
        progress.finish();
        state.status = JobStatus::Done;
        self.save(state);
        info
    }

    /// Удалить выходы этапа и их `*.part`.
    fn clear_outputs(&self, dir: &Path, stage: Stage) {
        for name in self.inner.pipeline.get(stage).outputs() {
            let path = dir.join(&name);
            for p in [fsio::with_suffix(&path, PART_SUFFIX), path] {
                if let Err(e) = remove_any(&p) {
                    eprintln!("[jobs] не удалось удалить {}: {e}", p.display());
                }
            }
        }
    }

    /// Записать `state.json` (с `updatedAt`) и отправить `job://state`.
    fn save(&self, state: &mut JobState) {
        state.updated_at = clock::now_ms();
        {
            let _guard = lock(&self.inner.write_lock);
            if let Err(e) = self.inner.store.save(state) {
                eprintln!("[jobs] не записан state.json задачи {}: {e}", state.job_id);
            }
        }
        self.inner.events.state(state);
    }
}

/// Освобождает слот запущенной задачи и будит ждущих `cancel_job`, даже если раннер
/// паникнул.
struct RunGuard {
    manager: JobManager,
    done: watch::Sender<bool>,
    /// Запрос «не засыпать»: снимается вместе с охранником (и при панике раннера).
    _awake: Box<dyn Send>,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        *lock(&self.manager.inner.running) = None;
        let _ = self.done.send(true);
    }
}

/// Экспорт в фоновом потоке (копирование блокирующее).
async fn run_export(
    cfg: ExportConfig,
    req: ExportRequest,
    cancel: CancellationToken,
    log: Arc<JobLog>,
    progress: Arc<Progress>,
) -> ExportInfo {
    let dir = req.job_dir.clone();
    let log2 = log.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::export::export(&cfg, &req, &cancel, &log2, &|pct, msg| {
            progress.report(pct, msg)
        })
    })
    .await;
    res.unwrap_or_else(|e| {
        log.write_tag("export", &format!("сбой копирования: {e}"));
        crate::export::failure(
            dir.join(crate::pipeline::render::report::OUT_DIR)
                .display()
                .to_string(),
            "Не удалось скопировать ролики в папку. Подробности — в job.log",
        )
    })
}

/// Итог запуска в конце `job.log`: результат, время этапов, ролики, источник моментов,
/// копирование. Без ключей и текста транскрипта.
fn write_summary(
    log: &JobLog,
    dir: &Path,
    state: &JobState,
    times: &[(&str, f64)],
    total: Duration,
    export: Option<&ExportInfo>,
) {
    use crate::pipeline::highlights::select::{CLIPS_FILE, ClipsFile};
    use crate::pipeline::render::report::ClipStatus;

    let result = match state.status {
        JobStatus::Done => "готово".to_owned(),
        JobStatus::Error => match &state.error {
            Some(e) => format!("ошибка на этапе {}: {}", e.stage, e.message),
            None => "ошибка".to_owned(),
        },
        JobStatus::Cancelled => format!("отменено на этапе {}", state.stage),
        JobStatus::Interrupted => format!("прервано на этапе {}", state.stage),
        JobStatus::Running | JobStatus::Idle => format!("{:?}", state.status),
    };
    let mut lines = vec![format!("итог: {result}")];
    let stages: Vec<String> = times
        .iter()
        .map(|(name, secs)| format!("{name} {secs:.1} с"))
        .collect();
    lines.push(format!(
        "время: {}; всего {:.1} с",
        if stages.is_empty() {
            "—".to_owned()
        } else {
            stages.join(" · ")
        },
        total.as_secs_f64()
    ));
    if let Ok(report) = crate::pipeline::render::read_report(dir) {
        let done = report
            .clips
            .iter()
            .filter(|c| c.status == ClipStatus::Done)
            .count();
        lines.push(format!(
            "роликов: {done} из {}, энкодер {}",
            report.clips.len(),
            report.encoder.name()
        ));
    }
    if let Some(clips) = std::fs::read_to_string(dir.join(CLIPS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<ClipsFile>(&t).ok())
    {
        let mut providers: Vec<&str> = Vec::new();
        for p in &clips.meta.providers {
            let p = p.as_str();
            if !providers.contains(&p) {
                providers.push(p);
            }
        }
        lines.push(format!(
            "моменты: {}{}",
            providers.join(", "),
            clips
                .meta
                .fallback_reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default()
        ));
    }
    if let Some(e) = export {
        lines.push(match &e.error {
            None => format!("папка: {}; скопировано {}", e.dir, e.files.len()),
            Some(err) => format!(
                "папка: {}; скопировано {}; ошибка копирования: {}",
                e.dir,
                e.files.len(),
                err.message
            ),
        });
    }
    log.write(None, &lines.join("\n"));
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod tests;
