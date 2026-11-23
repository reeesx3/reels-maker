//! Интеграционные тесты задач с настоящими ffmpeg/ffprobe (`src-tauri/binaries`).
//! Запуск: `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored jobs::integration`.

use std::io::BufRead;
use std::time::{Duration, Instant};

use super::events::MemEvents;
use super::model::StageStatus;
use super::stages::{StubConfig, StubStage};
use super::*;
use crate::pipeline::probe::{SOURCE_FILE, SourceInfo};
use crate::sidecar::{Sidecar, SpawnOptions};
use crate::test_util::{TempDir, make_test_video, process_alive, sidecars, wait_process_gone};

struct Env {
    tmp: TempDir,
    source: String,
    events: Arc<MemEvents>,
}

impl Env {
    /// Видео с кириллицей и пробелами в пути.
    async fn new(tag: &str, secs: f64, audio: bool) -> Self {
        let tmp = TempDir::new(tag);
        let dir = tmp.path().join("Мои видео");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("тестовый ролик.mp4");
        make_test_video(&path, secs, audio).await;
        Self {
            source: path.to_string_lossy().into_owned(),
            tmp,
            events: Arc::new(MemEvents::default()),
        }
    }

    fn manager(&self, stub: StubConfig) -> JobManager {
        JobManager::new(
            JobStore::new(self.tmp.path().join("Задачи с пробелом").join("jobs")),
            sidecars(),
            self.events.clone(),
            Pipeline::probe_and_stubs(&stub),
        )
    }
}

fn stub(sec: f64) -> StubConfig {
    StubConfig {
        sec: Some(sec),
        fail: None,
    }
}

fn short_options() -> JobOptions {
    JobOptions {
        min_sec: 2.0,
        ..JobOptions::default()
    }
}

async fn wait_until(
    m: &JobManager,
    id: &str,
    what: &str,
    f: impl Fn(&JobState) -> bool,
) -> JobState {
    let started = Instant::now();
    loop {
        let s = m.get_job(id).unwrap();
        if f(&s) {
            return s;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "не дождались: {what}; {s:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_idle(m: &JobManager) {
    let started = Instant::now();
    while m.is_running() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "задача не завершилась"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn read_log(m: &JobManager, id: &str) -> String {
    std::fs::read_to_string(m.job_dir(id).unwrap().join(log::LOG_FILE)).unwrap_or_default()
}

/// PID ffmpeg `nth`-го (с 1) запуска этапа из `job.log` (`[audio] pid 1234`).
async fn wait_stage_pid(m: &JobManager, id: &str, stage: Stage, nth: usize) -> u32 {
    let needle = format!("[{stage}] pid ");
    let started = Instant::now();
    loop {
        if let Some(pid) = read_log(m, id)
            .lines()
            .filter_map(|l| {
                l.split_once(&needle)
                    .and_then(|(_, p)| p.trim().parse().ok())
            })
            .nth(nth - 1)
        {
            return pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "нет pid этапа {stage}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn statuses(j: &JobState) -> Vec<StageStatus> {
    Stage::ALL.iter().map(|s| j.stages.get(*s)).collect()
}

use StageStatus::{Done as D, Error as E, Pending as P};

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn full_run_with_real_ffmpeg() {
    let env = Env::new("int-full", 3.0, true).await;
    let m = env.manager(stub(1.0));
    let job = m.create_job(&env.source, short_options()).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    wait_idle(&m).await;

    let state = m.get_job(&job.job_id).unwrap();
    assert_eq!(
        state.status,
        JobStatus::Done,
        "{:?}\n{}",
        state.error,
        read_log(&m, &job.job_id)
    );
    assert_eq!(statuses(&state), [D; 7]);

    let dir = m.job_dir(&job.job_id).unwrap();
    let info: SourceInfo =
        serde_json::from_slice(&std::fs::read(dir.join(SOURCE_FILE)).unwrap()).unwrap();
    assert!(info.has_audio);
    assert!(
        (info.duration_sec - 3.0).abs() < 0.2,
        "{}",
        info.duration_sec
    );
    assert_eq!((info.width, info.height), (320, 240));
    for s in &Stage::ALL[1..] {
        assert!(dir.join(format!("stub-{s}.txt")).is_file(), "{s}");
    }
    assert!(!std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        n.ends_with(".part") || n.ends_with(".tmp")
    }));

    // Живой прогресс заглушек: промежуточные значения между 0 и 100.
    let progress = env.events.progress.lock().unwrap().clone();
    let audio: Vec<f64> = progress
        .iter()
        .filter(|e| e.stage == Stage::Audio)
        .map(|e| e.pct)
        .collect();
    assert_eq!(audio.first(), Some(&0.0));
    assert_eq!(audio.last(), Some(&100.0));
    assert!(audio.iter().any(|p| *p > 0.0 && *p < 100.0), "{audio:?}");

    let log = read_log(&m, &job.job_id);
    assert!(log.contains("[probe] $ ffprobe.exe"), "{log}");
    assert!(log.contains("тестовый ролик.mp4"), "{log}");
    assert!(log.contains("[audio] $ ffmpeg.exe"), "{log}");
    assert!(log.contains("код возврата 0"), "{log}");
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn cancel_kills_ffmpeg_within_a_second() {
    let env = Env::new("int-cancel", 3.0, true).await;
    let m = env.manager(stub(30.0));
    let job = m.create_job(&env.source, short_options()).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    let pid = wait_stage_pid(&m, &job.job_id, Stage::Audio, 1).await;
    assert!(process_alive(pid));

    let started = Instant::now();
    m.cancel_job(&job.job_id).await;
    assert!(
        wait_process_gone(pid, Duration::from_secs(1)),
        "ffmpeg {pid} жив"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );

    let state = m.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Cancelled);
    assert_eq!(statuses(&state), [D, P, P, P, P, P, P]);

    // «Продолжить» запускает именно audio; probe не повторяется.
    m.run_pipeline(&job.job_id, None).unwrap();
    let pid2 = wait_stage_pid(&m, &job.job_id, Stage::Audio, 2).await;
    assert_ne!(pid, pid2);
    m.cancel_job(&job.job_id).await;
    let log = read_log(&m, &job.job_id);
    assert_eq!(log.matches("[probe] старт").count(), 1, "{log}");
    assert_eq!(log.matches("[audio] старт").count(), 2, "{log}");
    assert!(log.contains("запуск с этапа audio"), "{log}");
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn stub_fail_then_retry_reaches_done() {
    let env = Env::new("int-fail", 3.0, true).await;
    let failing = env.manager(StubConfig {
        sec: Some(1.0),
        fail: Some(Stage::Transcribe),
    });
    let job = failing.create_job(&env.source, short_options()).unwrap();
    failing.run_pipeline(&job.job_id, None).unwrap();
    wait_idle(&failing).await;

    let state = failing.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Error);
    assert_eq!(statuses(&state), [D, D, E, P, P, P, P]);
    let err = state.error.unwrap();
    assert_eq!(err.stage, Stage::Transcribe);
    assert!(err.message.contains("REELS_STUB_FAIL"), "{}", err.message);
    let log = read_log(&failing, &job.job_id);
    assert!(
        log.contains("REELS_STUB_FAIL=transcribe: этап остановлен"),
        "{log}"
    );

    // «Перезапуск приложения без переменной»: новый менеджер на той же папке.
    let m = env.manager(stub(1.0));
    assert_eq!(m.recover_on_startup(), 0);
    m.run_pipeline(&job.job_id, None).unwrap();
    wait_idle(&m).await;
    let state = m.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Done, "{:?}", state.error);
    let log = read_log(&m, &job.job_id);
    assert_eq!(log.matches("[audio] старт").count(), 1, "{log}");
    assert_eq!(log.matches("[transcribe] старт").count(), 2, "{log}");
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn crash_mid_stage_recovers_as_interrupted() {
    let env = Env::new("int-crash", 3.0, true).await;
    let m = env.manager(stub(30.0));
    let job = m.create_job(&env.source, short_options()).unwrap();
    m.run_pipeline(&job.job_id, None).unwrap();
    wait_stage_pid(&m, &job.job_id, Stage::Audio, 1).await;

    // Снимок state.json посреди этапа — так он выглядит, если приложение упало.
    let dir = m.job_dir(&job.job_id).unwrap();
    let crashed = std::fs::read(dir.join(store::STATE_FILE)).unwrap();
    m.cancel_job(&job.job_id).await;
    std::fs::write(dir.join(store::STATE_FILE), &crashed).unwrap();
    std::fs::write(dir.join("stub-audio.txt.part"), b"half").unwrap();
    assert_eq!(m.get_job(&job.job_id).unwrap().status, JobStatus::Running);

    // Следующий запуск приложения.
    let m = env.manager(stub(1.0));
    assert_eq!(m.recover_on_startup(), 1);
    let state = m.get_job(&job.job_id).unwrap();
    assert_eq!(state.status, JobStatus::Interrupted);
    assert_eq!(statuses(&state), [D, P, P, P, P, P, P]);
    assert!(!dir.join("stub-audio.txt.part").exists());
    assert!(m.list_jobs().iter().any(|j| j.job_id == job.job_id));

    m.run_pipeline(&job.job_id, None).unwrap();
    wait_idle(&m).await;
    assert_eq!(m.get_job(&job.job_id).unwrap().status, JobStatus::Done);
}

#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn probe_rejects_unusable_sources() {
    async fn probe_error(env: &Env) -> String {
        let m = env.manager(stub(1.0));
        let job = m.create_job(&env.source, JobOptions::default()).unwrap();
        m.run_pipeline(&job.job_id, None).unwrap();
        let state = wait_until(&m, &job.job_id, "ошибка probe", |s| {
            s.status == JobStatus::Error
        })
        .await;
        assert_eq!(state.stages.probe, StageStatus::Error);
        assert!(!m.job_dir(&job.job_id).unwrap().join(SOURCE_FILE).exists());
        wait_idle(&m).await;
        state.error.unwrap().message
    }

    let silent = Env::new("int-probe-silent", 16.0, false).await;
    assert_eq!(
        probe_error(&silent).await,
        "В видео нет звука — нечего распознавать"
    );

    let short = Env::new("int-probe-short", 3.0, true).await;
    assert_eq!(
        probe_error(&short).await,
        "Видео короче 15 с — из него не сделать ролик"
    );

    let not_video = Env::new("int-probe-text", 1.0, true).await;
    std::fs::write(&not_video.source, "это не видео").unwrap();
    // Отпечаток в задаче снимается при create_job — после перезаписи файла.
    assert_eq!(
        probe_error(&not_video).await,
        "Файл не похож на видео или повреждён"
    );
}

/// Помощник для [`job_object_kills_children_when_parent_dies`]: запускается отдельным
/// процессом, стартует ffmpeg через `Sidecars` (тот попадает в Job Object), печатает его
/// PID и ждёт, пока его убьют.
#[tokio::test]
#[ignore = "помощник job_object_kills_children_when_parent_dies"]
async fn job_object_helper() {
    if std::env::var_os("REELS_JOB_OBJECT_HELPER").is_none() {
        return;
    }
    let proc = sidecars()
        .spawn(
            Sidecar::Ffmpeg,
            StubStage::args(120.0),
            SpawnOptions::default(),
        )
        .unwrap();
    println!("PID={}", proc.pid());
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    tokio::time::sleep(Duration::from_secs(120)).await;
    drop(proc);
}

/// Приложение «снято через Диспетчер задач» (TerminateProcess): его ffmpeg умирает
/// вместе с ним благодаря Job Object.
#[test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
fn job_object_kills_children_when_parent_dies() {
    let mut helper = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "jobs::integration_tests::job_object_helper",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("REELS_JOB_OBJECT_HELPER", "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let stdout = helper.stdout.take().unwrap();
    let pid: Option<u32> = std::io::BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        // libtest печатает «test … ... » перед запуском: PID= может быть в середине.
        .find_map(|l| {
            l.split_once("PID=")
                .and_then(|(_, p)| p.trim().parse().ok())
        });
    let Some(pid) = pid else {
        let _ = helper.kill();
        panic!("помощник не напечатал PID");
    };
    assert!(process_alive(pid), "ffmpeg {pid} не запустился");

    helper.kill().unwrap(); // TerminateProcess, как «Снять задачу»
    let _ = helper.wait();
    assert!(
        wait_process_gone(pid, Duration::from_secs(2)),
        "ffmpeg {pid} пережил родителя"
    );
}
