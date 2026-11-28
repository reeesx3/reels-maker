//! `get_clip_editor` и черновик правки: всё для редактора клипа одним вызовом.
//!
//! Время в данных редактора — **шкала видео** (ключевые кадры трека, склейки, слова,
//! ручные сдвиги): так превью при сдвиге ручек обрезки не пересчитывает трек — только
//! смещает начало клипа. Строки субтитров — от начала клипа черновика.

use crate::i18n::{edit as m, ui_lang};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::bounds::{Limits, limits};
use super::layout::{self, SubtitleLayout};
use super::normalize::{EditCtx, effective_crop, effective_style, parse_style};
use super::proxy::{self, ProxyInfo, ProxyParams};
use super::text;
use crate::jobs::model::{CropMode, JobState};
use crate::jobs::stages::StageError;
use crate::pipeline::facetrack::TRACK_DIR;
use crate::pipeline::facetrack::model::{Keyframe, TrackFile, TrackMode};
use crate::pipeline::highlights::boundaries::{pad, pause_after, sentence_end_at};
use crate::pipeline::highlights::params::HighlightParams;
use crate::pipeline::highlights::select::{Clip, ClipsFile, CropOverride, EditedWord};
use crate::pipeline::probe::SourceInfo;
use crate::pipeline::render::graph::{FramePlan, plan_frame};
use crate::pipeline::render::params::RenderParams;
use crate::pipeline::subtitles::metrics::FontSet;
use crate::pipeline::subtitles::params::SubtitleParams;
use crate::pipeline::transcribe::{TRANSCRIPT_FILE, Transcript};

pub(crate) fn stage_msg(e: StageError) -> String {
    match e {
        StageError::Cancelled => m::cancelled(ui_lang()),
        StageError::Failed { message, .. } => message,
    }
}

/// Исходные границы клипа — от них считается окно прокси.
pub fn base_bounds(clip: &Clip) -> (f64, f64) {
    let b = clip.base();
    (b.start, b.end)
}

/// Что из задачи нужно правке: транскрипт, сведения об исходнике, кадр рендера.
pub struct JobData {
    pub transcript: Transcript,
    pub source: SourceInfo,
    pub frame: FramePlan,
    pub params: HighlightParams,
}

impl JobData {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(dir.join(TRANSCRIPT_FILE))
            .map_err(|_| m::no_transcript(ui_lang()))?;
        let transcript: Transcript =
            serde_json::from_str(&text).map_err(|_| m::transcript_corrupt(ui_lang()))?;
        let source =
            crate::pipeline::render::read_source(dir, crate::i18n::ui_lang()).map_err(stage_msg)?;
        let frame = plan_frame(&source);
        Ok(Self {
            transcript,
            source,
            frame,
            params: HighlightParams::default(),
        })
    }

    pub fn max_x(&self) -> f64 {
        f64::from(self.frame.src_w.saturating_sub(self.frame.crop_w))
    }

    pub fn duration(&self) -> f64 {
        if self.source.duration_sec > 0.0 {
            self.source.duration_sec
        } else {
            self.transcript.duration
        }
    }

    pub fn ctx<'a>(&'a self, job: &'a JobState) -> EditCtx<'a> {
        EditCtx {
            words: &self.transcript.words,
            duration: self.duration(),
            job_style: &job.options.subtitle_style,
            job_crop: job.options.crop,
            max_x: self.max_x(),
            params: &self.params,
        }
    }

    /// Слова клипа для субтитров: правленые или транскрипта (шкала видео).
    pub fn clip_words(&self, clip: &Clip) -> Vec<EditedWord> {
        clip.words.clone().unwrap_or_else(|| {
            text::from_transcript(&self.transcript.words, clip.start_word, clip.end_word)
        })
    }
}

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
    /// x кропа по центру и наибольший x, px кадра рендера.
    pub center_x: f64,
    pub max_x: f64,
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

/// Кадрирование клипа для превью.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CropView {
    /// Выбор у клипа (или у задачи) и опция задачи.
    pub mode: CropMode,
    pub job_mode: CropMode,
    /// Что даёт «Авто»: трек лица, центр (трека нет) или размытый фон (лица мало).
    pub auto: &'static str,
    /// Ключевые кадры трека, **шкала видео** (у `center` — одна точка центра).
    pub keyframes: Vec<Keyframe>,
    pub face_share: Option<f64>,
    /// Ручные сдвиги (шкала видео) и «для всего клипа».
    pub overrides: Vec<CropOverride>,
    pub crop_x: Option<f64>,
    pub blur: BlurView,
}

/// Слово транскрипта для обрезки.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorWord {
    pub i: usize,
    pub w: String,
    pub start: f64,
    pub end: f64,
    /// После слова кончается предложение.
    pub sentence_end: bool,
    /// Пауза до следующего слова, с.
    pub pause_after: f64,
}

/// Другой клип задачи (пометка пересечений).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OtherClip {
    pub id: String,
    pub index: usize,
    pub title: String,
    pub start: f64,
    pub end: f64,
    pub hidden: bool,
}

/// Ролик клипа.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rendered {
    /// Абсолютный путь `out/<id>.mp4`, если есть.
    pub file: Option<String>,
    /// `rev` клипа, из которой сделан ролик.
    pub rev: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipEditorData {
    pub clip: Clip,
    /// 1, 2, … — позиция в `clips.json`.
    pub index: usize,
    pub edited: bool,
    pub source: SourceGeom,
    pub limits: Limits,
    /// Слова транскрипта вокруг клипа (ход ручек ± 1 с).
    pub words: Vec<EditorWord>,
    pub others: Vec<OtherClip>,
    /// Склейки на шкале видео (где искали лица).
    pub cuts: Vec<f64>,
    pub crop: CropView,
    /// Стиль клипа (`"none"` — без субтитров) и стиль задачи.
    pub style: String,
    pub job_style: String,
    pub subtitles: SubtitleLayout,
    /// `None` — прокси ещё нет (`ensure_proxy`).
    pub proxy: Option<ProxyInfo>,
    pub rendered: Rendered,
}

/// Трек клипа на шкале видео: что даёт «Авто», ключевые кадры, склейки, доля лица.
fn track_view(
    dir: &Path,
    clip: &Clip,
    frame: &FramePlan,
) -> (&'static str, Vec<Keyframe>, Vec<f64>, Option<f64>) {
    let center = vec![Keyframe {
        t: 0.0,
        x: f64::from(frame.crop_x),
    }];
    let path = dir.join(TRACK_DIR).join(format!("{}.json", clip.id));
    let track: Option<TrackFile> = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let Some(t) = track
        .filter(|t| t.src_w == frame.src_w && t.src_h == frame.src_h && t.crop_w == frame.crop_w)
    else {
        return ("center", center, Vec::new(), None);
    };
    let start = t.start.unwrap_or_else(|| clip.base().start);
    let cuts = t.cuts.iter().map(|c| c + start).collect();
    match t.mode {
        TrackMode::Blur => ("blur", center, cuts, Some(t.face_share)),
        TrackMode::Track if t.keyframes.is_empty() => ("center", center, cuts, Some(t.face_share)),
        TrackMode::Track => (
            "track",
            t.keyframes
                .iter()
                .map(|k| Keyframe {
                    t: k.t + start,
                    x: k.x,
                })
                .collect(),
            cuts,
            Some(t.face_share),
        ),
    }
}

/// `rev` ролика клипа по `out/render.json`.
pub fn rendered_rev(dir: &Path, clip_id: &str) -> u32 {
    crate::pipeline::render::read_report(dir)
        .ok()
        .and_then(|r| r.clips.into_iter().find(|c| c.id == clip_id))
        .map_or(0, |c| c.rev)
}

/// Собрать данные редактора.
pub fn build(
    dir: &Path,
    job: &JobState,
    clips: &ClipsFile,
    clip_id: &str,
    data: &JobData,
    fonts: &FontSet,
    fonts_dir: &Path,
) -> Result<ClipEditorData, String> {
    let (i, clip) = clips
        .clips
        .iter()
        .enumerate()
        .find(|(_, c)| c.id == clip_id)
        .ok_or_else(|| crate::i18n::common::clip_not_in_job(ui_lang(), clip_id))?;
    let frame = &data.frame;
    let duration = data.duration();
    let lim = limits(&clip.base(), duration);

    let ws = &data.transcript.words;
    let (lo, hi) = (lim.start_min - 1.0, lim.end_max + 1.0);
    let words = ws
        .iter()
        .enumerate()
        .filter(|(_, w)| w.end > lo && w.start < hi)
        .map(|(k, w)| EditorWord {
            i: k,
            w: w.w.clone(),
            start: w.start,
            end: w.end,
            sentence_end: sentence_end_at(ws, k),
            pause_after: (pause_after(ws, k) * 1000.0).round() / 1000.0,
        })
        .collect();

    let others = clips
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.id != clip.id)
        .map(|(k, c)| OtherClip {
            id: c.id.clone(),
            index: k + 1,
            title: c.title.clone(),
            start: c.start,
            end: c.end,
            hidden: c.hidden,
        })
        .collect();

    let (auto, keyframes, cuts, face_share) = track_view(dir, clip, frame);
    let rp = RenderParams::default();
    let crop = CropView {
        mode: effective_crop(clip, job.options.crop),
        job_mode: job.options.crop,
        auto,
        keyframes,
        face_share,
        overrides: clip.crop_overrides.clone(),
        crop_x: clip.crop_x,
        blur: BlurView {
            fg_bottom: rp.blur_fg_bottom,
            radius: rp.blur_radius,
            dim: rp.blur_dim,
        },
    };

    let style = effective_style(clip, &job.options.subtitle_style);
    let mut subtitles = layout::build(
        &data.clip_words(clip),
        (clip.start, clip.end),
        style,
        fonts,
        &SubtitleParams::default(),
        fonts_dir,
    );
    subtitles.edited = clip.words.is_some();

    let pp = ProxyParams::default();
    let (bs, be) = base_bounds(clip);
    let want = proxy::Expected {
        window: proxy::window_for(bs, be, duration, pp.margin_sec),
        src_w: frame.src_w,
        src_h: frame.src_h,
        source: job.source,
        params: pp.key(),
    };
    let out = dir.join("out").join(format!("{}.mp4", clip.id));
    Ok(ClipEditorData {
        clip: clip.clone(),
        index: i + 1,
        edited: clip.edited(),
        source: SourceGeom {
            duration_sec: duration,
            src_w: frame.src_w,
            src_h: frame.src_h,
            crop_w: frame.crop_w,
            crop_h: frame.crop_h,
            center_x: f64::from(frame.crop_x),
            max_x: data.max_x(),
        },
        limits: lim,
        words,
        others,
        cuts,
        crop,
        style: clip
            .subtitle_style
            .clone()
            .unwrap_or_else(|| job.options.subtitle_style.clone()),
        job_style: job.options.subtitle_style.clone(),
        subtitles,
        proxy: proxy::ready(dir, &clip.id, &want),
        rendered: Rendered {
            file: out
                .is_file()
                .then(|| crate::sidecar::strip_verbatim(&out).display().to_string()),
            rev: rendered_rev(dir, &clip.id),
        },
    })
}

/// Правка одной строки субтитров: слова черновика `from..=to` → `text`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineEdit {
    pub from: usize,
    pub to: usize,
    pub text: String,
}

/// Черновик правки для превью субтитров.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LayoutDraft {
    pub start_word: usize,
    pub end_word: usize,
    /// Слова черновика (шкала видео); нет — слова транскрипта.
    #[serde(default)]
    pub words: Option<Vec<EditedWord>>,
    /// Для каких слов транскрипта `words` (границы сменились — слова сливаются заново).
    #[serde(default)]
    pub words_for: Option<[usize; 2]>,
    /// `"classic" | "box" | "minimal" | "none"`.
    pub style: String,
    #[serde(default)]
    pub edit: Option<LineEdit>,
}

/// Раскладка черновика: границы по словам, слияние слов при новых границах, правка строки
/// (перераспределение времени — [`text::redistribute`]).
pub fn draft_layout(
    draft: &LayoutDraft,
    ctx: &EditCtx<'_>,
    fonts: &FontSet,
    fonts_dir: &Path,
) -> Result<SubtitleLayout, String> {
    let (s, e) = (draft.start_word, draft.end_word);
    if s > e || e >= ctx.words.len() {
        return Err(m::bad_bounds(ui_lang()));
    }
    let (start, end) = pad(ctx.words, s, e, ctx.duration, ctx.params);
    let mut words = match &draft.words {
        None => text::from_transcript(ctx.words, s, e),
        Some(w) => match draft.words_for {
            Some([os, oe]) if (os, oe) != (s, e) => {
                text::merge_words(w, ctx.words, (os, oe), (s, e), (start, end))
            }
            _ => w.clone(),
        },
    };
    if let Some(ed) = &draft.edit {
        if ed.from > ed.to || ed.to >= words.len() {
            return Err(m::line_outside(ui_lang()));
        }
        let new = text::redistribute(&words[ed.from..=ed.to], &ed.text);
        words.splice(ed.from..=ed.to, new);
    }
    let style = parse_style(&draft.style)?;
    let mut lay = layout::build(
        &words,
        (start, end),
        style,
        fonts,
        &SubtitleParams::default(),
        fonts_dir,
    );
    lay.edited = !text::same_as_transcript(&words, ctx.words, s, e);
    Ok(lay)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::subtitles::styles::{SubtitleStyleId, preset};
    use crate::pipeline::transcribe::words::Word;

    fn words(n: usize) -> Vec<Word> {
        let mut t = 1.0;
        (0..n)
            .map(|i| {
                let w = Word {
                    i,
                    w: if i % 6 == 5 {
                        format!("слово{i}.")
                    } else {
                        format!("слово{i}")
                    },
                    start: t,
                    end: t + 0.4,
                    p: 0.9,
                };
                t += if i % 6 == 5 { 0.9 } else { 0.5 };
                w
            })
            .collect()
    }

    fn ctx(ws: &[Word]) -> EditCtx<'_> {
        static P: std::sync::OnceLock<HighlightParams> = std::sync::OnceLock::new();
        EditCtx {
            words: ws,
            duration: 1000.0,
            job_style: "classic",
            job_crop: CropMode::Auto,
            max_x: 876.0,
            params: P.get_or_init(HighlightParams::default),
        }
    }

    fn draft(s: usize, e: usize) -> LayoutDraft {
        LayoutDraft {
            start_word: s,
            end_word: e,
            words: None,
            words_for: None,
            style: "classic".into(),
            edit: None,
        }
    }

    #[test]
    fn line_edit_redistributes_and_layout_matches_ass() {
        let ws = words(200);
        let cx = ctx(&ws);
        let fonts = FontSet::repo();
        let lay = draft_layout(&draft(10, 50), &cx, fonts, Path::new("f")).unwrap();
        assert!(!lay.edited);
        let line = lay.lines[1].clone();
        assert!(line.to > line.from);
        // Строка из нескольких слов → одно слово на весь промежуток строки.
        let mut d = draft(10, 50);
        d.words = Some(lay.words.clone());
        d.words_for = Some([10, 50]);
        d.edit = Some(LineEdit {
            from: line.from,
            to: line.to,
            text: "ПРАВКА".into(),
        });
        let lay2 = draft_layout(&d, &cx, fonts, Path::new("f")).unwrap();
        assert!(lay2.edited);
        assert_eq!(lay2.words.len(), lay.words.len() - (line.to - line.from));
        let w = &lay2.words[line.from];
        assert_eq!(w.w, "ПРАВКА");
        assert!((w.start - lay.words[line.from].start).abs() < 1e-3);
        assert!((w.end - lay.words[line.to].end).abs() < 1e-3);
        assert!(
            lay2.lines
                .iter()
                .any(|l| l.words.iter().any(|x| x.text == "ПРАВКА"))
        );
        // Та же раскладка, что даст ASS ролика для этих слов.
        let doc = crate::pipeline::subtitles::ass::generate(
            &layout::input_words(&lay2.words, lay2.start),
            lay2.end - lay2.start,
            &preset(SubtitleStyleId::Classic),
            fonts,
            &SubtitleParams::default(),
        );
        assert_eq!(doc.lines.len(), lay2.lines.len());
        for (a, b) in lay2.lines.iter().zip(&doc.lines) {
            assert_eq!(a.start, f64::from(b.start) / 100.0);
            assert_eq!(a.words.len(), b.words.len());
        }
    }

    #[test]
    fn new_bounds_merge_edited_words() {
        let ws = words(200);
        let cx = ctx(&ws);
        let mut w = text::from_transcript(&ws, 10, 50);
        w[0].w = "НАЧАЛО".into();
        let mut d = draft(5, 50);
        d.words = Some(w);
        d.words_for = Some([10, 50]);
        let lay = draft_layout(&d, &cx, FontSet::repo(), Path::new("f")).unwrap();
        assert_eq!(lay.words[0].w, "слово5.");
        assert_eq!(lay.words[5].w, "НАЧАЛО");
        assert!(lay.edited);
        // Без субтитров: стиля нет, строки есть.
        d.style = "none".into();
        let lay = draft_layout(&d, &cx, FontSet::repo(), Path::new("f")).unwrap();
        assert!(lay.style.is_none() && !lay.lines.is_empty());
        d.style = "neon".into();
        assert!(draft_layout(&d, &cx, FontSet::repo(), Path::new("f")).is_err());
    }
}
