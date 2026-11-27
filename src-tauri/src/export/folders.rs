//! Куда копировать ролики.
//!
//! Корни по порядку: `<Видео>\Reels Maker` (известная папка `FOLDERID_Videos`; может быть
//! перенаправлена в OneDrive — это нормально), `<Документы>\Reels Maker`. В debug-сборке
//! `REELS_EXPORT_DIR` заменяет оба. Папка задачи — `<корень>\<имя исходника>`; если такое
//! имя уже занято не этой задачей — ` (2)`, ` (3)`… Своя папка известна из `export.json`.

use std::path::{Path, PathBuf};

use super::names;

pub const APP_FOLDER: &str = "Reels Maker";

/// Корни экспорта в «Видео» и «Документах» (те, что Windows вернула).
pub fn known_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_Videos};
        [FOLDERID_Videos, FOLDERID_Documents]
            .iter()
            .filter_map(known_folder)
            .map(|p| p.join(APP_FOLDER))
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Запасной корень: `<Документы>\Reels Maker`.
pub fn documents_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        known_folder(&windows::Win32::UI::Shell::FOLDERID_Documents).map(|p| p.join(APP_FOLDER))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    // SAFETY: id — указатель на константу; строку освобождаем CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = std::ffi::OsString::from_wide(p.as_wide());
        CoTaskMemFree(Some(p.0 as *const _));
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

/// `true`, если `p` лежит внутри `root` (без учёта регистра; пути не канонизируются).
pub fn is_inside(p: &Path, root: &Path) -> bool {
    let p = names::name_key(&p.to_string_lossy()).replace('/', "\\");
    let root = names::name_key(&root.to_string_lossy()).replace('/', "\\");
    let root = root.trim_end_matches('\\');
    p == root || p.starts_with(&format!("{root}\\"))
}

/// Папка роликов задачи (создаётся). `prev` — папка прошлого экспорта из `export.json`:
/// используется снова, если она не внутри папки задач (там бывает `out/` при откате) и её
/// можно создать. Иначе — первый корень, в котором удалось создать свободную папку.
/// `None` — ни один корень недоступен.
pub fn choose_dir(
    roots: &[PathBuf],
    prev: Option<&Path>,
    jobs_root: &Path,
    source_stem: &str,
) -> Option<PathBuf> {
    if let Some(prev) = prev
        && !is_inside(prev, jobs_root)
        && (prev.is_dir() || prev.parent().is_some_and(Path::is_dir))
        && std::fs::create_dir_all(prev).is_ok()
    {
        return Some(prev.to_owned());
    }
    let base = names::folder_name(source_stem);
    for root in roots {
        if std::fs::create_dir_all(root).is_err() {
            continue;
        }
        let name = names::free_name(&base, false, |n| root.join(n).exists());
        let dir = root.join(name);
        if std::fs::create_dir(&dir).is_ok() {
            return Some(dir);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn known_roots_exist_on_windows() {
        let roots = known_roots();
        assert_eq!(roots.len(), 2, "{roots:?}");
        assert!(roots.iter().all(|r| r.ends_with(APP_FOLDER)));
    }

    #[test]
    fn fresh_dir_conflicts_and_fallback() {
        let tmp = TempDir::new("export-folders");
        let jobs = tmp.path().join("jobs");
        // «Видео» недоступна: на месте папки — файл.
        let blocked = tmp.path().join("файл");
        std::fs::write(&blocked, b"x").unwrap();
        let videos = blocked.join(APP_FOLDER);
        let docs = tmp.path().join("Документы").join(APP_FOLDER);

        let a = choose_dir(&[videos.clone(), docs.clone()], None, &jobs, "Мой ролик").unwrap();
        assert_eq!(a, docs.join("Мой ролик"));
        assert!(a.is_dir());
        // Имя занято другой задачей → суффикс.
        let b = choose_dir(std::slice::from_ref(&docs), None, &jobs, "Мой ролик").unwrap();
        assert_eq!(b, docs.join("Мой ролик (2)"));
        // Своя папка из export.json — снова она.
        let again = choose_dir(std::slice::from_ref(&docs), Some(&a), &jobs, "Мой ролик").unwrap();
        assert_eq!(again, a);
        // Своя папка удалена пользователем — создаётся заново на том же месте.
        std::fs::remove_dir_all(&a).unwrap();
        assert_eq!(
            choose_dir(std::slice::from_ref(&docs), Some(&a), &jobs, "Мой ролик"),
            Some(a.clone())
        );
        // Прошлый экспорт был откатом в out/ задачи — ищем папку заново.
        let out = jobs.join("j1").join("out");
        let c = choose_dir(std::slice::from_ref(&docs), Some(&out), &jobs, "Мой ролик").unwrap();
        assert_eq!(c, docs.join("Мой ролик (3)"));
        // Ни один корень недоступен.
        assert_eq!(choose_dir(&[videos], None, &jobs, "x"), None);
    }

    #[test]
    fn inside_check() {
        let root = Path::new("C:\\Users\\u\\AppData\\Local\\app\\jobs");
        assert!(is_inside(
            Path::new("c:\\users\\u\\appdata\\local\\app\\jobs\\j\\out"),
            root
        ));
        assert!(is_inside(root, root));
        assert!(!is_inside(
            Path::new("C:\\Users\\u\\AppData\\Local\\app\\jobs2"),
            root
        ));
    }
}
