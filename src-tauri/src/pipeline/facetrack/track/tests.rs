use super::*;

/// 1920×1080, кроп 606×1080 (как у TEDx), исходник 25 к/с.
const G: Geometry = Geometry {
    src_w: 1920,
    src_h: 1080,
    crop_w: 606,
    crop_h: 1080,
    src_fps: 25.0,
};
const CW: f64 = 606.0;
const CENTER_X: f64 = (1920.0 - 606.0) / 2.0;

fn face(cx: f64, w: f64) -> FaceBox {
    face_at(cx, 0.3, w, 0.9)
}

fn face_at(cx: f64, cy: f64, w: f64, score: f64) -> FaceBox {
    let h = w * 16.0 / 9.0;
    FaceBox {
        x: cx - w / 2.0,
        y: cy - h / 2.0,
        w,
        h,
        score,
    }
}

/// Кадры 5 к/с на `[0, len)`; `faces(t)` — рамки кадра.
fn frames(len: f64, faces: impl Fn(f64) -> Vec<FaceBox>) -> Vec<FaceFrame> {
    let n = (len * 5.0).round() as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 / 5.0;
            FaceFrame { t, faces: faces(t) }
        })
        .collect()
}

fn run(len: f64, frames: &[FaceFrame], cuts: &[f64]) -> TrackResult {
    compute_track(
        &TrackInput {
            clip_id: "c01",
            len,
            frames,
            cuts,
            geom: G,
        },
        &TrackParams::default(),
    )
}

/// Левый край кропа, если центр лица в долях кадра `cx`.
fn left_for(cx: f64) -> f64 {
    (cx * 1920.0 - CW / 2.0).clamp(0.0, 1920.0 - CW)
}

fn xs(r: &TrackResult) -> Vec<f64> {
    r.track.keyframes.iter().map(|k| k.x).collect()
}

#[test]
fn larger_face_is_main() {
    let f = frames(10.0, |_| vec![face(0.3, 0.15), face(0.7, 0.08)]);
    let r = run(10.0, &f, &[]);
    assert_eq!(r.track.mode, TrackMode::Track);
    for x in xs(&r) {
        assert!((x - left_for(0.3)).abs() < 1.0, "{x}");
    }
    assert!(r.track.face_share > 0.99);
}

#[test]
fn flashing_big_face_is_ignored() {
    // Крупное лицо мелькает 0,3 с (2 кадра) — главным остаётся мелкое стабильное.
    let f = frames(10.0, |t| {
        let mut v = vec![face(0.3, 0.08)];
        if (4.0..4.3).contains(&t) {
            v.push(face(0.8, 0.3));
        }
        v
    });
    let r = run(10.0, &f, &[]);
    assert_eq!(
        r.debug.scenes[0]
            .tracks
            .iter()
            .filter(|t| t.dropped)
            .count(),
        1
    );
    for x in xs(&r) {
        assert!((x - left_for(0.3)).abs() < 1.0, "{x}");
    }
}

#[test]
fn static_face_on_screen_loses_to_moving_speaker() {
    // Фото на экране крупнее, но неподвижно; говорящий меньше, но живой.
    let f = frames(10.0, |t| {
        let k = (t * 5.0).round() as i64;
        let wob = if k % 2 == 0 { 0.008 } else { -0.008 };
        let size = if k % 3 == 0 { 0.062 } else { 0.058 };
        vec![face(0.6, 0.1), face(0.3 + wob, size)]
    });
    let r = run(10.0, &f, &[]);
    let s = &r.debug.scenes[0];
    let main = &s.tracks[s.main.unwrap()];
    assert!(!main.is_static);
    assert!(s.tracks.iter().any(|t| t.is_static));
    for x in xs(&r) {
        assert!((x - left_for(0.3)).abs() < 25.0, "{x}");
    }
}

#[test]
fn detector_jitter_does_not_move_crop() {
    // Дрожание рамки ±2 % кадра (38 px) вокруг центра: кроп стоит.
    let f = frames(20.0, |t| {
        let k = (t * 5.0).round() as i64;
        let j = [0.0, 0.02, -0.02, 0.01, -0.015][(k % 5) as usize];
        vec![face_at(0.5 + j, 0.3 + j / 2.0, 0.1 * (1.0 + j), 0.9)]
    });
    let r = run(20.0, &f, &[]);
    let x = xs(&r);
    assert_eq!(x.len(), 2, "{x:?}");
    assert_eq!(x[0], x[1]);
    // Начальное положение — медиана первых детекций: в пределах дрожания.
    assert!((x[0] - CENTER_X).abs() < 0.02 * 1920.0, "{x:?}");
}

/// Скорость и ускорение траектории по симуляции, cw/с и cw/с².
fn speed_accel(sim: &[(f64, f64)]) -> (f64, f64) {
    let v: Vec<(f64, f64)> = sim
        .windows(2)
        .filter(|w| w[1].0 - w[0].0 > 1e-6)
        .map(|w| (w[1].0, (w[1].1 - w[0].1) / (w[1].0 - w[0].0) / CW))
        .collect();
    let vmax = v.iter().map(|q| q.1.abs()).fold(0.0, f64::max);
    let amax = v
        .windows(2)
        .map(|w| ((w[1].1 - w[0].1) / (w[1].0 - w[0].0)).abs())
        .fold(0.0, f64::max);
    (vmax, amax)
}

#[test]
fn slow_drift_is_followed_smoothly() {
    // Лицо уходит от 0,35 к 0,65 за 10 с (0,095 cw/с), потом стоит.
    let f = frames(16.0, |t| vec![face(0.35 + 0.03 * t.min(10.0), 0.1)]);
    let r = run(16.0, &f, &[]);
    let p = TrackParams::default();
    let (vmax, amax) = speed_accel(&r.debug.sim);
    assert!(vmax <= p.v_max + 1e-6, "{vmax}");
    assert!(amax <= p.accel * 1.05, "{amax}");
    // Кроп встал у лица: в конце — в пределах мёртвой зоны.
    let end = r.track.keyframes.last().unwrap().x;
    assert!((end - left_for(0.65)).abs() < p.dead_zone * CW, "{end}");
    // Упрощение: ошибка интерполяции ≤ 1 px (+ округление до 0,1).
    for &(t, x) in &r.debug.sim {
        let e = (x_at(&r.track.keyframes, t) - x).abs();
        assert!(e <= 1.06, "t {t}: {e}");
    }
    assert!(r.track.keyframes.len() < r.debug.sim.len() / 10);
}

#[test]
fn face_jump_inside_scene_is_eased_with_speed_limit() {
    // Лицо у края кропа (без склейки) → быстрая, но плавная доводка.
    let f = frames(10.0, |t| vec![face(if t < 3.0 { 0.4 } else { 0.62 }, 0.1)]);
    let r = run(10.0, &f, &[]);
    let p = TrackParams::default();
    let (vmax, amax) = speed_accel(&r.debug.sim);
    assert!(vmax <= p.v_fast + 1e-6, "{vmax}");
    assert!(amax <= p.accel * 1.05, "{amax}");
    let end = r.track.keyframes.last().unwrap().x;
    assert!((end - left_for(0.62)).abs() < p.settle * CW + 1.0, "{end}");
}

#[test]
fn cut_jumps_exactly_between_source_frames() {
    let f = frames(20.0, |t| vec![face(if t < 10.0 { 0.3 } else { 0.7 }, 0.1)]);
    let r = run(20.0, &f, &[10.0]);
    let k = &r.track.keyframes;
    // Последний кадр старой сцены (9,96 с) — старое положение, кадр склейки — новое.
    assert!((x_at(k, 9.96) - left_for(0.3)).abs() < 0.5);
    assert!((x_at(k, 10.0) - left_for(0.7)).abs() < 0.5);
    // Переход — 1 мс, между кадрами исходника 40 мс.
    let jump: Vec<&Keyframe> = k.iter().filter(|q| (q.t - 9.98).abs() < 0.01).collect();
    assert_eq!(jump.len(), 2, "{k:?}");
    assert!((jump[1].t - jump[0].t - 0.001).abs() < 1e-9);
}

#[test]
fn detection_gaps_hold_position() {
    // Пропуск 3–7 с: кроп стоит, а не уезжает в центр.
    let f = frames(10.0, |t| {
        if (3.0..7.0).contains(&t) {
            vec![]
        } else {
            vec![face(0.25, 0.1)]
        }
    });
    let r = run(10.0, &f, &[]);
    for x in xs(&r) {
        assert!((x - left_for(0.25)).abs() < 1.0, "{x}");
    }
}

#[test]
fn scene_start_takes_first_found_face() {
    // Лицо находится только с 2 с: с начала сцены кроп уже на нём.
    let f = frames(10.0, |t| {
        if t < 2.0 {
            vec![]
        } else {
            vec![face(0.2, 0.1)]
        }
    });
    let r = run(10.0, &f, &[]);
    assert!((x_at(&r.track.keyframes, 0.0) - left_for(0.2)).abs() < 1.0);
}

#[test]
fn scene_without_faces_is_centered() {
    let f = frames(20.0, |t| {
        if t < 12.0 {
            vec![face(0.2, 0.1)]
        } else {
            vec![]
        }
    });
    let r = run(20.0, &f, &[12.0]);
    assert_eq!(r.track.mode, TrackMode::Track);
    assert!((x_at(&r.track.keyframes, 5.0) - left_for(0.2)).abs() < 1.0);
    assert!((x_at(&r.track.keyframes, 15.0) - CENTER_X).abs() < 1.0);
}

#[test]
fn low_face_share_is_blur() {
    let f = frames(20.0, |t| {
        if t < 6.0 {
            vec![face(0.4, 0.1)]
        } else {
            vec![]
        }
    });
    let r = run(20.0, &f, &[6.0]);
    assert_eq!(r.track.mode, TrackMode::Blur);
    assert!(r.track.keyframes.is_empty());
    assert!(
        (r.track.face_share - 0.3).abs() < 0.02,
        "{}",
        r.track.face_share
    );
}

#[test]
fn crop_stays_inside_frame_at_edges() {
    let f = frames(20.0, |t| {
        vec![face(if t < 10.0 { 0.02 } else { 0.99 }, 0.05)]
    });
    let r = run(20.0, &f, &[10.0]);
    for k in &r.track.keyframes {
        assert!(k.x >= 0.0 && k.x <= 1920.0 - CW, "{k:?}");
    }
    assert_eq!(x_at(&r.track.keyframes, 5.0), 0.0);
    assert_eq!(x_at(&r.track.keyframes, 15.0), 1920.0 - CW);
}

#[test]
fn low_score_and_tiny_faces_are_ignored() {
    let f = frames(10.0, |_| {
        vec![
            face_at(0.8, 0.3, 0.2, 0.6), // уверенность ниже 0,7 — дорожку не начинает
            face_at(0.1, 0.3, 0.01, 0.95), // меньше 1,5 % ширины
            face(0.3, 0.08),
        ]
    });
    let r = run(10.0, &f, &[]);
    assert_eq!(r.debug.scenes[0].tracks.len(), 1);
    for x in xs(&r) {
        assert!((x - left_for(0.3)).abs() < 1.0, "{x}");
    }
}

#[test]
fn new_main_face_after_cut() {
    // Монтаж «крупный план A → крупный план B»: после склейки главное лицо выбирается заново.
    let f = frames(20.0, |t| {
        if t < 8.0 {
            vec![face(0.3, 0.25), face(0.75, 0.05)]
        } else {
            vec![face(0.3, 0.05), face(0.7, 0.25)]
        }
    });
    let r = run(20.0, &f, &[8.0]);
    assert!((x_at(&r.track.keyframes, 4.0) - left_for(0.3)).abs() < 1.0);
    assert!((x_at(&r.track.keyframes, 12.0) - left_for(0.7)).abs() < 1.0);
}

#[test]
fn simplify_keeps_error_bound() {
    let pts: Vec<(f64, f64)> = (0..200)
        .map(|i| {
            let t = f64::from(i) * 0.02;
            (t, 100.0 * (t * 2.0).sin())
        })
        .collect();
    let s = simplify(&pts, 1.0);
    assert!(s.len() < 60, "{}", s.len());
    let keys: Vec<Keyframe> = s.iter().map(|&(t, x)| Keyframe { t, x }).collect();
    for &(t, x) in &pts {
        assert!((x_at(&keys, t) - x).abs() <= 1.0 + 1e-9);
    }
}

#[test]
fn weak_detections_continue_a_started_track() {
    // Уверенность говорящего проседает до 0,5 на 1,2 с: дорожка не рвётся.
    let f = frames(10.0, |t| {
        let s = if (3.0..4.2).contains(&t) { 0.5 } else { 0.85 };
        vec![face_at(0.3, 0.3, 0.08, s)]
    });
    let r = run(10.0, &f, &[]);
    let s = &r.debug.scenes[0];
    assert_eq!(s.tracks.len(), 1);
    assert_eq!(s.tracks[0].points.len(), 50);
    assert!(r.track.face_share > 0.99);
}
