//! Разбивка на строки и расстановка слов.
//!
//! **Разбивка.** Обязательные разрывы — после конца предложения и перед словом после паузы
//! ≥ `pause_break`. Внутри получившихся отрезков строки выбирает динамическое
//! программирование: строка — 1…`max_words` слов, шире безопасной зоны и длиннее
//! `max_line_sec` нельзя (кроме одиночного слова). Стоимость строки: база, надбавка за число
//! слов, штраф за «сироту» в конце отрезка, бонус за разрыв после запятой, штраф за запятую
//! внутри строки. Одно слово, которое не влезает и одно, ужимается по ширине (`\fscx`).
//!
//! **Расстановка.** Каждое слово ставится своим событием в `\an5\pos(cx, center_y)` по
//! измеренной ширине, поэтому подсветка и «прыжок» не сдвигают соседей. Промежуток между
//! словами одинаковый в строке: пробел + запас на пик «прыжка» самого широкого слова
//! строки, чтобы растущее слово не касалось соседей. Ширина строки с этим запасом (и с
//! обводкой, тенью, плашкой) не выходит за безопасную зону.

use super::metrics::FontMetrics;
use super::params::SubtitleParams;
use super::styles::SubtitleStyle;
use super::text::SubWord;

/// Слово на своём месте.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedWord {
    /// Индекс в списке слов раскладки.
    pub index: usize,
    /// Центр слова по горизонтали.
    pub x: f64,
    /// Ширина с учётом запаса и ужатия.
    pub width: f64,
    /// `\fscx` / 100: 1 — как есть, меньше — слово ужато до безопасной зоны.
    pub scale_x: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub words: Vec<PlacedWord>,
    /// Ширина текста строки (от левого края первого до правого края последнего слова).
    pub width: f64,
    /// Ширина с пиком «прыжка» (то, что проверяется против безопасной зоны).
    pub peak_width: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub lines: Vec<Line>,
    /// Символы, которых нет в шрифте.
    pub missing: Vec<char>,
}

/// Доступная ширина текста строки: безопасная зона минус чернила вокруг (обводка, тень,
/// размытие) или поля плашки.
pub fn available_width(style: &SubtitleStyle, p: &SubtitleParams) -> f64 {
    let extra = match style.plate {
        Some(plate) => plate.pad_x,
        None => style.ink_extra(),
    };
    p.safe.width() - 2.0 * extra
}

struct Ctx<'a> {
    words: &'a [SubWord],
    widths: Vec<f64>,
    space: f64,
    peak: f64,
    avail: f64,
    p: &'a SubtitleParams,
}

impl Ctx<'_> {
    fn gap(&self, max_w: f64) -> f64 {
        self.space + (self.peak - 1.0) * max_w / 2.0
    }

    /// (ширина текста, ширина с пиком) строки a..=b без ужатия.
    fn span_width(&self, a: usize, b: usize) -> (f64, f64) {
        let ws = &self.widths[a..=b];
        let max_w = ws.iter().copied().fold(0.0, f64::max);
        let total = ws.iter().sum::<f64>() + self.gap(max_w) * (ws.len() - 1) as f64;
        (total, total + (self.peak - 1.0) * max_w)
    }

    fn line_cost(&self, a: usize, b: usize, last_in_segment: bool) -> Option<f64> {
        let n = b - a + 1;
        if n > self.p.max_words {
            return None;
        }
        if n >= 2 {
            if self.span_width(a, b).1 > self.avail {
                return None;
            }
            if self.words[b].end - self.words[a].start > self.p.max_line_sec {
                return None;
            }
        }
        let mut c = self.p.line_cost + self.p.words_cost[n - 1];
        if n == 1 && last_in_segment {
            c += self.p.orphan_cost;
        }
        if self.words[b].clause_end && !last_in_segment {
            c -= self.p.comma_bonus;
        }
        c += self.p.inner_comma_cost
            * self.words[a..b].iter().filter(|w| w.clause_end).count() as f64;
        Some(c)
    }

    /// Разбивка отрезка s..=e на строки: список (a, b).
    fn split_segment(&self, s: usize, e: usize) -> Vec<(usize, usize)> {
        let n = e - s + 1;
        let mut best = vec![f64::INFINITY; n + 1];
        let mut from = vec![0usize; n + 1];
        best[0] = 0.0;
        for j in 1..=n {
            for len in 1..=j.min(self.p.max_words) {
                let (a, b) = (s + j - len, s + j - 1);
                // Одиночное слово допустимо всегда — разбивка существует для любого отрезка.
                let Some(c) = self.line_cost(a, b, j == n) else {
                    continue;
                };
                let total = best[j - len] + c;
                if total < best[j] - 1e-9 {
                    best[j] = total;
                    from[j] = j - len;
                }
            }
        }
        let mut out = Vec::new();
        let mut j = n;
        while j > 0 {
            out.push((s + from[j], s + j - 1));
            j = from[j];
        }
        out.reverse();
        out
    }
}

/// Отрезки между обязательными разрывами.
fn segments(words: &[SubWord], p: &SubtitleParams) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..words.len() {
        let hard = words[i].sentence_end
            || words
                .get(i + 1)
                .is_some_and(|next| next.start - words[i].end >= p.pause_break);
        if hard || i + 1 == words.len() {
            out.push((start, i));
            start = i + 1;
        }
    }
    out
}

/// Разбить слова на строки и расставить их.
pub fn layout(
    words: &[SubWord],
    style: &SubtitleStyle,
    font: &FontMetrics,
    p: &SubtitleParams,
) -> Layout {
    let mut missing = Vec::new();
    let widths = words
        .iter()
        .map(|w| {
            let m = font.measure(&w.text, style.size);
            for c in m.missing {
                if !missing.contains(&c) {
                    missing.push(c);
                }
            }
            m.width * (1.0 + p.width_margin)
        })
        .collect();
    let ctx = Ctx {
        words,
        widths,
        space: font.space(style.size),
        peak: if style.bounce { p.bounce_peak } else { 1.0 },
        avail: available_width(style, p),
        p,
    };

    let mut lines = Vec::new();
    for (s, e) in segments(words, p) {
        for (a, b) in ctx.split_segment(s, e) {
            lines.push(place(&ctx, a, b));
        }
    }
    Layout { lines, missing }
}

fn place(ctx: &Ctx, a: usize, b: usize) -> Line {
    let cx = ctx.p.safe.center_x();
    if a == b {
        let w = ctx.widths[a];
        let scale_x = (ctx.avail / (w * ctx.peak)).min(1.0);
        let width = w * scale_x;
        return Line {
            words: vec![PlacedWord {
                index: a,
                x: cx,
                width,
                scale_x,
            }],
            width,
            peak_width: width * ctx.peak,
        };
    }
    let (total, peak_width) = ctx.span_width(a, b);
    let max_w = ctx.widths[a..=b].iter().copied().fold(0.0, f64::max);
    let gap = ctx.gap(max_w);
    let mut x = cx - total / 2.0;
    let mut words = Vec::with_capacity(b - a + 1);
    for (i, &w) in ctx.widths.iter().enumerate().take(b + 1).skip(a) {
        words.push(PlacedWord {
            index: i,
            x: x + w / 2.0,
            width: w,
            scale_x: 1.0,
        });
        x += w + gap;
    }
    Line {
        words,
        width: total,
        peak_width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::subtitles::metrics::FontSet;
    use crate::pipeline::subtitles::styles::{SubtitleStyleId, preset};
    use crate::pipeline::subtitles::text::{InputWord, prepare};

    /// Слова с равномерным темпом: `step` с на слово, слово звучит 80 % шага.
    fn words(text: &str, step: f64) -> Vec<SubWord> {
        let input: Vec<InputWord> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, t)| InputWord {
                text: t.into(),
                start: i as f64 * step,
                end: i as f64 * step + step * 0.8,
            })
            .collect();
        prepare(&input, false)
    }

    fn run(ws: &[SubWord], id: SubtitleStyleId) -> Vec<Vec<String>> {
        let style = preset(id);
        let l = layout(
            ws,
            &style,
            FontSet::repo().get(style.font_file),
            &SubtitleParams::default(),
        );
        l.lines
            .iter()
            .map(|line| {
                line.words
                    .iter()
                    .map(|w| ws[w.index].text.clone())
                    .collect()
            })
            .collect()
    }

    fn texts(lines: &[Vec<String>]) -> Vec<String> {
        lines.iter().map(|l| l.join(" ")).collect()
    }

    #[test]
    fn sentence_end_always_breaks() {
        let ws = words("Да. Это так. Hi there", 0.3);
        assert_eq!(
            texts(&run(&ws, SubtitleStyleId::Classic)),
            ["Да", "Это так", "Hi there"]
        );
    }

    #[test]
    fn pause_breaks_line() {
        let mut ws = words("one two three four", 0.3);
        // Пауза 0,4 с перед «three».
        for w in &mut ws[2..] {
            w.start += 0.4;
            w.end += 0.4;
        }
        assert_eq!(
            texts(&run(&ws, SubtitleStyleId::Classic)),
            ["one two", "three four"]
        );
        // Пауза короче порога — не разрыв.
        let ws = words("one two three four", 0.3);
        assert_eq!(
            texts(&run(&ws, SubtitleStyleId::Classic)),
            ["one two three four"]
        );
    }

    #[test]
    fn prefers_break_after_comma() {
        let ws = words("Well, we can do it", 0.3);
        assert_eq!(
            texts(&run(&ws, SubtitleStyleId::Classic)),
            ["Well", "we can do it"]
        );
        let ws = words("we can, do it now", 0.3);
        assert_eq!(
            texts(&run(&ws, SubtitleStyleId::Classic)),
            ["we can", "do it now"]
        );
    }

    #[test]
    fn no_orphan_at_sentence_end() {
        let ws = words("this is a good idea.", 0.3);
        assert_eq!(
            texts(&run(&ws, SubtitleStyleId::Classic)),
            ["this is a", "good idea"]
        );
        let ws = words("I see it.", 0.3);
        assert_eq!(texts(&run(&ws, SubtitleStyleId::Classic)), ["I see it"]);
    }

    #[test]
    fn at_most_four_words() {
        let ws = words("a b c d e f g h i", 0.2);
        let lines = run(&ws, SubtitleStyleId::Minimal);
        assert!(
            lines.iter().all(|l| (1..=4).contains(&l.len())),
            "{lines:?}"
        );
        assert_eq!(lines.concat().len(), 9);
    }

    #[test]
    fn long_lines_split_by_duration() {
        let ws = words("one two three", 1.0);
        let lines = run(&ws, SubtitleStyleId::Classic);
        assert_eq!(texts(&lines), ["one", "two three"]);
    }

    #[test]
    fn width_limit_respected_for_every_style() {
        let p = SubtitleParams::default();
        let ws = words(
            "запрещают детям использовать свои гаджеты Широкие ЖЖЖ ШШШ WWW MMM достопримечательности",
            0.3,
        );
        for id in SubtitleStyleId::ALL {
            let style = preset(id);
            let font = FontSet::repo().get(style.font_file);
            let l = layout(&ws, &style, font, &p);
            let avail = available_width(&style, &p);
            for line in &l.lines {
                assert!(line.peak_width <= avail + 1e-6, "{id}: {line:?}");
                if line.words.len() == 1 && line.words[0].scale_x < 1.0 {
                    assert!((line.peak_width - avail).abs() < 1e-6);
                }
            }
            // «запрещают детям использовать» в 696 px не помещается — строк больше одной.
            assert!(l.lines.len() >= 4, "{id}");
        }
    }

    #[test]
    fn long_single_word_is_squeezed_not_cut() {
        let ws = words("достопримечательности", 0.3);
        let style = preset(SubtitleStyleId::Classic);
        let p = SubtitleParams::default();
        let l = layout(&ws, &style, FontSet::repo().get(style.font_file), &p);
        let w = &l.lines[0].words[0];
        assert!(w.scale_x < 1.0 && w.scale_x > 0.7, "{}", w.scale_x);
        assert_eq!(w.x, p.safe.center_x());
    }

    #[test]
    fn neighbours_do_not_touch_at_bounce_peak_and_line_is_centered() {
        let p = SubtitleParams::default();
        let ws = words("we can do it", 0.3);
        for id in SubtitleStyleId::ALL {
            let style = preset(id);
            let peak = if style.bounce { p.bounce_peak } else { 1.0 };
            let l = layout(&ws, &style, FontSet::repo().get(style.font_file), &p);
            let line = &l.lines[0];
            for pair in line.words.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                assert!(a.x + a.width * peak / 2.0 < b.x - b.width / 2.0, "{id}");
                assert!(a.x + a.width / 2.0 < b.x - b.width * peak / 2.0, "{id}");
            }
            let left = line.words[0].x - line.words[0].width / 2.0;
            let last = line.words.last().unwrap();
            let right = last.x + last.width / 2.0;
            assert!(((left + right) / 2.0 - p.safe.center_x()).abs() < 1e-6);
            assert!((right - left - line.width).abs() < 1e-6);
        }
    }

    #[test]
    fn missing_glyphs_collected() {
        let ws = words("漢字 ok", 0.3);
        let style = preset(SubtitleStyleId::Box);
        let l = layout(
            &ws,
            &style,
            FontSet::repo().get(style.font_file),
            &SubtitleParams::default(),
        );
        assert_eq!(l.missing, vec!['漢', '字']);
    }
}
