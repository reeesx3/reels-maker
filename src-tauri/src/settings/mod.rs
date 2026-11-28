//! Настройки программы.
//!
//! - [`keys`] — ключи API в Windows Credential Manager (этап 4);
//! - [`app`] — `settings.json`: язык, режим и модель распознавания, папка роликов, опции
//!   новых задач, мастер первого запуска (этап 10);
//! - [`folder`] — проверка папки роликов;
//! - [`env`] — `REELS_DATA_DIR`, `REELS_KEYRING_SERVICE`, язык Windows.

pub mod app;
pub mod env;
pub mod folder;
pub mod keys;

use std::path::PathBuf;

use serde::Serialize;

pub use app::{Settings, SettingsStore, TranscriptionMode};
pub use keys::*;

/// Итоговые значения, которые нужны интерфейсу рядом с настройками.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    /// Корень папки роликов, куда пойдёт следующая задача.
    pub output_dir: String,
    /// `outputDir` не задан — используется `<Видео>\Reels Maker`.
    pub output_dir_is_default: bool,
    /// Задан ли ключ Groq (Турбо без него недоступен).
    pub groq_key: bool,
}

/// Значения, перекрытые переменными окружения (интерфейс показывает «задано переменной»).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyring_service: Option<String>,
}

/// Ответ `get_settings` / `set_settings` (`SettingsView` в ipc.ts).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub settings: Settings,
    pub resolved: Resolved,
    pub overrides: Overrides,
}

/// Где лежат данные программы (для проверки папки роликов и строк о подмене).
#[derive(Debug, Clone)]
pub struct DataDirs {
    /// `<appData>` (Roaming) программы.
    pub app_data: PathBuf,
    /// `<localAppData>` программы (задачи, модели).
    pub local_data: PathBuf,
    /// Задано `REELS_DATA_DIR`.
    pub overridden: bool,
}

impl DataDirs {
    pub fn forbidden(&self) -> Vec<PathBuf> {
        vec![self.app_data.clone(), self.local_data.clone()]
    }
}
