//! Общие загрузки моделей (этап 10): одна загрузка на модель, кто бы её ни начал.
//!
//! - Загрузка из настроек или мастера и загрузка внутри задачи — одна и та же: второй
//!   участник подписывается на ход идущей загрузки (тот же прогресс) и ждёт её итога.
//! - Отмена участника (задачи) снимает только его интерес; загрузка останавливается, когда
//!   интересантов не осталось. Явная отмена из настроек ([`ModelManager::cancel_download`])
//!   останавливает её сразу — но не модель, нужную идущей задаче (отказ).
//! - Ход всех загрузок уходит в `sink` (событие `model://progress`): мастер, настройки и
//!   шапка видят и загрузку, начатую задачей.
//! - [`ModelManager::mark_in_use`]: модель нужна идущему распознаванию — её нельзя удалить
//!   и нельзя отменить её загрузку.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use super::{DownloadEvent, DownloadOptions, EnsureEvent, ModelError, ModelManager, ModelSpec};
use crate::sidecar::CancellationToken;

/// Событие `model://progress`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEvent {
    pub model_id: String,
    /// `"waiting"`, `"download"`, `"verify"`, `"done"`, `"cancelled"`, `"error"`.
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    /// Текст ошибки на языке интерфейса (`phase: "error"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub type Sink = Arc<dyn Fn(ModelEvent) + Send + Sync>;

pub(super) struct Shared {
    cancel: CancellationToken,
    interest: AtomicUsize,
    events: tokio::sync::broadcast::Sender<EnsureEvent>,
    done: tokio::sync::watch::Sender<Option<Result<PathBuf, ModelError>>>,
    last: Mutex<Option<ModelEvent>>,
}

#[derive(Default)]
pub(super) struct Registry {
    downloads: Mutex<HashMap<&'static str, Arc<Shared>>>,
    in_use: Mutex<HashMap<&'static str, usize>>,
    sink: Mutex<Option<Sink>>,
}

/// Отметка «модель нужна идущей задаче» (снимается при выходе из области видимости).
pub struct InUse<'a> {
    reg: &'a Registry,
    id: &'static str,
}

impl Drop for InUse<'_> {
    fn drop(&mut self) {
        if let Ok(mut m) = self.reg.in_use.lock()
            && let Some(n) = m.get_mut(self.id)
        {
            *n -= 1;
            if *n == 0 {
                m.remove(self.id);
            }
        }
    }
}

fn event_of(spec: &ModelSpec, e: &EnsureEvent) -> Option<ModelEvent> {
    let ev = |phase, done, total| ModelEvent {
        model_id: spec.id.to_owned(),
        phase,
        done,
        total,
        error: None,
    };
    match e {
        EnsureEvent::Waiting => Some(ev("waiting", 0, spec.size)),
        EnsureEvent::Download(DownloadEvent::Progress { done, total }) => {
            Some(ev("download", *done, *total))
        }
        EnsureEvent::Verifying { done, total } => Some(ev("verify", *done, *total)),
        EnsureEvent::Download(_) => None,
    }
}

impl ModelManager {
    /// Куда сообщать о ходе загрузок (`model://progress`).
    pub fn set_sink(&self, sink: Sink) {
        if let Ok(mut s) = self.registry.sink.lock() {
            *s = Some(sink);
        }
    }

    fn emit(&self, e: ModelEvent) {
        let sink = self.registry.sink.lock().ok().and_then(|s| s.clone());
        if let Some(sink) = sink {
            sink(e);
        }
    }

    /// Модель нужна идущей задаче (распознавание или его ожидание загрузки).
    pub fn mark_in_use(&self, spec: &'static ModelSpec) -> InUse<'_> {
        if let Ok(mut m) = self.registry.in_use.lock() {
            *m.entry(spec.id).or_default() += 1;
        }
        InUse {
            reg: &self.registry,
            id: spec.id,
        }
    }

    pub fn in_use(&self, id: &str) -> bool {
        self.registry
            .in_use
            .lock()
            .is_ok_and(|m| m.contains_key(id))
    }

    /// Последнее событие идущей загрузки (для `list_models`).
    pub fn download_state(&self, id: &str) -> Option<ModelEvent> {
        let shared = self.registry.downloads.lock().ok()?.get(id).cloned()?;
        let last = shared.last.lock().ok()?.clone();
        last.or_else(|| {
            super::spec(id).map(|s| ModelEvent {
                model_id: id.to_owned(),
                phase: "waiting",
                done: 0,
                total: s.size,
                error: None,
            })
        })
    }

    /// Какая-нибудь идущая загрузка модели (id), например, чтобы не ставить обновление
    /// программы посреди неё (этап 11).
    pub fn any_downloading(&self) -> Option<String> {
        let downloads = self.registry.downloads.lock().ok()?;
        let mut ids: Vec<&'static str> = downloads.keys().copied().collect();
        ids.sort_unstable();
        ids.first().map(|s| (*s).to_owned())
    }

    pub fn downloading(&self, id: &str) -> bool {
        self.registry
            .downloads
            .lock()
            .is_ok_and(|m| m.contains_key(id))
    }

    /// Найти модель или скачать — общей загрузкой. `cancel` — отмена этого участника.
    pub async fn ensure_shared(
        self: &Arc<Self>,
        spec: &'static ModelSpec,
        cancel: &CancellationToken,
        on_event: &(dyn Fn(EnsureEvent) + Send + Sync),
    ) -> Result<PathBuf, ModelError> {
        if self.installed(spec) && self.verified(spec) {
            return Ok(self.path(spec));
        }
        let (shared, is_new) = {
            let mut map = self
                .registry
                .downloads
                .lock()
                .map_err(|_| ModelError::Io("lock".into()))?;
            match map.get(spec.id) {
                Some(s) => {
                    s.interest.fetch_add(1, Ordering::SeqCst);
                    (s.clone(), false)
                }
                None => {
                    let s = Arc::new(Shared {
                        cancel: CancellationToken::new(),
                        interest: AtomicUsize::new(1),
                        events: tokio::sync::broadcast::channel(256).0,
                        done: tokio::sync::watch::channel(None).0,
                        last: Mutex::new(None),
                    });
                    map.insert(spec.id, s.clone());
                    (s, true)
                }
            }
        };
        let mut events = shared.events.subscribe();
        let mut done = shared.done.subscribe();
        if is_new {
            let me = self.clone();
            let sh = shared.clone();
            tokio::spawn(async move {
                let opts = DownloadOptions::new(sh.cancel.clone());
                let res = me
                    .ensure(spec, &opts, &|e: EnsureEvent| {
                        if let Some(ev) = event_of(spec, &e) {
                            if let Ok(mut l) = sh.last.lock() {
                                *l = Some(ev.clone());
                            }
                            me.emit(ev);
                        }
                        let _ = sh.events.send(e);
                    })
                    .await;
                if let Ok(mut map) = me.registry.downloads.lock() {
                    map.remove(spec.id);
                }
                let (phase, error) = match &res {
                    Ok(_) => ("done", None),
                    Err(ModelError::Cancelled) => ("cancelled", None),
                    Err(e) => ("error", Some(e.message(crate::i18n::ui_lang()))),
                };
                // Отмена и ошибка: сколько уже скачано (`.part` остаётся для докачки).
                let last_done = sh
                    .last
                    .lock()
                    .ok()
                    .and_then(|l| l.as_ref().map(|e| e.done))
                    .unwrap_or(0);
                me.emit(ModelEvent {
                    model_id: spec.id.to_owned(),
                    phase,
                    done: if phase == "done" {
                        spec.size
                    } else {
                        last_done
                    },
                    total: spec.size,
                    error,
                });
                let _ = sh.done.send(Some(res));
            });
        }
        loop {
            if let Some(res) = done.borrow().clone() {
                return res;
            }
            tokio::select! {
                () = cancel.cancelled() => {
                    if shared.interest.fetch_sub(1, Ordering::SeqCst) == 1 {
                        shared.cancel.cancel();
                    }
                    return Err(ModelError::Cancelled);
                }
                r = done.changed() => {
                    if r.is_err() {
                        return Err(ModelError::Cancelled);
                    }
                }
                e = events.recv() => {
                    if let Ok(e) = e {
                        on_event(e);
                    }
                }
            }
        }
    }

    /// Отменить загрузку из настроек. Модель нужна идущей задаче — отказ (текст на языке
    /// интерфейса); загрузки нет — ничего.
    pub fn cancel_download(&self, spec: &ModelSpec) -> Result<(), String> {
        if self.in_use(spec.id) {
            return Err(crate::i18n::models::in_use(crate::i18n::ui_lang(), spec.id));
        }
        if let Some(s) = self
            .registry
            .downloads
            .lock()
            .ok()
            .and_then(|m| m.get(spec.id).cloned())
        {
            s.cancel.cancel();
        }
        Ok(())
    }
}
