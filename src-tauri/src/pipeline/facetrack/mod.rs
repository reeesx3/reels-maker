//! Этап `facetrack`: кадры клипов и склейки (ffmpeg) → детекция лиц в WebView (MediaPipe) →
//! трек кропа (Rust, чистые функции) → `track/<clipId>.json` для рендера.

pub mod extract;
pub mod params;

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
            program: format!("создание {}", frames_dir.display()),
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
        stage: Stage::Facetrack,
        tag: Some(&clip.id),
        cancel: cancel.clone(),
        stall: Some(std::time::Duration::from_secs(60)),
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
    use crate::pipeline::render::graph::{CropPlan, plan_frame};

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
        square: plan_frame(&source, &CropPlan::Center).square,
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
