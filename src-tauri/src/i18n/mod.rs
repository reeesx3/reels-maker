//! Каталог сообщений для пользователя: русский и английский (этап 10).
//!
//! Каждое сообщение — функция `fn имя(l: Lang, …) -> String` с `match` по языку: оба
//! перевода лежат рядом, а пропуск языка не скомпилируется. Модули — по областям
//! (`settings`, `jobs`, `transcribe`, …). Кириллица в строковых литералах Rust допустима
//! только здесь (и в тестах и данных — см. тест-сторож `guard`).
//!
//! Язык:
//! - **задачи** — `JobOptions.uiLanguage`, фиксируется при `create_job`: всё, что пишется в
//!   файлы задачи (ошибки, предупреждения, `fallbackReason`, `reason` клипов);
//! - **интерфейса** — [`ui_lang`]: ошибки команд, проверка ключей, настройки, тексты для
//!   экранов (названия стилей, причина выбора модели).
//!
//! `job.log`, `eprintln!` и технические подробности ошибок — по-английски, без каталога.

pub mod common;
pub mod edit;
pub mod export;
pub mod facetrack;
#[cfg(test)]
mod guard;
pub mod highlights;
pub mod hw;
pub mod jobs;
pub mod media;
pub mod models;
pub mod render;
pub mod settings;
pub mod subtitles;
pub mod transcribe;
pub mod update;

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// Язык интерфейса и текстов задачи.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    /// Старые задачи без `uiLanguage` — русские (до этапа 10 интерфейс был только русским).
    #[default]
    Ru,
    En,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ru" => Some(Self::Ru),
            "en" => Some(Self::En),
            _ => None,
        }
    }

    /// Название языка для промпта LLM (`reason` клипов).
    #[allow(dead_code)] // подключается вместе с языком задачи
    pub fn english_name(self) -> &'static str {
        match self {
            Self::Ru => "Russian",
            Self::En => "English",
        }
    }
}

static UI_LANG: AtomicU8 = AtomicU8::new(0);

/// Текущий язык интерфейса (меняется в `set_settings`).
pub fn ui_lang() -> Lang {
    match UI_LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Ru,
    }
}

pub fn set_ui_lang(l: Lang) {
    UI_LANG.store(
        match l {
            Lang::Ru => 0,
            Lang::En => 1,
        },
        Ordering::Relaxed,
    );
}

/// Выбрать перевод без форматирования.
pub fn tr(l: Lang, ru: &str, en: &str) -> String {
    match l {
        Lang::Ru => ru.to_owned(),
        Lang::En => en.to_owned(),
    }
}

#[cfg(test)]
/// Есть ли в строке кириллица (тесты: английские тексты не должны её содержать).
pub fn has_cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_parse_and_names() {
        assert_eq!(Lang::parse(" EN "), Some(Lang::En));
        assert_eq!(Lang::parse("ru"), Some(Lang::Ru));
        assert_eq!(Lang::parse("de"), None);
        assert_eq!(Lang::default(), Lang::Ru);
        assert_eq!(serde_json::to_string(&Lang::En).unwrap(), "\"en\"");
        assert_eq!(Lang::En.english_name(), "English");
    }
}
