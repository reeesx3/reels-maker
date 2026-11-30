//! Проводник и браузер: открыть файл или папку в программе по умолчанию, показать файл в
//! Проводнике с выделением, открыть ссылку в браузере.
//!
//! Открываемые пути проверяются ([`allowed`]): только внутри папки задач и внутри папок
//! роликов из `export.json`. Пути канонизируются (`..`, символьные ссылки и соединения
//! раскрываются) — ссылка изнутри разрешённой папки наружу не проходит. Ссылки — только
//! `https://` на страницы получения ключей ([`URL_HOSTS`]).
//!
//! Это не наши дочерние процессы: к Job Object они не привязываются и переживают
//! приложение. `tauri-plugin-opener`/`shell` не используем.

use std::path::{Path, PathBuf};

/// Хосты, которые можно открыть в браузере.
use crate::i18n::{common, ui_lang};

pub const URL_HOSTS: [&str; 2] = ["aistudio.google.com", "console.groq.com"];

/// Страница релизов проекта (кнопка в окне обновления, этап 11) — ровно она, не весь github.com.
pub const RELEASES_URL: &str = "https://github.com/reeesx3/reels-maker/releases";

/// Канонический путь `path`, если он существует и лежит внутри одного из `roots`
/// (несуществующие корни пропускаются).
pub fn allowed(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let p = dunce(
        path.canonicalize()
            .map_err(|_| common::path_not_found(ui_lang()))?,
    );
    let ok = roots
        .iter()
        .filter_map(|r| r.canonicalize().ok().map(dunce))
        .any(|r| p.starts_with(&r));
    if ok {
        Ok(p)
    } else {
        Err(common::open_not_allowed(ui_lang()))
    }
}

/// Убрать префикс `\\?\` после `canonicalize` (Проводник и плееры его не любят).
fn dunce(p: PathBuf) -> PathBuf {
    crate::sidecar::strip_verbatim(&p)
}

/// Ссылка из белого списка: `https://<хост>/…`.
pub fn url_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (URL_HOSTS.contains(&host)
        || url == RELEASES_URL
        || url.starts_with(&format!("{RELEASES_URL}/")))
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"')
}

/// Открыть файл или папку в программе по умолчанию.
pub fn open(path: &Path) -> Result<(), String> {
    shell_execute(path.as_os_str())
}

/// Открыть ссылку в браузере по умолчанию.
pub fn open_url(url: &str) -> Result<(), String> {
    if !url_allowed(url) {
        return Err(common::url_not_allowed(ui_lang()));
    }
    shell_execute(std::ffi::OsStr::new(url))
}

#[cfg(windows)]
fn shell_execute(target: &std::ffi::OsStr) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = target.encode_wide().chain(Some(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    // SAFETY: строки оканчиваются нулём и живут до конца вызова.
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // По документации успех — значение больше 32.
    if h.0 as usize > 32 {
        Ok(())
    } else {
        Err(common::open_failed(
            ui_lang(),
            &target.to_string_lossy(),
            h.0 as usize,
        ))
    }
}

#[cfg(not(windows))]
fn shell_execute(_target: &std::ffi::OsStr) -> Result<(), String> {
    Err(common::windows_only(ui_lang()))
}

/// Показать файл в Проводнике с выделением (`SHOpenFolderAndSelectItems`). Блокирующая
/// (COM) — вызывать из `spawn_blocking`.
#[cfg(windows)]
pub fn reveal(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: COM инициализируется и снимается в этом же потоке; ITEMIDLIST освобождается.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        let res = if pidl.is_null() {
            Err(common::reveal_not_found(
                ui_lang(),
                &path.display().to_string(),
            ))
        } else {
            let r = SHOpenFolderAndSelectItems(pidl, None, 0)
                .map_err(|e| common::explorer_failed(ui_lang(), &e.to_string()));
            ILFree(Some(pidl));
            r
        };
        if com.is_ok() {
            CoUninitialize();
        }
        res
    }
}

#[cfg(not(windows))]
pub fn reveal(_path: &Path) -> Result<(), String> {
    Err(common::windows_only(ui_lang()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn urls() {
        assert!(url_allowed("https://aistudio.google.com/apikey"));
        assert!(url_allowed("https://console.groq.com/keys"));
        assert!(url_allowed(RELEASES_URL));
        assert!(url_allowed(
            "https://github.com/reeesx3/reels-maker/releases/tag/v0.11.0"
        ));
        assert!(!url_allowed(
            "https://github.com/reeesx3/reels-maker/releases-evil"
        ));
        assert!(!url_allowed("https://github.com/someone/else"));
        for bad in [
            "http://aistudio.google.com/apikey",
            "https://aistudio.google.com.evil.com/",
            "https://evil.com/?https://console.groq.com",
            "https://console.groq.com@evil.com/",
            "file:///C:/Windows/System32/calc.exe",
            "https://console.groq.com/ \" & calc",
            "C:\\Windows\\notepad.exe",
        ] {
            assert!(!url_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn paths_inside_roots_only() {
        let tmp = TempDir::new("shell-allowed");
        let jobs = tmp.path().join("jobs");
        let export = tmp
            .path()
            .join("Видео")
            .join("Reels Maker")
            .join("Мой ролик");
        let out = jobs.join("j1").join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(&export).unwrap();
        std::fs::write(out.join("c01.mp4"), b"x").unwrap();
        std::fs::write(export.join("01 — a.mp4"), b"x").unwrap();
        let secret = tmp.path().join("secret.txt");
        std::fs::write(&secret, b"x").unwrap();
        let roots = [jobs.clone(), export.clone(), tmp.path().join("нет такой")];

        assert!(allowed(&out.join("c01.mp4"), &roots).is_ok());
        assert!(allowed(&export.join("01 — a.mp4"), &roots).is_ok());
        assert!(allowed(&export, &roots).is_ok());
        assert!(allowed(&jobs.join("j1"), &roots).is_ok());
        // `..` наружу.
        assert_eq!(
            allowed(
                &out.join("..").join("..").join("..").join("secret.txt"),
                &roots
            ),
            Err(common::open_not_allowed(crate::i18n::Lang::Ru))
        );
        // Соседняя папка с похожим именем.
        let jobs2 = tmp.path().join("jobs2");
        std::fs::create_dir_all(&jobs2).unwrap();
        assert!(allowed(&jobs2, &roots).is_err());
        // Другой диск.
        assert!(allowed(Path::new("C:\\Windows\\notepad.exe"), &roots).is_err());
        // Несуществующий путь.
        assert!(allowed(&out.join("нет.mp4"), &roots).is_err());
    }

    /// Соединение (junction) внутри папки задач, ведущее наружу, не проходит.
    #[cfg(windows)]
    #[test]
    fn junction_outside_is_rejected() {
        let tmp = TempDir::new("shell-junction");
        let jobs = tmp.path().join("jobs");
        std::fs::create_dir_all(&jobs).unwrap();
        let outside = tmp.path().join("снаружи");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("x.txt"), b"x").unwrap();
        let link = jobs.join("link");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            eprintln!("mklink /J не удался — тест пропущен");
            return;
        }
        assert!(link.join("x.txt").is_file());
        assert_eq!(
            allowed(&link.join("x.txt"), std::slice::from_ref(&jobs)),
            Err(common::open_not_allowed(crate::i18n::Lang::Ru))
        );
    }
}
