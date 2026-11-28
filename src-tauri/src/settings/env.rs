//! Переменные окружения для проверки «чистой установки» (работают и в release) и язык
//! интерфейса Windows.
//!
//! - `REELS_DATA_DIR=<папка>` — корень вместо `<appData>` и `<localAppData>` программы:
//!   там окажутся `settings.json`, `hw.json`, `whisper-gpu.json`, `models/`, `jobs/` и профиль
//!   WebView2 (localStorage). Подмена делается штатно — `app.appDirectoriesOverride` Tauri
//!   до запуска, поэтому за ней идут и пути `$APPLOCALDATA` области asset protocol.
//! - `REELS_KEYRING_SERVICE=<имя>` — служба Credential Manager вместо `ReelsMaker`.

use std::path::PathBuf;

use crate::i18n::Lang;

pub const DATA_DIR_ENV: &str = "REELS_DATA_DIR";
pub const KEYRING_SERVICE_ENV: &str = "REELS_KEYRING_SERVICE";

fn var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// `REELS_DATA_DIR` — абсолютный путь (папка создаётся). Относительный путь Tauri разрешил
/// бы от exe, а это не то, что ждёт проверяющий, — такой путь игнорируется с сообщением.
pub fn data_dir_override() -> Option<PathBuf> {
    let v = var(DATA_DIR_ENV)?;
    let p = PathBuf::from(&v);
    if !p.is_absolute() {
        eprintln!("[settings] {DATA_DIR_ENV} must be an absolute path, ignored: {v}");
        return None;
    }
    if let Err(e) = std::fs::create_dir_all(&p) {
        eprintln!("[settings] {DATA_DIR_ENV}: can't create {v}: {e}");
        return None;
    }
    Some(p)
}

/// `REELS_KEYRING_SERVICE` — имя службы ключей.
pub fn keyring_service_override() -> Option<String> {
    var(KEYRING_SERVICE_ENV)
}

/// Язык интерфейса по LANGID: русский, украинский, белорусский, казахский → RU, иначе EN.
pub fn lang_for_langid(langid: u16) -> Lang {
    match langid & 0x3FF {
        0x19 | 0x22 | 0x23 | 0x3F => Lang::Ru,
        _ => Lang::En,
    }
}

/// Язык интерфейса Windows (`GetUserDefaultUILanguage`).
pub fn windows_ui_lang() -> Lang {
    #[cfg(windows)]
    {
        // SAFETY: функция без аргументов, только читает настройку пользователя.
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        lang_for_langid(id)
    }
    #[cfg(not(windows))]
    {
        Lang::En
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn langid_mapping() {
        assert_eq!(lang_for_langid(0x0419), Lang::Ru); // ru-RU
        assert_eq!(lang_for_langid(0x0819), Lang::Ru); // ru-MD
        assert_eq!(lang_for_langid(0x0422), Lang::Ru); // uk-UA
        assert_eq!(lang_for_langid(0x0423), Lang::Ru); // be-BY
        assert_eq!(lang_for_langid(0x043F), Lang::Ru); // kk-KZ
        assert_eq!(lang_for_langid(0x0409), Lang::En); // en-US
        assert_eq!(lang_for_langid(0x0809), Lang::En); // en-GB
        assert_eq!(lang_for_langid(0x0407), Lang::En); // de-DE
        assert_eq!(lang_for_langid(0x0415), Lang::En); // pl-PL
        assert_eq!(lang_for_langid(0x0443), Lang::En); // uz-Latn (редкая локаль → EN)
    }

    #[test]
    fn real_windows_lang_is_some_lang() {
        let _ = windows_ui_lang();
    }
}
