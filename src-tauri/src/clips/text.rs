//! Текст субтитров правленого клипа — чистые функции.
//!
//! - [`redistribute`]: правка строки. Число слов то же — время слов сохраняется; другое —
//!   время перераспределяется пропорционально длине слов (буквы и цифры, у знаков — 1)
//!   внутри исходного промежутка строки. Пустая строка — слова строки убираются.
//!   Пунктуация остаётся частью слова, как в транскрипте.
//! - [`merge_words`]: границы клипа изменились — правленые слова, чья середина внутри новых
//!   границ, остаются; на добавленные куски берутся слова транскрипта.
//! - [`same_as_transcript`]: правка ничего не изменила — поле `words` не нужно.

use crate::i18n::{edit as m, ui_lang};
use crate::pipeline::highlights::select::EditedWord;
use crate::pipeline::transcribe::words::Word;

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn weight(token: &str) -> f64 {
    token.chars().filter(|c| c.is_alphanumeric()).count().max(1) as f64
}

/// Новые слова строки `line` после правки текста строки на `text`.
pub fn redistribute(line: &[EditedWord], text: &str) -> Vec<EditedWord> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() || line.is_empty() {
        return Vec::new();
    }
    if tokens.len() == line.len() {
        return line
            .iter()
            .zip(&tokens)
            .map(|(w, t)| EditedWord {
                w: (*t).to_owned(),
                start: w.start,
                end: w.end,
            })
            .collect();
    }
    let a = line[0].start;
    let b = line.iter().map(|w| w.end).fold(a, f64::max);
    let total: f64 = tokens.iter().map(|t| weight(t)).sum();
    let mut acc = 0.0;
    let n = tokens.len();
    tokens
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let s = a + (b - a) * acc / total;
            acc += weight(t);
            let e = if i + 1 == n {
                b
            } else {
                a + (b - a) * acc / total
            };
            EditedWord {
                w: (*t).to_owned(),
                start: round3(s),
                end: round3(e).max(round3(s) + 0.001),
            }
        })
        .collect()
}

/// Слова транскрипта `s..=e` как правленые слова.
pub fn from_transcript(words: &[Word], s: usize, e: usize) -> Vec<EditedWord> {
    words
        .get(s..=e.min(words.len().saturating_sub(1)))
        .unwrap_or_default()
        .iter()
        .map(|w| EditedWord {
            w: w.w.clone(),
            start: w.start,
            end: w.end,
        })
        .collect()
}

/// Правленые слова при новых границах: свои внутри `[start; end]` + слова транскрипта на
/// добавленных кусках (вне прежних слов `old`).
pub fn merge_words(
    edited: &[EditedWord],
    transcript: &[Word],
    old: (usize, usize),
    new: (usize, usize),
    bounds: (f64, f64),
) -> Vec<EditedWord> {
    let (start, end) = bounds;
    let mut out: Vec<EditedWord> = edited
        .iter()
        .filter(|w| {
            let mid = (w.start + w.end) / 2.0;
            mid >= start && mid <= end
        })
        .map(|w| EditedWord {
            w: w.w.clone(),
            start: w.start.max(start),
            end: w.end.min(end),
        })
        .filter(|w| w.end > w.start)
        .collect();
    let added = (new.0..=new.1).filter(|&i| i < old.0 || i > old.1);
    out.extend(added.filter_map(|i| transcript.get(i)).map(|w| EditedWord {
        w: w.w.clone(),
        start: w.start,
        end: w.end,
    }));
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// Слова совпадают со словами транскрипта клипа (текст и время).
pub fn same_as_transcript(words: &[EditedWord], transcript: &[Word], s: usize, e: usize) -> bool {
    let tr = from_transcript(transcript, s, e);
    tr.len() == words.len()
        && tr.iter().zip(words).all(|(a, b)| {
            a.w == b.w && (a.start - b.start).abs() < 1e-3 && (a.end - b.end).abs() < 1e-3
        })
}

/// Проверка инварианта `words`: внутри `[start; end]`, по возрастанию, `start < end`, без
/// пустых. Ошибка — по-русски.
pub fn validate(words: &[EditedWord], start: f64, end: f64) -> Result<(), String> {
    let mut prev = f64::NEG_INFINITY;
    for w in words {
        if w.w.trim().is_empty() {
            return Err(m::empty_word(ui_lang()));
        }
        let ordered = w.start.partial_cmp(&w.end) == Some(std::cmp::Ordering::Less);
        if !ordered || w.start < start - 1e-3 || w.end > end + 1e-3 {
            return Err(m::word_outside(ui_lang(), &w.w));
        }
        if w.start < prev - 1e-3 {
            return Err(m::words_out_of_order(ui_lang()));
        }
        prev = w.start;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ew(spec: &[(&str, f64, f64)]) -> Vec<EditedWord> {
        spec.iter()
            .map(|&(w, s, e)| EditedWord {
                w: w.into(),
                start: s,
                end: e,
            })
            .collect()
    }

    fn tr(spec: &[(&str, f64, f64)]) -> Vec<Word> {
        spec.iter()
            .enumerate()
            .map(|(i, &(w, s, e))| Word {
                i,
                w: w.into(),
                start: s,
                end: e,
                p: 0.9,
            })
            .collect()
    }

    #[test]
    fn same_word_count_keeps_times() {
        let line = ew(&[
            ("сплетни", 1.0, 1.5),
            ("это", 1.6, 1.8),
            ("плохо.", 1.9, 2.4),
        ]);
        let out = redistribute(&line, "Сплетни  — плохо!");
        assert_eq!(
            out.iter().map(|w| w.w.as_str()).collect::<Vec<_>>(),
            ["Сплетни", "—", "плохо!"]
        );
        for (a, b) in out.iter().zip(&line) {
            assert_eq!((a.start, a.end), (b.start, b.end));
        }
    }

    #[test]
    fn more_or_fewer_words_spread_by_length() {
        let line = ew(&[("abcd", 2.0, 2.4), ("ef", 2.5, 3.0)]);
        // Больше слов: «ab cd ef» — длины 2+2+2 → по трети промежутка 2,0–3,0.
        let out = redistribute(&line, "ab cd ef");
        assert_eq!(out.len(), 3);
        assert_eq!((out[0].start, out[0].end), (2.0, 2.333));
        assert_eq!((out[1].start, out[1].end), (2.333, 2.667));
        assert_eq!((out[2].start, out[2].end), (2.667, 3.0));
        // Меньше слов: одно слово занимает весь промежуток.
        let out = redistribute(&line, "всё");
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].start, out[0].end), (2.0, 3.0));
        // Пустая строка — слова убираются.
        assert!(redistribute(&line, "   ").is_empty());
        // Знак отдельно — короткое, но не нулевое слово.
        let out = redistribute(&line, "да , нет");
        assert!(out.iter().all(|w| w.end > w.start));
        assert!(out[1].end - out[1].start < out[2].end - out[2].start);
    }

    #[test]
    fn merge_keeps_edits_inside_and_adds_transcript_outside() {
        let t = tr(&[
            ("a", 0.0, 0.4),
            ("b", 0.5, 0.9),
            ("c", 1.0, 1.4),
            ("d", 1.5, 1.9),
            ("e", 2.0, 2.4),
        ]);
        let edited = ew(&[("B!", 0.5, 0.9), ("C!", 1.0, 1.4), ("D!", 1.5, 1.9)]);
        // Расширили в обе стороны: a и e из транскрипта.
        let m = merge_words(&edited, &t, (1, 3), (0, 4), (0.0, 2.7));
        assert_eq!(
            m.iter().map(|w| w.w.as_str()).collect::<Vec<_>>(),
            ["a", "B!", "C!", "D!", "e"]
        );
        // Сузили: остаётся правка внутри.
        let m = merge_words(&edited, &t, (1, 3), (2, 3), (0.95, 2.2));
        assert_eq!(
            m.iter().map(|w| w.w.as_str()).collect::<Vec<_>>(),
            ["C!", "D!"]
        );
        assert!(validate(&m, 0.95, 2.2).is_ok());
    }

    #[test]
    fn same_and_validate() {
        let t = tr(&[("a", 0.0, 0.4), ("b", 0.5, 0.9)]);
        assert!(same_as_transcript(&from_transcript(&t, 0, 1), &t, 0, 1));
        assert!(!same_as_transcript(
            &ew(&[("a", 0.0, 0.4), ("B", 0.5, 0.9)]),
            &t,
            0,
            1
        ));
        assert!(validate(&ew(&[("x", 1.0, 0.9)]), 0.0, 2.0).is_err());
        assert!(validate(&ew(&[("x", 1.0, 1.2), ("y", 0.5, 0.6)]), 0.0, 2.0).is_err());
        assert!(validate(&ew(&[("x", 3.0, 3.2)]), 0.0, 2.0).is_err());
        assert!(validate(&ew(&[(" ", 1.0, 1.2)]), 0.0, 2.0).is_err());
    }
}
