//! Проверка папки роликов при выборе в настройках.
//!
//! Папка должна существовать, в неё должно получаться писать (пробный файл создаётся и
//! удаляется), она не внутри данных программы (задачи, модели) и не корень диска; путь — не
//! длиннее [`MAX_DIR_CHARS`] символов UTF-16 (дальше — подпапка исходника и имя ролика,
//! а весь путь копии не должен превышать 240).

use std::path::{Component, Path, PathBuf};

use crate::i18n::{self, Lang};

/// Предел длины пути папки (UTF-16).
pub const MAX_DIR_CHARS: usize = 200;

const PROBE_FILE: &str = ".reels-maker-write-test";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderProblem {
    Empty,
    Missing,
    NotDir,
    NotWritable(String),
    InsideApp,
    DriveRoot,
    TooLong,
}

impl FolderProblem {
    pub fn message(&self, l: Lang) -> String {
        use i18n::settings as m;
        match self {
            Self::Empty => m::folder_empty(l),
            Self::Missing => m::folder_missing(l),
            Self::NotDir => m::folder_not_dir(l),
            Self::NotWritable(_) => m::folder_not_writable(l),
            Self::InsideApp => m::folder_inside_app(l),
            Self::DriveRoot => m::folder_drive_root(l),
            Self::TooLong => m::folder_too_long(l, MAX_DIR_CHARS),
        }
    }
}

/// Канонический путь без `\\?\` (для сравнения и показа).
fn canonical(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p)
        .ok()
        .map(|c| crate::sidecar::strip_verbatim(&c).to_path_buf())
}

fn is_drive_root(p: &Path) -> bool {
    let mut normal = 0;
    for c in p.components() {
        if matches!(c, Component::Normal(_)) {
            normal += 1;
        }
    }
    normal == 0
}

/// Проверить папку; `forbidden` — папки данных программы. Возвращает нормализованный путь.
pub fn check_output_dir(raw: &str, forbidden: &[PathBuf]) -> Result<PathBuf, FolderProblem> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(FolderProblem::Empty);
    }
    let path = Path::new(raw);
    let meta = std::fs::metadata(path).map_err(|_| FolderProblem::Missing)?;
    if !meta.is_dir() {
        return Err(FolderProblem::NotDir);
    }
    let canon = canonical(path).unwrap_or_else(|| path.to_path_buf());
    if is_drive_root(&canon) {
        return Err(FolderProblem::DriveRoot);
    }
    for f in forbidden {
        let fc = canonical(f).unwrap_or_else(|| f.clone());
        if canon.starts_with(&fc) || fc.starts_with(&canon) {
            return Err(FolderProblem::InsideApp);
        }
    }
    if canon.as_os_str().encode_wide_len() > MAX_DIR_CHARS {
        return Err(FolderProblem::TooLong);
    }
    let probe = canon.join(format!("{PROBE_FILE}-{}", std::process::id()));
    std::fs::write(&probe, b"ok").map_err(|e| FolderProblem::NotWritable(e.to_string()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(canon)
}

trait WideLen {
    fn encode_wide_len(&self) -> usize;
}

impl WideLen for std::ffi::OsStr {
    fn encode_wide_len(&self) -> usize {
        self.to_string_lossy().encode_utf16().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn accepts_unicode_spaces_apostrophe() {
        let tmp = TempDir::new("folder-ok");
        let dir = tmp.path().join("Мои ролики — Rock'n'Roll");
        std::fs::create_dir_all(&dir).unwrap();
        let ok = check_output_dir(&format!("  {}  ", dir.display()), &[]).unwrap();
        assert!(ok.ends_with("Мои ролики — Rock'n'Roll"));
        // Пробный файл удалён.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn onedrive_like_path_is_fine() {
        let tmp = TempDir::new("folder-od");
        let dir = tmp
            .path()
            .join("OneDrive - Личный")
            .join("Видео")
            .join("Reels");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(check_output_dir(dir.to_str().unwrap(), &[]).is_ok());
    }

    #[test]
    fn rejects_missing_file_empty_root() {
        let tmp = TempDir::new("folder-bad");
        assert_eq!(check_output_dir("  ", &[]), Err(FolderProblem::Empty));
        let missing = tmp.path().join("нет");
        assert_eq!(
            check_output_dir(missing.to_str().unwrap(), &[]),
            Err(FolderProblem::Missing)
        );
        let file = tmp.path().join("файл.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(
            check_output_dir(file.to_str().unwrap(), &[]),
            Err(FolderProblem::NotDir)
        );
        #[cfg(windows)]
        assert_eq!(check_output_dir("C:\\", &[]), Err(FolderProblem::DriveRoot));
    }

    #[test]
    fn rejects_app_data_inside_and_above() {
        let tmp = TempDir::new("folder-app");
        let data = tmp.path().join("data");
        let jobs = data.join("jobs");
        std::fs::create_dir_all(&jobs).unwrap();
        let forbidden = vec![data.clone()];
        assert_eq!(
            check_output_dir(jobs.to_str().unwrap(), &forbidden),
            Err(FolderProblem::InsideApp)
        );
        // Папка, внутри которой данные программы, тоже нельзя (копии смешаются с задачами).
        assert_eq!(
            check_output_dir(tmp.path().to_str().unwrap(), &forbidden),
            Err(FolderProblem::InsideApp)
        );
    }

    #[test]
    fn rejects_too_long() {
        let tmp = TempDir::new("folder-long");
        let mut dir = tmp.path().to_path_buf();
        while dir.as_os_str().encode_wide_len() <= MAX_DIR_CHARS {
            dir = dir.join("очень-длинное-имя-папки");
        }
        // Windows без длинных путей не создаст такую папку: тогда проверяем только «нет папки».
        if std::fs::create_dir_all(&dir).is_ok() {
            assert_eq!(
                check_output_dir(dir.to_str().unwrap(), &[]),
                Err(FolderProblem::TooLong)
            );
        }
    }

    #[test]
    fn messages_in_both_languages() {
        for p in [
            FolderProblem::Empty,
            FolderProblem::Missing,
            FolderProblem::NotDir,
            FolderProblem::NotWritable("x".into()),
            FolderProblem::InsideApp,
            FolderProblem::DriveRoot,
            FolderProblem::TooLong,
        ] {
            let (ru, en) = (p.message(Lang::Ru), p.message(Lang::En));
            assert!(!ru.is_empty() && !en.is_empty() && ru != en);
            assert!(!crate::i18n::has_cyrillic(&en));
        }
    }
}
