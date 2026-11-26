//! Границы правленого клипа — чистые функции.
//!
//! - Привязка к словам: ручка на времени `T` → начало — первое слово, которое кончается
//!   после `T`; конец — последнее слово, которое начинается до `T`. Отступы — как у этапа
//!   `highlights` (`boundaries::pad`: −0,15 / +0,30 с, без захода в соседнее слово).
//! - Пределы: начало и конец — в пределах ±10 с от исходных границ (AI или при создании
//!   своего клипа) и внутри видео; длина 15–60 с. У края ручка упирается, и сказано почему.

use serde::Serialize;

use crate::pipeline::highlights::boundaries::pad;
use crate::pipeline::highlights::params::HighlightParams;
use crate::pipeline::highlights::select::{Clip, ClipOriginal};
use crate::pipeline::transcribe::words::Word;

/// Длина правленого и своего клипа, с.
pub const MIN_LEN: f64 = 15.0;
pub const MAX_LEN: f64 = 60.0;
/// Ход ручек от исходных границ, с.
pub const RANGE: f64 = 10.0;

const EPS: f64 = 1e-6;

/// Пределы ручек на шкале видео.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub start_min: f64,
    pub start_max: f64,
    pub end_min: f64,
    pub end_max: f64,
    pub min_len: f64,
    pub max_len: f64,
}

/// Пределы для клипа с исходными границами `base` в видео длиной `duration`.
pub fn limits(base: &ClipOriginal, duration: f64) -> Limits {
    Limits {
        start_min: (base.start - RANGE).max(0.0),
        start_max: base.start + RANGE,
        end_min: base.end - RANGE,
        end_max: (base.end + RANGE).min(duration),
        min_len: MIN_LEN,
        max_len: MAX_LEN,
    }
}

/// Почему ручка остановилась.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Limit {
    /// ±10 с от исходных границ.
    Range,
    /// 15–60 с.
    Length,
    /// Начало или конец видео (речи).
    Video,
}

/// Какую ручку двигают (у той, что не двигается, слово не меняется).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Handle {
    Start,
    End,
    #[default]
    Both,
}

/// Итог привязки.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapped {
    pub start: f64,
    pub end: f64,
    pub start_word: usize,
    pub end_word: usize,
    pub limited_start: Option<Limit>,
    pub limited_end: Option<Limit>,
}

/// Первое слово, которое кончается после `t`.
fn word_at_start(words: &[Word], t: f64) -> usize {
    words
        .partition_point(|w| w.end <= t + EPS)
        .min(words.len().saturating_sub(1))
}

/// Последнее слово, которое начинается до `t`.
fn word_at_end(words: &[Word], t: f64) -> usize {
    words
        .partition_point(|w| w.start < t - EPS)
        .saturating_sub(1)
}

/// Привязать ручки к словам и удержать в пределах. `current` — слова клипа сейчас (у
/// неподвижной ручки слово не меняется).
pub fn snap(
    words: &[Word],
    duration: f64,
    current: (usize, usize),
    target: (f64, f64),
    handle: Handle,
    lim: &Limits,
    p: &HighlightParams,
) -> Option<Snapped> {
    let n = words.len();
    if n == 0 {
        return None;
    }
    let padded = |s: usize, e: usize| pad(words, s, e, duration, p);
    let mut s = match handle {
        Handle::End => current.0.min(n - 1),
        _ => word_at_start(words, target.0),
    };
    let mut e = match handle {
        Handle::Start => current.1.min(n - 1),
        _ => word_at_end(words, target.1),
    };
    let mut ls = None;
    let mut le = None;
    if handle != Handle::End && target.0 < words[0].start - p.pad_start - EPS {
        ls = Some(Limit::Video);
    }
    if handle != Handle::Start && target.1 > words[n - 1].end + p.pad_end + EPS {
        le = Some(Limit::Video);
    }
    if e < s {
        // Ручки сошлись: двигаемая упирается в другую (длина проверится ниже).
        match handle {
            Handle::End => e = s,
            _ => s = e,
        }
    }

    // ±10 с и края видео: начало не раньше start_min и не позже start_max, конец — так же.
    while s + 1 < n && padded(s, e.max(s)).0 < lim.start_min - EPS {
        s += 1;
        ls = Some(Limit::Range);
    }
    while s > 0 && padded(s, e.max(s)).0 > lim.start_max + EPS {
        s -= 1;
        ls = Some(Limit::Range);
    }
    while e > 0 && padded(s.min(e), e).1 > lim.end_max + EPS {
        e -= 1;
        le = Some(if lim.end_max < duration - EPS {
            Limit::Range
        } else {
            Limit::Video
        });
    }
    while e + 1 < n && padded(s.min(e), e).1 < lim.end_min - EPS {
        e += 1;
        le = Some(Limit::Range);
    }
    let e = e.max(s);

    // 15–60 с: двигаемая ручка упирается (неподвижная — нет). Для `Both` — конец.
    let len = |s: usize, e: usize| {
        let (a, b) = padded(s, e);
        b - a
    };
    let (mut s, mut e) = (s, e);
    let move_start = handle == Handle::Start;
    while len(s, e) < lim.min_len - EPS {
        let grown = if move_start {
            (s > 0 && padded(s - 1, e).0 >= lim.start_min - EPS).then(|| s -= 1)
        } else {
            (e + 1 < n && padded(s, e + 1).1 <= lim.end_max + EPS).then(|| e += 1)
        };
        if grown.is_none() {
            break;
        }
        if move_start {
            ls = Some(Limit::Length);
        } else {
            le = Some(Limit::Length);
        }
    }
    while len(s, e) > lim.max_len + EPS && s < e {
        if move_start {
            s += 1;
            ls = Some(Limit::Length);
        } else {
            e -= 1;
            le = Some(Limit::Length);
        }
    }
    let (start, end) = padded(s, e);
    Some(Snapped {
        start,
        end,
        start_word: s,
        end_word: e,
        limited_start: ls,
        limited_end: le,
    })
}

/// Причина, по которой границы недопустимы (по-русски, для UI), или `None`.
pub fn check(start: f64, end: f64, lim: &Limits) -> Option<String> {
    let len = end - start;
    if len < lim.min_len - 1e-3 {
        return Some(format!("Клип короче {} с — так нельзя", lim.min_len as u32));
    }
    if len > lim.max_len + 1e-3 {
        return Some(format!(
            "Клип длиннее {} с — так нельзя",
            lim.max_len as u32
        ));
    }
    if start < lim.start_min - 1e-3
        || start > lim.start_max + 1e-3
        || end < lim.end_min - 1e-3
        || end > lim.end_max + 1e-3
    {
        return Some("Границы можно двигать не дальше 10 с от исходных".into());
    }
    None
}

/// Пересечение с другими видимыми клипами: `(id, секунды)`.
pub fn overlaps<'a>(start: f64, end: f64, me: &str, others: &'a [Clip]) -> Vec<(&'a str, f64)> {
    others
        .iter()
        .filter(|c| c.id != me && !c.hidden)
        .filter_map(|c| {
            let o = end.min(c.end) - start.max(c.start);
            (o > 0.05).then_some((c.id.as_str(), (o * 10.0).round() / 10.0))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Слова по 0,4 с через 0,1 с паузы, предложение каждые 5 слов — с паузой 0,6 с.
    fn words(n: usize) -> Vec<Word> {
        let mut t = 1.0;
        (0..n)
            .map(|i| {
                let w = Word {
                    i,
                    w: if i % 5 == 4 {
                        format!("w{i}.")
                    } else {
                        format!("w{i}")
                    },
                    start: t,
                    end: t + 0.4,
                    p: 0.9,
                };
                t += if i % 5 == 4 { 1.0 } else { 0.5 };
                w
            })
            .collect()
    }

    fn base(ws: &[Word], s: usize, e: usize) -> ClipOriginal {
        let (start, end) = pad(ws, s, e, 1000.0, &HighlightParams::default());
        ClipOriginal {
            start,
            end,
            start_word: s,
            end_word: e,
            title: "t".into(),
        }
    }

    fn snap_at(ws: &[Word], b: &ClipOriginal, t: (f64, f64), h: Handle) -> Snapped {
        let lim = limits(b, 1000.0);
        snap(
            ws,
            1000.0,
            (b.start_word, b.end_word),
            t,
            h,
            &lim,
            &HighlightParams::default(),
        )
        .unwrap()
    }

    #[test]
    fn padding_like_highlights_and_no_entry_into_neighbours() {
        let ws = words(200);
        let b = base(&ws, 20, 60);
        // Ручка внутри слова 18 → начало перед ним с отступом 0,15 с, но не раньше конца
        // слова 17 (зазор 0,1 с — середина зазора).
        let s = snap_at(&ws, &b, (ws[18].start + 0.1, b.end), Handle::Start);
        assert_eq!(s.start_word, 18);
        assert!(s.start >= ws[17].end - 1e-9 && s.start <= ws[18].start);
        // Ручка в паузе после конца предложения → следующее слово, отступ полный.
        let t = ws[19].end + 0.3;
        let s = snap_at(&ws, &b, (t, b.end), Handle::Start);
        assert_eq!(s.start_word, 20);
        assert!((s.start - (ws[20].start - 0.15)).abs() < 1e-9);
        // Конец: последнее слово, которое начинается до ручки; +0,30 с, не дальше следующего.
        let s = snap_at(&ws, &b, (b.start, ws[64].start + 0.05), Handle::End);
        assert_eq!(s.end_word, 64);
        assert!(s.end <= ws[65].start + 1e-9 && s.end > ws[64].end);
        assert_eq!((s.limited_start, s.limited_end), (None, None));
    }

    #[test]
    fn range_of_ten_seconds() {
        let ws = words(300);
        let b = base(&ws, 60, 100);
        // Начало на 20 с раньше — упирается в −10 с.
        let s = snap_at(&ws, &b, (b.start - 20.0, b.end), Handle::Start);
        assert_eq!(s.limited_start, Some(Limit::Range));
        assert!(s.start >= b.start - 10.0 - 1e-9 && s.start < b.start - 9.0);
        // Конец на 20 с позже — упирается в +10 с.
        let s = snap_at(&ws, &b, (b.start, b.end + 20.0), Handle::End);
        assert_eq!(s.limited_end, Some(Limit::Range));
        assert!(s.end <= b.end + 10.0 + 1e-9);
    }

    #[test]
    fn length_fifteen_to_sixty() {
        let ws = words(400);
        let b = base(&ws, 100, 140); // ~ 25 с
        // Конец к самому началу — упирается в 15 с.
        let s = snap_at(&ws, &b, (b.start, b.start + 3.0), Handle::End);
        assert_eq!(s.limited_end, Some(Limit::Length));
        assert!(s.end - s.start >= 15.0 - 1e-9 && s.end - s.start < 16.5);
        // Начало к самому концу: у короткого клипа (~17 с) раньше ±10 с упирается в 15 с.
        let short = base(&ws, 100, 130);
        let s = snap_at(&ws, &short, (short.end - 3.0, short.end), Handle::Start);
        assert_eq!(s.limited_start, Some(Limit::Length));
        assert!(s.end - s.start >= 15.0 - 1e-9);
        // У клипа 25 с первым срабатывает предел ±10 с.
        let s = snap_at(&ws, &b, (b.end - 3.0, b.end), Handle::Start);
        assert_eq!(s.limited_start, Some(Limit::Range));
        // Длинный клип: 55 с исходно, конец +10 с → упирается в 60 с.
        let b = base(&ws, 100, 192);
        assert!(b.end - b.start > 50.0, "{}", b.end - b.start);
        let s = snap_at(&ws, &b, (b.start, b.end + 10.0), Handle::End);
        assert!(s.end - s.start <= 60.0 + 1e-9);
        assert_eq!(s.limited_end, Some(Limit::Length));
    }

    #[test]
    fn video_edges() {
        let ws = words(80); // 1,0 … ~43 с
        let b = base(&ws, 0, 30);
        let s = snap_at(&ws, &b, (-5.0, b.end), Handle::Start);
        assert_eq!(s.start_word, 0);
        assert!(s.start >= 0.0);
        assert_eq!(s.limited_start, Some(Limit::Video));
        let dur = ws[79].end + 0.5;
        let b2 = {
            let (start, end) = pad(&ws, 50, 79, dur, &HighlightParams::default());
            ClipOriginal {
                start,
                end,
                start_word: 50,
                end_word: 79,
                title: "t".into(),
            }
        };
        let lim = limits(&b2, dur);
        let s = snap(
            &ws,
            dur,
            (50, 79),
            (b2.start, dur + 5.0),
            Handle::End,
            &lim,
            &HighlightParams::default(),
        )
        .unwrap();
        assert_eq!(s.end_word, 79);
        assert!(s.end <= dur + 1e-9);
        assert_eq!(s.limited_end, Some(Limit::Video));
    }

    #[test]
    fn check_and_overlaps() {
        let ws = words(300);
        let b = base(&ws, 60, 100);
        let lim = limits(&b, 1000.0);
        assert_eq!(check(b.start, b.end, &lim), None);
        assert!(
            check(b.start, b.start + 10.0, &lim)
                .unwrap()
                .contains("короче 15")
        );
        assert!(check(b.start - 11.0, b.end, &lim).unwrap().contains("10 с"));
        let mut c = crate::pipeline::highlights::select::Clip::proposed(
            "c02".into(),
            0,
            1,
            b.end - 4.0,
            b.end + 20.0,
            "x".into(),
            "".into(),
            50,
            "".into(),
            crate::pipeline::highlights::select::ClipProvider::Gemini,
        );
        assert_eq!(
            overlaps(b.start, b.end, "c01", std::slice::from_ref(&c)),
            [("c02", 4.0)]
        );
        c.hidden = true;
        assert!(overlaps(b.start, b.end, "c01", &[c]).is_empty());
    }
}
