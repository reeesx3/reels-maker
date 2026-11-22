//! Параллельный рендер клипов: пул `Semaphore` + `JoinSet` под одним токеном отмены.
//!
//! Каждый клип получает дочерний токен `cancel.child_token()`: отмена этапа убивает все
//! процессы сразу. Пул ждёт завершения всех задач (процессы мертвы, `*.part` можно
//! удалять) и только потом возвращается. Прогресс клипы шлют в канал; агрегатор считает
//! общий процент, взвешенный по длине клипов.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

use crate::sidecar::CancellationToken;

/// Прогресс одного клипа (0–1) → агрегатор.
#[derive(Debug, Clone)]
pub struct ClipProgress {
    idx: usize,
    tx: mpsc::UnboundedSender<(usize, f64)>,
}

impl ClipProgress {
    pub fn report(&self, frac: f64) {
        let _ = self.tx.send((self.idx, frac));
    }
}

/// Работа над одним клипом.
pub trait ClipJob: Send + Sync + 'static {
    type Output: Send + 'static;

    fn run(
        self: Arc<Self>,
        idx: usize,
        cancel: CancellationToken,
        progress: ClipProgress,
    ) -> Pin<Box<dyn Future<Output = Self::Output> + Send>>;
}

/// Общий процент этапа: Σ wᵢ·fᵢ / Σ wᵢ, по клипу только вперёд.
#[derive(Debug, Clone)]
pub struct ProgressAgg {
    weights: Vec<f64>,
    fracs: Vec<f64>,
    done: Vec<bool>,
}

impl ProgressAgg {
    pub fn new(weights: Vec<f64>) -> Self {
        let n = weights.len();
        let weights = weights
            .into_iter()
            .map(|w| if w.is_finite() && w > 0.0 { w } else { 1.0 })
            .collect();
        Self {
            weights,
            fracs: vec![0.0; n],
            done: vec![false; n],
        }
    }

    pub fn update(&mut self, idx: usize, frac: f64) {
        if let Some(f) = self.fracs.get_mut(idx) {
            *f = f.max(frac.clamp(0.0, 1.0));
        }
    }

    pub fn finish(&mut self, idx: usize) {
        if let Some(d) = self.done.get_mut(idx) {
            *d = true;
            self.fracs[idx] = 1.0;
        }
    }

    pub fn done_count(&self) -> usize {
        self.done.iter().filter(|d| **d).count()
    }

    pub fn total(&self) -> usize {
        self.done.len()
    }

    /// 0–100. Пока не все клипы закончены — не больше 99,9 (100 — только в конце).
    pub fn percent(&self) -> f64 {
        let sum: f64 = self.weights.iter().sum();
        if sum <= 0.0 {
            return 0.0;
        }
        let got: f64 = self
            .weights
            .iter()
            .zip(&self.fracs)
            .map(|(w, f)| w * f)
            .sum();
        let pct = got / sum * 100.0;
        if self.done_count() < self.total() {
            pct.min(99.9)
        } else {
            100.0
        }
    }
}

/// Запустить `count` клипов не больше `size` одновременно. `weights` — длины клипов.
/// `report(percent, done, total)` вызывается на каждое обновление прогресса и завершение
/// клипа. Результат по индексу: `None` — клип не начат из-за отмены или задача паниковала.
pub async fn run_pool<J: ClipJob>(
    job: Arc<J>,
    weights: Vec<f64>,
    size: usize,
    cancel: &CancellationToken,
    mut report: impl FnMut(f64, usize, usize),
) -> Vec<Option<J::Output>> {
    let count = weights.len();
    let mut agg = ProgressAgg::new(weights);
    let sem = Arc::new(Semaphore::new(size.max(1)));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut set = JoinSet::new();
    for idx in 0..count {
        let job = job.clone();
        let sem = sem.clone();
        let child = cancel.child_token();
        let progress = ClipProgress {
            idx,
            tx: tx.clone(),
        };
        set.spawn(async move {
            let permit = tokio::select! {
                p = sem.acquire_owned() => p.ok(),
                _ = child.cancelled() => None,
            };
            let Some(_permit) = permit else {
                return (idx, None);
            };
            if child.is_cancelled() {
                return (idx, None);
            }
            (idx, Some(job.run(idx, child, progress).await))
        });
    }
    drop(tx);

    let mut out: Vec<Option<J::Output>> = (0..count).map(|_| None).collect();
    let mut rx_open = true;
    while !set.is_empty() {
        tokio::select! {
            joined = set.join_next() => {
                let Some(joined) = joined else { break };
                if let Ok((idx, res)) = joined {
                    agg.finish(idx);
                    out[idx] = res;
                }
                report(agg.percent(), agg.done_count(), agg.total());
            }
            msg = rx.recv(), if rx_open => match msg {
                Some((idx, frac)) => {
                    agg.update(idx, frac);
                    report(agg.percent(), agg.done_count(), agg.total());
                }
                None => rx_open = false,
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn aggregation_weighted_by_length() {
        let mut a = ProgressAgg::new(vec![10.0, 30.0]);
        assert_eq!(a.percent(), 0.0);
        a.update(1, 0.5);
        assert!((a.percent() - 37.5).abs() < 1e-9);
        a.update(1, 0.2); // назад не идёт
        assert!((a.percent() - 37.5).abs() < 1e-9);
        a.finish(1);
        assert!((a.percent() - 75.0).abs() < 1e-9);
        assert_eq!((a.done_count(), a.total()), (1, 2));
        a.update(0, 1.0);
        assert_eq!(a.percent(), 99.9, "100 — только когда все клипы закончены");
        a.finish(0);
        assert_eq!(a.percent(), 100.0);
        // Мусорные веса → 1.
        let mut b = ProgressAgg::new(vec![0.0, f64::NAN]);
        b.update(0, 1.0);
        assert!((b.percent() - 50.0).abs() < 1e-9);
    }

    struct Sleepy {
        running: AtomicUsize,
        peak: AtomicUsize,
        started: Mutex<Vec<usize>>,
    }

    impl ClipJob for Sleepy {
        type Output = usize;
        fn run(
            self: Arc<Self>,
            idx: usize,
            cancel: CancellationToken,
            progress: ClipProgress,
        ) -> Pin<Box<dyn Future<Output = usize> + Send>> {
            Box::pin(async move {
                self.started.lock().unwrap().push(idx);
                let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                for k in 1..=4 {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(40)) => {}
                        _ = cancel.cancelled() => break,
                    }
                    progress.report(f64::from(k) / 4.0);
                }
                self.running.fetch_sub(1, Ordering::SeqCst);
                idx * 10
            })
        }
    }

    fn sleepy() -> Arc<Sleepy> {
        Arc::new(Sleepy {
            running: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: Mutex::new(Vec::new()),
        })
    }

    #[tokio::test]
    async fn pool_limits_parallelism_and_reports() {
        let job = sleepy();
        let mut reports = Vec::new();
        let out = run_pool(
            job.clone(),
            vec![1.0; 5],
            3,
            &CancellationToken::new(),
            |p, d, t| {
                reports.push((p, d, t));
            },
        )
        .await;
        assert_eq!(out, vec![Some(0), Some(10), Some(20), Some(30), Some(40)]);
        assert_eq!(job.peak.load(Ordering::SeqCst), 3);
        let last = *reports.last().unwrap();
        assert_eq!(last, (100.0, 5, 5));
        assert!(
            reports.windows(2).all(|w| w[1].0 >= w[0].0),
            "прогресс не убывает"
        );
    }

    #[tokio::test]
    async fn cancel_stops_running_and_skips_queued() {
        let job = sleepy();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            c2.cancel();
        });
        let t0 = Instant::now();
        let out = run_pool(job.clone(), vec![1.0; 5], 2, &cancel, |_, _, _| {}).await;
        assert!(t0.elapsed() < Duration::from_millis(500));
        assert_eq!(
            job.running.load(Ordering::SeqCst),
            0,
            "все задачи закончились"
        );
        assert_eq!(
            job.started.lock().unwrap().len(),
            2,
            "ждавшие слот не стартовали"
        );
        assert_eq!(out.iter().filter(|o| o.is_none()).count(), 3);
    }
}
