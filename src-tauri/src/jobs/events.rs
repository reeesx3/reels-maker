//! События задачи для фронтенда: `job://state` (полный `JobState` при каждой смене
//! статуса задачи или этапа) и `job://progress`.
//!
//! Отправка идёт через трейт [`JobEvents`], а не напрямую через `AppHandle`, чтобы в
//! тестах события можно было собрать ([`MemEvents`]).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Serialize, Serializer};

use super::model::{JobState, Stage};
use crate::pipeline::progress::EtaEstimator;

pub const STATE_EVENT: &str = "job://state";
pub const PROGRESS_EVENT: &str = "job://progress";

/// Не чаще 10 событий прогресса в секунду на задачу.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Чей прогресс: этап конвейера или копирование готовых роликов в папку пользователя
/// (`"export"` — не этап: в `state.json` его нет, `state.stage` остаётся `render`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressStage {
    Stage(Stage),
    Export,
}

impl ProgressStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stage(s) => s.as_str(),
            Self::Export => "export",
        }
    }
}

impl From<Stage> for ProgressStage {
    fn from(s: Stage) -> Self {
        Self::Stage(s)
    }
}

impl PartialEq<Stage> for ProgressStage {
    fn eq(&self, other: &Stage) -> bool {
        *self == Self::Stage(*other)
    }
}

impl Serialize for ProgressStage {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// Событие `job://progress`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub job_id: String,
    pub stage: ProgressStage,
    /// 0–100.
    pub pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta_sec: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

pub trait JobEvents: Send + Sync + 'static {
    fn state(&self, state: &JobState);
    fn progress(&self, event: &ProgressEvent);
}

/// События в WebView.
pub struct TauriEvents(pub tauri::AppHandle);

impl JobEvents for TauriEvents {
    fn state(&self, state: &JobState) {
        use tauri::Emitter;
        if let Err(e) = self.0.emit(STATE_EVENT, state) {
            eprintln!("[jobs] не отправлено {STATE_EVENT}: {e}");
        }
    }

    fn progress(&self, event: &ProgressEvent) {
        use tauri::Emitter;
        if let Err(e) = self.0.emit(PROGRESS_EVENT, event) {
            eprintln!("[jobs] не отправлено {PROGRESS_EVENT}: {e}");
        }
    }
}

/// Прогресс одного этапа: ETA и ограничение частоты. 0 и 100 отправляются всегда.
///
/// TODO(этап 6): рендер идёт несколькими процессами параллельно, у каждого клипа свой
/// прогресс. Тогда здесь появится `clip_id` (или отдельный репортер на клип), а
/// ограничение частоты останется общим на задачу.
pub struct Progress {
    job_id: String,
    stage: ProgressStage,
    events: Arc<dyn JobEvents>,
    inner: Mutex<ProgressInner>,
}

struct ProgressInner {
    eta: EtaEstimator,
    last_emit: Option<Instant>,
    /// Последний текст: финальные 100 % ([`Progress::finish`]) идут с ним.
    last_message: Option<String>,
}

impl Progress {
    pub fn new(
        job_id: String,
        stage: impl Into<ProgressStage>,
        events: Arc<dyn JobEvents>,
    ) -> Self {
        Self {
            job_id,
            stage: stage.into(),
            events,
            inner: Mutex::new(ProgressInner {
                eta: EtaEstimator::new(Instant::now()),
                last_emit: None,
                last_message: None,
            }),
        }
    }

    /// 100 % с последним текстом этапа (например, «Готово 4 из 5 — 1 не удалось»).
    pub fn finish(&self) {
        let last = self.inner.lock().ok().and_then(|i| i.last_message.clone());
        self.report(100.0, last.as_deref());
    }

    /// Начать новую фазу этапа (например, загрузка модели → распознавание): процент
    /// дальше идёт с нуля, ETA считается заново.
    pub fn new_phase(&self) {
        self.rebase(0.0);
    }

    /// Начать отсчёт ETA заново с текущего процента `pct` (процент не сбрасывается).
    /// Так пауза (ожидание лимита запросов) не портит оценку: до заметного прироста
    /// после паузы ETA не показывается.
    pub fn rebase(&self, pct: f64) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.eta = EtaEstimator::with_base(Instant::now(), pct);
            inner.last_emit = None;
        }
    }

    /// Сообщить процент (0–100) и необязательный текст.
    pub fn report(&self, pct: f64, message: Option<&str>) {
        self.report_at(pct, message, Instant::now());
    }

    fn report_at(&self, pct: f64, message: Option<&str>, now: Instant) {
        let pct = if pct.is_finite() {
            pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if let Some(m) = message {
            inner.last_message = Some(m.to_owned());
        }
        let eta_sec = inner.eta.update(pct, now);
        let forced = pct <= 0.0 || pct >= 100.0;
        let due = inner
            .last_emit
            .is_none_or(|t| now.saturating_duration_since(t) >= PROGRESS_INTERVAL);
        if !forced && !due {
            return;
        }
        inner.last_emit = Some(now);
        drop(inner);
        self.events.progress(&ProgressEvent {
            job_id: self.job_id.clone(),
            stage: self.stage,
            pct,
            eta_sec: eta_sec.map(|s| (s * 10.0).round() / 10.0),
            message: message.map(str::to_owned),
        });
    }
}

/// Сборщик событий для тестов.
#[cfg(test)]
#[derive(Default)]
pub struct MemEvents {
    pub states: Mutex<Vec<JobState>>,
    pub progress: Mutex<Vec<ProgressEvent>>,
}

#[cfg(test)]
impl JobEvents for MemEvents {
    fn state(&self, state: &JobState) {
        self.states.lock().unwrap().push(state.clone());
    }
    fn progress(&self, event: &ProgressEvent) {
        self.progress.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttles_but_always_sends_0_and_100() {
        let events = Arc::new(MemEvents::default());
        let p = Progress::new("j".into(), Stage::Audio, events.clone());
        let t0 = Instant::now();
        p.report_at(0.0, None, t0);
        for i in 1..100 {
            // 99 обновлений за 99 мс — пройдёт не больше одного-двух.
            p.report_at(f64::from(i), None, t0 + Duration::from_millis(i as u64));
        }
        p.report_at(100.0, Some("готово"), t0 + Duration::from_millis(100));
        let got = events.progress.lock().unwrap();
        let pcts: Vec<f64> = got.iter().map(|e| e.pct).collect();
        assert_eq!(pcts.first(), Some(&0.0));
        assert_eq!(pcts.last(), Some(&100.0));
        assert!(pcts.len() <= 3, "{pcts:?}");
        assert_eq!(got.last().unwrap().message.as_deref(), Some("готово"));
        assert_eq!(got.last().unwrap().eta_sec, Some(0.0));
    }

    #[test]
    fn ten_per_second() {
        let events = Arc::new(MemEvents::default());
        let p = Progress::new("j".into(), Stage::Render, events.clone());
        let t0 = Instant::now();
        // Обновление каждые 10 мс в течение секунды.
        for i in 0..100u64 {
            p.report_at(
                1.0 + i as f64 * 0.5,
                None,
                t0 + Duration::from_millis(i * 10),
            );
        }
        let n = events.progress.lock().unwrap().len();
        assert!((9..=11).contains(&n), "{n}");
    }

    #[test]
    fn serializes_camel_case_without_empty_fields() {
        let e = ProgressEvent {
            job_id: "j".into(),
            stage: Stage::Transcribe.into(),
            pct: 12.5,
            eta_sec: None,
            message: None,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"jobId": "j", "stage": "transcribe", "pct": 12.5})
        );
        let e = ProgressEvent {
            stage: ProgressStage::Export,
            ..e
        };
        assert_eq!(serde_json::to_value(&e).unwrap()["stage"], "export");
    }

    #[test]
    fn finish_keeps_last_message() {
        let events = Arc::new(MemEvents::default());
        let p = Progress::new("j".into(), Stage::Render, events.clone());
        p.report(50.0, Some("Готово 4 из 5 — 1 не удалось"));
        p.report(90.0, None);
        p.finish();
        let got = events.progress.lock().unwrap();
        let last = got.last().unwrap();
        assert_eq!(last.pct, 100.0);
        assert_eq!(
            last.message.as_deref(),
            Some("Готово 4 из 5 — 1 не удалось")
        );
    }
}
