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
