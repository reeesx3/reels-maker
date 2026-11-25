//! Раскладка субтитров для превью в редакторе: та же разбивка, позиции и время, что в ASS
//! ([`ass::generate`]), плюс параметры стиля для HTML/CSS. Пиксельного совпадения с libass
//! не требуется: слова, строки, время, цвет акцента и положение.

use std::path::Path;

use serde::Serialize;

use crate::pipeline::highlights::select::EditedWord;
use crate::pipeline::subtitles::ass::generate;
use crate::pipeline::subtitles::metrics::FontSet;
use crate::pipeline::subtitles::params::SubtitleParams;
use crate::pipeline::subtitles::styles::{Rgb, SubtitleStyle, SubtitleStyleId, preset};
use crate::pipeline::subtitles::text::InputWord;

/// Слово строки на холсте 1080×1920.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutWord {
    pub text: String,
    /// Центр слова по горизонтали.
    pub x: f64,
    pub width: f64,
    pub scale_x: f64,
    /// Подсветка: [on; off), с от начала клипа.
    pub on: f64,
    pub off: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PlateBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutLine {
    /// [start; end), с от начала клипа (те же сотые, что в ASS).
    pub start: f64,
    pub end: f64,
    pub words: Vec<LayoutWord>,
    pub plate: Option<PlateBox>,
    /// Слова черновика в строке: `words[from..=to]` (со знаками, которые не показываются).
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bounce {
    pub peak: f64,
    pub up_ms: u32,
    pub end_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlateStyle {
    /// `rgba(…)`.
    pub color: String,
    pub radius: f64,
}

/// Стиль для CSS (размеры — на холсте).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewStyle {
    pub id: SubtitleStyleId,
    /// Файл шрифта (`Montserrat-ExtraBold.ttf`) — он же имя семейства `FontFace` в превью.
    pub font_file: String,
    /// Абсолютный путь к TTF (asset protocol).
    pub font_path: String,
    /// em в px холста (кегль ASS — высота ячейки, см. `metrics`).
    pub font_size: f64,
    /// Высота ячейки (кегль ASS) — высота строки.
    pub cell: f64,
    pub text: String,
    pub accent: String,
    pub outline: f64,
    pub outline_color: String,
    pub shadow: f64,
    pub shadow_color: String,
    pub blur: f64,
    pub bounce: Option<Bounce>,
    pub plate: Option<PlateStyle>,
    pub uppercase: bool,
    /// Центр строки по вертикали.
    pub center_y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleLayout {
    /// `None` — без субтитров (строки всё равно есть — для правки текста; разбивка —
    /// стилем по умолчанию).
    pub style: Option<PreviewStyle>,
    pub lines: Vec<LayoutLine>,
    /// Слова черновика (шкала видео) — на них ссылаются `from`/`to` строк.
    pub words: Vec<EditedWord>,
    /// Текст отличается от транскрипта.
    pub edited: bool,
    /// Границы клипа черновика, шкала видео.
    pub start: f64,
    pub end: f64,
    pub canvas_w: u32,
    pub canvas_h: u32,
}

/// `rgba()` из цвета и прозрачности ASS (0 — непрозрачный).
pub fn css_rgba(c: Rgb, ass_alpha: u8) -> String {
    let a = f64::from(255 - ass_alpha) / 255.0;
    format!("rgba({},{},{},{:.3})", c.0, c.1, c.2, a)
}

fn sec(cs: u32) -> f64 {
    f64::from(cs) / 100.0
}

/// Стиль для CSS превью и образцов на экране Import.
pub fn preview_style(
    style: &SubtitleStyle,
    fonts: &FontSet,
    p: &SubtitleParams,
    fonts_dir: &Path,
) -> PreviewStyle {
    let metrics = fonts.get(style.font_file);
    PreviewStyle {
        id: style.id,
        font_file: style.font_file.to_owned(),
        font_path: crate::sidecar::strip_verbatim(&fonts_dir.join(style.font_file))
            .display()
            .to_string(),
        font_size: style.size * metrics.em_per_size(),
        cell: style.size,
        text: style.text.hex(),
        accent: style.accent.hex(),
        outline: style.outline,
        outline_color: css_rgba(style.outline_color, style.outline_alpha),
        shadow: style.shadow,
        shadow_color: css_rgba(style.shadow_color, style.shadow_alpha),
        blur: style.blur,
        bounce: style.bounce.then_some(Bounce {
            peak: p.bounce_peak,
            up_ms: p.bounce_up_ms,
            end_ms: p.bounce_end_ms,
        }),
        plate: style.plate.map(|pl| PlateStyle {
            color: css_rgba(pl.color, pl.alpha),
            radius: pl.radius,
        }),
        uppercase: style.uppercase,
        center_y: p.center_y,
    }
}

/// Слова клипа (шкала видео) → вход генератора (отсчёт клипа).
pub fn input_words(words: &[EditedWord], clip_start: f64) -> Vec<InputWord> {
    words
        .iter()
        .map(|w| InputWord {
            text: w.w.clone(),
            start: w.start - clip_start,
            end: w.end - clip_start,
        })
        .collect()
}

/// Раскладка слов клипа `[start; end]` (`words` — шкала видео). `style: None` — без
/// субтитров: строки для правки текста считаются стилем по умолчанию.
pub fn build(
    words: &[EditedWord],
    (start, end): (f64, f64),
    style: Option<SubtitleStyleId>,
    fonts: &FontSet,
    p: &SubtitleParams,
    fonts_dir: &Path,
) -> SubtitleLayout {
    let visible = style.is_some();
    let style = preset(style.unwrap_or(SubtitleStyleId::DEFAULT));
    let style = &style;
    let len = end - start;
    let doc = generate(&input_words(words, start), len, style, fonts, p);
    let firsts: Vec<usize> = doc
        .lines
        .iter()
        .map(|l| l.words.first().map_or(0, |w| w.src))
        .collect();
    let lines = doc
        .lines
        .iter()
        .enumerate()
        .map(|(li, l)| LayoutLine {
            from: firsts[li],
            to: firsts
                .get(li + 1)
                .map_or(words.len().saturating_sub(1), |n| n.saturating_sub(1)),
            start: sec(l.start),
            end: sec(l.end),
            words: l
                .words
                .iter()
                .map(|w| LayoutWord {
                    text: w.text.clone(),
                    x: w.x,
                    width: w.width,
                    scale_x: w.scale_x,
                    on: sec(w.active.0),
                    off: sec(w.active.1),
                })
                .collect(),
            plate: l.plate.map(|r| PlateBox {
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
            }),
        })
        .collect();
    SubtitleLayout {
        words: words.to_vec(),
        edited: false,
        start,
        end,
        style: visible.then(|| preview_style(style, fonts, p, fonts_dir)),
        lines,
        canvas_w: p.play_res.0,
        canvas_h: p.play_res.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(spec: &[(&str, f64, f64)]) -> Vec<EditedWord> {
        spec.iter()
            .map(|&(t, s, e)| EditedWord {
                w: t.into(),
                start: s + 100.0,
                end: e + 100.0,
            })
            .collect()
    }

    /// Превью показывает те же строки, слова и время, что ASS, для всех пресетов; строки
    /// знают свои слова черновика (вместе со знаками, которые не показываются).
    #[test]
    fn layout_matches_ass_lines_and_times() {
        let w = words(&[
            ("Есть", 0.20, 0.45),
            ("семь", 0.50, 0.80),
            ("смертных", 0.85, 1.30),
            ("грехов", 1.35, 1.80),
            ("речи.", 1.85, 2.30),
            ("—", 2.31, 2.35),
            ("И", 3.00, 3.10),
            ("я", 3.15, 3.25),
            ("хочу", 3.30, 3.60),
        ]);
        let p = SubtitleParams::default();
        for id in SubtitleStyleId::ALL {
            let style = preset(id);
            let doc = generate(&input_words(&w, 100.0), 5.0, &style, FontSet::repo(), &p);
            let lay = build(
                &w,
                (100.0, 105.0),
                Some(id),
                FontSet::repo(),
                &p,
                Path::new("fonts"),
            );
            assert_eq!(lay.lines.len(), doc.lines.len());
            assert!(lay.lines.len() >= 2);
            for (a, b) in lay.lines.iter().zip(&doc.lines) {
                assert_eq!(a.start, f64::from(b.start) / 100.0);
                assert_eq!(a.end, f64::from(b.end) / 100.0);
                let ta: Vec<&str> = a.words.iter().map(|w| w.text.as_str()).collect();
                let tb: Vec<&str> = b.words.iter().map(|w| w.text.as_str()).collect();
                assert_eq!(ta, tb);
                for (x, y) in a.words.iter().zip(&b.words) {
                    assert_eq!(x.x, y.x);
                    assert_eq!(x.on, f64::from(y.active.0) / 100.0);
                    assert_eq!(x.off, f64::from(y.active.1) / 100.0);
                }
                assert_eq!(a.plate.is_some(), style.plate.is_some());
            }
            // Строки покрывают все слова подряд; «—» — в строке со «речи.».
            assert_eq!(lay.lines[0].from, 0);
            assert_eq!(lay.lines.last().unwrap().to, w.len() - 1);
            for l in lay.lines.windows(2) {
                assert_eq!(l[0].to + 1, l[1].from);
            }
            let dash = lay.lines.iter().find(|l| l.from <= 5 && 5 <= l.to).unwrap();
            assert!(dash.from <= 4 && 4 <= dash.to);
            let s = lay.style.unwrap();
            assert_eq!(s.accent, style.accent.hex());
            assert_eq!(s.center_y, p.center_y);
            assert!(
                s.font_size > s.cell * 0.5 && s.font_size < s.cell,
                "{} {}",
                s.font_size,
                s.cell
            );
            assert!(s.font_path.ends_with(style.font_file));
        }
        // Без субтитров: строк столько же, стиля нет.
        let none = build(
            &w,
            (100.0, 105.0),
            None,
            FontSet::repo(),
            &p,
            Path::new("fonts"),
        );
        assert!(none.style.is_none());
        assert!(!none.lines.is_empty());
    }

    #[test]
    fn rgba_from_ass_alpha() {
        assert_eq!(css_rgba(Rgb(0, 0, 0), 0), "rgba(0,0,0,1.000)");
        assert_eq!(css_rgba(Rgb(16, 16, 16), 0x50), "rgba(16,16,16,0.686)");
    }
}
