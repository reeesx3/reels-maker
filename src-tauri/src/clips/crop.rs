//! Кадрирование правленого клипа — чистые функции.
//!
//! - [`apply_overrides`]: ручные сдвиги поверх авто-трека: на сцене `[from; to)` — фиксированный
//!   `x` (прыжок на её краях, как на склейке), «для всего клипа» — `x` на весь клип.
//! - [`rebase_faces`]: рамки `faces.json` (шкала от начала клипа на момент детекции) → шкала
//!   нового начала клипа; кадры вне клипа отбрасываются.
//! - [`needs_detection`]: новые границы вышли за кадры, на которых уже искали лица.

use crate::jobs::model::CropMode;
use crate::pipeline::facetrack::model::{FaceFrame, Keyframe};
use crate::pipeline::facetrack::track::x_at;
use crate::pipeline::highlights::select::{Clip, CropOverride};
use crate::pipeline::render::graph::{CropPlan, FramePlan};

/// Прыжок на краю ручного сдвига — как на склейке: две точки через 1 мс.
const JUMP: f64 = 0.001;
/// Допуск «кадры покрывают клип», с (шаг кадров детекции — 0,25 с).
const COVER_TOL: f64 = 0.3;

fn round4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// Ключевые кадры клипа длиной `len` с ручными сдвигами. `auto` — трек (или одна точка
/// центра), шкала клипа; `overrides` — шкала видео; `clip_start` — начало клипа.
pub fn apply_overrides(
    auto: &[Keyframe],
    overrides: &[CropOverride],
    crop_x: Option<f64>,
    clip_start: f64,
    len: f64,
    max_x: f64,
) -> Vec<Keyframe> {
    let clamp = |x: f64| x.clamp(0.0, max_x.max(0.0));
    if let Some(x) = crop_x {
        let x = clamp(x);
        return vec![Keyframe { t: 0.0, x }, Keyframe { t: len, x }];
    }
    let mut ranges: Vec<(f64, f64, f64)> = overrides
        .iter()
        .map(|o| {
            (
                (o.from - clip_start).max(0.0),
                (o.to - clip_start).min(len),
                clamp(o.x),
            )
        })
        .filter(|(a, b, _)| b - a > JUMP)
        .collect();
    if ranges.is_empty() {
        return auto.to_vec();
    }
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let base = |t: f64| clamp(x_at(auto, t));
    // Сдвиг до конца клипа держится и в самой последней точке.
    let inside = |t: f64| {
        ranges
            .iter()
            .any(|(a, b, _)| t >= *a && (t < *b || (*b >= len - JUMP && t <= len)))
    };
    let mut out: Vec<Keyframe> = Vec::new();
    let mut push = |t: f64, x: f64| {
        let t = round4(t.clamp(0.0, len));
        if out.last().is_none_or(|k| t > k.t) {
            out.push(Keyframe { t, x });
        }
    };
    let mut keys = auto.iter().peekable();
    for &(a, b, x) in &ranges {
        // Авто до начала сдвига.
        while let Some(k) = keys.peek() {
            if k.t >= a {
                break;
            }
            if !inside(k.t) {
                push(k.t, clamp(k.x));
            }
            keys.next();
        }
        if a > 0.0 && !inside(a - JUMP) {
            push(a - JUMP, base(a - JUMP));
        }
        push(a, x);
        push(if b >= len - JUMP { len } else { b - JUMP }, x);
        // Точки авто внутри сдвига пропускаются.
        while keys.peek().is_some_and(|k| k.t < b) {
            keys.next();
        }
        if b < len && !inside(b) {
            push(b, base(b));
        }
    }
    for k in keys {
        if !inside(k.t) {
            push(k.t, clamp(k.x));
        }
    }
    if out.first().is_some_and(|k| k.t > 0.0) {
        let x0 = if inside(0.0) { ranges[0].2 } else { base(0.0) };
        out.insert(0, Keyframe { t: 0.0, x: x0 });
    }
    out
}

/// Кадрирование клипа для рендера: план по треку (`crops_for_render`) + режим кадра клипа
/// (или задачи) + ручные сдвиги. «Размытый фон» сдвигов не знает.
pub fn plan_for_clip(
    track: CropPlan,
    clip: &Clip,
    job_crop: CropMode,
    frame: &FramePlan,
) -> CropPlan {
    let center = || {
        vec![Keyframe {
            t: 0.0,
            x: f64::from(frame.crop_x),
        }]
    };
    let base = match (clip.crop.unwrap_or(job_crop), track) {
        (CropMode::Blur, _) | (CropMode::Auto, CropPlan::Blur) => return CropPlan::Blur,
        (CropMode::Center, _) | (CropMode::Auto, CropPlan::Center) => None,
        (CropMode::Auto, CropPlan::Track(keys)) => Some(keys),
    };
    if clip.crop_overrides.is_empty() && clip.crop_x.is_none() {
        return base.map_or(CropPlan::Center, CropPlan::Track);
    }
    let max_x = f64::from(frame.src_w.saturating_sub(frame.crop_w));
    CropPlan::Track(apply_overrides(
        &base.unwrap_or_else(center),
        &clip.crop_overrides,
        clip.crop_x,
        clip.start,
        clip.end - clip.start,
        max_x,
    ))
}

/// Нормализовать сдвиги: по времени, без пересечений (поздний перекрывает ранний), `x` в
/// пределах кадра, пустые отброшены.
pub fn normalize_overrides(list: &[CropOverride], max_x: f64) -> Vec<CropOverride> {
    let mut out: Vec<CropOverride> = Vec::new();
    for o in list {
        let ok = o.from.is_finite() && o.to.is_finite() && o.x.is_finite();
        if !ok || o.to - o.from <= JUMP {
            continue;
        }
        let o = CropOverride {
            from: round4(o.from),
            to: round4(o.to),
            x: round4(o.x.clamp(0.0, max_x.max(0.0))),
        };
        // Новый сдвиг вырезает себе место у прежних.
        let mut next = Vec::with_capacity(out.len() + 1);
        for p in out.drain(..) {
            if p.to <= o.from || p.from >= o.to {
                next.push(p);
                continue;
            }
            if p.from < o.from {
                next.push(CropOverride { to: o.from, ..p });
            }
            if p.to > o.to {
                next.push(CropOverride { from: o.to, ..p });
            }
        }
        next.push(o);
        out = next;
    }
    out.sort_by(|a, b| a.from.total_cmp(&b.from));
    out
}

/// Рамки и склейки на шкале нового начала клипа.
pub fn rebase_faces(
    frames: &[FaceFrame],
    cuts: &[f64],
    faces_start: f64,
    new_start: f64,
    new_len: f64,
) -> (Vec<FaceFrame>, Vec<f64>) {
    let shift = faces_start - new_start;
    let frames = frames
        .iter()
        .filter_map(|f| {
            let t = round4(f.t + shift);
            (t >= -1e-6 && t <= new_len + 1e-6).then(|| FaceFrame {
                t: t.max(0.0),
                faces: f.faces.clone(),
            })
        })
        .collect();
    let cuts = cuts
        .iter()
        .map(|c| round4(c + shift))
        .filter(|c| *c > 0.0 && *c < new_len)
        .collect();
    (frames, cuts)
}

/// Нужна ли детекция лиц для новых границ: режим «Авто» и `[start; end]` выходит за
/// кадры, на которых лица уже искали (`faces` — `(начало, длина)` на шкале видео, `None` —
/// лиц не искали вовсе).
pub fn needs_detection(mode: CropMode, faces: Option<(f64, f64)>, start: f64, end: f64) -> bool {
    if mode != CropMode::Auto {
        return false;
    }
    match faces {
        None => true,
        Some((fs, flen)) => start < fs - COVER_TOL || end > fs + flen + COVER_TOL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(t: f64, x: f64) -> Keyframe {
        Keyframe { t, x }
    }

    fn ov(from: f64, to: f64, x: f64) -> CropOverride {
        CropOverride { from, to, x }
    }

    #[test]
    fn scene_override_jumps_at_its_edges() {
        // Трек 100 → 200 за 10 с, склейка на 4 с (в треке — прыжок), клип начинается на 50 с.
        let auto = [
            k(0.0, 100.0),
            k(4.0, 140.0),
            k(4.001, 300.0),
            k(10.0, 200.0),
        ];
        // Сцена 4–10 с клипа (54–60 видео) — фиксированный x = 500.
        let out = apply_overrides(&auto, &[ov(54.0, 60.0, 500.0)], None, 50.0, 10.0, 800.0);
        assert_eq!(x_at(&out, 2.0), 120.0);
        assert!((x_at(&out, 3.999) - 140.0).abs() < 0.1);
        assert_eq!(x_at(&out, 4.0), 500.0);
        assert_eq!(x_at(&out, 9.0), 500.0);
        assert_eq!(x_at(&out, 10.0), 500.0);
        // Сдвиг в середине сцены: после него — снова трек.
        let out = apply_overrides(&auto, &[ov(51.0, 53.0, 0.0)], None, 50.0, 10.0, 800.0);
        assert_eq!(x_at(&out, 0.5), 105.0);
        assert_eq!(x_at(&out, 1.5), 0.0);
        assert!((x_at(&out, 3.0) - 130.0).abs() < 1e-6);
        assert!((x_at(&out, 7.0) - x_at(&auto, 7.0)).abs() < 1e-6);
        // Значения за кадром прижимаются.
        let out = apply_overrides(&auto, &[ov(51.0, 53.0, 5000.0)], None, 50.0, 10.0, 800.0);
        assert_eq!(x_at(&out, 2.0), 800.0);
        // Точки идут по возрастанию времени.
        assert!(out.windows(2).all(|w| w[0].t < w[1].t));
    }

    #[test]
    fn whole_clip_and_center_and_shifted_start() {
        let auto = [k(0.0, 100.0), k(10.0, 200.0)];
        let out = apply_overrides(
            &auto,
            &[ov(51.0, 53.0, 0.0)],
            Some(333.0),
            50.0,
            10.0,
            800.0,
        );
        assert_eq!(out, vec![k(0.0, 333.0), k(10.0, 333.0)]);
        // Центр (одна точка) + сдвиг сцены, которая началась до клипа.
        let out = apply_overrides(
            &[k(0.0, 400.0)],
            &[ov(40.0, 52.0, 10.0)],
            None,
            50.0,
            10.0,
            800.0,
        );
        assert_eq!(x_at(&out, 0.0), 10.0);
        assert_eq!(x_at(&out, 1.9), 10.0);
        assert_eq!(x_at(&out, 2.5), 400.0);
        // Без сдвигов — авто как есть.
        assert_eq!(
            apply_overrides(&auto, &[], None, 0.0, 10.0, 800.0),
            auto.to_vec()
        );
    }

    #[test]
    fn plan_for_clip_combines_mode_track_and_overrides() {
        use crate::pipeline::highlights::select::ClipProvider;
        let frame = FramePlan {
            square: None,
            src_w: 1920,
            src_h: 1080,
            crop_w: 606,
            crop_h: 1080,
            crop_x: 656,
            crop_y: 0,
        };
        let mut c = Clip::proposed(
            "c01".into(),
            0,
            1,
            50.0,
            60.0,
            "t".into(),
            "".into(),
            50,
            "".into(),
            ClipProvider::Gemini,
        );
        let track = CropPlan::Track(vec![k(0.0, 100.0), k(10.0, 200.0)]);
        // Без правок — как дал трек.
        assert_eq!(
            plan_for_clip(track.clone(), &c, CropMode::Auto, &frame),
            track
        );
        // Опция задачи «По центру» / «Размытый фон» и режим клипа поверх неё.
        assert_eq!(
            plan_for_clip(track.clone(), &c, CropMode::Center, &frame),
            CropPlan::Center
        );
        assert_eq!(
            plan_for_clip(track.clone(), &c, CropMode::Blur, &frame),
            CropPlan::Blur
        );
        c.crop = Some(CropMode::Auto);
        assert_eq!(
            plan_for_clip(track.clone(), &c, CropMode::Blur, &frame),
            track
        );
        // Сдвиг сцены поверх центра — трек с прыжками; размытый фон сдвиги не знает.
        c.crop = Some(CropMode::Center);
        c.crop_overrides = vec![ov(52.0, 55.0, 0.0)];
        let CropPlan::Track(keys) = plan_for_clip(track.clone(), &c, CropMode::Auto, &frame) else {
            panic!("ожидался трек");
        };
        assert_eq!(x_at(&keys, 1.0), 656.0);
        assert_eq!(x_at(&keys, 3.0), 0.0);
        assert_eq!(x_at(&keys, 6.0), 656.0);
        c.crop = Some(CropMode::Blur);
        assert_eq!(
            plan_for_clip(track, &c, CropMode::Auto, &frame),
            CropPlan::Blur
        );
    }

    #[test]
    fn overrides_normalized() {
        let n = normalize_overrides(
            &[
                ov(10.0, 20.0, 1.0),
                ov(15.0, 25.0, 2.0),
                ov(5.0, 5.0, 3.0),
                ov(0.0, 1.0, -9.0),
            ],
            800.0,
        );
        assert_eq!(
            n,
            vec![ov(0.0, 1.0, 0.0), ov(10.0, 15.0, 1.0), ov(15.0, 25.0, 2.0)]
        );
    }

    #[test]
    fn rebase_and_detection_decision() {
        let frames: Vec<FaceFrame> = (0..40)
            .map(|i| FaceFrame {
                t: f64::from(i) * 0.25,
                faces: vec![],
            })
            .collect();
        // Детекция шла с 100 с; клип теперь с 102 с длиной 5 с.
        let (f, c) = rebase_faces(&frames, &[1.0, 3.0, 9.0], 100.0, 102.0, 5.0);
        assert_eq!(f.first().unwrap().t, 0.0);
        assert_eq!(f.last().unwrap().t, 5.0);
        assert_eq!(c, vec![1.0]);
        // Начало раньше — кадры сдвигаются вправо.
        let (f, _) = rebase_faces(&frames, &[], 100.0, 99.0, 12.0);
        assert_eq!(f.first().unwrap().t, 1.0);

        assert!(!needs_detection(
            CropMode::Auto,
            Some((100.0, 10.0)),
            101.0,
            109.0
        ));
        assert!(!needs_detection(
            CropMode::Auto,
            Some((100.0, 10.0)),
            99.8,
            110.2
        ));
        assert!(needs_detection(
            CropMode::Auto,
            Some((100.0, 10.0)),
            95.0,
            109.0
        ));
        assert!(needs_detection(
            CropMode::Auto,
            Some((100.0, 10.0)),
            101.0,
            112.0
        ));
        assert!(needs_detection(CropMode::Auto, None, 101.0, 109.0));
        assert!(!needs_detection(CropMode::Center, None, 0.0, 9.0));
        assert!(!needs_detection(
            CropMode::Blur,
            Some((100.0, 10.0)),
            0.0,
            9.0
        ));
    }
}
