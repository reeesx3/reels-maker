//! Модели whisper: таблица с закреплёнными размерами и SHA256, проверка, загрузка и
//! импорт файла, указанного пользователем.
//!
//! Папка моделей — `<localAppData>/models/`, общая для всех задач:
//! ```text
//! ggml-small.bin            готовая модель
//! ggml-small.bin.verified   отметка «хэш проверен»: размер + mtime + sha256
//! ggml-small.bin.part       недокачанный файл (докачка через HTTP Range)
//! ```
//! Модель не входит в выходы этапа `transcribe`: сброс этапа её не удаляет, а `.part`
//! переживает отмену — это осознанное исключение из правила «отмена удаляет `.part`»
//! (файл лежит вне папки задачи).
//!
//! Проверка:
//! - при каждой задаче — быстро: размер файла и отметка (размер + mtime);
//! - полный SHA256 (~2–4 с на 550 МБ) — один раз после загрузки или импорта, либо если
//!   отметки нет или она не совпала с файлом. Размер и хэш проверяются всегда — и для
//!   зеркала, и для файла, указанного вручную.
//!
//! Одновременно идёт не больше одной загрузки или импорта ([`ModelManager`] держит замок).

pub mod disk;
pub mod download;
pub mod shared;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::i18n::Lang;
use crate::jobs::fsio::{rename_with_retry, with_suffix, write_atomic};
pub use download::{DownloadEvent, DownloadOptions};

/// Ревизия (коммит) репозитория `ggerganov/whisper.cpp` на Hugging Face, из которой
/// берутся модели. Не `main`: файл по закреплённой ревизии не изменится.
pub const MODELS_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

/// Источники по порядку: сначала Hugging Face, потом зеркало (путь одинаковый).
pub const DEFAULT_BASE_URLS: [&str; 2] = ["https://huggingface.co", "https://hf-mirror.com"];

/// Только debug: подменить источники (`<url1>,<url2>`), например на локальный сервер.
#[cfg(debug_assertions)]
pub const BASE_URLS_ENV: &str = "REELS_MODEL_BASE_URLS";

/// Переопределить модель (для отладки; выбор в настройках — этап 10).
pub const MODEL_ENV: &str = "REELS_WHISPER_MODEL";

pub const VERIFIED_SUFFIX: &str = ".verified";
pub const PART_SUFFIX: &str = ".part";

/// Модель whisper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: &'static str,
    pub file: &'static str,
    pub size: u64,
    /// SHA256 в нижнем регистре (`lfs.oid` в API Hugging Face).
    pub sha256: &'static str,
    /// Пресет выравнивающих голов для `-dtw`.
    pub dtw: &'static str,
    pub revision: &'static str,
}

/// Все модели, которые может выбрать `hw::model::MODEL_RULES` (это проверяет тест).
/// Размеры и хэши сверены с
/// `https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/<MODELS_REVISION>`.
pub const MODELS: [ModelSpec; 3] = [
    ModelSpec {
        id: "large-v3-turbo-q5_0",
        file: "ggml-large-v3-turbo-q5_0.bin",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        dtw: "large.v3.turbo",
        revision: MODELS_REVISION,
    },
    ModelSpec {
        id: "small",
        file: "ggml-small.bin",
        size: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        dtw: "small",
        revision: MODELS_REVISION,
    },
    ModelSpec {
        id: "base",
        file: "ggml-base.bin",
        size: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        dtw: "base",
        revision: MODELS_REVISION,
    },
];

pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.id == id)
}

impl ModelSpec {
    /// Путь на сервере: `/ggerganov/whisper.cpp/resolve/<revision>/<file>`.
    pub fn url(&self, base: &str) -> String {
        format!(
            "{}/ggerganov/whisper.cpp/resolve/{}/{}",
            base.trim_end_matches('/'),
            self.revision,
            self.file
        )
    }
}

/// `ModelInfo` для UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub file: String,
    pub size_bytes: u64,
    pub installed: bool,
    /// Рекомендована по железу (этап 10; до него — «её возьмёт распознавание»).
    pub recommended: bool,
    /// Её возьмёт следующая задача (отладка → настройка → по железу).
    pub effective: bool,
    /// Выбрана в настройках явно.
    pub selected: bool,
    /// Нужна идущей задаче: удалить и отменить загрузку нельзя.
    pub in_use: bool,
    /// Идёт загрузка: последнее событие.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<shared::ModelEvent>,
}

/// Ошибки менеджера моделей. Тексты — по-русски, для пользователя.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelError {
    UnknownModel(String),
    /// Сеть недоступна или ни один источник не отдал файл.
    Download(String),
    /// Файл скачался, но хэш не совпал ни из одного источника.
    Corrupt(String),
    DiskFull {
        drive: String,
        need_bytes: u64,
        free_bytes: u64,
    },
    /// Указанный вручную файл — не эта модель.
    WrongFile(String),
    Io(String),
    Cancelled,
    /// Нельзя сейчас (модель нужна задаче или скачивается); текст готов.
    Busy(String),
}

impl ModelError {
    /// Текст для пользователя на языке `l`.
    pub fn message(&self, l: Lang) -> String {
        use crate::i18n::models as m;
        match self {
            Self::UnknownModel(id) => m::unknown_model(l, id),
            Self::Download(_) => m::download_failed(l),
            Self::Corrupt(_) => m::corrupt(l),
            Self::DiskFull {
                drive,
                need_bytes,
                free_bytes,
            } => m::disk_full(
                l,
                drive,
                &human_mb(l, *need_bytes),
                &human_mb(l, *free_bytes),
            ),
            Self::WrongFile(id) => m::wrong_file(l, id),
            Self::Io(e) => m::io(l, e),
            Self::Cancelled => m::cancelled(l),
            Self::Busy(text) => text.clone(),
        }
    }
}

/// Английский текст (журнал, технические подробности).
impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::En))
    }
}

impl std::error::Error for ModelError {}

/// Мегабайты для сообщений — двоичные, как в проводнике Windows: `487601967` → `"465 МБ"`.
pub fn human_mb(l: Lang, bytes: u64) -> String {
    crate::i18n::models::mb(l, mib(bytes))
}

/// Байты → целые МиБ.
pub fn mib(bytes: u64) -> u64 {
    (bytes as f64 / (1024.0 * 1024.0)).round() as u64
}

/// Отметка о проверенном хэше.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifiedMark {
    size: u64,
    mtime_ms: u64,
    sha256: String,
}

fn mtime_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// SHA256 файла в нижнем регистре. `on_progress(прочитано)` — примерно раз на 8 МБ.
pub fn sha256_file(path: &Path, mut on_progress: impl FnMut(u64)) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    let mut reported = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        if done - reported >= 8 << 20 {
            reported = done;
            on_progress(done);
        }
    }
    Ok(hex(&hasher.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Источники загрузки: по умолчанию [`DEFAULT_BASE_URLS`], в debug — из окружения.
pub fn base_urls_from_env() -> Vec<String> {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var(BASE_URLS_ENV) {
        let urls: Vec<String> = v
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if !urls.is_empty() {
            return urls;
        }
    }
    DEFAULT_BASE_URLS.iter().map(|s| (*s).to_owned()).collect()
}

/// Модель для задачи: `REELS_WHISPER_MODEL` (отладка) → выбор в настройках (`"auto"` —
/// пропустить) → рекомендованная по железу.
pub fn choose_model(recommended: &str, preference: &str) -> &'static ModelSpec {
    std::env::var(MODEL_ENV)
        .ok()
        .and_then(|id| spec(id.trim()))
        .or_else(|| spec(preference.trim()))
        .or_else(|| spec(recommended))
        .unwrap_or(&MODELS[MODELS.len() - 1])
}

/// Менеджер моделей. Один на приложение (состояние Tauri), этапам передаётся через
/// конструктор пайплайна.
pub struct ModelManager {
    dir: PathBuf,
    base_urls: Vec<String>,
    user_agent: String,
    /// Одна загрузка или импорт за раз.
    lock: tokio::sync::Mutex<()>,
    /// Выбор модели в настройках (`"auto"` или id).
    preference: std::sync::RwLock<String>,
    /// Общие загрузки и модели, нужные задачам (этап 10, [`shared`]).
    registry: shared::Registry,
}

/// Что сообщает [`ModelManager::ensure`] по ходу дела.
#[derive(Debug, Clone, PartialEq)]
pub enum EnsureEvent {
    /// Ждём, пока закончится другая загрузка.
    Waiting,
    Download(DownloadEvent),
    /// Проверка SHA256: прочитано `done` из `total` байт.
    Verifying {
        done: u64,
        total: u64,
    },
}

impl ModelManager {
    pub fn new(dir: PathBuf, base_urls: Vec<String>, app_version: &str) -> Self {
        Self {
            dir,
            base_urls,
            user_agent: crate::net::user_agent(app_version),
            lock: tokio::sync::Mutex::new(()),
            preference: std::sync::RwLock::new("auto".into()),
            registry: shared::Registry::default(),
        }
    }

    /// Выбор модели в настройках (`"auto"` или id).
    pub fn set_preference(&self, id: &str) {
        if let Ok(mut p) = self.preference.write() {
            *p = id.to_owned();
        }
    }

    pub fn preference(&self) -> String {
        self.preference
            .read()
            .map(|p| p.clone())
            .unwrap_or_else(|_| "auto".into())
    }

    /// Модель следующей задачи: отладка → настройка → рекомендованная.
    pub fn choose(&self, recommended: &str) -> &'static ModelSpec {
        choose_model(recommended, &self.preference())
    }

    #[cfg(test)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, spec: &ModelSpec) -> PathBuf {
        self.dir.join(spec.file)
    }

    fn mark_path(&self, spec: &ModelSpec) -> PathBuf {
        with_suffix(&self.path(spec), VERIFIED_SUFFIX)
    }

    pub fn part_path(&self, spec: &ModelSpec) -> PathBuf {
        with_suffix(&self.path(spec), PART_SUFFIX)
    }

    /// Файл на месте и нужного размера (быстрая проверка, без хэша).
    pub fn installed(&self, spec: &ModelSpec) -> bool {
        std::fs::metadata(self.path(spec)).is_ok_and(|m| m.is_file() && m.len() == spec.size)
    }

    /// Отметка о хэше совпадает с файлом (размер + mtime).
    pub fn verified(&self, spec: &ModelSpec) -> bool {
        let Ok(meta) = std::fs::metadata(self.path(spec)) else {
            return false;
        };
        let Some(mark) = std::fs::read_to_string(self.mark_path(spec))
            .ok()
            .and_then(|t| serde_json::from_str::<VerifiedMark>(&t).ok())
        else {
            return false;
        };
        mark.size == spec.size
            && meta.len() == spec.size
            && mark.mtime_ms == mtime_ms(&meta)
            && mark.sha256 == spec.sha256
    }

    fn write_mark(&self, spec: &ModelSpec) -> std::io::Result<()> {
        let meta = std::fs::metadata(self.path(spec))?;
        let mark = VerifiedMark {
            size: meta.len(),
            mtime_ms: mtime_ms(&meta),
            sha256: spec.sha256.to_owned(),
        };
        let json = serde_json::to_vec_pretty(&mark).map_err(std::io::Error::other)?;
        write_atomic(&self.mark_path(spec), &json, ".tmp")
    }

    pub fn list(&self, recommended: &str) -> Vec<ModelInfo> {
        MODELS.iter().map(|m| self.info(m, recommended)).collect()
    }

    pub fn info(&self, spec: &ModelSpec, recommended: &str) -> ModelInfo {
        ModelInfo {
            id: spec.id.to_owned(),
            file: spec.file.to_owned(),
            size_bytes: spec.size,
            installed: self.installed(spec),
            recommended: spec.id == recommended,
            effective: self.choose(recommended).id == spec.id,
            selected: self.preference() == spec.id,
            in_use: self.in_use(spec.id),
            download: self.download_state(spec.id),
        }
    }

    /// Удалить модель, отметку и недокачанный файл. Нельзя, пока модель нужна идущей
    /// задаче или скачивается (отказ — [`ModelError::Busy`]).
    pub async fn delete(&self, spec: &ModelSpec) -> Result<(), ModelError> {
        if self.in_use(spec.id) {
            return Err(ModelError::Busy(crate::i18n::models::in_use(
                crate::i18n::ui_lang(),
                spec.id,
            )));
        }
        if self.downloading(spec.id) {
            return Err(ModelError::Busy(crate::i18n::models::downloading_now(
                crate::i18n::ui_lang(),
                spec.id,
            )));
        }
        let _guard = self.lock.lock().await;
        for p in [self.path(spec), self.mark_path(spec), self.part_path(spec)] {
            match std::fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ModelError::Io(format!("{}: {e}", p.display()))),
            }
        }
        Ok(())
    }

    /// Готовая проверенная модель или ошибка. Без загрузки: файл нужного размера с
    /// отметкой — сразу; без отметки — полный SHA256 (и отметка); не совпало — файл
    /// удаляется, `Ok(None)`.
    async fn check_existing(
        &self,
        spec: &'static ModelSpec,
        on_event: &(dyn Fn(EnsureEvent) + Send + Sync),
    ) -> Result<Option<PathBuf>, ModelError> {
        let path = self.path(spec);
        let Ok(meta) = std::fs::metadata(&path) else {
            return Ok(None);
        };
        if meta.len() != spec.size {
            // Обрезанный или чужой файл — перекачиваем.
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(self.mark_path(spec));
            return Ok(None);
        }
        if self.verified(spec) {
            return Ok(Some(path));
        }
        if self.verify_file(&path, spec, on_event).await? {
            self.write_mark(spec)
                .map_err(|e| ModelError::Io(e.to_string()))?;
            Ok(Some(path))
        } else {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(self.mark_path(spec));
            Ok(None)
        }
    }

    /// SHA256 файла совпадает с таблицей.
    async fn verify_file(
        &self,
        path: &Path,
        spec: &'static ModelSpec,
        on_event: &(dyn Fn(EnsureEvent) + Send + Sync),
    ) -> Result<bool, ModelError> {
        let total = std::fs::metadata(path)
            .map_err(|e| ModelError::Io(e.to_string()))?
            .len();
        on_event(EnsureEvent::Verifying { done: 0, total });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let p = path.to_path_buf();
        let task = tokio::task::spawn_blocking(move || {
            sha256_file(&p, |done| {
                let _ = tx.send(done);
            })
        });
        // Прогресс хэширования, пока считается.
        while let Some(done) = rx.recv().await {
            on_event(EnsureEvent::Verifying { done, total });
        }
        let hash = task
            .await
            .map_err(|e| ModelError::Io(e.to_string()))?
            .map_err(|e| ModelError::Io(e.to_string()))?;
        on_event(EnsureEvent::Verifying { done: total, total });
        Ok(hash == spec.sha256)
    }

    /// Найти модель, при необходимости скачать. Отмена прерывает загрузку, а `.part`
    /// остаётся для докачки.
    pub async fn ensure(
        &self,
        spec: &'static ModelSpec,
        opts: &DownloadOptions,
        on_event: &(dyn Fn(EnsureEvent) + Send + Sync),
    ) -> Result<PathBuf, ModelError> {
        // Быстрый путь без замка: проверенная модель на месте.
        if self.installed(spec) && self.verified(spec) {
            return Ok(self.path(spec));
        }
        let guard = match self.lock.try_lock() {
            Ok(g) => g,
            Err(_) => {
                on_event(EnsureEvent::Waiting);
                tokio::select! {
                    g = self.lock.lock() => g,
                    _ = opts.cancel.cancelled() => return Err(ModelError::Cancelled),
                }
            }
        };
        std::fs::create_dir_all(&self.dir).map_err(|e| ModelError::Io(e.to_string()))?;
        if let Some(path) = self.check_existing(spec, on_event).await? {
            return Ok(path);
        }

        let part = self.part_path(spec);
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let need = (spec.size + spec.size / 10).saturating_sub(have.min(spec.size));
        if let Some(free) = disk::free_bytes(&self.dir)
            && free < need
        {
            return Err(ModelError::DiskFull {
                drive: disk::drive_label(&self.dir),
                need_bytes: need,
                free_bytes: free,
            });
        }

        let mut corrupt = Vec::new();
        let mut failures = Vec::new();
        for base in &self.base_urls {
            let url = spec.url(base);
            match download::download(&url, &part, spec.size, &self.user_agent, opts, &|e| {
                on_event(EnsureEvent::Download(e))
            })
            .await
            {
                Ok(()) => {}
                Err(download::DownloadError::Cancelled) => return Err(ModelError::Cancelled),
                Err(download::DownloadError::Io(e)) => return Err(ModelError::Io(e)),
                Err(e) => {
                    failures.push(format!("{url}: {e}"));
                    continue;
                }
            }
            if self.verify_file(&part, spec, on_event).await? {
                rename_with_retry(&part, &self.path(spec))
                    .map_err(|e| ModelError::Io(e.to_string()))?;
                self.write_mark(spec)
                    .map_err(|e| ModelError::Io(e.to_string()))?;
                drop(guard);
                return Ok(self.path(spec));
            }
            corrupt.push(url);
            let _ = std::fs::remove_file(&part);
        }
        if !corrupt.is_empty() && failures.is_empty() {
            Err(ModelError::Corrupt(format!(
                "SHA256 mismatch: {}",
                corrupt.join(", ")
            )))
        } else if !corrupt.is_empty() {
            Err(ModelError::Corrupt(format!(
                "SHA256 mismatch: {}; errors: {}",
                corrupt.join(", "),
                failures.join("; ")
            )))
        } else {
            Err(ModelError::Download(failures.join("; ")))
        }
    }

    /// Импорт файла модели, указанного пользователем: проверка размера и SHA256,
    /// копирование через `.import.part` и rename. Исходный файл не трогаем.
    pub async fn import(&self, spec: &'static ModelSpec, src: &Path) -> Result<(), ModelError> {
        let meta = std::fs::metadata(src).map_err(|e| ModelError::Io(e.to_string()))?;
        if !meta.is_file() || meta.len() != spec.size {
            return Err(ModelError::WrongFile(spec.id.to_owned()));
        }
        let _guard = self.lock.lock().await;
        let noop = |_: EnsureEvent| {};
        if !self.verify_file(src, spec, &noop).await? {
            return Err(ModelError::WrongFile(spec.id.to_owned()));
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| ModelError::Io(e.to_string()))?;
        let dest = self.path(spec);
        let tmp = with_suffix(&dest, ".import.part");
        let src_owned = src.to_path_buf();
        let tmp_owned = tmp.clone();
        let copied = tokio::task::spawn_blocking(move || std::fs::copy(&src_owned, &tmp_owned))
            .await
            .map_err(|e| ModelError::Io(e.to_string()))?;
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&tmp);
            return Err(ModelError::Io(e.to_string()));
        }
        rename_with_retry(&tmp, &dest).map_err(|e| ModelError::Io(e.to_string()))?;
        // Недокачанный файл больше не нужен.
        let _ = std::fs::remove_file(self.part_path(spec));
        self.write_mark(spec)
            .map_err(|e| ModelError::Io(e.to_string()))
    }
}

#[cfg(test)]
mod tests;
