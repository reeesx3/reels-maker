//! Папка вшитых шрифтов: `<resource_dir>/fonts/` в установленном приложении, в `tauri dev`
//! та же раскладка в `target/debug/fonts/` (ресурсы копирует сборка Tauri, как `bin/`).

use std::path::{Path, PathBuf};

use crate::sidecar::strip_verbatim;

pub const FONTS_DIR: &str = "fonts";

/// Файлы шрифтов, которые нужны пресетам (порядок — как в `versions.json`).
pub const FONT_FILES: [&str; 3] = [
    "Montserrat-ExtraBold.ttf",
    "Montserrat-Bold.ttf",
    "Inter-SemiBold.ttf",
];

pub const FONTS_MISSING: &str = "Не найдены шрифты субтитров — переустановите программу";

/// `<resource_dir>/fonts`.
pub fn fonts_dir(resource_dir: &Path) -> PathBuf {
    strip_verbatim(resource_dir).join(FONTS_DIR)
}

/// Каких файлов не хватает в папке.
pub fn missing_fonts(dir: &Path) -> Vec<&'static str> {
    FONT_FILES
        .into_iter()
        .filter(|f| !dir.join(f).is_file())
        .collect()
}

/// Папка шрифтов в репозитории (тесты, примеры).
#[cfg(test)]
pub fn repo_fonts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join(FONTS_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_has_all_fonts() {
        assert!(missing_fonts(&repo_fonts_dir()).is_empty());
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        assert_eq!(
            fonts_dir(Path::new(r"\\?\C:\app")),
            PathBuf::from(r"C:\app\fonts")
        );
    }

    #[test]
    fn missing_reported() {
        let tmp = crate::test_util::TempDir::new("fonts-missing");
        assert_eq!(missing_fonts(tmp.path()), FONT_FILES.to_vec());
    }
}
