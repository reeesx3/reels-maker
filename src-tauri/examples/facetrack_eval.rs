//! Пересчёт треков кропа по сохранённым рамкам лиц без детекции (калибровка `TrackParams`).
//!
//! `cargo run --example facetrack_eval -- <папка с *.faces.json> [crop_w] [src_fps]`
//! Длина клипа — время последнего кадра + шаг. Печатает режим, долю лица и сцены.

use reels_maker_lib::facetrack_api::{FacesFile, Geometry, TrackInput, TrackParams, compute_track};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(args.get(1).expect("папка с *.faces.json"));
    let src_fps: f64 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(25.0);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("папка")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".faces.json"))
        .collect();
    files.sort();
    let p = TrackParams::default();
    for f in files {
        let faces: FacesFile =
            serde_json::from_str(&std::fs::read_to_string(&f).expect("файл")).expect("faces.json");
        let crop_w: u32 = args
            .get(2)
            .and_then(|v| v.parse().ok())
            .unwrap_or(((f64::from(faces.src_h) * 9.0 / 16.0 / 2.0).floor() as u32) * 2);
        let len = faces.frames.last().map_or(0.0, |x| x.t + 0.2);
        let r = compute_track(
            &TrackInput {
                clip_id: &faces.clip_id,
                len,
                frames: &faces.frames,
                cuts: &faces.cuts,
                geom: Geometry {
                    src_w: faces.src_w,
                    src_h: faces.src_h,
                    crop_w,
                    crop_h: faces.src_h,
                    src_fps,
                },
            },
            &p,
        );
        println!(
            "{} {:?} faceShare {:.2} keyframes {}",
            faces.clip_id,
            r.track.mode,
            r.track.face_share,
            r.track.keyframes.len()
        );
        for s in &r.debug.scenes {
            let main = s.main.map(|m| &s.tracks[m]);
            println!(
                "   {:5.2}–{:5.2} кадров {:3} дорожек {} главная: {}",
                s.start,
                s.end,
                s.frames,
                s.tracks.len(),
                main.map_or("—".to_owned(), |t| format!(
                    "{} кадров, w {:.3}{}",
                    t.points.len(),
                    t.mean_w,
                    if t.is_static {
                        ", неподвижна"
                    } else {
                        ""
                    }
                ))
            );
        }
        let out = dir.join(format!("{}.track.json", faces.clip_id));
        std::fs::write(out, serde_json::to_vec_pretty(&r.track).expect("json")).expect("запись");
    }
}
