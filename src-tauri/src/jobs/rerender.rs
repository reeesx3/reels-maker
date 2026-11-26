//! Перерендер отдельных клипов готовой задачи (этап 9): очередь, отмена по клипу,
//! прогресс, блокировка «одна обработка за раз», копия в папку после каждого клипа.
//!
//! - Очередь одна на задачу; клипы идут пулом (размер даёт [`ClipRerenderer::pool_size`] —
//!   по правилам рендера). Пока идёт очередь, слот [`super::JobManager`] занят перерендером
//!   этой задачи: конвейер любой задачи не стартует, новые клипы этой задачи встают в
//!   очередь, клип, который уже рендерится, при повторном «Применить» начинается заново.
//! - Сама работа над клипом (лица, трек, ASS, рендер, запись в `render.json`) — за трейтом
//!   [`ClipRerenderer`] (реализация — `crate::clips::apply`); здесь — очередь, события и
//!   копия в папку пользователя.
//! - Отмена клипа и закрытие окна: ffmpeg убит, `.part` удалён, прежний ролик и копия на
//!   месте; правка уже в `clips.json` → «Правка не применена».

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::{Notify, Semaphore};

use super::log::JobLog;
use super::model::JobState;
use crate::sidecar::{CancellationToken, Sidecars};

pub const CLIP_EVENT: &str = "clip://progress";
pub const LOG_TAG: &str = "edit";

/// Фаза перерендера клипа.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipPhase {
    Queued,
    /// Кадры для поиска лиц.
    Frames,
    /// Поиск лиц в WebView.
    Faces,
    Render,
    /// Копирование в папку пользователя.
    Export,
    Done,
    Error,
    Cancelled,
}

/// Событие `clip://progress` (и состояние клипа в `get_job_result`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipEvent {
    pub job_id: String,
    pub clip_id: String,
    pub phase: ClipPhase,
    /// Общий процент перерендера клипа, 0–100.
    pub pct: f64,
    /// По-русски: почему не вышло (`error`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// По-русски: вышло, но не всё (детектор не ответил и т. п.).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Отчёт о ходе одного клипа: фаза и доля 0–1 внутри фазы.
pub type PhaseFn = Arc<dyn Fn(ClipPhase, f64) + Send + Sync>;

/// Всё, что нужно реализации для одного клипа.
pub struct RerenderCtx {
    pub job: JobState,
    pub dir: PathBuf,
    pub clip_id: String,
    pub sidecars: Sidecars,
    pub log: Arc<JobLog>,
    pub cancel: CancellationToken,
    pub progress: PhaseFn,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RerenderOk {
    /// `rev` клипа, из которой сделан ролик.
    pub rev: u32,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RerenderFail {
    Cancelled,
    /// По-русски, для карточки; подробности — в `job.log`.
    Failed(String),
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Перерендер одного клипа: лица (если нужно), трек, ASS, рендер, запись в `render.json`.
pub trait ClipRerenderer: Send + Sync {
    /// Сколько клипов рендерить параллельно.
    fn pool_size(&self) -> BoxFut<'_, usize>;
    fn rerender<'a>(&'a self, ctx: &'a RerenderCtx)
    -> BoxFut<'a, Result<RerenderOk, RerenderFail>>;
}

/// Очередь и последние состояния клипов (для экрана после перезагрузки WebView).
#[derive(Default)]
pub(super) struct Queue {
    pub job_id: Option<String>,
    pub pending: VecDeque<String>,
    pub active: HashMap<String, CancellationToken>,
    /// Последнее событие по клипу: `(jobId, clipId)`.
    pub last: HashMap<(String, String), ClipEvent>,
    pub notify: Arc<Notify>,
}

impl Queue {
    /// Поставить клипы в очередь. Уже рендерится — отменить и поставить заново.
    pub fn enqueue(&mut self, job_id: &str, ids: &[String]) -> Vec<String> {
        self.job_id = Some(job_id.to_owned());
        let mut queued = Vec::new();
        for id in ids {
            if let Some(t) = self.active.get(id) {
                t.cancel();
            }
            if !self.pending.contains(id) {
                self.pending.push_back(id.clone());
                queued.push(id.clone());
            }
        }
        self.notify.notify_one();
        queued
    }

    /// Следующий клип и его токен (дочерний от токена очереди); `None` — пусто или отменено.
    pub fn take(&mut self, parent: &CancellationToken) -> Option<(String, CancellationToken)> {
        if parent.is_cancelled() {
            self.pending.clear();
            return None;
        }
        let id = self.pending.pop_front()?;
        let token = parent.child_token();
        self.active.insert(id.clone(), token.clone());
        Some((id, token))
    }

    /// Отменить клип (или все): из очереди убрать, идущий — убить.
    pub fn cancel(&mut self, clip_id: Option<&str>) -> Vec<String> {
        let mut removed = Vec::new();
        self.pending.retain(|id| {
            let hit = clip_id.is_none_or(|c| c == id);
            if hit {
                removed.push(id.clone());
            }
            !hit
        });
        for (id, t) in &self.active {
            if clip_id.is_none_or(|c| c == id) {
                t.cancel();
            }
        }
        removed
    }

    pub fn status(&self, job_id: &str) -> HashMap<String, ClipEvent> {
        self.last
            .iter()
            .filter(|((j, _), _)| j == job_id)
            .map(|((_, c), e)| (c.clone(), e.clone()))
            .collect()
    }
}

/// Доли фаз в общем проценте клипа.
pub fn overall_pct(phase: ClipPhase, f: f64) -> f64 {
    let f = f.clamp(0.0, 1.0);
    let (a, b) = match phase {
        ClipPhase::Queued => (0.0, 0.0),
        ClipPhase::Frames => (0.0, 10.0),
        ClipPhase::Faces => (10.0, 25.0),
        ClipPhase::Render => (25.0, 95.0),
        ClipPhase::Export => (95.0, 100.0),
        ClipPhase::Done => (100.0, 100.0),
        ClipPhase::Error | ClipPhase::Cancelled => (0.0, 0.0),
    };
    ((a + (b - a) * f) * 10.0).round() / 10.0
}

/// Ограничение частоты событий клипа: не чаще 4 раз в секунду, смена фазы — всегда.
pub struct Throttle {
    last: std::sync::Mutex<(ClipPhase, std::time::Instant, f64)>,
}

impl Throttle {
    pub fn new() -> Self {
        Self {
            last: std::sync::Mutex::new((
                ClipPhase::Queued,
                std::time::Instant::now() - std::time::Duration::from_secs(1),
                -1.0,
            )),
        }
    }

    pub fn pass(&self, phase: ClipPhase, pct: f64) -> bool {
        let mut g = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        let ok = phase != g.0
            || (now.duration_since(g.1).as_millis() >= 250 && (pct - g.2).abs() >= 0.5);
        if ok {
            *g = (phase, now, pct);
        }
        ok
    }
}

/// Семафор пула (обёртка: размер известен только после `pool_size`).
pub fn pool(n: usize) -> Arc<Semaphore> {
    Arc::new(Semaphore::new(n.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_restarts_active_and_skips_duplicates() {
        let mut q = Queue::default();
        let parent = CancellationToken::new();
        assert_eq!(
            q.enqueue("j", &["c01".into(), "c02".into(), "c01".into()]),
            ["c01", "c02"]
        );
        let (id, t1) = q.take(&parent).unwrap();
        assert_eq!(id, "c01");
        // Повторное «Применить» идущего клипа: он отменяется и встаёт в конец.
        assert_eq!(q.enqueue("j", &["c01".into()]), ["c01"]);
        assert!(t1.is_cancelled());
        assert_eq!(q.pending, ["c02", "c01"]);
        // Отмена одного клипа убирает его из очереди.
        assert_eq!(q.cancel(Some("c02")), ["c02"]);
        assert_eq!(q.pending, ["c01"]);
        // Отмена очереди: дальше ничего не берётся.
        parent.cancel();
        assert!(q.take(&parent).is_none());
        assert!(q.pending.is_empty());
    }

    #[test]
    fn pct_by_phase() {
        assert_eq!(overall_pct(ClipPhase::Frames, 0.5), 5.0);
        assert_eq!(overall_pct(ClipPhase::Render, 0.0), 25.0);
        assert_eq!(overall_pct(ClipPhase::Render, 1.0), 95.0);
        assert_eq!(overall_pct(ClipPhase::Done, 0.0), 100.0);
        let t = Throttle::new();
        assert!(t.pass(ClipPhase::Render, 30.0));
        assert!(!t.pass(ClipPhase::Render, 31.0));
        assert!(t.pass(ClipPhase::Export, 95.0));
    }
}
