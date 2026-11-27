//! Этап `facetrack`: кадры клипов и склейки (ffmpeg) → детекция лиц в WebView (MediaPipe) →
//! трек кропа (Rust, чистые функции) → `track/<clipId>.json` для рендера.

#[cfg(debug_assertions)]
pub mod debug;
pub mod extract;
pub mod model;
pub mod params;
pub mod source;
pub mod stage;
pub mod track;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use extract::{Extracted, extract_args, jpeg_size, list_frames, merge_cuts, parse_cuts};
use params::ExtractParams;

use crate::jobs::ffmpeg_run::{FfmpegError, FfmpegRun};
use crate::jobs::log::JobLog;
use crate::jobs::model::Stage;
use crate::sidecar::{CancellationToken, Sidecars};

/// Кадры для детекции: `frames/<clipId>/00000.jpg, …` (выход этапа).
pub const FRAMES_DIR: &str = "frames";
/// Треки и сырые рамки: `track/<clipId>.json`, `track/<clipId>.faces.json`,
/// `track/index.json` (выход этапа).
pub const TRACK_DIR: &str = "track";

/// Кадрирование клипов для рендера и предупреждения для `render.json`.
pub struct RenderCrops {
    pub plans: Vec<crate::pipeline::render::graph::CropPlan>,
    /// По-русски, для `render.json`.
    pub warnings: Vec<String>,
    /// Для `job.log`.
    pub notes: Vec<String>,
}

/// Прочитать треки клипов. Нет папки `track/` (заглушка, старые задачи) — все по центру
/// без предупреждений. Трек не читается или не совпадает с кадром рендера — центр.
pub fn crops_for_render(
    dir: &Path,
    clip_ids: &[String],
    clip_starts: &[f64],
    frame: &crate::pipeline::render::graph::FramePlan,
    l: crate::i18n::Lang,
) -> RenderCrops {
    use crate::pipeline::render::graph::CropPlan;
    use model::{ClipCrop, INDEX_FILE, IndexFile, TrackFile, TrackMode};

    let track_dir = dir.join(TRACK_DIR);
    let mut out = RenderCrops {
        plans: vec![CropPlan::Center; clip_ids.len()],
        warnings: Vec::new(),
        notes: Vec::new(),
    };
    if !track_dir.is_dir() {
        return out;
    }
    let index: Option<IndexFile> = std::fs::read_to_string(track_dir.join(INDEX_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let mut summary = Vec::new();
    let mut fallback = 0;
    for (i, id) in clip_ids.iter().enumerate() {
        let path = track_dir.join(format!("{id}.json"));
        let track: Option<Result<TrackFile, String>> = std::fs::read_to_string(&path)
            .ok()
            .map(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
        let plan = match track {
            Some(Ok(t))
                if t.src_w == frame.src_w && t.src_h == frame.src_h && t.crop_w == frame.crop_w =>
            {
                // Трек считался от своего начала клипа (`start`); у клипа оно могло сдвинуться.
                let shift = match (t.start, clip_starts.get(i)) {
                    (Some(ts), Some(cs)) => ts - cs,
                    _ => 0.0,
                };
                match t.mode {
                    TrackMode::Blur => CropPlan::Blur,
                    TrackMode::Track if !t.keyframes.is_empty() => CropPlan::Track(
                        t.keyframes
                            .iter()
                            .map(|k| model::Keyframe {
                                t: k.t + shift,
                                x: k.x,
                            })
                            .collect(),
                    ),
                    TrackMode::Track => CropPlan::Center,
                }
            }
            Some(Ok(t)) => {
                out.notes.push(format!(
                    "{id}: track for a {}×{} frame (crop {}), but render is {}×{} (crop {}) — centered",
                    t.src_w, t.src_h, t.crop_w, frame.src_w, frame.src_h, frame.crop_w
                ));
                CropPlan::Center
            }
            Some(Err(e)) => {
                out.notes
                    .push(format!("{id}: track unreadable ({e}) — centered"));
                CropPlan::Center
            }
            None => {
                let entry = index
                    .as_ref()
                    .and_then(|x| x.clips.iter().find(|c| &c.clip_id == id));
                if index.as_ref().is_some_and(|x| x.fallback_reason.is_some())
                    && entry.is_none_or(|c| c.mode == ClipCrop::Center && c.reason.is_none())
                {
                    fallback += 1;
                }
                CropPlan::Center
            }
        };
        summary.push(format!(
            "{id} {}",
            match &plan {
                CropPlan::Center => "center".to_owned(),
                CropPlan::Track(k) => format!("track ({} points)", k.len()),
                CropPlan::Blur => "blurred background".to_owned(),
            }
        ));
        out.plans[i] = plan;
    }
    out.notes
        .insert(0, format!("framing: {}", summary.join(", ")));
    if fallback > 0
        && let Some(reason) = index.and_then(|x| x.fallback_reason)
    {
        out.warnings.push(crate::i18n::facetrack::centered_warning(
            l,
            &reason,
            fallback,
            clip_ids.len(),
        ));
    }
    out
}

/// Геометрия трека: кадр рендера после поворота и квадратного пикселя, кроп 9:16 той же
/// ширины, что у рендера по центру (`plan_frame`).
pub fn geometry(src: &crate::pipeline::probe::SourceInfo) -> track::Geometry {
    let f = crate::pipeline::render::graph::plan_frame(src);
    let fps = src
        .avg_frame_rate
        .as_deref()
        .and_then(crate::pipeline::probe::parse_rate)
        .filter(|f| *f > 0.0)
        .unwrap_or(if src.fps > 0.0 { src.fps } else { 25.0 });
    track::Geometry {
        src_w: f.src_w,
        src_h: f.src_h,
        crop_w: f.crop_w,
        crop_h: f.crop_h,
        src_fps: fps,
    }
}

/// Что извлечь для одного клипа.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSource {
    pub id: String,
    /// Начало на шкале видео, с.
    pub start: f64,
    pub len: f64,
}

/// Общее для всех клипов задачи.
pub struct ExtractEnv {
    pub sidecars: Sidecars,
    pub log: Arc<JobLog>,
    pub source_path: PathBuf,
    /// Квадратный пиксель: как у рендера (`FramePlan::square`).
    pub square: Option<(u32, u32)>,
    pub params: ExtractParams,
}

/// Извлечь кадры и склейки клипа в `frames_dir` (папка создаётся, старое содержимое
/// удаляется).
pub async fn extract_clip(
    env: &ExtractEnv,
    clip: &ClipSource,
    frames_dir: &Path,
    cancel: &CancellationToken,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<Extracted, FfmpegError> {
    let _ = std::fs::remove_dir_all(frames_dir);
    std::fs::create_dir_all(frames_dir).map_err(|e| {
        FfmpegError::Sidecar(crate::sidecar::SidecarError::Io {
            program: format!("creating {}", frames_dir.display()),
            source: e,
        })
    })?;
    let started = Instant::now();
    let args = extract_args(
        &env.source_path,
        clip.start,
        clip.len,
        env.square,
        &env.params,
        frames_dir,
    );
    let run = FfmpegRun {
        sidecars: &env.sidecars,
        log: &env.log,
        stage: Stage::Facetrack.into(),
        tag: Some(&clip.id),
        cancel: cancel.clone(),
        stall: Some(std::time::Duration::from_secs(60)),
        low_priority: false,
    };
    run.run(&args, clip.len, |pct| {
        progress(pct / 100.0);
        Ok(())
    })
    .await?;
    let cuts_text =
        std::fs::read_to_string(frames_dir.join(extract::CUTS_FILE)).unwrap_or_default();
    let cuts = merge_cuts(&parse_cuts(&cuts_text), env.params.min_scene_sec);
    let frames = list_frames(frames_dir, env.params.fps).unwrap_or_default();
    let (frame_w, frame_h) = frames
        .first()
        .and_then(|f| std::fs::read(&f.file).ok())
        .and_then(|b| jpeg_size(&b))
        .unwrap_or((0, 0));
    Ok(Extracted {
        clip_id: clip.id.clone(),
        frame_w,
        frame_h,
        frames,
        cuts,
        ms: started.elapsed().as_millis() as u64,
    })
}

/// Только debug: извлечь кадры всех клипов задачи шириной `width` в
/// `frames/<clipId><suffix>/` (замеры моделей и размеров кадра, `FacetrackDev`).
#[cfg(debug_assertions)]
pub async fn debug_extract(
    sidecars: &Sidecars,
    dir: &Path,
    source_path: &Path,
    width: u32,
    suffix: &str,
) -> Result<Vec<Extracted>, String> {
    use crate::pipeline::highlights::select::{CLIPS_FILE, ClipsFile};
    use crate::pipeline::probe::{SOURCE_FILE, SourceInfo};
    use crate::pipeline::render::graph::plan_frame;

    let read =
        |name: &str| std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"));
    let clips: ClipsFile =
        serde_json::from_str(&read(CLIPS_FILE)?).map_err(|e| format!("{CLIPS_FILE}: {e}"))?;
    let source: SourceInfo =
        serde_json::from_str(&read(SOURCE_FILE)?).map_err(|e| format!("{SOURCE_FILE}: {e}"))?;
    let env = Arc::new(ExtractEnv {
        sidecars: sidecars.clone(),
        log: Arc::new(JobLog::open(dir)),
        source_path: source_path.to_path_buf(),
        square: plan_frame(&source).square,
        params: ExtractParams {
            width,
            ..ExtractParams::default()
        },
    });
    let sem = Arc::new(tokio::sync::Semaphore::new(env.params.parallel));
    let mut set = tokio::task::JoinSet::new();
    for (i, c) in clips.clips.iter().enumerate() {
        let clip = ClipSource {
            id: c.id.clone(),
            start: c.start,
            len: c.end - c.start,
        };
        let frames_dir = dir.join(FRAMES_DIR).join(format!("{}{suffix}", c.id));
        let (env, sem) = (env.clone(), sem.clone());
        set.spawn(async move {
            let _permit = sem.acquire_owned().await;
            let r =
                extract_clip(&env, &clip, &frames_dir, &CancellationToken::new(), &|_| {}).await;
            (i, r)
        });
    }
    let mut out: Vec<Option<Extracted>> = vec![None; clips.clips.len()];
    while let Some(res) = set.join_next().await {
        let (i, r) = res.map_err(|e| e.to_string())?;
        out[i] = Some(r.map_err(|e| format!("{}: {}", clips.clips[i].id, e.stderr()))?);
    }
    Ok(out.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod geometry_tests {
    use super::*;
    use crate::pipeline::render::graph::tests::src;

    #[test]
    fn geometry_follows_render_frame() {
        let g = geometry(&src(1920, 1080));
        assert_eq!(
            (g.src_w, g.src_h, g.crop_w, g.crop_h),
            (1920, 1080, 606, 1080)
        );
        assert_eq!(g.src_fps, 25.0);
        assert!(g.can_move());

        // Поворот 90°: показывается 1080×1920 — уже 9:16, двигать нечего.
        let mut s = src(1920, 1080);
        s.rotation = 90;
        s.display_width = 1080;
        s.display_height = 1920;
        assert!(!geometry(&s).can_move());
        s.rotation = 270;
        assert!(!geometry(&s).can_move());

        // Неквадратный пиксель: 720×576 SAR 16:15 → 768×576.
        let mut s = src(720, 576);
        s.sar = Some("16:15".into());
        let g = geometry(&s);
        assert_eq!((g.src_w, g.src_h, g.crop_w), (768, 576, 324));
        assert!(g.can_move());

        // Квадрат: есть запас по ширине; почти 9:16 — нет.
        assert!(geometry(&src(1080, 1080)).can_move());
        assert!(!geometry(&src(1080, 1900)).can_move());
    }
}
