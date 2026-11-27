//! Генерация ASS — чистая функция: слова клипа (текст как в транскрипте, время от начала
//! клипа) + пресет + метрики шрифтов + параметры → текст файла. Этап 9 вызывает её же при
//! правке текста или смене стиля одного клипа.
//!
//! **Время.** Всё переводится в сотые секунды (точность ASS) одним округлением, дальше —
//! только целые числа, поэтому соседние события стыкуются ровно. Строка появляется с началом
//! первого слова и держится `hold_sec` после конца последнего, но не дольше начала следующей;
//! если до следующей меньше `bridge_sec`, тянется до неё (без мигания). Слово активно от
//! своего начала до начала следующего слова строки (в паузах подсветка не гаснет), последнее —
//! до конца строки.
//!
//! **События.** На каждое слово строки — одно событие длиной во всю строку с `\an5\pos`;
//! подсветка переключается внутри события тегами `\t(a,a+1,\1c…)` (мс от начала события;
//! `\t(0,0,…)` нельзя — в libass это «вся длительность события»). Внутри строки границ
//! событий нет вообще, границы есть только между строками. У «Плашки» под словами — одно
//! событие-рисунок `\p1` на строку (слой 0): `BorderStyle=3/4` рисуют подложку на каждое
//! событие, то есть на каждое слово.

use std::fmt::Write as _;

use super::layout::{Layout, layout};
use super::metrics::FontSet;
use super::params::SubtitleParams;
use super::styles::{SubtitleStyle, SubtitleStyleId};
use super::text::{InputWord, SubWord, escape_ass, prepare};

/// Слово в готовом файле.
#[derive(Debug, Clone, PartialEq)]
pub struct WordOut {
    pub text: String,
    pub x: f64,
    pub width: f64,
    pub scale_x: f64,
    /// Окно подсветки, сотые секунды от начала клипа: [начало; конец).
    pub active: (u32, u32),
    /// Номер слова во входе [`generate`].
    pub src: usize,
}

/// Подложка строки: левый верхний угол, ширина, высота.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlateRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Строка в готовом файле.
#[derive(Debug, Clone, PartialEq)]
pub struct LineOut {
    /// Сотые секунды от начала клипа: [начало; конец).
    pub start: u32,
    pub end: u32,
    pub words: Vec<WordOut>,
    pub plate: Option<PlateRect>,
}

/// Что записать в `job.log`.
#[derive(Debug, Clone, PartialEq)]
pub struct AssReport {
    pub style: SubtitleStyleId,
    pub lines: usize,
    pub events: usize,
    /// Слова, ужатые по ширине до безопасной зоны.
    pub squeezed: Vec<String>,
    /// Символы, которых нет в шрифте (libass подставит системный шрифт).
    pub missing_glyphs: Vec<char>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssDoc {
    pub text: String,
    pub lines: Vec<LineOut>,
    pub report: AssReport,
}

/// Секунды → сотые (единственное место округления).
fn cs(t: f64) -> u32 {
    (t.max(0.0) * 100.0).round() as u32
}

/// Сгенерировать ASS для клипа длительностью `duration` с.
pub fn generate(
    words: &[InputWord],
    duration: f64,
    style: &SubtitleStyle,
    fonts: &FontSet,
    p: &SubtitleParams,
) -> AssDoc {
    let dur = duration.max(0.0);
    // Слова внутри клипа и их номера во входе.
    let (kept, clipped): (Vec<usize>, Vec<InputWord>) = words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.end > 0.0 && w.start < dur)
        .map(|(i, w)| {
            (
                i,
                InputWord {
                    text: w.text.clone(),
                    start: w.start.clamp(0.0, dur),
                    end: w.end.clamp(0.0, dur),
                },
            )
        })
        .unzip();
    let mut sub = prepare(&clipped, style.uppercase);
    for w in &mut sub {
        w.src = kept[w.src];
    }
    let lay = layout(&sub, style, fonts.get(style.font_file), p);
    let lines = timeline(&sub, &lay, dur, style, p);

    let squeezed = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .filter(|w| w.scale_x < 1.0)
        .map(|w| w.text.clone())
        .collect();
    let events = lines
        .iter()
        .map(|l| l.words.len() + usize::from(l.plate.is_some()))
        .sum();
    let text = write_ass(&lines, style, p);
    AssDoc {
        text,
        report: AssReport {
            style: style.id,
            lines: lines.len(),
            events,
            squeezed,
            missing_glyphs: lay.missing.clone(),
        },
        lines,
    }
}

/// Время строк и окна подсветки слов (см. описание модуля).
fn timeline(
    sub: &[SubWord],
    lay: &Layout,
    dur: f64,
    style: &SubtitleStyle,
    p: &SubtitleParams,
) -> Vec<LineOut> {
    let dur_cs = cs(dur);
    let mut out: Vec<LineOut> = Vec::with_capacity(lay.lines.len());
    let mut prev_end = 0u32;
    for (li, line) in lay.lines.iter().enumerate() {
        let first = &sub[line.words[0].index];
        let last = &sub[line.words.last().expect("the line isn't empty").index];
        let next_first = lay.lines.get(li + 1).map(|l| &sub[l.words[0].index]);

        let start = cs(first.start).max(prev_end).min(dur_cs.saturating_sub(1));
        let natural = cs(last.end + p.hold_sec);
        let mut end = match next_first {
            Some(n) if n.start - last.end < p.bridge_sec => cs(n.start),
            Some(n) => natural.min(cs(n.start)),
            None => natural,
        }
        .min(dur_cs);
        if end <= start {
            end = (start + 1).min(dur_cs.max(1));
        }
        prev_end = end;

        let mut words: Vec<WordOut> = Vec::with_capacity(line.words.len());
        let mut a = start;
        for (k, pw) in line.words.iter().enumerate() {
            let w = &sub[pw.index];
            let begin = if k == 0 {
                start
            } else {
                cs(w.start).clamp(a, end)
            };
            if let Some(prev) = words.last_mut() {
                prev.active.1 = begin;
            }
            words.push(WordOut {
                text: w.text.clone(),
                x: pw.x,
                width: pw.width,
                scale_x: pw.scale_x,
                active: (begin, end),
                src: w.src,
            });
            a = begin;
        }
        let plate = style.plate.map(|pl| {
            let w = line.width + 2.0 * pl.pad_x;
            let h = style.size + 2.0 * pl.pad_y;
            PlateRect {
                x: p.safe.center_x() - w / 2.0,
                y: p.center_y - h / 2.0,
                w,
                h,
            }
        });
        out.push(LineOut {
            start,
            end,
            words,
            plate,
        });
    }
    out
}

/// Число с одной цифрой после запятой, без хвоста `.0` (детерминированно).
fn n(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    let r = if r == 0.0 { 0.0 } else { r };
    if r.fract() == 0.0 {
        format!("{r:.0}")
    } else {
        format!("{r:.1}")
    }
}

fn ts(c: u32) -> String {
    format!(
        "{}:{:02}:{:02}.{:02}",
        c / 360_000,
        c / 6000 % 60,
        c / 100 % 60,
        c % 100
    )
}

fn write_ass(lines: &[LineOut], style: &SubtitleStyle, p: &SubtitleParams) -> String {
    let mut s = String::with_capacity(512 + lines.len() * 600);
    let _ = write!(
        s,
        "[Script Info]\n\
         ; Reels Maker: clip subtitles, style {id}\n\
         ScriptType: v4.00+\n\
         PlayResX: {w}\n\
         PlayResY: {h}\n\
         WrapStyle: 2\n\
         ScaledBorderAndShadow: yes\n\
         YCbCr Matrix: TV.709\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, \
         Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, \
         Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n",
        id = style.id,
        w = p.play_res.0,
        h = p.play_res.1,
    );
    let _ = writeln!(
        s,
        "Style: Word,{font},{size},{text},{accent},{oc},{bc},{bold},0,0,0,100,100,0,0,1,{o},{sh},5,0,0,0,1",
        font = style.font_name,
        size = n(style.size),
        text = style.text.ass_style(0),
        accent = style.accent.ass_style(0),
        oc = style.outline_color.ass_style(style.outline_alpha),
        bc = style.shadow_color.ass_style(style.shadow_alpha),
        bold = if style.bold { -1 } else { 0 },
        o = n(style.outline),
        sh = n(style.shadow),
    );
    if let Some(pl) = style.plate {
        let _ = writeln!(
            s,
            "Style: Plate,{font},{size},{c},&H000000FF,&H00000000,&H00000000,{bold},0,0,0,100,100,0,0,1,0,0,7,0,0,0,1",
            font = style.font_name,
            size = n(style.size),
            c = pl.color.ass_style(pl.alpha),
            bold = if style.bold { -1 } else { 0 },
        );
    }
    s.push_str(
        "\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
    );

    let peak = p.bounce_peak * 100.0;
    for line in lines {
        let (t0, t1) = (ts(line.start), ts(line.end));
        if let (Some(r), Some(pl)) = (line.plate, style.plate) {
            let _ = writeln!(
                s,
                "Dialogue: 0,{t0},{t1},Plate,,0,0,0,,{{\\an7\\pos({x},{y})\\p1}}{path}{{\\p0}}",
                x = n(r.x),
                y = n(r.y),
                path = rounded_rect(r.w, r.h, pl.radius),
            );
        }
        let layer = u8::from(style.plate.is_some());
        for (k, w) in line.words.iter().enumerate() {
            let mut tags = format!("\\an5\\pos({},{})", n(w.x), n(p.center_y));
            if style.blur > 0.0 {
                let _ = write!(tags, "\\blur{}", n(style.blur));
            }
            let sx = w.scale_x * 100.0;
            if w.scale_x < 1.0 {
                let _ = write!(tags, "\\fscx{}", n(sx));
            }
            let (a, b) = w.active;
            let on = (a - line.start) * 10;
            let off = (b - line.start) * 10;
            if b > a {
                if k == 0 {
                    let _ = write!(tags, "\\1c{}", style.accent.ass_tag());
                } else {
                    let _ = write!(tags, "\\t({on},{},\\1c{})", on + 1, style.accent.ass_tag());
                }
                if style.bounce {
                    let up = on + p.bounce_up_ms;
                    let back = on + p.bounce_end_ms;
                    let _ = write!(
                        tags,
                        "\\t({on},{up},\\fscx{}\\fscy{})\\t({up},{back},\\fscx{}\\fscy100)",
                        n(sx * p.bounce_peak),
                        n(peak),
                        n(sx),
                    );
                }
                if b < line.end {
                    let _ = write!(tags, "\\t({off},{},\\1c{})", off + 1, style.text.ass_tag());
                }
            }
            let _ = writeln!(
                s,
                "Dialogue: {layer},{t0},{t1},Word,,0,0,0,,{{{tags}}}{}",
                escape_ass(&w.text)
            );
        }
    }
    s
}

/// Контур скруглённого прямоугольника для `\p1` (кубические кривые, k ≈ 0,5523).
fn rounded_rect(w: f64, h: f64, r: f64) -> String {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * (1.0 - 0.552_284_75);
    let (w_r, h_r) = (w - r, h - r);
    let pts: [(char, &[(f64, f64)]); 9] = [
        ('m', &[(r, 0.0)]),
        ('l', &[(w_r, 0.0)]),
        ('b', &[(w - k, 0.0), (w, k), (w, r)]),
        ('l', &[(w, h_r)]),
        ('b', &[(w, h - k), (w - k, h), (w_r, h)]),
        ('l', &[(r, h)]),
        ('b', &[(k, h), (0.0, h - k), (0.0, h_r)]),
        ('l', &[(0.0, r)]),
        ('b', &[(0.0, k), (k, 0.0), (r, 0.0)]),
    ];
    let mut s = String::new();
    for (cmd, ps) in pts {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push(cmd);
        for (x, y) in ps {
            let _ = write!(s, " {} {}", n(*x), n(*y));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::subtitles::styles::preset;

    fn input(spec: &[(&str, f64, f64)]) -> Vec<InputWord> {
        spec.iter()
            .map(|&(t, s, e)| InputWord {
                text: t.into(),
                start: s,
                end: e,
            })
            .collect()
    }

    fn gen_with(words: &[InputWord], dur: f64, id: SubtitleStyleId) -> AssDoc {
        generate(
            words,
            dur,
            &preset(id),
            FontSet::repo(),
            &SubtitleParams::default(),
        )
    }

    fn make(words: &[InputWord], dur: f64) -> AssDoc {
        gen_with(words, dur, SubtitleStyleId::Classic)
    }

    #[test]
    fn timestamps_and_numbers() {
        assert_eq!(ts(0), "0:00:00.00");
        assert_eq!(ts(6123), "0:01:01.23");
        assert_eq!(ts(360_001), "1:00:00.01");
        assert_eq!(n(540.0), "540");
        assert_eq!(n(540.04), "540");
        assert_eq!(n(540.06), "540.1");
        assert_eq!(n(-0.01), "0");
        assert_eq!(cs(1.006), 101);
        assert_eq!(cs(1.004), 100);
        assert_eq!(cs(-1.0), 0);
    }

    #[test]
    fn line_holds_after_last_word_and_stops_at_next_line() {
        // Две фразы с паузой 0,5 с (≥ 0,35 — разрыв): первая держится 0,25 с.
        let w = input(&[
            ("one", 0.2, 0.5),
            ("two", 0.55, 0.9),
            ("three", 1.4, 1.8),
            ("four", 1.85, 2.2),
        ]);
        let d = make(&w, 5.0);
        assert_eq!(d.lines.len(), 2);
        assert_eq!((d.lines[0].start, d.lines[0].end), (20, 115));
        assert_eq!((d.lines[1].start, d.lines[1].end), (140, 245));
        // Пауза 0,4 с (разрыв, но < hold + зазор): держится до начала следующей, не дольше.
        let w = input(&[("one", 0.2, 0.5), ("two", 0.9, 1.2)]);
        let d = make(&w, 5.0);
        assert_eq!(d.lines[0].end, 75);
        assert_eq!(d.lines[1].start, 90);
    }

    #[test]
    fn short_gap_bridges_without_blinking() {
        // Конец предложения без паузы: зазор 0,2 с < 0,3 — первая строка тянется до второй.
        let w = input(&[("Да.", 0.2, 0.5), ("Нет.", 0.7, 1.0)]);
        let d = make(&w, 3.0);
        assert_eq!(d.lines[0].end, d.lines[1].start);
        assert_eq!(d.lines[1].start, 70);
        // Последняя строка: конец + 0,25, но не позже конца клипа.
        assert_eq!(d.lines[1].end, 125);
        let d = make(&w, 1.1);
        assert_eq!(d.lines[1].end, 110);
    }

    #[test]
    fn times_relative_to_clip_and_clipped() {
        // Слово, начавшееся до клипа, и слово после конца клипа.
        let w = input(&[("до", -0.3, 0.1), ("внутри", 0.2, 0.6), ("после", 3.2, 3.5)]);
        let d = make(&w, 3.0);
        let all: Vec<&str> = d
            .lines
            .iter()
            .flat_map(|l| l.words.iter().map(|w| w.text.as_str()))
            .collect();
        assert_eq!(all, ["до", "внутри"]);
        assert_eq!(d.lines[0].start, 0);
        assert!(d.lines.iter().all(|l| l.end <= 300));
    }

    #[test]
    fn exactly_one_active_word_during_speech() {
        let w = input(&[
            ("We", 0.10, 0.25),
            ("can", 0.30, 0.50),
            ("do", 0.62, 0.80),
            ("it,", 0.81, 1.0),
            ("right", 1.05, 1.3),
            ("now.", 1.31, 1.7),
        ]);
        for id in SubtitleStyleId::ALL {
            let d = gen_with(&w, 3.0, id);
            for line in &d.lines {
                for t in line.start..line.end {
                    let active = line
                        .words
                        .iter()
                        .filter(|w| (w.active.0..w.active.1).contains(&t))
                        .count();
                    assert_eq!(active, 1, "{id} t={t}");
                }
                // Слово не подсвечивается раньше своего начала.
                assert_eq!(line.words[0].active.0, line.start);
            }
        }
    }

    #[test]
    fn rounding_leaves_no_gap_or_overlap() {
        // Времена с тысячными: стыки только по одним и тем же целым сотым.
        let w = input(&[
            ("a.", 0.004, 0.333),
            ("b.", 0.505, 0.6449),
            ("c", 0.6451, 0.9),
            ("d.", 0.905, 1.2549),
            ("e", 1.2551, 1.5),
        ]);
        let d = make(&w, 2.0);
        for pair in d.lines.windows(2) {
            assert!(pair[0].end <= pair[1].start, "наложение: {pair:?}");
        }
        // Мост (зазор < 0,3 с): конец строки == начало следующей, ровно.
        let bridged = d
            .lines
            .windows(2)
            .filter(|p| p[0].end == p[1].start)
            .count();
        assert_eq!(bridged, d.lines.len() - 1);
        for line in &d.lines {
            assert!(line.start < line.end);
            let mut t = line.start;
            for w in &line.words {
                assert_eq!(w.active.0, t);
                t = w.active.1;
            }
            assert_eq!(t, line.end);
        }
    }

    #[test]
    fn positions_do_not_change_when_active_word_changes() {
        let w = input(&[
            ("we", 0.1, 0.3),
            ("can", 0.35, 0.6),
            ("do", 0.65, 0.8),
            ("it", 0.85, 1.0),
        ]);
        let d = make(&w, 2.0);
        assert_eq!(d.lines.len(), 1);
        // Каждое слово — одно событие на всю строку: позиция одна на всё время строки.
        let events: Vec<&str> = d
            .text
            .lines()
            .filter(|l| l.starts_with("Dialogue:"))
            .collect();
        assert_eq!(events.len(), 4);
        for (ev, wo) in events.iter().zip(&d.lines[0].words) {
            assert!(ev.contains(&format!("\\pos({},1150)", n(wo.x))), "{ev}");
            assert!(
                ev.starts_with("Dialogue: 0,0:00:00.10,0:00:01.25,Word"),
                "{ev}"
            );
            assert_eq!(ev.matches("\\pos(").count(), 1);
            assert!(!ev.contains("\\move"));
        }
        // Подсветка и «прыжок» второго слова: смещения в мс от начала строки.
        assert!(
            events[1].contains("\\t(250,251,\\1c&H00D4FF&)"),
            "{}",
            events[1]
        );
        assert!(
            events[1].contains("\\t(250,290,\\fscx112\\fscy112)\\t(290,350,\\fscx100\\fscy100)")
        );
        assert!(events[1].contains("\\t(550,551,\\1c&HFFFFFF&)"));
        // Первое слово подсвечено с начала строки (без \t(0,0) — это «всё событие» в libass).
        assert!(events[0].contains("\\1c&H00D4FF&\\t(0,40,"));
        assert!(!d.text.contains("\\t(0,0"));
        // Последнее слово гаснет только вместе со строкой.
        assert!(!events[3].contains("\\1c&HFFFFFF&"));
    }

    #[test]
    fn box_has_one_plate_per_line_and_no_bounce() {
        let w = input(&[
            ("we", 0.1, 0.3),
            ("can.", 0.35, 0.6),
            ("do", 1.5, 1.8),
            ("it", 1.85, 2.0),
        ]);
        let d = gen_with(&w, 3.0, SubtitleStyleId::Box);
        let plates = d.text.lines().filter(|l| l.contains(",Plate,")).count();
        assert_eq!(plates, d.lines.len());
        assert_eq!(d.report.events, 4 + 2);
        assert!(!d.text.contains("\\fscy112"));
        assert!(d.text.contains("Dialogue: 1,"));
        assert!(d.text.contains("\\p1}m "));
    }

    #[test]
    fn header_and_escaping() {
        let w = input(&[("a{b}c", 0.1, 0.5), ("x\\Ny", 0.55, 0.9)]);
        let d = make(&w, 2.0);
        for h in [
            "PlayResX: 1080\n",
            "PlayResY: 1920\n",
            "WrapStyle: 2\n",
            "ScaledBorderAndShadow: yes\n",
            "YCbCr Matrix: TV.709\n",
            "Style: Word,Montserrat ExtraBold,84,&H00FFFFFF,&H0000D4FF,&H00000000,&H60000000,0,",
        ] {
            assert!(d.text.contains(h), "нет {h:?}");
        }
        assert!(!d.text.contains("Kerning"));
        assert!(!d.text.contains("[Fonts]"));
        assert!(d.text.contains("}a\\{b\\}c\n"));
        assert!(d.text.contains("}x\\\u{200B}Ny\n"));
    }

    #[test]
    fn deterministic_output() {
        let w = input(&[
            ("Привет,", 0.1, 0.5),
            ("мир!", 0.55, 0.9),
            ("Как", 1.5, 1.7),
            ("дела?", 1.75, 2.1),
        ]);
        for id in SubtitleStyleId::ALL {
            assert_eq!(gen_with(&w, 3.0, id).text, gen_with(&w, 3.0, id).text);
        }
    }

    #[test]
    fn report_counts_squeezed_and_missing() {
        let w = input(&[("достопримечательности", 0.1, 1.0), ("漢字", 1.5, 1.8)]);
        let d = make(&w, 3.0);
        assert_eq!(d.report.squeezed, ["достопримечательности"]);
        assert_eq!(d.report.missing_glyphs, ['漢', '字']);
        assert!(d.text.contains("\\fscx"));
        assert_eq!(d.report.lines, 2);
        assert_eq!(d.report.events, 2);
    }

    #[test]
    fn empty_input_gives_header_only() {
        let d = make(&[], 3.0);
        assert!(d.lines.is_empty());
        assert!(d.text.ends_with("Effect, Text\n"));
    }

    #[test]
    fn rounded_rect_path() {
        assert_eq!(
            rounded_rect(100.0, 50.0, 10.0),
            "m 10 0 l 90 0 b 95.5 0 100 4.5 100 10 l 100 40 b 100 45.5 95.5 50 90 50 l 10 50 \
             b 4.5 50 0 45.5 0 40 l 0 10 b 0 4.5 4.5 0 10 0"
        );
    }
}
