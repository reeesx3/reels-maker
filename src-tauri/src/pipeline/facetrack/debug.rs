//! Только debug: данные для `FacetrackDev` — трек и сырые рамки клипа, пересчёт трека по
//! сохранённым рамкам без детекции (подбор параметров) и превью 360p с рамкой кропа поверх
//! полного кадра (`overlay` по тому же выражению `x(t)`, что у `crop` рендера).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::extract::{FrameRef, list_frames};
use super::model::{FacesFile, TrackFile, TrackMode};
use super::params::{ExtractParams, TrackParams};
use super::track::{Geometry, TrackDebug, TrackInput, compute_track};
use super::{FRAMES_DIR, TRACK_DIR, geometry};
use crate::jobs::fsio::write_output;
use crate::pipeline::highlights::preview::PREVIEW_DIR;
use crate::pipeline::highlights::select::{CLIPS_FILE, ClipsFile};
use crate::pipeline::probe::{SOURCE_FILE, SourceInfo};
use crate::pipeline::render::graph::{plan_frame, x_expr};
use crate::sidecar::{RunOptions, Sidecar, Sidecars};

/// Подмена параметров траектории из `FacetrackDev` (только заданные поля).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackParamsPatch {
    pub min_score: Option<f64>,
    pub keep_score: Option<f64>,
    pub dead_zone: Option<f64>,
    pub settle: Option<f64>,
    pub edge_zone: Option<f64>,
    pub v_max: Option<f64>,
    pub v_fast: Option<f64>,
    pub accel: Option<f64>,
    pub median_window: Option<usize>,
    pub track_share: Option<f64>,
    pub static_weight: Option<f64>,
}

impl TrackParamsPatch {
    pub fn apply(&self, p: &mut TrackParams) {
        macro_rules! set {
            ($($f:ident),*) => { $( if let Some(v) = self.$f { p.$f = v; } )* };
        }
        set!(
            min_score,
            keep_score,
            dead_zone,
            settle,
            edge_zone,
            v_max,
            v_fast,
            accel,
            median_window,
            track_share,
            static_weight
        );
    }
}

/// Всё о клипе для `FacetrackDev`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackView {
    pub clip_id: String,
    pub len: f64,
    pub src_w: u32,
    pub src_h: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub track: Option<TrackFile>,
    pub faces: Option<FacesFile>,
    /// Промежуточные данные расчёта (по текущим параметрам).
    pub debug: Option<TrackDebug>,
    pub frames: Vec<FrameRef>,
}

fn check_id(clip_id: &str) -> Result<(), String> {
    if clip_id.is_empty() || !clip_id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("неверный id клипа: {clip_id}"));
    }
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

struct ClipCtx {
    start: f64,
    len: f64,
    source: SourceInfo,
    geom: Geometry,
}

fn clip_ctx(dir: &Path, clip_id: &str) -> Result<ClipCtx, String> {
    check_id(clip_id)?;
    let clips: ClipsFile = read_json(&dir.join(CLIPS_FILE))?;
    let c = clips
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| format!("нет клипа {clip_id}"))?;
    let source: SourceInfo = read_json(&dir.join(SOURCE_FILE))?;
    let geom = geometry(&source);
    Ok(ClipCtx {
        start: c.start,
        len: c.end - c.start,
        source,
        geom,
    })
}

fn view(dir: &Path, clip_id: &str, p: &TrackParams, write: bool) -> Result<TrackView, String> {
    let cx = clip_ctx(dir, clip_id)?;
    let tdir = dir.join(TRACK_DIR);
    let faces: Option<FacesFile> = read_json(&tdir.join(format!("{clip_id}.faces.json"))).ok();
    let mut track: Option<TrackFile> = read_json(&tdir.join(format!("{clip_id}.json"))).ok();
    let debug = faces.as_ref().map(|f| {
        let r = compute_track(
            &TrackInput {
                clip_id,
                len: cx.len,
                frames: &f.frames,
                cuts: &f.cuts,
                geom: cx.geom,
            },
            p,
        );
        if write {
            track = Some(r.track.clone());
        }
        r.debug
    });
    if write {
        let t = track
            .as_ref()
            .ok_or("нет рамок лиц (faces.json) — пересчитывать нечего")?;
        let json = serde_json::to_vec_pretty(t).map_err(|e| e.to_string())?;
        write_output(&tdir.join(format!("{clip_id}.json")), &json).map_err(|e| e.to_string())?;
    }
    let frames = list_frames(
        &dir.join(FRAMES_DIR).join(clip_id),
        ExtractParams::default().fps,
    )
    .unwrap_or_default();
    Ok(TrackView {
        clip_id: clip_id.to_owned(),
        len: cx.len,
        src_w: cx.geom.src_w,
        src_h: cx.geom.src_h,
        crop_w: cx.geom.crop_w,
        crop_h: cx.geom.crop_h,
        track,
        faces,
        debug,
        frames,
    })
}

/// Трек, сырые рамки и кадры клипа.
pub fn get_track(dir: &Path, clip_id: &str) -> Result<TrackView, String> {
    view(dir, clip_id, &TrackParams::default(), false)
}

/// Пересчитать трек по `faces.json` с подменой параметров и записать `track/<id>.json`.
pub fn recompute_track(
    dir: &Path,
    clip_id: &str,
    patch: &TrackParamsPatch,
) -> Result<TrackView, String> {
    let mut p = TrackParams::default();
    patch.apply(&mut p);
    view(dir, clip_id, &p, true)
}

/// Граф превью: рамка `w×h` (цветная, внутри прозрачная) поверх полного кадра — `overlay` с
/// `eval=frame` по `x(t)`: у `drawbox` выражения от времени не зависят (`t` там — толщина).
fn preview_graph(square: Option<(u32, u32)>, x: &str, w: u32, h: u32, color: &str) -> String {
    let sq = square
        .map(|(w, h)| format!("scale={w}:{h},setsar=1,"))
        .unwrap_or_default();
    format!(
        "color=c={color}:s={w}x{h}:r=25,format=rgba,\
         drawbox=x=8:y=8:w=iw-16:h=ih-16:color=black@0:t=fill:replace=1[box];\
         [0:v]{sq}null[full];[full][box]overlay=x='{x}':y=0:eval=frame:shortest=1,\
         scale=-2:360,format=yuv420p[v]"
    )
}

/// Превью 360p: полный кадр, жёлтая рамка — кроп по треку (`blur` — рамка по всему кадру,
/// нет трека — по центру); `preview/<clipId>.track.mp4`.
pub async fn export_track_preview(
    sidecars: &Sidecars,
    dir: &Path,
    source_path: &Path,
    clip_id: &str,
) -> Result<PathBuf, String> {
    let cx = clip_ctx(dir, clip_id)?;
    let f = plan_frame(&cx.source);
    let track: Option<TrackFile> =
        read_json(&dir.join(TRACK_DIR).join(format!("{clip_id}.json"))).ok();
    let max_x = f.src_w - f.crop_w;
    let (x, w, color) = match &track {
        Some(t) if t.mode == TrackMode::Track && !t.keyframes.is_empty() => {
            (x_expr(&t.keyframes, max_x), f.crop_w, "yellow")
        }
        Some(t) if t.mode == TrackMode::Blur => ("0".to_owned(), f.src_w, "deepskyblue"),
        _ => (f.crop_x.to_string(), f.crop_w, "white"),
    };
    let vf = preview_graph(f.square, &x, w, f.src_h, color);
    let out_dir = dir.join(PREVIEW_DIR);
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let out = out_dir.join(format!("{clip_id}.track.mp4"));
    let part = out_dir.join(format!("{clip_id}.track.part.mp4"));
    let args: Vec<std::ffi::OsString> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-ss".into(),
        format!("{:.3}", cx.start).into(),
        "-t".into(),
        format!("{:.3}", cx.len).into(),
        "-i".into(),
        crate::sidecar::strip_verbatim(source_path).into_os_string(),
        "-filter_complex".into(),
        vf.into(),
        "-map".into(),
        "[v]".into(),
        "-map".into(),
        "0:a:0?".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "ultrafast".into(),
        "-crf".into(),
        "26".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "96k".into(),
        "-movflags".into(),
        "+faststart".into(),
        crate::sidecar::strip_verbatim(&part).into_os_string(),
    ];
    let res = sidecars
        .run(
            Sidecar::Ffmpeg,
            &args,
            &RunOptions {
                timeout: Duration::from_secs(180),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    if !res.success() {
        let _ = std::fs::remove_file(&part);
        return Err(format!("ffmpeg: {}", res.stderr_text().trim()));
    }
    crate::jobs::fsio::rename_with_retry(&part, &out).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_graph_overlays_frame_by_time() {
        assert_eq!(
            super::preview_graph(
                Some((768, 576)),
                "clip(10+5*clip(t-1,0,2),0,444)",
                324,
                576,
                "yellow"
            ),
            "color=c=yellow:s=324x576:r=25,format=rgba,\
             drawbox=x=8:y=8:w=iw-16:h=ih-16:color=black@0:t=fill:replace=1[box];\
             [0:v]scale=768:576,setsar=1,null[full];\
             [full][box]overlay=x='clip(10+5*clip(t-1,0,2),0,444)':y=0:eval=frame:shortest=1,\
             scale=-2:360,format=yuv420p[v]"
        );
    }
}
