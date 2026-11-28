//! Юнит-тесты менеджера на фейковых этапах (без ffmpeg).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::events::{MemEvents, ProgressEvent, ProgressStage};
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
    /// Паника внутри этапа.
    Panic,
    /// Удалить исходник (флешку выдернули) и упасть.
    FailRemovingSource,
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
                Behavior::Panic => panic!("сбой этапа {}", self.stage),
                Behavior::FailRemovingSource => {
                    std::fs::remove_file(&ctx.job.source_path).unwrap();
                    return Err(StageError::failed("Не удалось выполнить этап"));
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
        Self::with_hooks(tag, |_| JobHooks::default())
    }

    /// `hooks(tmp)` — службы раннера с путями во временной папке.
    fn with_hooks(tag: &str, hooks: impl FnOnce(&Path) -> JobHooks) -> Self {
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
        let manager = JobManager::with_hooks(
            JobStore::new(tmp.path().join("jobs")),
            Sidecars::new(tmp.path().join("bin")),
            events.clone(),
            pipeline,
            hooks(tmp.path()),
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
    assert!(log.contains("[job] run from stage probe"), "{log}");
    assert!(log.contains("[job] job finished"), "{log}");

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
    assert!(log.contains("cancelled by the user"), "{log}");
    assert!(log.contains("run from stage transcribe"), "{log}");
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
    assert_eq!(
        err,
        crate::i18n::jobs::source_changed(crate::i18n::Lang::Ru)
    );
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Error);
    assert_eq!(state.error.unwrap().stage, Stage::Probe);
    assert!(!f.manager.is_running());
    assert_eq!(f.runs(Stage::Probe), 0);
    assert_eq!(
        f.events.states.lock().unwrap().last().unwrap().status,
        JobStatus::Error
    );

    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(
        state.error.unwrap().code,
        Some(model::FailureCode::SourceChanged)
    );

    std::fs::remove_file(&f.source).unwrap();
    let err = f.manager.run_pipeline(&job.job_id, None).unwrap_err();
    assert!(err.starts_with("Исходный файл не найден"), "{err}");
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(
        state.error.unwrap().code,
        Some(model::FailureCode::SourceMissing)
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
    assert!(log.contains("[audio] the app was closed"), "{log}");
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

// --- Экспорт после рендера, запрос питания ---

/// Готовые «ролики» задачи: `clips.json`, `out/render.json`, `out/c01.mp4` (фейковые этапы
/// их не трогают — их выходы только маркеры).
fn write_rendered(dir: &Path) {
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(
        dir.join("clips.json"),
        r#"{"schemaVersion":1,"meta":{"providers":["heuristic"],"models":[],"promptVersion":"4.2","chunks":1,"createdAt":1},"clips":[{"id":"c01","startWord":0,"endWord":1,"start":0.0,"end":20.0,"title":"Заголовок","hook":"h","score":50,"reason":"r","provider":"heuristic","status":"candidate"}]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("out/c01.mp4"), vec![7u8; 4096]).unwrap();
    std::fs::write(
        dir.join("out/render.json"),
        r#"{"schemaVersion":1,"createdAt":1,"encoder":"libx264","parallel":2,"warnings":[],"clips":[{"id":"c01","status":"done","file":"out/c01.mp4","durationSec":20.0,"sizeBytes":4096,"hdr":null,"ms":5}]}"#,
    )
    .unwrap();
}

struct Hooked {
    f: Fixture,
    root: PathBuf,
    fail: Arc<std::sync::atomic::AtomicBool>,
    delay_ms: Arc<std::sync::atomic::AtomicU64>,
    acquired: Arc<AtomicUsize>,
    released: Arc<AtomicUsize>,
}

fn hooked(tag: &str) -> Hooked {
    use std::sync::atomic::{AtomicBool, AtomicU64};
    let fail = Arc::new(AtomicBool::new(false));
    let delay_ms = Arc::new(AtomicU64::new(0));
    let keep = crate::power::CountingKeepAwake::default();
    let (acquired, released) = (keep.acquired.clone(), keep.released.clone());
    let root = Arc::new(Mutex::new(PathBuf::new()));
    let (fail2, delay2, root2) = (fail.clone(), delay_ms.clone(), root.clone());
    let f = Fixture::with_hooks(tag, move |tmp| {
        *root2.lock().unwrap() = tmp.join("Видео 'тест'").join("Reels Maker");
        let root3 = root2.clone();
        JobHooks {
            keep_awake: Arc::new(keep),
            export: Some(Arc::new(move || {
                let ms = delay2.load(Ordering::SeqCst);
                if ms > 0 {
                    std::thread::sleep(Duration::from_millis(ms));
                }
                crate::export::ExportConfig {
                    roots: vec![root3.lock().unwrap().clone()],
                    fail: fail2.load(Ordering::SeqCst),
                }
            })),
            run_info: None,
            rerender: None,
            after_done: None,
        }
    });
    let root = root.lock().unwrap().clone();
    Hooked {
        f,
        root,
        fail,
        delay_ms,
        acquired,
        released,
    }
}

#[tokio::test]
async fn export_runs_after_render_and_job_is_done() {
    let h = hooked("jobs-export");
    let job = h.f.create();
    write_rendered(&h.f.dir(&job));
    h.f.manager.run_pipeline(&job.job_id, None).unwrap();
    h.f.wait_idle().await;

    let state = h.f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    let info = crate::export::manifest::read(&h.f.dir(&job)).unwrap();
    assert_eq!(info.error, None);
    assert_eq!(info.files.len(), 1);
    assert!(
        info.files[0].path.ends_with("01 — Заголовок.mp4"),
        "{}",
        info.files[0].path
    );
    assert!(info.dir.starts_with(&h.root.display().to_string()));

    // Во время копирования задача running со всеми этапами done; прогресс — "export".
    {
        let states = h.f.events.states.lock().unwrap();
        let n = states.len();
        assert_eq!(states[n - 2].status, JobStatus::Running);
        assert_eq!(statuses(&states[n - 2]), [D; 7]);
        assert_eq!(states[n - 1].status, JobStatus::Done);
        let progress = h.f.events.progress.lock().unwrap();
        let export: Vec<&ProgressEvent> = progress
            .iter()
            .filter(|e| e.stage == ProgressStage::Export)
            .collect();
        assert_eq!(export.last().unwrap().pct, 100.0);
    }
    assert_eq!(h.acquired.load(Ordering::SeqCst), 1);
    assert_eq!(h.released.load(Ordering::SeqCst), 1);

    let log = std::fs::read_to_string(h.f.dir(&job).join(log::LOG_FILE)).unwrap();
    assert!(log.contains("[export] copied 1"), "{log}");
    assert!(log.contains("summary: done"), "{log}");
    assert!(log.contains("clips: 1 of 1"), "{log}");
    assert!(log.contains("moments: heuristic"), "{log}");
    assert!(log.contains("copied 1"), "{log}");

    // Повтор только с highlights: снова экспорт в ту же папку.
    h.f.manager
        .run_pipeline(&job.job_id, Some(Stage::Highlights))
        .unwrap();
    h.f.wait_idle().await;
    let again = crate::export::manifest::read(&h.f.dir(&job)).unwrap();
    assert_eq!(again.dir, info.dir);
    assert_eq!(again.files[0].path, info.files[0].path);
}

#[tokio::test]
async fn export_failure_keeps_job_done_and_retry_copies() {
    let h = hooked("jobs-export-fail");
    h.fail.store(true, Ordering::SeqCst);
    let job = h.f.create();
    write_rendered(&h.f.dir(&job));
    h.f.manager.run_pipeline(&job.job_id, None).unwrap();
    h.f.wait_idle().await;
    let state = h.f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    assert_eq!(state.error, None);
    let info = crate::export::manifest::read(&h.f.dir(&job)).unwrap();
    assert!(info.error.unwrap().message.contains("REELS_EXPORT_FAIL"));

    // «Скопировать снова».
    h.fail.store(false, Ordering::SeqCst);
    let info = h.f.manager.export_clips(&job.job_id, None).await.unwrap();
    assert_eq!(info.error, None);
    assert_eq!(info.files.len(), 1);
    assert!(std::path::Path::new(&info.files[0].path).is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_during_export_leaves_job_done() {
    let h = hooked("jobs-export-cancel");
    h.delay_ms.store(400, Ordering::SeqCst);
    let job = h.f.create();
    write_rendered(&h.f.dir(&job));
    h.f.manager.run_pipeline(&job.job_id, None).unwrap();
    // Ждём фазу копирования: все этапы done, задача running.
    for _ in 0..500 {
        let s = h.f.manager.get_job(&job.job_id).unwrap();
        if s.status == JobStatus::Running && s.first_unfinished().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    h.f.manager.cancel_job(&job.job_id).await;
    let state = h.f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done);
    let info = crate::export::manifest::read(&h.f.dir(&job)).unwrap();
    assert_eq!(
        info.error.unwrap().message,
        crate::i18n::export::cancelled(crate::i18n::Lang::Ru)
    );
    let dir = std::path::Path::new(&info.dir);
    let leftovers: Vec<_> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(h.released.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn panic_in_stage_releases_slot_and_power() {
    let h = hooked("jobs-panic");
    h.f.set(Stage::Audio, Behavior::Panic);
    let job = h.f.create();
    h.f.manager.run_pipeline(&job.job_id, None).unwrap();
    h.f.wait_idle().await;
    assert_eq!(h.acquired.load(Ordering::SeqCst), 1);
    assert_eq!(h.released.load(Ordering::SeqCst), 1);
    assert!(!h.f.manager.is_running());
    // Состояние осталось running — его исправит восстановление при старте.
    assert_eq!(h.f.manager.recover_on_startup(), 1);
    assert_eq!(
        h.f.manager.get_job(&job.job_id).unwrap().status,
        JobStatus::Interrupted
    );
}

#[tokio::test]
async fn stage_failure_caused_by_missing_source() {
    let f = Fixture::new("jobs-source-gone");
    f.set(Stage::Audio, Behavior::FailRemovingSource);
    let job = f.create();
    f.manager.run_pipeline(&job.job_id, None).unwrap();
    f.wait_idle().await;
    let state = f.manager.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Error);
    let err = state.error.unwrap();
    assert_eq!(err.stage, Stage::Audio);
    assert_eq!(err.code, Some(model::FailureCode::SourceMissing));
    assert!(
        err.message.starts_with("Исходный файл не найден"),
        "{}",
        err.message
    );
}
