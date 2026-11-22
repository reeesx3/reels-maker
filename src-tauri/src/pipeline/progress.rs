//! Прогресс ffmpeg (`-progress pipe:1 -nostats`) и оценка оставшегося времени.
//!
//! ffmpeg пишет в stdout блоки `key=value`, каждый блок заканчивается строкой
//! `progress=continue` или (последний) `progress=end`:
//! ```text
//! frame=120
//! out_time_us=4000000
//! out_time_ms=4000000      <- несмотря на имя, тоже микросекунды
//! out_time=00:00:04.000000
//! speed=2.01x
//! progress=continue
//! ```
//! В начале работы значения бывают `N/A` или отрицательными.
//!
//! Модуль не знает о задачах: его используют заглушки этапа 2, извлечение звука (этап 3)
//! и рендер (этап 6).

use std::time::{Duration, Instant};

/// Итог одного блока `-progress`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FfmpegProgress {
    /// Сколько секунд выхода уже готово; `None`, если ffmpeg ещё не знает (`N/A`).
    pub out_time_sec: Option<f64>,
    /// Скорость относительно реального времени (`2.01x` → 2.01).
    pub speed: Option<f64>,
    /// `progress=end`: ffmpeg закончил.
    pub end: bool,
}

impl FfmpegProgress {
    /// Процент от ожидаемой длительности выхода, 0–100. На `progress=end` — 100.
    pub fn percent(&self, expected_sec: f64) -> Option<f64> {
        if self.end {
            return Some(100.0);
        }
        let t = self.out_time_sec?;
        (expected_sec > 0.0).then(|| (t / expected_sec * 100.0).clamp(0.0, 100.0))
    }
}

/// Построчный разбор блоков. Скормите каждую строку stdout в [`feed`](Self::feed).
#[derive(Debug, Default)]
pub struct ProgressParser {
    out_time_us: Option<i64>,
    out_time_ms: Option<i64>,
    speed: Option<f64>,
}

impl ProgressParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Возвращает итог, когда строка закрывает блок (`progress=...`).
    pub fn feed(&mut self, line: &str) -> Option<FfmpegProgress> {
        let (key, value) = line.trim().split_once('=')?;
        let value = value.trim();
        match key.trim() {
            "out_time_us" => self.out_time_us = parse_us(value),
            "out_time_ms" => self.out_time_ms = parse_us(value),
            "speed" => self.speed = parse_speed(value),
            "progress" => {
                let us = self.out_time_us.or(self.out_time_ms);
                let progress = FfmpegProgress {
                    out_time_sec: us.map(|us| us as f64 / 1_000_000.0),
                    speed: self.speed,
                    end: value == "end",
                };
                *self = Self::default();
                return Some(progress);
            }
            _ => {}
        }
        None
    }
}

/// Микросекунды; `N/A`, мусор и отрицательные значения → `None`.
fn parse_us(v: &str) -> Option<i64> {
    v.parse::<i64>().ok().filter(|&us| us >= 0)
}

/// `"2.01x"`, `"  2.01x"` → 2.01; `"N/A"` → `None`.
fn parse_speed(v: &str) -> Option<f64> {
    v.strip_suffix('x')?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s > 0.0)
}

/// Оценка оставшегося времени по проценту и прошедшему времени.
///
/// Первая оценка — только после [`MIN_PCT`](Self::MIN_PCT) и
/// [`MIN_ELAPSED`](Self::MIN_ELAPSED): раньше она скачет. Дальше сглаживание: прошлую
/// оценку уменьшаем на прошедшее время и смешиваем с новой «сырой» оценкой
/// (`elapsed · (100 − pct) / pct`) с весом [`ALPHA`](Self::ALPHA). Так ETA убывает
/// плавно, без рывков на неравномерных обновлениях ffmpeg.
#[derive(Debug, Clone)]
pub struct EtaEstimator {
    started: Instant,
    /// Процент, с которого начат отсчёт (фаза может начаться не с нуля).
    base: f64,
    last: Option<(Instant, f64)>,
}

impl EtaEstimator {
    pub const MIN_PCT: f64 = 3.0;
    pub const MIN_ELAPSED: Duration = Duration::from_secs(2);
    pub const ALPHA: f64 = 0.3;

    pub fn new(started: Instant) -> Self {
        Self::with_base(started, 0.0)
    }

    /// Отсчёт с `base` процентов: скорость считается только по приросту после старта
    /// (например, после паузы на лимите запросов).
    pub fn with_base(started: Instant, base: f64) -> Self {
        Self {
            started,
            base: base.clamp(0.0, 99.0),
            last: None,
        }
    }

    /// Секунды до конца или `None`, пока оценивать рано.
    pub fn update(&mut self, pct: f64, now: Instant) -> Option<f64> {
        let elapsed = now.saturating_duration_since(self.started);
        if pct >= 100.0 {
            self.last = Some((now, 0.0));
            return Some(0.0);
        }
        let done = pct - self.base;
        if done < Self::MIN_PCT || elapsed < Self::MIN_ELAPSED {
            return None;
        }
        let raw = elapsed.as_secs_f64() * (100.0 - pct) / done;
        let eta = match self.last {
            None => raw,
            Some((at, prev)) => {
                let predicted = (prev - now.saturating_duration_since(at).as_secs_f64()).max(0.0);
                predicted + Self::ALPHA * (raw - predicted)
            }
        };
        self.last = Some((now, eta));
        Some(eta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вывод `ffmpeg -progress pipe:1` с `N/A` в первом блоке и `progress=end`.
    const FIXTURE: &str = "\
frame=0
fps=0.00
stream_0_0_q=0.0
bitrate=N/A
total_size=N/A
out_time_us=N/A
out_time_ms=N/A
out_time=N/A
dup_frames=0
drop_frames=0
speed=N/A
progress=continue
frame=60
fps=59.8
bitrate=N/A
out_time_us=2000000
out_time_ms=2000000
out_time=00:00:02.000000
speed=1.99x
progress=continue
frame=90
out_time_ms=3000000
out_time=00:00:03.000000
speed=2x
progress=continue
frame=120
out_time_us=4000000
out_time_ms=4000000
out_time=00:00:04.000000
speed=2.01x
progress=end
";

    fn parse_all(text: &str) -> Vec<FfmpegProgress> {
        let mut p = ProgressParser::new();
        text.lines().filter_map(|l| p.feed(l)).collect()
    }

    #[test]
    fn parses_blocks_with_na_and_end() {
        let blocks = parse_all(FIXTURE);
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0].out_time_sec, None);
        assert_eq!(blocks[0].speed, None);
        assert!(!blocks[0].end);
        assert_eq!(blocks[0].percent(4.0), None);

        assert_eq!(blocks[1].out_time_sec, Some(2.0));
        assert_eq!(blocks[1].speed, Some(1.99));
        assert_eq!(blocks[1].percent(4.0), Some(50.0));

        // Только out_time_ms — это тоже микросекунды.
        assert_eq!(blocks[2].out_time_sec, Some(3.0));
        assert_eq!(blocks[2].percent(4.0), Some(75.0));

        assert!(blocks[3].end);
        assert_eq!(blocks[3].percent(4.0), Some(100.0));
    }

    #[test]
    fn crlf_and_garbage_are_tolerated() {
        let mut p = ProgressParser::new();
        assert_eq!(p.feed("out_time_us=1500000\r"), None);
        assert_eq!(p.feed("not a key value line"), None);
        assert_eq!(p.feed(""), None);
        let b = p.feed("progress=continue\r").unwrap();
        assert_eq!(b.out_time_sec, Some(1.5));
        // Значения не переходят в следующий блок.
        assert_eq!(p.feed("progress=continue").unwrap().out_time_sec, None);
    }

    #[test]
    fn negative_time_and_overshoot() {
        let mut p = ProgressParser::new();
        p.feed("out_time_us=-9223372036854775807");
        assert_eq!(p.feed("progress=continue").unwrap().out_time_sec, None);
        p.feed("out_time_us=5000000");
        let b = p.feed("progress=continue").unwrap();
        assert_eq!(b.percent(4.0), Some(100.0));
        assert_eq!(b.percent(0.0), None);
    }

    #[test]
    fn eta_waits_for_thresholds() {
        let t0 = Instant::now();
        let mut eta = EtaEstimator::new(t0);
        // Рано по времени.
        assert_eq!(eta.update(10.0, t0 + Duration::from_secs(1)), None);
        // Рано по проценту.
        assert_eq!(eta.update(2.0, t0 + Duration::from_secs(5)), None);
        // 10 % за 2 с → ещё 18 с.
        let first = eta.update(10.0, t0 + Duration::from_secs(2)).unwrap();
        assert!((first - 18.0).abs() < 1e-9, "{first}");
        assert_eq!(eta.update(100.0, t0 + Duration::from_secs(20)), Some(0.0));
    }

    #[test]
    fn eta_is_smoothed_and_tracks_steady_rate() {
        let t0 = Instant::now();
        let mut eta = EtaEstimator::new(t0);
        // Ровно 5 %/с: точная оценка = (100 − pct) / 5.
        let mut last = None;
        for s in 2..=19 {
            let pct = 5.0 * s as f64;
            last = eta.update(pct, t0 + Duration::from_secs(s));
            let exact = (100.0 - pct) / 5.0;
            assert!(
                (last.unwrap() - exact).abs() < 0.5,
                "s={s}: {last:?} vs {exact}"
            );
        }
        assert!(last.unwrap() < 1.5);

        // Рывок «сырой» оценки сглаживается: после внезапного замедления ETA растёт
        // не сразу до сырого значения.
        let t1 = Instant::now();
        let mut eta = EtaEstimator::new(t1);
        let a = eta.update(50.0, t1 + Duration::from_secs(10)).unwrap(); // сырая 10
        let b = eta.update(51.0, t1 + Duration::from_secs(20)).unwrap(); // сырая ≈19.2
        assert!((a - 10.0).abs() < 1e-9);
        assert!(b < 19.0 && b > 0.0, "{b}");
    }

    #[test]
    fn eta_with_base_counts_only_progress_after_rebase() {
        // После паузы на 40 %: пока прирост < 3 %, ETA нет; потом — по приросту.
        let t0 = Instant::now();
        let mut eta = EtaEstimator::with_base(t0, 40.0);
        assert_eq!(eta.update(40.0, t0 + Duration::from_secs(5)), None);
        assert_eq!(eta.update(42.0, t0 + Duration::from_secs(6)), None);
        // 10 % за 10 с → осталось 50 % ≈ 50 с.
        let e = eta.update(50.0, t0 + Duration::from_secs(10)).unwrap();
        assert!((e - 50.0).abs() < 1e-9, "{e}");
    }
}
