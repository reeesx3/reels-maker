//! Общие помощники для тестов.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::sidecar::Sidecars;

/// Временная папка, удаляется при drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("reels-maker-test-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Бинарники из `src-tauri/binaries` (та же раскладка `ffmpeg/`, `whisper/`, что в ресурсах).
pub fn sidecars() -> Sidecars {
    Sidecars::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries"))
}

/// Жив ли процесс с этим PID (не завершён). PID, который не удаётся открыть, считается
/// завершённым.
pub fn process_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: обычные вызовы Win32, хендл закрывается здесь же.
    unsafe {
        let Ok(h) = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) else {
            return false;
        };
        let alive = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(h);
        alive
    }
}

/// Сгенерировать тестовое видео настоящим ffmpeg: `testsrc2` 320×240 и, если `audio`,
/// синус 440 Гц.
pub async fn make_test_video(path: &Path, secs: f64, audio: bool) {
    use crate::sidecar::{RunOptions, Sidecar};
    let d = format!("{secs}");
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut push = |a: &str| args.push(a.into());
    for a in ["-v", "error", "-y", "-f", "lavfi", "-i"] {
        push(a);
    }
    push(&format!("testsrc2=s=320x240:r=30:d={d}"));
    if audio {
        for a in ["-f", "lavfi", "-i"] {
            push(a);
        }
        push(&format!("sine=frequency=440:duration={d}"));
        for a in ["-c:a", "aac"] {
            push(a);
        }
    }
    for a in [
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
    ] {
        push(a);
    }
    args.push(path.as_os_str().to_owned());
    let out = sidecars()
        .run(Sidecar::Ffmpeg, &args, &RunOptions::default())
        .await
        .expect("ffmpeg");
    assert!(out.success(), "{}", out.stderr_text());
}

/// Ждать исчезновения процесса не дольше `limit`. `true` — исчез.
pub fn wait_process_gone(pid: u32, limit: std::time::Duration) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < limit {
        if !process_alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    !process_alive(pid)
}

/// Контекст одного этапа для тестов: задача по `source`, папка `dir`, события в память.
pub fn stage_ctx(
    dir: &Path,
    stage: crate::jobs::model::Stage,
    source: &Path,
    options: crate::jobs::model::JobOptions,
) -> (
    crate::jobs::stages::StageCtx,
    std::sync::Arc<crate::jobs::events::MemEvents>,
) {
    use std::sync::Arc;

    use crate::jobs::events::{MemEvents, Progress};
    use crate::jobs::log::JobLog;
    use crate::jobs::model::{JobState, SourceFingerprint};
    use crate::jobs::stages::StageCtx;
    use crate::sidecar::CancellationToken;

    std::fs::create_dir_all(dir).expect("job dir");
    let fp = crate::jobs::store::fingerprint(source).unwrap_or(SourceFingerprint {
        size_bytes: 0,
        mtime_ms: 0,
    });
    let job = JobState::new(
        "20261121-000000-test".into(),
        source.to_string_lossy().into_owned(),
        fp,
        options,
        0,
    );
    let events = Arc::new(MemEvents::default());
    let ctx = StageCtx {
        stage,
        dir: dir.to_path_buf(),
        progress: Progress::new(job.job_id.clone(), stage, events.clone()),
        job,
        sidecars: sidecars(),
        cancel: CancellationToken::new(),
        log: Arc::new(JobLog::open(dir)),
    };
    (ctx, events)
}

/// Выполнить `probe` в папке задачи (нужен `source.json` для следующих этапов).
pub async fn run_probe(dir: &Path, source: &Path) {
    use crate::jobs::model::{JobOptions, Stage};
    use crate::jobs::stages::StageRunner;
    let opts = JobOptions {
        min_sec: 1.0,
        ..JobOptions::default()
    };
    let (ctx, _) = stage_ctx(dir, Stage::Probe, source, opts);
    if let Err(e) = crate::pipeline::probe::ProbeStage.run(&ctx).await {
        panic!("probe: {e:?}");
    }
}

/// Сведения о железе машины разработки (Ryzen 7 8845HS, Radeon 780M) для тестов.
pub fn hw_info() -> crate::hw::HwInfo {
    use crate::hw::encoders::EncoderProbe;
    use crate::hw::gpu::{GpuInfo, Vendor};
    use crate::hw::tools::{FfmpegInfo, WhisperInfo};
    use crate::hw::{CpuInfo, HwInfo};
    let enc = |name: &str| EncoderProbe {
        name: name.into(),
        ok: true,
        ms: 100,
        error: None,
    };
    HwInfo {
        os: "windows".into(),
        os_version: "26300".into(),
        arch: "x86_64".into(),
        cpu: CpuInfo {
            name: "AMD Ryzen 7 8845HS".into(),
            physical_cores: 8,
            logical_cores: 16,
        },
        ram_total_mb: 32_000,
        ram_available_mb: 16_000,
        gpus: vec![GpuInfo {
            name: "AMD Radeon 780M Graphics".into(),
            vendor: Vendor::Amd,
            dedicated_vram_mb: 512,
            integrated: true,
            driver_version: Some("31.0.22042.4001".into()),
            pci_vendor_id: 0x1002,
            pci_device_id: 0x1900,
            luid: None,
        }],
        vulkan_available: true,
        vulkan_devices: vec![],
        ffmpeg: FfmpegInfo {
            found: true,
            version: Some("n8.1.3".into()),
            has_libass: true,
            has_libx264: true,
            error: None,
        },
        whisper: WhisperInfo {
            found: true,
            version: Some("v1.9.5".into()),
            error: None,
        },
        encoders: vec![enc("h264_amf"), enc("libx264")],
        best_encoder: Some("h264_amf".into()),
        recommended_model: "small".into(),
        model_reason: String::new(),
        detected_at: 0,
        from_cache: false,
        forced_cpu: false,
    }
}
