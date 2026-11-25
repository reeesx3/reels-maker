//! `get_clip_editor`: всё для редактора клипа одним вызовом.
//!
//! Шаг 1 этапа 9: клип, геометрия кадра, кадрирование (как его увидит рендер — та же
//! функция `crops_for_render`), раскладка субтитров (та же, что ASS), готовый прокси.
//! Границы и слова для обрезки, другие клипы, ручные сдвиги — следующие шаги.

use std::path::Path;

use serde::Serialize;

use super::layout::{self, SubtitleLayout};
use super::proxy::{self, ProxyInfo, ProxyParams};
use crate::jobs::model::JobState;
use crate::jobs::stages::StageError;
use crate::pipeline::facetrack::crops_for_render;
use crate::pipeline::facetrack::model::Keyframe;
use crate::pipeline::highlights::select::Clip;
use crate::pipeline::render::graph::{CropPlan, plan_frame};
use crate::pipeline::render::params::RenderParams;
use crate::pipeline::subtitles::metrics::FontSet;
use crate::pipeline::subtitles::params::SubtitleParams;
use crate::pipeline::subtitles::styles::{SubtitleStyleId, preset};
use crate::pipeline::subtitles::{clip_words, read_inputs};

/// Геометрия исходника для превью.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceGeom {
    pub duration_sec: f64,
    /// Кадр рендера (после поворота и квадратного пикселя).
    pub src_w: u32,
    pub src_h: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub fps: f64,
}

/// Кадрирование клипа так, как его сделает рендер.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CropView {
    /// `center` | `track` | `blur`.
    pub mode: &'static str,
    /// Левый край кропа по времени клипа (`track`); у `center` — одна точка.
    pub keyframes: Vec<Keyframe>,
    /// Параметры `blur` рендера (холст 1080×1920).
    pub blur: BlurView,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlurView {
    /// Нижний край кадра поверх фона, px холста.
    pub fg_bottom: u32,
    /// Радиус `boxblur` на фоне в четверть размера (два прохода).
    pub radius: u32,
    /// Затемнение фона, 0–1.
    pub dim: f64,
}

/// Ролик клипа.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rendered {
    /// Абсолютный путь `out/<id>.mp4`, если есть.
    pub file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipEditorData {
    pub clip: Clip,
    /// 1, 2, … — позиция в `clips.json`.
    pub index: usize,
    pub source: SourceGeom,
    pub crop: CropView,
    pub subtitles: SubtitleLayout,
    /// `None` — прокси ещё нет (`ensure_proxy`).
    pub proxy: Option<ProxyInfo>,
    pub rendered: Rendered,
}

pub(crate) fn stage_msg(e: StageError) -> String {
    match e {
        StageError::Cancelled => "Отменено".into(),
        StageError::Failed { message, .. } => message,
    }
}

/// Исходные границы клипа — от них считается окно прокси.
pub fn base_bounds(clip: &Clip) -> (f64, f64) {
    (clip.start, clip.end)
}

fn crop_view(plan: CropPlan, center_x: u32, rp: &RenderParams) -> CropView {
    let (mode, keyframes) = match plan {
        CropPlan::Center => (
            "center",
            vec![Keyframe {
                t: 0.0,
                x: f64::from(center_x),
            }],
        ),
        CropPlan::Track(keys) => ("track", keys),
        CropPlan::Blur => ("blur", Vec::new()),
    };
    CropView {
        mode,
        keyframes,
        blur: BlurView {
            fg_bottom: rp.blur_fg_bottom,
            radius: rp.blur_radius,
            dim: rp.blur_dim,
        },
    }
}

/// Собрать данные редактора.
pub fn build(
    dir: &Path,
    job: &JobState,
    clip_id: &str,
    style: Option<&str>,
    fonts: &FontSet,
    fonts_dir: &Path,
) -> Result<ClipEditorData, String> {
    let (clips, transcript) = read_inputs(dir).map_err(stage_msg)?;
    let (i, clip) = clips
        .clips
        .iter()
        .enumerate()
        .find(|(_, c)| c.id == clip_id)
        .ok_or_else(|| format!("Клипа {clip_id} нет в задаче"))?;
    let source = crate::pipeline::render::read_source(dir).map_err(stage_msg)?;
    let frame = plan_frame(&source);
    let geom = crate::pipeline::facetrack::geometry(&source);

    let plan = crops_for_render(dir, std::slice::from_ref(&clip.id), &frame)
        .plans
        .into_iter()
        .next()
        .unwrap_or(CropPlan::Center);

    let params = SubtitleParams::default();
    let len = clip.end - clip.start;
    let (style, _) = SubtitleStyleId::resolve(style.unwrap_or(&job.options.subtitle_style));
    let words = clip_words(&transcript, clip)?;
    let subtitles = layout::build(&words, len, &preset(style), fonts, &params, fonts_dir);

    let pp = ProxyParams::default();
    let (bs, be) = base_bounds(clip);
    let want = proxy::Expected {
        window: proxy::window_for(bs, be, source.duration_sec, pp.margin_sec),
        src_w: frame.src_w,
        src_h: frame.src_h,
        source: job.source,
        params: pp.key(),
    };
    let out = dir.join("out").join(format!("{}.mp4", clip.id));
    Ok(ClipEditorData {
        clip: clip.clone(),
        index: i + 1,
        source: SourceGeom {
            duration_sec: source.duration_sec,
            src_w: frame.src_w,
            src_h: frame.src_h,
            crop_w: frame.crop_w,
            crop_h: frame.crop_h,
            fps: geom.src_fps,
        },
        crop: crop_view(plan, frame.crop_x, &RenderParams::default()),
        subtitles,
        proxy: proxy::ready(dir, &clip.id, &want),
        rendered: Rendered {
            file: out
                .is_file()
                .then(|| crate::sidecar::strip_verbatim(&out).display().to_string()),
        },
    })
}
