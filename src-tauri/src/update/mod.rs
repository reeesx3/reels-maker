//! Обновление программы (этап 11): `tauri-plugin-updater` + GitHub Releases.
//!
//! - Источник — `plugins.updater.endpoints` в `tauri.conf.json`
//!   (`…/releases/latest/download/latest.json`), подпись minisign проверяется всегда
//!   (`plugins.updater.pubkey`). В debug проверка выключена, пока не задан
//!   `REELS_UPDATER_ENDPOINT=<URL latest.json>` (переменная читается только в debug).
//! - При запуске release-сборки — тихая проверка в фоне (`updates.autoCheck`), находка —
//!   событие `update://available`; ошибки — только в лог (stderr).
//! - Установка запрещена, пока идёт обработка, перерендер или загрузка модели
//!   ([`install_block`]); на время загрузки обновления новые обработки и загрузки моделей
//!   отказываются ([`UpdateService::guard`]). Прогресс — `update://progress`.
//! - На Windows `Update::install` запускает NSIS-установщик (`/P /R` — passive, перезапуск
//!   программы после установки) и завершает процесс сам.

use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::i18n::{Lang, update as m};
use crate::jobs::Busy;
use crate::sidecar::CancellationToken;

pub const PROGRESS_EVENT: &str = "update://progress";
pub const AVAILABLE_EVENT: &str = "update://available";
/// Свой `latest.json` вместо GitHub (только debug): проверка потока до первого релиза.
pub const ENDPOINT_ENV: &str = "REELS_UPDATER_ENDPOINT";
/// Разделитель русской и английской части заметок (`scripts/release-assets.mjs`).
pub const NOTES_EN_MARKER: &str = "--- EN ---";
pub const MAX_NOTES_CHARS: usize = 4000;
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// Задержка автопроверки после запуска: не мешать старту окна и определению железа.
pub const AUTO_CHECK_DELAY: Duration = Duration::from_secs(3);

/// Найденная новая версия (`check_update`, `update://available`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    /// Заметки на языке интерфейса, простой текст.
    pub notes: String,
    /// `pub_date` из `latest.json` (RFC 3339), если есть.
    pub date: Option<String>,
}

/// `update://progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    /// `download` | `install` | `error` | `cancelled`.
    pub phase: &'static str,
    pub done: u64,
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Почему сейчас нельзя ставить обновление.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum Block {
    /// Идёт обработка задачи (в том числе ожидание лимита Gemini/Groq внутри неё).
    Pipeline { file_name: String },
    /// Идёт перерендер роликов.
    Rerender { file_name: String },
    /// Скачивается модель whisper (закрытие программы её прервёт).
    ModelDownload { model_id: String },
}

impl Block {
    pub fn message(&self, l: Lang) -> String {
        match self {
            Self::Pipeline { file_name } => m::blocked_job(l, file_name),
            Self::Rerender { file_name } => m::blocked_rerender(l, file_name),
            Self::ModelDownload { model_id } => m::blocked_model(l, model_id),
        }
    }
}

/// Можно ли ставить обновление: `None` — можно.
pub fn install_block(busy: Option<&Busy>, model_download: Option<&str>) -> Option<Block> {
    if let Some(b) = busy {
        let file_name = b.file_name.clone();
        return Some(if b.kind == "rerender" {
            Block::Rerender { file_name }
        } else {
            Block::Pipeline { file_name }
        });
    }
    model_download.map(|id| Block::ModelDownload {
        model_id: id.to_owned(),
    })
}

/// Заметки из `latest.json` для показа: часть на языке интерфейса (до/после
/// [`NOTES_EN_MARKER`]; нет английской — русская), без HTML-тегов и управляющих символов,
/// не длиннее [`MAX_NOTES_CHARS`] символов.
pub fn clean_notes(raw: &str, l: Lang) -> String {
    let raw = raw.replace("\r\n", "\n");
    let (ru, en) = match raw.split_once(NOTES_EN_MARKER) {
        Some((ru, en)) => (ru.trim(), en.trim()),
        None => (raw.trim(), ""),
    };
    let part = match l {
        Lang::En if !en.is_empty() => en,
        _ => ru,
    };
    let mut out = String::with_capacity(part.len());
    let mut in_tag = false;
    for c in part.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    let mut text = out
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    let text = text.trim();
    if text.chars().count() > MAX_NOTES_CHARS {
        let cut: String = text.chars().take(MAX_NOTES_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        text.to_owned()
    }
}

/// Вид сбоя проверки/загрузки — для понятного текста.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    /// Нет сети, DNS, таймаут, соединение сброшено.
    Offline,
    /// Сервер ответил не 2xx или отдал не тот `latest.json`.
    Server,
    /// Подпись не сошлась (или её нет / битая).
    Signature,
    Other,
}

pub fn classify(e: &tauri_plugin_updater::Error) -> FailKind {
    use tauri_plugin_updater::Error as E;
    match e {
        E::Reqwest(r) if r.is_connect() || r.is_timeout() || r.is_request() => FailKind::Offline,
        E::Reqwest(r) if r.is_status() || r.is_decode() || r.is_body() => FailKind::Server,
        E::Reqwest(_) => FailKind::Offline,
        E::ReleaseNotFound | E::Network(_) | E::Serialization(_) | E::Semver(_) => FailKind::Server,
        E::TargetNotFound(_) | E::TargetsNotFound(_) | E::UrlParse(_) => FailKind::Server,
        E::Minisign(_) | E::Base64(_) | E::SignatureUtf8(_) => FailKind::Signature,
        E::SignedVersionMismatch { .. } | E::MissingSignedVersion => FailKind::Signature,
        _ => FailKind::Other,
    }
}

/// Текст сбоя проверки для пользователя.
pub fn check_error_message(kind: FailKind, detail: &str, l: Lang) -> String {
    match kind {
        FailKind::Offline => m::offline(l),
        FailKind::Server => m::server(l, detail),
        FailKind::Signature => m::signature(l),
        FailKind::Other => m::other(l, detail),
    }
}

fn download_error_message(kind: FailKind, detail: &str, l: Lang) -> String {
    match kind {
        FailKind::Offline => m::offline(l),
        FailKind::Signature => m::signature(l),
        FailKind::Server | FailKind::Other => m::download_failed(l, detail),
    }
}

/// Короткая техническая подробность ошибки (без длинных цепочек и URL с параметрами).
fn detail(e: &tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as E;
    match e {
        E::ReleaseNotFound => "HTTP error".to_owned(),
        E::Reqwest(r) => match r.status() {
            Some(s) => format!("HTTP {}", s.as_u16()),
            None => "network error".to_owned(),
        },
        other => {
            let s = other.to_string();
            s.chars().take(200).collect()
        }
    }
}

/// Что сейчас с обновлением — для баннера после перемонтирования экранов.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStateView {
    /// Проверка обновлений возможна (release или debug с `REELS_UPDATER_ENDPOINT`).
    pub enabled: bool,
    pub current_version: String,
    pub available: Option<UpdateInfo>,
    /// `idle` | `download` | `install`.
    pub phase: &'static str,
    pub done: u64,
    pub total: Option<u64>,
    /// Почему сейчас нельзя ставить (`None` — можно).
    pub blocked: Option<Block>,
    pub blocked_message: Option<String>,
}

#[derive(Default)]
struct Inner {
    found: Option<(Update, UpdateInfo)>,
    phase: Phase,
    done: u64,
    total: Option<u64>,
    cancel: Option<CancellationToken>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Idle,
    Download,
    Install,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Download => "download",
            Self::Install => "install",
        }
    }
}

/// Состояние обновления в приложении (`app.manage`).
pub struct UpdateService {
    inner: Mutex<Inner>,
    endpoint: Option<String>,
    enabled: bool,
}

impl UpdateService {
    /// `debug_endpoint` — `REELS_UPDATER_ENDPOINT` (только debug); release — всегда включено.
    pub fn new(debug_endpoint: Option<String>) -> Self {
        let enabled = !cfg!(debug_assertions) || debug_endpoint.is_some();
        Self {
            inner: Mutex::default(),
            endpoint: debug_endpoint,
            enabled,
        }
    }

    pub fn from_env() -> Self {
        let endpoint = if cfg!(debug_assertions) {
            std::env::var(ENDPOINT_ENV)
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        Self::new(endpoint)
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn debug_endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Идёт загрузка или установка обновления: новые обработки и загрузки моделей — отказ.
    pub fn guard(&self, l: Lang) -> Result<(), String> {
        if self.lock().phase == Phase::Idle {
            Ok(())
        } else {
            Err(m::updating(l))
        }
    }

    pub fn state(&self, current_version: &str, block: Option<Block>, l: Lang) -> UpdateStateView {
        let g = self.lock();
        UpdateStateView {
            enabled: self.enabled,
            current_version: current_version.to_owned(),
            available: g.found.as_ref().map(|(_, i)| i.clone()),
            phase: g.phase.name(),
            done: g.done,
            total: g.total,
            blocked_message: block.as_ref().map(|b| b.message(l)),
            blocked: block,
        }
    }

    /// Проверить обновление. `Ok(None)` — установлена последняя версия.
    pub async fn check<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        l: Lang,
    ) -> Result<Option<UpdateInfo>, String> {
        if !self.enabled {
            return Err(m::disabled_dev(l));
        }
        let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
        if let Some(ep) = &self.endpoint {
            let url = ep
                .parse()
                .map_err(|e| m::other(l, &format!("{ENDPOINT_ENV}: {e}")))?;
            builder = builder
                .endpoints(vec![url])
                .map_err(|e| m::other(l, &e.to_string()))?;
        }
        let updater = builder.build().map_err(|e| m::other(l, &e.to_string()))?;
        let found = updater.check().await.map_err(|e| {
            let kind = classify(&e);
            eprintln!("[update] check failed ({kind:?}): {e}");
            check_error_message(kind, &detail(&e), l)
        })?;
        let mut g = self.lock();
        let Some(update) = found else {
            g.found = None;
            return Ok(None);
        };
        let info = UpdateInfo {
            version: update.version.clone(),
            current_version: update.current_version.clone(),
            notes: clean_notes(update.body.as_deref().unwrap_or_default(), l),
            date: update
                .raw_json
                .get("pub_date")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
        };
        eprintln!(
            "[update] available: {} -> {}",
            info.current_version, info.version
        );
        g.found = Some((update, info.clone()));
        Ok(Some(info))
    }

    /// Скачать (с прогрессом) и установить найденное обновление. На Windows при успехе не
    /// возвращается: установщик запущен, процесс завершён. `block` — проверка «можно ли
    /// ставить», вызывается до загрузки и ещё раз перед установкой.
    pub async fn install<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        l: Lang,
        block: impl Fn() -> Option<Block>,
    ) -> Result<(), String> {
        if let Some(b) = block() {
            return Err(b.message(l));
        }
        let (update, cancel) = {
            let mut g = self.lock();
            if g.phase != Phase::Idle {
                return Err(m::already_running(l));
            }
            let Some((update, _)) = g.found.as_ref() else {
                return Err(m::not_checked(l));
            };
            let update = update.clone();
            let cancel = CancellationToken::new();
            g.phase = Phase::Download;
            g.done = 0;
            g.total = None;
            g.cancel = Some(cancel.clone());
            (update, cancel)
        };
        let emit = |e: ProgressEvent| {
            let _ = app.emit(PROGRESS_EVENT, e);
        };
        emit(ProgressEvent {
            phase: "download",
            done: 0,
            total: None,
            error: None,
        });

        let mut last_emit = std::time::Instant::now();
        let mut done = 0u64;
        let download = update.download(
            |chunk, total| {
                done += chunk as u64;
                {
                    let mut g = self.lock();
                    g.done = done;
                    g.total = total;
                }
                if last_emit.elapsed() >= Duration::from_millis(150) || Some(done) == total {
                    last_emit = std::time::Instant::now();
                    emit(ProgressEvent {
                        phase: "download",
                        done,
                        total,
                        error: None,
                    });
                }
            },
            || {},
        );
        let result = tokio::select! {
            r = download => Some(r),
            _ = cancel.cancelled() => None,
        };
        let fail = |message: String, phase: &'static str| {
            let mut g = self.lock();
            g.phase = Phase::Idle;
            g.cancel = None;
            drop(g);
            emit(ProgressEvent {
                phase,
                done: 0,
                total: None,
                error: Some(message.clone()),
            });
            message
        };
        let bytes = match result {
            None => return Err(fail(m::cancelled(l), "cancelled")),
            Some(Err(e)) => {
                let kind = classify(&e);
                eprintln!("[update] download failed ({kind:?}): {e}");
                return Err(fail(download_error_message(kind, &detail(&e), l), "error"));
            }
            Some(Ok(b)) => b,
        };
        // Обработку не запустить, пока phase ≠ Idle (guard), но загрузка модели из мастера
        // могла начаться раньше — проверяем ещё раз.
        if let Some(b) = block() {
            return Err(fail(b.message(l), "error"));
        }
        {
            let mut g = self.lock();
            g.phase = Phase::Install;
            g.cancel = None;
        }
        let total = bytes.len() as u64;
        emit(ProgressEvent {
            phase: "install",
            done: total,
            total: Some(total),
            error: None,
        });
        eprintln!("[update] installing {} ({total} bytes)", update.version);
        // Windows: запускает установщик и завершает процесс (std::process::exit).
        update.install(&bytes).map_err(|e| {
            eprintln!("[update] install failed: {e}");
            fail(m::install_failed(l, &detail(&e)), "error")
        })
    }

    /// Найденное обновление (интеграционные тесты: загрузка с проверкой подписи без установки).
    #[doc(hidden)]
    pub fn found_update(&self) -> Option<Update> {
        self.lock().found.as_ref().map(|(u, _)| u.clone())
    }

    pub fn cancel(&self) {
        if let Some(c) = self.lock().cancel.as_ref() {
            c.cancel();
        }
    }
}

#[cfg(test)]
mod tests;
