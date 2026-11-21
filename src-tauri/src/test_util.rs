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
