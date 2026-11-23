//! Юнит-тесты менеджера на фейковых этапах (без ffmpeg).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::events::MemEvents;
use super::model::StageStatus;
use super::stages::{StageFuture, StageRunner};
use super::*;
use crate::test_util::TempDir;

#[derive(Clone, Copy, PartialEq)]
enum Behavior {
    Ok,
    Fail,
    /// Ждать отмены (имитация долгого процесса).
    Hang,
}

struct FakeStage {
    stage: Stage,
    behavior: Mutex<Behavior>,
    runs: AtomicUsize,
}

impl FakeStage {
    fn marker(&self) -> String {
        format!("fake-{}.txt", self.stage)
    }
}

impl StageRunner for FakeStage {
    fn stage(&self) -> Stage {
        self.stage
    }
    fn outputs(&self) -> Vec<String> {
        vec![self.marker()]
    }
    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            // Недописанный выход: должен исчезнуть при отмене/ошибке.
            std::fs::write(ctx.dir.join(format!("{}.part", self.marker())), b"partial").unwrap();
            ctx.progress.report(50.0, Some("половина"));
            let behavior = *self.behavior.lock().unwrap();
            match behavior {
                Behavior::Ok => {}
                Behavior::Fail => {
                    return Err(StageError::with_detail(
                        "Понятная ошибка",
                        "технические детали",
                    ));
                }
                Behavior::Hang => {
                    ctx.cancel.cancelled().await;
                    return Err(StageError::Cancelled);
                }
            }
            fsio::write_output(&ctx.dir.join(self.marker()), b"ok").unwrap();
            Ok(())
        })
    }
}

struct Fixture {
    _tmp: TempDir,
    source: String,
    events: Arc<MemEvents>,
    stages: Vec<Arc<FakeStage>>,
    manager: JobManager,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let tmp = TempDir::new(tag);
        let src_dir = tmp.path().join("Мои видео");
        std::fs::create_dir_all(&src_dir).unwrap();
        let source = src_dir.join("ролик с пробелами.mp4");
        std::fs::write(&source, b"video").unwrap();

        let stages: Vec<Arc<FakeStage>> = Stage::ALL
            .into_iter()
            .map(|stage| {
                Arc::new(FakeStage {
                    stage,
                    behavior: Mutex::new(Behavior::Ok),
                    runs: AtomicUsize::new(0),
                })
            })
            .collect();
        let pipeline = Pipeline::new(
            stages
                .iter()
                .map(|s| s.clone() as Arc<dyn StageRunner>)
                .collect(),
        );
        let events = Arc::new(MemEvents::default());
        let manager = JobManager::new(
            JobStore::new(tmp.path().join("jobs")),
            Sidecars::new(tmp.path().join("bin")),
            events.clone(),
            pipeline,
        );
        Self {
            source: source.to_string_lossy().into_owned(),
            _tmp: tmp,
            events,
            stages,
            manager,
        }
    }

    fn stage(&self, s: Stage) -> &FakeStage {
        &self.stages[Stage::ALL.iter().position(|x| *x == s).unwrap()]
    }

    fn set(&self, s: Stage, b: Behavior) {
        *self.stage(s).behavior.lock().unwrap() = b;
    }

    fn runs(&self, s: Stage) -> usize {
        self.stage(s).runs.load(Ordering::SeqCst)
    }

    fn create(&self) -> JobState {
        self.manager
            .create_job(&self.source, JobOptions::default())
            .unwrap()
    }

    fn dir(&self, job: &JobState) -> PathBuf {
        self.manager.job_dir(&job.job_id).unwrap()
    }

    async fn wait_idle(&self) {
        for _ in 0..500 {
            if !self.manager.is_running() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("задача не завершилась");
    }

    async fn wait_stage_running(&self, job: &JobState, s: Stage) {
        for _ in 0..500 {
            if self.manager.get_job(&job.job_id).unwrap().stages.get(s) == StageStatus::Running {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("этап {s} не запустился");
    }
}

fn statuses(j: &JobState) -> Vec<StageStatus> {
    Stage::ALL.iter().map(|s| j.stages.get(*s)).collect()
}

use StageStatus::{Done as D, Error as E, Pending as P};

#[tokio::test]
async fn full_run_emits_states_and_progress() {
    let f = Fixture::new("jobs-full");
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;

    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    assert_eq!(statuses(&state), [D; 7]);
    assert!(state.updated_at >= state.created_at);
    for s in Stage::ALL {
        assert_eq!(f.runs(s), 1);
        assert!(f.dir(&job).join(format!("fake-{s}.txt")).is_file());
    }

    {
        let states = f.events.states.lock().unwrap();
        assert_eq!(states.first().unwrap().status, JobStatus::Running);
        assert_eq!(states.last().unwrap().status, JobStatus::Done);
        // start + (started + done) × 7
        assert_eq!(states.len(), 1 + 2 * 7);
    }

    // Клон, а не guard: повторный run_pipeline ниже отправляет события в этот же Mutex.
    let progress = f.events.progress.lock().unwrap().clone();
    for s in Stage::ALL {
        let pcts: Vec<f64> = progress
            .iter()
            .filter(|e| e.stage == s)
            .map(|e| e.pct)
            .collect();
        assert_eq!(pcts.first(), Some(&0.0), "{s}");
        assert_eq!(pcts.last(), Some(&100.0), "{s}");
    }

    let log = std::fs::read_to_string(f.dir(&job).join(log::LOG_FILE)).unwrap();
    assert!(log.contains("[job] запуск с этапа probe"), "{log}");
    assert!(log.contains("[job] задача завершена"), "{log}");

    // Повторный запуск без fromStage ничего не делает.
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;
    assert_eq!(f.runs(Stage::Probe), 1);
}

#[tokio::test]
async fn one_job_at_a_time() {
    let f = Fixture::new("jobs-single");
    f.set(Stage::Audio, Behavior::Hang);
    let a = f.create();
    let b = f.create();
    f.manager.run_pipeline(&a.job_id, None).unwrap();
    f.wait_stage_running(&a, Stage::Audio).await;

    let err = f.manager.run_pipeline(&b.job_id, None).unwrap_err();
    assert_eq!(err, "Уже идёт обработка «ролик с пробелами.mp4»");
    let err = f.manager.run_pipeline(&a.job_id, None).unwrap_err();
    assert_eq!(err, "Эта задача уже обрабатывается");
    assert!(
        f.manager
            .delete_job(&a.job_id)
            .unwrap_err()
            .contains("во время обработки")
    );
    // create_job работает всегда.
    f.create();
    // Другую задачу удалить можно.
    f.manager.delete_job(&b.job_id).unwrap();

    f.manager.cancel_job(&a.job_id).await;
    assert!(!f.manager.is_running());
}

#[tokio::test]
async fn cancel_then_continue_from_same_stage() {
    let f = Fixture::new("jobs-cancel");
    f.set(Stage::Transcribe, Behavior::Hang);
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_stage_running(&job, Stage::Transcribe).await;

    f.manager.cancel_job(&job.job_id).await;
    // cancel_job вернулся — состояние уже записано.
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Cancelled);
    assert_eq!(state.stage, Stage::Transcribe);
    assert_eq!(statuses(&state), [D, D, P, P, P, P, P]);
    assert!(!f.dir(&job).join("fake-transcribe.txt.part").exists());
    assert!(f.dir(&job).join("fake-audio.txt").is_file());
    // Повторная отмена безопасна.
    f.manager.cancel_job(&job.job_id).await;

    f.set(Stage::Transcribe, Behavior::Ok);
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    assert_eq!(f.runs(Stage::Probe), 1);
    assert_eq!(f.runs(Stage::Audio), 1);
    assert_eq!(f.runs(Stage::Transcribe), 2);

    let log = std::fs::read_to_string(f.dir(&job).join(log::LOG_FILE)).unwrap();
    assert!(log.contains("отменено пользователем"), "{log}");
    assert!(log.contains("запуск с этапа transcribe"), "{log}");
}

#[tokio::test]
async fn failure_then_retry() {
    let f = Fixture::new("jobs-fail");
    f.set(Stage::Transcribe, Behavior::Fail);
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;

    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Error);
    assert_eq!(statuses(&state), [D, D, E, P, P, P, P]);
    let err = state.error.unwrap();
    assert_eq!(err.stage, Stage::Transcribe);
    assert_eq!(err.message, "Понятная ошибка");
    assert!(!f.dir(&job).join("fake-transcribe.txt.part").exists());
    let log = std::fs::read_to_string(f.dir(&job).join(log::LOG_FILE)).unwrap();
    assert!(log.contains("Понятная ошибка"), "{log}");
    assert!(log.contains("технические детали"), "{log}");

    f.set(Stage::Transcribe, Behavior::Ok);
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    assert_eq!(state.error, None);
    assert_eq!(f.runs(Stage::Audio), 1);
}

#[tokio::test]
async fn from_stage_resets_and_deletes_outputs() {
    let f = Fixture::new("jobs-from");
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;

    // Следующий запуск с subtitles падает на render: видно, что выходы subtitles и
    // render удалены перед стартом, а более ранние — нет.
    f.set(Stage::Subtitles, Behavior::Hang);
    f.manager
        .run_pipeline(&job.job_id, Some(Stage::Subtitles))
        .unwrap();
    f.wait_stage_running(&job, Stage::Subtitles).await;
    let dir = f.dir(&job);
    assert!(!dir.join("fake-render.txt").exists());
    assert!(!dir.join("fake-subtitles.txt").exists());
    assert!(dir.join("fake-facetrack.txt").is_file());
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(statuses(&state), [D, D, D, D, D, StageStatus::Running, P]);
    f.manager.cancel_job(&job.job_id).await;
    assert_eq!(f.runs(Stage::Facetrack), 1);
}

#[tokio::test]
async fn source_changed_is_an_error() {
    let f = Fixture::new("jobs-source");
    let job = f.create();
    std::fs::write(&f.source, b"another video").unwrap();
    let err = f.manager.run_pipeline(&job.job_id, None).unwrap_err();
    assert_eq!(err, store::SOURCE_CHANGED);
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Error);
    assert_eq!(state.error.unwrap().stage, Stage::Probe);
    assert!(!f.manager.is_running());
    assert_eq!(f.runs(Stage::Probe), 0);
    assert_eq!(
        f.events.states.lock().unwrap().last().unwrap().status,
        JobStatus::Error
    );

    std::fs::remove_file(&f.source).unwrap();
    assert_eq!(
        f.manager.run_pipeline(&job.job_id, None).unwrap_err(),
        store::SOURCE_CHANGED
    );
}

#[tokio::test]
async fn shutdown_marks_interrupted() {
    let f = Fixture::new("jobs-shutdown");
    assert!(!f.manager.shutdown().await);
    f.set(Stage::Audio, Behavior::Hang);
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_stage_running(&job, Stage::Audio).await;
    assert!(f.manager.shutdown().await);
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Interrupted);
    assert_eq!(statuses(&state), [D, P, P, P, P, P, P]);
}

#[test]
fn recover_on_startup_after_crash() {
    let f = Fixture::new("jobs-recover");
    let mut job = f.create();
    job.start(None);
    job.stage_started(Stage::Probe);
    job.stage_done(Stage::Probe);
    job.stage_started(Stage::Audio);
    f.manager.inner.store.save(&job).unwrap();
    let dir = f.dir(&job);
    std::fs::write(dir.join("fake-audio.txt.part"), b"half").unwrap();
    std::fs::write(dir.join("fake-probe.txt"), b"ok").unwrap();
    let idle = f.create();

    assert_eq!(f.manager.recover_on_startup(), 1);
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Interrupted);
    assert_eq!(statuses(&state), [D, P, P, P, P, P, P]);
    assert!(!dir.join("fake-audio.txt.part").exists());
    assert!(dir.join("fake-probe.txt").is_file());
    assert_eq!(
        f.manager.get_job(&idle.job_id).unwrap().status,
        JobStatus::Idle
    );
    let log = std::fs::read_to_string(dir.join(log::LOG_FILE)).unwrap();
    assert!(log.contains("[audio] приложение было закрыто"), "{log}");
    // Повторно — нечего восстанавливать.
    assert_eq!(f.manager.recover_on_startup(), 0);
}

/// Ошибка этапа 2: перед запрошенным диапазоном остался `pending`-этап → после успеха
/// задача была `cancelled`. Теперь недоделанный этап выполняется, задача `done`.
#[tokio::test]
async fn from_stage_with_earlier_pending_stage_ends_done() {
    let f = Fixture::new("jobs-pending-before");
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;
    let mut state = f.manager.get_job(&job.job_id).unwrap();
    state.stages.set(Stage::Facetrack, StageStatus::Pending);
    f.manager.inner.store.save(&state).unwrap();

    f.manager
        .run_pipeline(&job.job_id, Some(Stage::Render))
        .unwrap();
    f.wait_idle().await;
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    assert_eq!(statuses(&state), [D; 7]);
    assert_eq!(f.runs(Stage::Facetrack), 2);
    assert_eq!(f.runs(Stage::Render), 2);
    assert_eq!(f.runs(Stage::Highlights), 1);
}

#[test]
fn recover_after_crash_during_export_keeps_outputs() {
    let f = Fixture::new("jobs-recover-export");
    let mut job = f.create();
    job.start(None);
    for s in Stage::ALL {
        job.stage_started(s);
        job.stage_done(s);
    }
    // Копирование в папку: все этапы готовы, задача ещё running.
    job.status = JobStatus::Running;
    f.manager.inner.store.save(&job).unwrap();
    let dir = f.dir(&job);
    std::fs::write(dir.join("fake-render.txt"), b"ok").unwrap();

    assert_eq!(f.manager.recover_on_startup(), 1);
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    assert_eq!(statuses(&state), [D; 7]);
    assert!(dir.join("fake-render.txt").is_file());
    assert_eq!(f.manager.recover_on_startup(), 0);
}
