//! Трек кропа из сырых рамок лиц — чистые функции.
//!
//! 1. Сцены — промежутки между склейками; кадры детекции у самой склейки не используются.
//! 2. В сцене рамки склеиваются в дорожки лиц (по положению и размеру), короткие дорожки
//!    (мелькнувшие лица) отбрасываются, неподвижным (фото на слайде) снижается вес.
//! 3. Главное лицо сцены — наибольший вес: площадь × доля кадров сцены × уверенность.
//! 4. «Камера» — штатив с доводкой: стоит, пока центр лица в мёртвой зоне; вышло —
//!    плавно доводит (ускорение, ограничение скорости, торможение точно в цель) и снова
//!    встаёт. На склейке — прыжок в положение новой сцены. Сцена без лица — центр кадра.
//! 5. Доля времени с главным лицом ниже порога — весь клип `blur`.
//! 6. Траектория упрощается до ключевых кадров (кусочно-линейная, ошибка ≤ `simplify_px`);
//!    склейка — пара точек вплотную (1 мс), между кадрами исходника.

use serde::Serialize;

use super::model::{FaceBox, FaceFrame, Keyframe, SCHEMA_VERSION, TrackFile, TrackMode};
use super::params::TrackParams;

/// Геометрия кадра рендера.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    /// Кадр после автоповорота и квадратного пикселя.
    pub src_w: u32,
    pub src_h: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    /// Частота исходника (прыжок на склейке — посередине между его кадрами), к/с.
    pub src_fps: f64,
}

impl Geometry {
    /// Есть ли куда двигать кроп: исходник уже 9:16 (или уже) — нет.
    pub fn can_move(&self) -> bool {
        self.src_w > self.crop_w + self.src_w / 25
    }

    fn max_x(&self) -> f64 {
        f64::from(self.src_w.saturating_sub(self.crop_w))
    }
}

/// Дорожка лица в сцене (для `FacetrackDev`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceTrackDebug {
    /// `(время, номер рамки в кадре)`.
    pub points: Vec<(f64, usize)>,
    pub mean_w: f64,
    pub mean_score: f64,
    pub weight: f64,
    pub is_static: bool,
    /// Отброшена как мелькнувшая.
    pub dropped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneDebug {
    pub start: f64,
    pub end: f64,
    /// Кадров детекции в сцене.
    pub frames: usize,
    pub tracks: Vec<FaceTrackDebug>,
    /// Индекс главной дорожки в `tracks`.
    pub main: Option<usize>,
}

/// Промежуточные данные расчёта (график в `FacetrackDev`).
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrackDebug {
    pub scenes: Vec<SceneDebug>,
    /// Центр главного лица, px: `(t, cx)` как есть.
    pub raw: Vec<(f64, f64)>,
    /// После медианы.
    pub target: Vec<(f64, f64)>,
    /// Левый край кропа по симуляции, px.
    pub sim: Vec<(f64, f64)>,
}

/// Итог расчёта.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackResult {
    pub track: TrackFile,
    pub debug: TrackDebug,
}

/// Входы расчёта одного клипа.
pub struct TrackInput<'a> {
    pub clip_id: &'a str,
    /// Длина клипа, с.
    pub len: f64,
    pub frames: &'a [FaceFrame],
    /// Склейки, с от начала клипа.
    pub cuts: &'a [f64],
    pub geom: Geometry,
}

struct Point {
    t: f64,
    idx: usize,
    b: FaceBox,
}

struct Track {
    pts: Vec<Point>,
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Шаг кадров детекции (медиана разностей времени), с.
fn frame_step(frames: &[FaceFrame]) -> f64 {
    let mut d: Vec<f64> = frames
        .windows(2)
        .map(|w| w[1].t - w[0].t)
        .filter(|d| *d > 1e-6)
        .collect();
    if d.is_empty() { 0.2 } else { median(&mut d) }
}

/// Границы сцен: `[a, b)`. Прыжок — посередине между кадром до склейки и кадром склейки.
fn scene_bounds(len: f64, cuts: &[f64], half_frame: f64) -> Vec<(f64, f64)> {
    let mut starts = vec![0.0];
    for &c in cuts {
        let a = c - half_frame;
        if a > starts.last().copied().unwrap_or(0.0) + 1e-3 && a < len - 1e-3 {
            starts.push(a);
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(i, &a)| (a, starts.get(i + 1).copied().unwrap_or(len)))
        .collect()
}

/// Дорожки лиц сцены (жадное сопоставление по стоимости).
fn build_tracks(frames: &[&FaceFrame], geom: &Geometry, p: &TrackParams) -> Vec<Track> {
    let (w, h) = (f64::from(geom.src_w), f64::from(geom.src_h));
    let mut tracks: Vec<Track> = Vec::new();
    for f in frames {
        let faces: Vec<(usize, FaceBox)> = f
            .faces
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, b)| b.score >= p.keep_score && b.w >= p.min_face_w)
            .collect();
        let mut pairs = Vec::new();
        for (ti, tr) in tracks.iter().enumerate() {
            let last = tr.pts.last().expect("the track isn't empty");
            if f.t - last.t > p.link_gap_sec + 1e-6 {
                continue;
            }
            for (fi, (_, b)) in faces.iter().enumerate() {
                let size = (b.w.max(last.b.w)) / b.w.min(last.b.w).max(1e-9);
                if size > p.link_size_ratio {
                    continue;
                }
                let d = ((b.cx() - last.b.cx()) * w).hypot((b.cy() - last.b.cy()) * h)
                    / (b.w.max(last.b.w) * w);
                if d <= p.link_dist {
                    pairs.push((d, ti, fi));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut used_t = vec![false; tracks.len()];
        let mut used_f = vec![false; faces.len()];
        for (_, ti, fi) in pairs {
            if used_t[ti] || used_f[fi] {
                continue;
            }
            used_t[ti] = true;
            used_f[fi] = true;
            let (idx, b) = faces[fi];
            tracks[ti].pts.push(Point { t: f.t, idx, b });
        }
        for (fi, &(idx, b)) in faces.iter().enumerate() {
            // Новую дорожку начинает только уверенная рамка; слабые лишь продолжают.
            if !used_f[fi] && b.score >= p.min_score {
                tracks.push(Track {
                    pts: vec![Point { t: f.t, idx, b }],
                });
            }
        }
    }
    tracks
}

fn track_stats(
    tr: &Track,
    scene_frames: usize,
    step: f64,
    geom: &Geometry,
    p: &TrackParams,
) -> FaceTrackDebug {
    let (w, h) = (f64::from(geom.src_w), f64::from(geom.src_h));
    let n = tr.pts.len() as f64;
    let mean_w = tr.pts.iter().map(|q| q.b.w).sum::<f64>() / n;
    let mean_score = tr.pts.iter().map(|q| q.b.score).sum::<f64>() / n;
    let area = tr.pts.iter().map(|q| q.b.w * w * q.b.h * h).sum::<f64>() / n;
    let duration = n * step;
    let scene_sec = scene_frames as f64 * step;
    let dropped = duration + 1e-9 < p.min_track_sec.min(scene_sec);
    let is_static = duration + 1e-9 >= p.static_min_sec && {
        let mut steps: Vec<f64> = tr
            .pts
            .windows(2)
            .map(|q| {
                ((q[1].b.cx() - q[0].b.cx()) * w).hypot((q[1].b.cy() - q[0].b.cy()) * h)
                    / (q[1].b.w * w).max(1e-9)
            })
            .collect();
        let mut sizes: Vec<f64> = tr
            .pts
            .windows(2)
            .map(|q| (q[1].b.w - q[0].b.w).abs() / q[1].b.w.max(1e-9))
            .collect();
        median(&mut steps) < p.static_step && median(&mut sizes) < p.static_size
    };
    let presence = n / scene_frames.max(1) as f64;
    let weight = area * presence * mean_score * if is_static { p.static_weight } else { 1.0 };
    FaceTrackDebug {
        points: tr.pts.iter().map(|q| (q.t, q.idx)).collect(),
        mean_w,
        mean_score,
        weight,
        is_static,
        dropped,
    }
}

/// Центр лица по времени: до первой детекции — первая, после последней — последняя,
/// между детекциями — интерполяция (короткий пропуск) или удержание (длинный).
fn target_at(samples: &[(f64, f64)], t: f64, interp_gap: f64) -> f64 {
    let i = samples.partition_point(|s| s.0 <= t);
    if i == 0 {
        return samples[0].1;
    }
    if i == samples.len() {
        return samples[i - 1].1;
    }
    let (a, b) = (samples[i - 1], samples[i]);
    if b.0 - a.0 <= interp_gap + 1e-9 {
        a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0)
    } else {
        a.1
    }
}

/// «Штатив с доводкой» в сцене `[a, b]`: центр кропа по времени, px.
fn simulate(
    samples: &[(f64, f64)],
    a: f64,
    b: f64,
    geom: &Geometry,
    p: &TrackParams,
) -> Vec<(f64, f64)> {
    let cw = f64::from(geom.crop_w);
    let (lo, hi) = (cw / 2.0, f64::from(geom.src_w) - cw / 2.0);
    let first_t = samples[0].0;
    let mut start: Vec<f64> = samples
        .iter()
        .filter(|s| s.0 <= first_t + p.scene_start_sec + 1e-9)
        .map(|s| s.1)
        .collect();
    let mut c = median(&mut start).clamp(lo, hi);
    let mut v = 0.0_f64;
    let mut moving = false;
    let dt = 1.0 / p.sim_fps;
    let acc = p.accel * cw;
    let mut out = vec![(a, c)];
    let mut t = a;
    while t < b - 1e-9 {
        let step = dt.min(b - t);
        t += step;
        let f = target_at(samples, t, p.interp_gap_sec);
        let g = f.clamp(lo, hi);
        let err = g - c;
        if !moving && err.abs() > p.dead_zone * cw {
            moving = true;
        }
        if moving {
            let vmax = if (f - c).abs() > p.edge_zone * cw {
                p.v_fast
            } else {
                p.v_max
            } * cw;
            // Скорость, с которой ещё можно затормозить точно в цели.
            let v_des = err.signum() * vmax.min((2.0 * acc * err.abs()).sqrt());
            let dv = (v_des - v).clamp(-acc * step, acc * step);
            v += dv;
            c += v * step;
            if (g - c).abs() < p.settle * cw && v.abs() <= acc * step * 1.01 {
                moving = false;
                v = 0.0;
            }
        }
        c = c.clamp(lo, hi);
        out.push((t, c));
    }
    out
}

/// Упрощение ломаной: точки, без которых интерполяция отличается не больше `eps`
/// (по вертикали), выбрасываются (Рамер — Дуглас — Пекер).
pub fn simplify(points: &[(f64, f64)], eps: f64) -> Vec<(f64, f64)> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((i, j)) = stack.pop() {
        let (a, b) = (points[i], points[j]);
        let mut worst = (0.0, i);
        for (k, q) in points.iter().enumerate().take(j).skip(i + 1) {
            let y = if (b.0 - a.0).abs() < 1e-12 {
                a.1
            } else {
                a.1 + (b.1 - a.1) * (q.0 - a.0) / (b.0 - a.0)
            };
            let d = (q.1 - y).abs();
            if d > worst.0 {
                worst = (d, k);
            }
        }
        if worst.0 > eps {
            keep[worst.1] = true;
            stack.push((i, worst.1));
            stack.push((worst.1, j));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(q, k)| k.then_some(*q))
        .collect()
}

/// `x` кропа в момент `t` по ключевым кадрам (так же считает выражение рендера и превью).
pub fn x_at(keys: &[Keyframe], t: f64) -> f64 {
    let i = keys.partition_point(|k| k.t <= t);
    if i == 0 {
        return keys.first().map_or(0.0, |k| k.x);
    }
    if i == keys.len() {
        return keys[i - 1].x;
    }
    let (a, b) = (keys[i - 1], keys[i]);
    a.x + (b.x - a.x) * (t - a.t) / (b.t - a.t)
}

fn round_to(v: f64, digits: i32) -> f64 {
    let m = 10f64.powi(digits);
    (v * m).round() / m
}

/// Трек клипа.
pub fn compute_track(input: &TrackInput<'_>, p: &TrackParams) -> TrackResult {
    let geom = input.geom;
    let w = f64::from(geom.src_w);
    let cw = f64::from(geom.crop_w);
    let half = 0.5 / geom.src_fps.max(1.0);
    let scenes = scene_bounds(input.len, input.cuts, half);
    let step = frame_step(input.frames);
    let near_cut = |t: f64| input.cuts.iter().any(|c| (t - c).abs() < p.cut_guard_sec);

    let mut debug = TrackDebug::default();
    let mut used = 0usize;
    let mut with_face = 0usize;
    let mut per_scene: Vec<Option<Vec<(f64, f64)>>> = Vec::with_capacity(scenes.len());
    for &(a, b) in &scenes {
        let frames: Vec<&FaceFrame> = input
            .frames
            .iter()
            .filter(|f| f.t >= a && f.t < b && !near_cut(f.t))
            .collect();
        used += frames.len();
        let tracks = build_tracks(&frames, &geom, p);
        let stats: Vec<FaceTrackDebug> = tracks
            .iter()
            .map(|t| track_stats(t, frames.len(), step, &geom, p))
            .collect();
        let main = stats
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.dropped)
            .max_by(|x, y| x.1.weight.total_cmp(&y.1.weight))
            .map(|(i, _)| i);
        let samples = main.map(|m| {
            let pts = &tracks[m].pts;
            with_face += pts.len();
            let raw: Vec<(f64, f64)> = pts.iter().map(|q| (q.t, q.b.cx() * w)).collect();
            let k = p.median_window.max(1);
            let filtered: Vec<(f64, f64)> = (0..raw.len())
                .map(|i| {
                    let lo = i.saturating_sub(k / 2);
                    let hi = (i + k / 2 + 1).min(raw.len());
                    let mut win: Vec<f64> = raw[lo..hi].iter().map(|r| r.1).collect();
                    (raw[i].0, median(&mut win))
                })
                .collect();
            debug.raw.extend(&raw);
            debug.target.extend(&filtered);
            filtered
        });
        per_scene.push(samples);
        debug.scenes.push(SceneDebug {
            start: a,
            end: b,
            frames: frames.len(),
            tracks: stats,
            main,
        });
    }
    let face_share = if used == 0 {
        0.0
    } else {
        with_face as f64 / used as f64
    };
    let mode = if face_share + 1e-9 >= p.track_share {
        TrackMode::Track
    } else {
        TrackMode::Blur
    };

    let mut keyframes = Vec::new();
    if mode == TrackMode::Track {
        for (i, (&(a, b), samples)) in scenes.iter().zip(&per_scene).enumerate() {
            let centers = match samples {
                Some(s) if !s.is_empty() => simulate(s, a, b, &geom, p),
                _ => vec![(a, w / 2.0), (b, w / 2.0)],
            };
            let mut left: Vec<(f64, f64)> = centers
                .iter()
                .map(|&(t, c)| (t, (c - cw / 2.0).clamp(0.0, geom.max_x())))
                .collect();
            debug.sim.extend(&left);
            if i > 0 {
                // Прыжок: новая сцена начинается через 1 мс после конца старой.
                left[0].0 = a + 0.001;
            }
            for (t, x) in simplify(&left, p.simplify_px) {
                keyframes.push(Keyframe {
                    t: round_to(t, 4),
                    x: round_to(x, 1),
                });
            }
        }
        // Склейка без смены положения: лишние точки на прямой убираются.
        let pts: Vec<(f64, f64)> = keyframes.iter().map(|k| (k.t, k.x)).collect();
        keyframes = simplify(&pts, 0.05)
            .into_iter()
            .map(|(t, x)| Keyframe { t, x })
            .collect();
    }
    TrackResult {
        track: TrackFile {
            schema_version: SCHEMA_VERSION,
            clip_id: input.clip_id.to_owned(),
            src_w: geom.src_w,
            src_h: geom.src_h,
            crop_w: geom.crop_w,
            crop_h: geom.crop_h,
            mode,
            keyframes,
            face_share: round_to(face_share, 3),
            cuts: input.cuts.to_vec(),
            start: None,
        },
        debug,
    }
}

#[cfg(test)]
mod tests;
