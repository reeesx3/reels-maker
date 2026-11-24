//! Источник рамок лиц для этапа: в приложении — WebView (MediaPipe) через события и
//! команды, в тестах — фейк с заданными рамками.
//!
//! Протокол с WebView:
//! 1. Этап открывает сеанс (`runId`) и по мере готовности кадров шлёт по клипу событие
//!    `facetrack://request { jobId, runId, clips: [{ clipId, frameW, frameH, frames }] }`.
//! 2. Фронтенд шлёт `facetrack_progress` (прогресс и «пульс» для таймаута, или `error`) и по
//!    готовности клипа `save_faces`. Ответы с чужим `jobId`/`runId` отвергаются хабом.
//! 3. Отмена или конец этапа — событие `facetrack://cancel { jobId, runId }`.
//!
//! `facetrack_pending` отдаёт фронтенду запросы текущего сеанса: событие, отправленное
//! без слушателя (перезагрузка WebView), иначе потерялось бы.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::extract::FrameRef;
use super::model::{Delegate, FaceFrame};

pub const REQUEST_EVENT: &str = "facetrack://request";
pub const CANCEL_EVENT: &str = "facetrack://cancel";

/// Кадры одного клипа для детекции.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipRequest {
    pub clip_id: String,
    pub frame_w: u32,
    pub frame_h: u32,
    pub frames: Vec<FrameRef>,
}

/// Событие `facetrack://request` и ответ `facetrack_pending`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestEvent {
    pub job_id: String,
    pub run_id: String,
    pub clips: Vec<ClipRequest>,
}

/// Событие `facetrack://cancel`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelEvent {
    pub job_id: String,
    pub run_id: String,
}

/// Рамки клипа от детектора (`save_faces`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FacesPayload {
    pub frame_w: u32,
    pub frame_h: u32,
    pub model: String,
    pub delegate: Delegate,
    pub frames: Vec<FaceFrame>,
}

/// Что приходит этапу от источника.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceEvent {
    /// Обработано `done` кадров клипа.
    Progress { clip_id: String, done: u32 },
    Faces {
        clip_id: String,
        faces: FacesPayload,
    },
    /// Детектор не работает (по-русски, для предупреждения): дальше не ждать.
    Failed { reason: String },
}

/// Источник рамок для этапа.
pub trait FaceSource: Send + Sync {
    /// Открыть сеанс: события сеанса приходят в возвращённый канал.
    fn open(&self, job_id: &str, run_id: &str) -> mpsc::UnboundedReceiver<SourceEvent>;
    /// Кадры клипа готовы — детектировать.
    fn request(&self, job_id: &str, run_id: &str, clip: ClipRequest);
    /// Закрыть сеанс (конец этапа, отмена, таймаут): детекция прекращается, поздние ответы
    /// отвергаются.
    fn close(&self, job_id: &str, run_id: &str);
}

struct Active {
    job_id: String,
    run_id: String,
    tx: mpsc::UnboundedSender<SourceEvent>,
    pending: Vec<ClipRequest>,
}

/// Текущий сеанс детекции (один на приложение: одна задача за раз). Команды `save_faces`
/// и `facetrack_progress` передают ответы фронтенда сюда.
#[derive(Default)]
pub struct FacetrackHub {
    active: Mutex<Option<Active>>,
}

/// Ответ не от текущего сеанса.
pub const STALE_RUN: &str = "Устаревший запуск кадрирования — ответ отброшен";

impl FacetrackHub {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Active>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn open(&self, job_id: &str, run_id: &str) -> mpsc::UnboundedReceiver<SourceEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.lock() = Some(Active {
            job_id: job_id.to_owned(),
            run_id: run_id.to_owned(),
            tx,
            pending: Vec::new(),
        });
        rx
    }

    /// Запомнить запрос клипа. `false` — сеанс уже не этот.
    pub fn add_request(&self, job_id: &str, run_id: &str, clip: ClipRequest) -> bool {
        match self.lock().as_mut() {
            Some(a) if a.job_id == job_id && a.run_id == run_id => {
                a.pending.push(clip);
                true
            }
            _ => false,
        }
    }

    pub fn close(&self, job_id: &str, run_id: &str) -> bool {
        let mut g = self.lock();
        if g.as_ref()
            .is_some_and(|a| a.job_id == job_id && a.run_id == run_id)
        {
            *g = None;
            true
        } else {
            false
        }
    }

    /// Ответ фронтенда. Чужой `jobId`/`runId` или закрытый сеанс — [`STALE_RUN`].
    pub fn deliver(&self, job_id: &str, run_id: &str, ev: SourceEvent) -> Result<(), String> {
        let mut g = self.lock();
        let Some(a) = g.as_mut() else {
            return Err(STALE_RUN.into());
        };
        if a.job_id != job_id || a.run_id != run_id {
            return Err(STALE_RUN.into());
        }
        if let SourceEvent::Faces { clip_id, .. } = &ev {
            a.pending.retain(|c| &c.clip_id != clip_id);
        }
        a.tx.send(ev).map_err(|_| STALE_RUN.to_owned())
    }

    /// Необработанные запросы текущего сеанса.
    pub fn pending(&self) -> Option<RequestEvent> {
        self.lock().as_ref().map(|a| RequestEvent {
            job_id: a.job_id.clone(),
            run_id: a.run_id.clone(),
            clips: a.pending.clone(),
        })
    }
}

/// Отправка событий во фронтенд (в приложении — `AppHandle::emit`).
pub type Emit = Arc<dyn Fn(&'static str, serde_json::Value) + Send + Sync>;

/// Источник «WebView»: запросы — событиями, ответы — через хаб.
pub struct WebviewFaceSource {
    pub hub: Arc<FacetrackHub>,
    pub emit: Emit,
}

impl FaceSource for WebviewFaceSource {
    fn open(&self, job_id: &str, run_id: &str) -> mpsc::UnboundedReceiver<SourceEvent> {
        self.hub.open(job_id, run_id)
    }

    fn request(&self, job_id: &str, run_id: &str, clip: ClipRequest) {
        if !self.hub.add_request(job_id, run_id, clip.clone()) {
            return;
        }
        let ev = RequestEvent {
            job_id: job_id.to_owned(),
            run_id: run_id.to_owned(),
            clips: vec![clip],
        };
        (self.emit)(
            REQUEST_EVENT,
            serde_json::to_value(ev).unwrap_or(serde_json::Value::Null),
        );
    }

    fn close(&self, job_id: &str, run_id: &str) {
        self.hub.close(job_id, run_id);
        let ev = CancelEvent {
            job_id: job_id.to_owned(),
            run_id: run_id.to_owned(),
        };
        (self.emit)(
            CANCEL_EVENT,
            serde_json::to_value(ev).unwrap_or(serde_json::Value::Null),
        );
    }
}

/// Фейк для тестов: отвечает рамками из функции `(clipId, t) → рамки`.
#[cfg(test)]
pub mod fake {
    use super::*;
    use crate::pipeline::facetrack::model::FaceBox;

    pub type FacesFn = Arc<dyn Fn(&str, f64) -> Vec<FaceBox> + Send + Sync>;

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Behavior {
        /// Отвечает сразу.
        Answer,
        /// Молчит (проверка таймаута).
        Silent,
        /// Сообщает об ошибке детектора.
        Fail,
    }

    pub struct FakeFaceSource {
        pub hub: Arc<FacetrackHub>,
        pub faces: FacesFn,
        pub behavior: Behavior,
        /// Сколько раз вызвали `close`.
        pub closed: Mutex<u32>,
        /// Задержка ответа на клип.
        pub delay: std::time::Duration,
    }

    impl FakeFaceSource {
        pub fn new(behavior: Behavior, faces: FacesFn) -> Arc<Self> {
            Arc::new(Self {
                hub: Arc::new(FacetrackHub::default()),
                faces,
                behavior,
                closed: Mutex::new(0),
                delay: std::time::Duration::ZERO,
            })
        }
    }

    impl FaceSource for FakeFaceSource {
        fn open(&self, job_id: &str, run_id: &str) -> mpsc::UnboundedReceiver<SourceEvent> {
            self.hub.open(job_id, run_id)
        }

        fn request(&self, job_id: &str, run_id: &str, clip: ClipRequest) {
            if !self.hub.add_request(job_id, run_id, clip.clone()) {
                return;
            }
            let (hub, faces, behavior, delay) = (
                self.hub.clone(),
                self.faces.clone(),
                self.behavior,
                self.delay,
            );
            let (job, run) = (job_id.to_owned(), run_id.to_owned());
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                match behavior {
                    Behavior::Silent => {}
                    Behavior::Fail => {
                        let _ = hub.deliver(
                            &job,
                            &run,
                            SourceEvent::Failed {
                                reason: "детектор лиц не запустился (тест)".into(),
                            },
                        );
                    }
                    Behavior::Answer => {
                        let frames: Vec<FaceFrame> = clip
                            .frames
                            .iter()
                            .map(|f| FaceFrame {
                                t: f.t,
                                faces: faces(&clip.clip_id, f.t),
                            })
                            .collect();
                        let _ = hub.deliver(
                            &job,
                            &run,
                            SourceEvent::Progress {
                                clip_id: clip.clip_id.clone(),
                                done: frames.len() as u32,
                            },
                        );
                        let _ = hub.deliver(
                            &job,
                            &run,
                            SourceEvent::Faces {
                                clip_id: clip.clip_id.clone(),
                                faces: FacesPayload {
                                    frame_w: clip.frame_w,
                                    frame_h: clip.frame_h,
                                    model: "fake".into(),
                                    delegate: Delegate::Cpu,
                                    frames,
                                },
                            },
                        );
                    }
                }
            });
        }

        fn close(&self, job_id: &str, run_id: &str) {
            self.hub.close(job_id, run_id);
            *self.closed.lock().unwrap() += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: &str) -> ClipRequest {
        ClipRequest {
            clip_id: id.into(),
            frame_w: 320,
            frame_h: 180,
            frames: vec![],
        }
    }

    #[tokio::test]
    async fn foreign_run_id_is_rejected() {
        let hub = FacetrackHub::default();
        let mut rx = hub.open("job1", "run2");
        let ev = SourceEvent::Progress {
            clip_id: "c01".into(),
            done: 1,
        };
        assert_eq!(
            hub.deliver("job1", "run1", ev.clone()),
            Err(STALE_RUN.into())
        );
        assert_eq!(
            hub.deliver("job2", "run2", ev.clone()),
            Err(STALE_RUN.into())
        );
        assert!(rx.try_recv().is_err());
        hub.deliver("job1", "run2", ev.clone()).unwrap();
        assert_eq!(rx.try_recv().unwrap(), ev);
        // Закрытый сеанс: и свой runId больше не принимается.
        assert!(hub.close("job1", "run2"));
        assert_eq!(hub.deliver("job1", "run2", ev), Err(STALE_RUN.into()));
    }

    #[tokio::test]
    async fn pending_requests_until_faces_arrive() {
        let hub = FacetrackHub::default();
        let _rx = hub.open("j", "r");
        assert!(hub.add_request("j", "r", clip("c01")));
        assert!(hub.add_request("j", "r", clip("c02")));
        assert!(!hub.add_request("j", "old", clip("c03")));
        assert_eq!(hub.pending().unwrap().clips.len(), 2);
        hub.deliver(
            "j",
            "r",
            SourceEvent::Faces {
                clip_id: "c01".into(),
                faces: FacesPayload {
                    frame_w: 320,
                    frame_h: 180,
                    model: "m".into(),
                    delegate: Delegate::Gpu,
                    frames: vec![],
                },
            },
        )
        .unwrap();
        let p = hub.pending().unwrap();
        assert_eq!(p.clips.len(), 1);
        assert_eq!(p.clips[0].clip_id, "c02");
        hub.close("j", "r");
        assert!(hub.pending().is_none());
    }

    #[test]
    fn webview_source_emits_request_and_cancel() {
        let sent: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::default();
        let s2 = sent.clone();
        let src = WebviewFaceSource {
            hub: Arc::new(FacetrackHub::default()),
            emit: Arc::new(move |name, v| s2.lock().unwrap().push((name.into(), v))),
        };
        let _rx = src.open("j", "r");
        src.request("j", "r", clip("c01"));
        src.request("j", "stale", clip("c02"));
        src.close("j", "r");
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].0, REQUEST_EVENT);
        assert_eq!(
            sent[0].1,
            serde_json::json!({ "jobId": "j", "runId": "r",
                "clips": [{ "clipId": "c01", "frameW": 320, "frameH": 180, "frames": [] }] })
        );
        assert_eq!(sent[1].0, CANCEL_EVENT);
        assert_eq!(sent[1].1, serde_json::json!({ "jobId": "j", "runId": "r" }));
    }
}
