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
//! - после падения приложения задачи `running` при старте становятся `interrupted`.

pub mod clock;
pub mod events;
pub mod ffmpeg_run;
pub mod fsio;
pub mod log;
pub mod model;
pub mod stages;
pub mod store;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::sidecar::{CancellationToken, Sidecars};
use events::{JobEvents, Progress};
use fsio::{PART_SUFFIX, remove_any};
use log::JobLog;
use model::{JobOptions, JobState, JobStatus, Stage, StopReason};
use stages::{Pipeline, StageCtx, StageError};
use store::{JobStore, check_source};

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
    pub fn new(
        store: JobStore,
        sidecars: Sidecars,
        events: Arc<dyn JobEvents>,
        pipeline: Pipeline,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                sidecars,
                events,
                pipeline,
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

        if let Err(message) = check_source(&state) {
            let stage = from
                .or_else(|| state.first_unfinished())
                .unwrap_or(Stage::Probe);
            log.write(
                Some(stage),
                &format!("исходник не прошёл проверку: {}", state.source_path),
            );
            state.stage_failed(stage, message.clone(), None);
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
            let started = std::time::Instant::now();
            let result = runner.run(&ctx).await;
            let secs = started.elapsed().as_secs_f64();

            match result {
                Ok(()) => {
                    ctx.progress.finish();
                    state.stage_done(stage);
                    self.save(&mut state);
                    log.write(Some(stage), &format!("готово за {secs:.1} с"));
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
                    state.stage_failed(stage, message, code);
                    self.save(&mut state);
                    return;
                }
            }
        }

        if state.status == JobStatus::Done {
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
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        *lock(&self.manager.inner.running) = None;
        let _ = self.done.send(true);
    }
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
mod integration_tests;
#[cfg(test)]
mod tests;
