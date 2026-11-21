//! Атомарная запись файлов задачи.
//!
//! Файл пишется во временное имя рядом и переименовывается поверх старого
//! (`MoveFileExW(MOVEFILE_REPLACE_EXISTING)` внутри `std::fs::rename`). Переименование
//! повторяется несколько раз: антивирус или индексатор могут на мгновение держать файл
//! открытым, и тогда Windows отвечает «Отказано в доступе».

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RENAME_ATTEMPTS: u32 = 6;

/// Суффикс временных файлов этапов: `source.json.part`.
pub const PART_SUFFIX: &str = ".part";

/// `path` + суффикс (`state.json` → `state.json.tmp`).
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s: OsString = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Переименовать с повторами.
pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if attempt + 1 < RENAME_ATTEMPTS && e.kind() != io::ErrorKind::NotFound => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(25 * u64::from(attempt)));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Записать `path` атомарно через `path + tmp_suffix`.
pub fn write_atomic(path: &Path, bytes: &[u8], tmp_suffix: &str) -> io::Result<()> {
    let tmp = with_suffix(path, tmp_suffix);
    let res = std::fs::write(&tmp, bytes).and_then(|()| rename_with_retry(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Записать выход этапа атомарно через `*.part`.
pub fn write_output(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(path, bytes, PART_SUFFIX)
}

/// Удалить файл или папку; отсутствие — не ошибка.
pub fn remove_any(path: &Path) -> io::Result<()> {
    let res = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match res {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn atomic_write_replaces_and_leaves_no_tmp() {
        let tmp = TempDir::new("fsio-atomic");
        let path = tmp.path().join("папка с пробелом");
        std::fs::create_dir_all(&path).unwrap();
        let file = path.join("state.json");
        write_atomic(&file, b"one", ".tmp").unwrap();
        write_atomic(&file, b"two", ".tmp").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert!(!with_suffix(&file, ".tmp").exists());
    }

    /// Файл назначения открыт без FILE_SHARE_DELETE (как это делает антивирус):
    /// переименование ждёт и проходит, когда файл отпустили.
    #[test]
    fn rename_retries_while_target_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = TempDir::new("fsio-locked");
        let file = tmp.path().join("state.json");
        std::fs::write(&file, b"old").unwrap();
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ: ни записи, ни удаления
            .open(&file)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(locked);
        });
        write_atomic(&file, b"new", ".tmp").unwrap();
        releaser.join().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
    }

    #[test]
    fn remove_any_handles_files_dirs_and_missing() {
        let tmp = TempDir::new("fsio-remove");
        let f = tmp.path().join("a.txt");
        let d = tmp.path().join("frames");
        std::fs::write(&f, b"x").unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        remove_any(&f).unwrap();
        remove_any(&d).unwrap();
        remove_any(&tmp.path().join("missing")).unwrap();
        assert!(!f.exists() && !d.exists());
    }
}
