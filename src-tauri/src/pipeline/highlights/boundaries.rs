//! Границы в транскрипте и привязка к ним выбора модели (чистые функции).
//!
//! - Конец предложения — слово кончается на `. ! ? …` (после знака могут идти `»`, `"`,
//!   `)` и т. п.).
//! - Граница фразы — конец предложения или пауза после слова ≥ `phrase_pause`.
//! - Слабая граница — запятая / точка с запятой + пауза ≥ `weak_pause`.
//!
//! Длительность клипа везде считается с отступами ([`pad`]): итоговые `end − start`
//! лежат в `[minSec, maxSec]`.

use super::params::{ClipSpan, HighlightParams};
use crate::pipeline::transcribe::words::Word;

/// Закрывающие кавычки и скобки, которые могут стоять после знака конца предложения.
const CLOSERS: &[char] = &['»', '"', '“', '”', '\'', '’', ')', ']', '}', '>'];

/// Слова-паразиты, которые всегда срезаются в начале клипа.
const FILLERS: &[&str] = &[
    "ну", "эм", "э", "ээ", "эээ", "м", "мм", "ммм", "um", "uh", "uhm", "erm", "er", "hmm",
];

/// Связки, которые срезаются, только если за ними запятая или другой паразит: «Так,
/// давайте…», «Ну вот, это…», «So, …» — да; «Вот три правила», «Так мы решили» — нет.
const WEAK_FILLERS: &[&str] = &["вот", "так", "so", "well"];

/// Вводные связки из двух слов, которые срезаются в начале клипа.
const LEADING_PAIRS: &[(&str, &str)] = &[
    ("то", "есть"),
    ("так", "сказать"),
    ("в", "общем"),
    ("you", "know"),
];

fn strip_closers(w: &str) -> &str {
    w.trim_end_matches(|c: char| CLOSERS.contains(&c) || c.is_whitespace())
}

/// Слово кончает предложение.
pub fn is_sentence_end(w: &str) -> bool {
    matches!(
        strip_closers(w).chars().next_back(),
        Some('.' | '!' | '?' | '…')
    )
}

fn ends_with_comma(w: &str) -> bool {
    matches!(strip_closers(w).chars().next_back(), Some(',' | ';'))
}

/// Нормальная форма слова: нижний регистр, без пунктуации по краям.
pub fn normalize(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

pub fn is_filler(w: &str) -> bool {
    let n = normalize(w);
    FILLERS.contains(&n.as_str())
}

fn is_weak_filler(w: &str) -> bool {
    WEAK_FILLERS.contains(&normalize(w).as_str())
}

/// Слово `i` — паразит в начале клипа (с учётом соседа для слабых связок).
pub fn leading_filler_at(words: &[Word], i: usize) -> bool {
    let w = &words[i].w;
    if is_filler(w) {
        return true;
    }
    let n = normalize(w);
    if !WEAK_FILLERS.contains(&n.as_str()) {
        return false;
    }
    ends_with_comma(w)
        || strip_closers(w).ends_with(['—', '-', ':'])
        || words.get(i + 1).is_some_and(|next| {
            is_filler(&next.w) || WEAK_FILLERS.contains(&normalize(&next.w).as_str())
        })
}

/// Пауза после слова `i` (после последнего — бесконечность).
pub fn pause_after(words: &[Word], i: usize) -> f64 {
    match words.get(i + 1) {
        Some(next) => next.start - words[i].end,
        None => f64::INFINITY,
    }
}

/// Граница предложения после слова `i` (или конец транскрипта).
pub fn sentence_end_at(words: &[Word], i: usize) -> bool {
    i + 1 >= words.len() || is_sentence_end(&words[i].w)
}

/// Граница фразы после слова `i`: конец предложения или пауза.
pub fn phrase_end_at(words: &[Word], i: usize, p: &HighlightParams) -> bool {
    sentence_end_at(words, i) || pause_after(words, i) >= p.phrase_pause
}

/// Слабая граница после слова `i`.
pub fn weak_end_at(words: &[Word], i: usize, p: &HighlightParams) -> bool {
    ends_with_comma(&words[i].w) && pause_after(words, i) >= p.weak_pause
}

pub fn sentence_start_at(words: &[Word], j: usize) -> bool {
    j == 0 || sentence_end_at(words, j - 1)
}

pub fn phrase_start_at(words: &[Word], j: usize, p: &HighlightParams) -> bool {
    j == 0 || phrase_end_at(words, j - 1, p)
}

/// Время начала и конца клипа с отступами.
///
/// `start = words[s].start − pad_start`, но не раньше `words[s−1].end`; `end =
/// words[e].end + pad_end`, но не позже `words[e+1].start`. При сплошной речи (зазор <
/// `tight_gap`) — середина зазора. `start ≥ 0`, `end ≤ duration`.
pub fn pad(words: &[Word], s: usize, e: usize, duration: f64, p: &HighlightParams) -> (f64, f64) {
    let ws = &words[s];
    let mut start = ws.start - p.pad_start;
    // Нижняя граница начала: конец предыдущего слова (или 0).
    let mut start_lo = 0.0_f64;
    if s > 0 {
        let prev_end = words[s - 1].end;
        let gap = ws.start - prev_end;
        if gap < 0.0 {
            start = ws.start;
        } else {
            start_lo = prev_end;
            if gap < p.tight_gap {
                start = (prev_end + ws.start) / 2.0;
            } else {
                start = start.max(prev_end);
            }
        }
    }
    let start_lo = start_lo.min(ws.start);
    let start = start.max(0.0).min(ws.start);

    let we = &words[e];
    let mut end = we.end + p.pad_end;
    // Верхняя граница конца: начало следующего слова и конец видео.
    let mut end_hi = duration.max(we.end);
    if let Some(next) = words.get(e + 1) {
        let gap = next.start - we.end;
        if gap < 0.0 {
            end = we.end;
        } else {
            end_hi = end_hi.min(next.start);
            if gap < p.tight_gap {
                end = (we.end + next.start) / 2.0;
            } else {
                end = end.min(next.start);
            }
        }
    }
    let end = end.min(end_hi).max(we.end);
    // Округление до тысячных не должно вывести за границы.
    (
        round3(start).clamp(start_lo, ws.start),
        round3(end).clamp(we.end, end_hi),
    )
}

/// До тысячных: в JSON не тянутся хвосты вроде `12.299999999`.
pub fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Длительность клипа `s..=e` с отступами.
pub fn padded_len(words: &[Word], s: usize, e: usize, duration: f64, p: &HighlightParams) -> f64 {
    let (a, b) = pad(words, s, e, duration, p);
    b - a
}

/// Длительность в рамках (с отступами).
pub fn fits(
    words: &[Word],
    s: usize,
    e: usize,
    duration: f64,
    span: ClipSpan,
    p: &HighlightParams,
) -> bool {
    if e < s || e >= words.len() {
        return false;
    }
    let len = padded_len(words, s, e, duration, p);
    len >= span.min_sec - 1e-9 && len <= span.max_sec + 1e-9
}

/// Ближайший к `t` индекс среди подходящих (по |Δt|; при равенстве — более ранний).
fn nearest(
    range: impl Iterator<Item = usize>,
    t: f64,
    time_of: impl Fn(usize) -> f64,
    ok: impl Fn(usize) -> bool,
) -> Option<usize> {
    nearest_cost(range, |i| (time_of(i) - t).abs(), ok)
}

/// Индекс с наименьшей стоимостью среди подходящих (при равенстве — более ранний).
fn nearest_cost(
    range: impl Iterator<Item = usize>,
    cost: impl Fn(usize) -> f64,
    ok: impl Fn(usize) -> bool,
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for i in range {
        if !ok(i) {
            continue;
        }
        let d = cost(i);
        if best.is_none_or(|(_, bd)| d < bd - 1e-9) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

/// Привязать начало: ближайшее начало предложения в окне `start_window` от выбора
/// модели, иначе ближайшее начало предложения не дальше `start_back_extra` назад, иначе
/// начало фразы, иначе как есть.
pub fn snap_start(words: &[Word], s: usize, limit_end: usize, p: &HighlightParams) -> usize {
    let t = words[s].start;
    let (lo, hi) = (t + p.start_window.0, t + p.start_window.1);
    let in_window = |j: usize| words[j].start >= lo - 1e-9 && words[j].start <= hi + 1e-9;
    let range = || 0..=limit_end.min(words.len() - 1);
    let gap_before = |j: usize| {
        if j == 0 {
            f64::INFINITY
        } else {
            words[j].start - words[j - 1].end
        }
    };
    nearest_cost(
        range(),
        |j| {
            (words[j].start - t).abs()
                + if gap_before(j) < p.prefer_gap {
                    p.no_gap_penalty
                } else {
                    0.0
                }
        },
        |j| in_window(j) && sentence_start_at(words, j),
    )
    .or_else(|| {
        (0..s)
            .rev()
            .take_while(|&j| words[j].start >= t - p.start_back_extra - 1e-9)
            .find(|&j| sentence_start_at(words, j))
    })
    .or_else(|| {
        nearest(
            range(),
            t,
            |j| words[j].start,
            |j| in_window(j) && phrase_start_at(words, j, p),
        )
    })
    .unwrap_or(s)
}

/// Привязать конец: ближайший конец предложения в окне `end_window`, иначе граница фразы.
pub fn snap_end(words: &[Word], e: usize, from: usize, p: &HighlightParams) -> usize {
    let t = words[e].end;
    let (lo, hi) = (t + p.end_window.0, t + p.end_window.1);
    let in_window = |k: usize| words[k].end >= lo - 1e-9 && words[k].end <= hi + 1e-9;
    let range = || from..words.len();
    nearest_cost(
        range(),
        |k| {
            (words[k].end - t).abs()
                + if pause_after(words, k) < p.prefer_gap {
                    p.no_gap_penalty
                } else {
                    0.0
                }
        },
        |k| in_window(k) && sentence_end_at(words, k),
    )
    .or_else(|| {
        nearest(
            range(),
            t,
            |k| words[k].end,
            |k| in_window(k) && phrase_end_at(words, k, p),
        )
    })
    .unwrap_or(e)
}

/// Почему клип не удалось привязать.
#[derive(Debug, Clone, PartialEq)]
pub enum SnapReject {
    /// Не удалось уложить в [minSec, maxSec].
    Duration { len: f64 },
}

impl std::fmt::Display for SnapReject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Duration { len } => {
                write!(f, "длительность {len:.1} с не укладывается в рамки")
            }
        }
    }
}

/// Привязка выбора модели `(s, e)` к границам и рамкам длительности.
///
/// 1. Начало и конец — к ближайшим границам предложений ([`snap_start`], [`snap_end`]).
/// 2. Длиннее `maxSec` → конец назад: последний конец предложения с длительностью ≤
///    `maxSec`, затем граница фразы, затем слабая граница, в крайнем случае — стык слов
///    с самой длинной паузой.
/// 3. Короче `minSec` → конец вперёд до следующих концов предложений (≤ `maxSec`), затем
///    границы фраз, потом начало назад; не вышло — клип отбрасывается.
/// 4. Ведущие паразиты и связки срезаются, если клип всё ещё не короче `minSec`.
pub fn snap_clip(
    words: &[Word],
    s: usize,
    e: usize,
    duration: f64,
    span: ClipSpan,
    p: &HighlightParams,
) -> Result<(usize, usize), SnapReject> {
    let n = words.len();
    if n == 0 || s > e || e >= n {
        return Err(SnapReject::Duration { len: 0.0 });
    }
    let mut s = snap_start(words, s, e, p);
    let mut e = snap_end(words, e, s, p).max(s);
    let len = |s: usize, e: usize| padded_len(words, s, e, duration, p);
    let fits = |s: usize, e: usize| fits(words, s, e, duration, span, p);

    if len(s, e) > span.max_sec + 1e-9 {
        // Последний подходящий конец (по убыванию), по приоритету видов границ.
        let tries: [&dyn Fn(usize) -> bool; 3] = [
            &|k| sentence_end_at(words, k),
            &|k| phrase_end_at(words, k, p),
            &|k| weak_end_at(words, k, p),
        ];
        let found = tries
            .iter()
            .find_map(|ok| (s..e).rev().find(|&k| ok(k) && fits(s, k)));
        e = match found {
            Some(k) => k,
            None => {
                // Стык слов с самой длинной паузой среди укладывающихся в рамки.
                (s..e)
                    .filter(|&k| fits(s, k))
                    .max_by(|&a, &b| {
                        pause_after(words, a)
                            .partial_cmp(&pause_after(words, b))
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(b.cmp(&a))
                    })
                    .ok_or(SnapReject::Duration { len: len(s, e) })?
            }
        };
    }

    if len(s, e) < span.min_sec - 1e-9 {
        let ext = (e + 1..n)
            .find(|&k| sentence_end_at(words, k) && fits(s, k))
            .or_else(|| (e + 1..n).find(|&k| phrase_end_at(words, k, p) && fits(s, k)));
        match ext {
            Some(k) => e = k,
            None => {
                let back = (0..s)
                    .rev()
                    .find(|&j| sentence_start_at(words, j) && fits(j, e))
                    .or_else(|| {
                        (0..s)
                            .rev()
                            .find(|&j| phrase_start_at(words, j, p) && fits(j, e))
                    });
                match back {
                    Some(j) => s = j,
                    None => return Err(SnapReject::Duration { len: len(s, e) }),
                }
            }
        }
    }

    // Паразиты в начале; «так вот», «ну вот» и т. п. срезаются парой.
    let mut pair = false;
    loop {
        // Связки из двух слов: «то есть», «так сказать», «в общем».
        if s + 2 <= e && fits(s + 2, e) {
            let two = (normalize(&words[s].w), normalize(&words[s + 1].w));
            if LEADING_PAIRS
                .iter()
                .any(|(a, b)| *a == two.0 && *b == two.1)
            {
                s += 2;
                pair = false;
                continue;
            }
        }
        if !(s < e && (leading_filler_at(words, s) || pair) && fits(s + 1, e)) {
            break;
        }
        pair = is_weak_filler(&words[s].w)
            && words
                .get(s + 1)
                .is_some_and(|n| is_weak_filler(&n.w) && !ends_with_comma(&words[s].w));
        s += 1;
    }

    if fits(s, e) {
        Ok((s, e))
    } else {
        Err(SnapReject::Duration { len: len(s, e) })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Слова из текста: каждое длится `dur`, между словами `gap`; `|` в тексте — пауза
    /// `long` секунд.
    pub fn words_from(text: &str, dur: f64, gap: f64, long: f64) -> Vec<Word> {
        let mut t = 0.0;
        let mut out = Vec::new();
        for tok in text.split_whitespace() {
            if tok == "|" {
                t += long - gap;
                continue;
            }
            out.push(Word {
                i: out.len(),
                w: tok.into(),
                start: round3(t),
                end: round3(t + dur),
                p: 0.9,
            });
            t += dur + gap;
        }
        out
    }

    fn p() -> HighlightParams {
        HighlightParams::default()
    }

    #[test]
    fn sentence_ends_ru_en_quotes_ellipsis() {
        for w in [
            "конец.",
            "вопрос?",
            "ура!",
            "так…",
            "так...",
            "сказал.»",
            "said.\"",
            "(это).",
            "end?)",
            "«Да!»",
        ] {
            assert!(is_sentence_end(w), "{w}");
        }
        for w in ["слово", "запятая,", "«цитата»", "(скобка)", "e.g", "-"]
        {
            assert!(!is_sentence_end(w), "{w}");
        }
    }

    #[test]
    fn fillers_are_normalized() {
        assert!(is_filler("Ну,"));
        assert!(is_filler("Эм..."));
        assert!(!is_filler("нужно"));
        assert!(!is_filler("solution"));
        let w = words_from(
            "Ну вот, это Вот три правила Так, давайте so we Так вот мы",
            0.3,
            0.1,
            0.0,
        );
        assert!(leading_filler_at(&w, 0)); // Ну
        assert!(leading_filler_at(&w, 1)); // вот,
        assert!(!leading_filler_at(&w, 3)); // Вот три
        assert!(leading_filler_at(&w, 6)); // Так,
        assert!(!leading_filler_at(&w, 8)); // so we
        assert!(leading_filler_at(&w, 10)); // Так вот
        assert!(!leading_filler_at(&w, 11)); // вот мы
    }

    #[test]
    fn phrase_and_weak_boundaries() {
        // 0.3 с слово, 0.1 с зазор; «|» — пауза 0.6 с.
        let w = words_from("один два, | три четыре, пять", 0.3, 0.1, 0.6);
        let p = p();
        assert!(phrase_end_at(&w, 1, &p)); // пауза 0.6
        assert!(weak_end_at(&w, 1, &p));
        assert!(!weak_end_at(&w, 3, &p)); // запятая без паузы
        assert!(phrase_end_at(&w, 4, &p)); // конец транскрипта
        assert!(phrase_start_at(&w, 2, &p));
    }

    #[test]
    fn padding_respects_neighbours_and_tight_speech() {
        let p = p();
        // Зазор 0.5 с: полный отступ.
        let w = words_from("a b c d", 0.4, 0.5, 0.0);
        let (s, e) = pad(&w, 1, 2, 100.0, &p);
        assert_eq!(s, round3(w[1].start - 0.15));
        assert_eq!(e, round3(w[2].end + 0.30));
        // Зазор 0.1 с: упираемся в соседей.
        let w = words_from("a b c d", 0.4, 0.1, 0.0);
        let (s, e) = pad(&w, 1, 2, 100.0, &p);
        assert_eq!(s, w[0].end);
        assert_eq!(e, w[3].start);
        // Сплошная речь (зазор 0.02 с): середина зазора.
        let w = words_from("a b c d", 0.4, 0.02, 0.0);
        let (s, e) = pad(&w, 1, 2, 100.0, &p);
        assert_eq!(s, round3((w[0].end + w[1].start) / 2.0));
        assert_eq!(e, round3((w[2].end + w[3].start) / 2.0));
        // Края видео.
        let (s, e) = pad(&w, 0, 3, w[3].end + 0.1, &p);
        assert_eq!(s, 0.0);
        assert_eq!(e, round3(w[3].end + 0.1));
    }

    /// Текст из предложений по `k` слов: «wN wN … wN.» — каждое слово 0.4 с + 0.1 с.
    fn sentences(n: usize, k: usize) -> Vec<Word> {
        let mut text = String::new();
        for i in 0..n {
            for j in 0..k {
                text.push_str(&format!("s{i}w{j}"));
                text.push_str(if j + 1 == k { ". " } else { " " });
            }
        }
        words_from(&text, 0.4, 0.1, 0.0)
    }

    #[test]
    fn snap_moves_to_nearest_sentence_boundaries() {
        // Предложения по 10 слов = 5 с. Модель выбрала середину предложений.
        let w = sentences(20, 10);
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        let (s, e) = snap_clip(&w, 12, 47, 100.0, span, &p()).unwrap();
        assert!(sentence_start_at(&w, s), "s={s}");
        assert!(sentence_end_at(&w, e), "e={e}");
        assert_eq!(s, 10);
        assert_eq!(e, 49);
    }

    #[test]
    fn snap_trims_too_long_and_extends_too_short() {
        let w = sentences(30, 10);
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        let p = p();
        // 80 слов ≈ 40 с → обрезка до последнего конца предложения ≤ 30 с.
        let (s, e) = snap_clip(&w, 0, 79, 200.0, span, &p).unwrap();
        assert_eq!(s, 0);
        assert!(sentence_end_at(&w, e));
        let len = padded_len(&w, s, e, 200.0, &p);
        assert!((15.0..=30.0).contains(&len), "{len}");
        // 10 слов ≈ 5 с → продление до конца предложения, где ≥ 15 с.
        let (s, e) = snap_clip(&w, 50, 59, 200.0, span, &p).unwrap();
        assert_eq!(s, 50);
        assert_eq!(e, 79);
        // В самом конце продлевать некуда → начало назад.
        let n = w.len();
        let (s, e) = snap_clip(&w, n - 10, n - 1, 200.0, span, &p).unwrap();
        assert_eq!(e, n - 1);
        assert_eq!(s, n - 30);
    }

    #[test]
    fn snap_rejects_impossible() {
        // Всего 8 слов ≈ 4 с.
        let w = sentences(1, 8);
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        assert!(snap_clip(&w, 0, 7, 10.0, span, &p()).is_err());
    }

    #[test]
    fn snap_without_punctuation_uses_longest_pause() {
        // 100 слов без знаков, каждые 7 слов — пауза 0.35 с, у слова 40 — пауза 0.45 с.
        let mut w = words_from(&"x ".repeat(100), 0.4, 0.1, 0.0);
        let mut shift = 0.0;
        for (i, wi) in w.iter_mut().enumerate() {
            wi.start += shift;
            wi.end += shift;
            if i % 7 == 6 {
                shift += 0.25;
            }
            if i == 40 {
                shift += 0.35;
            }
        }
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        let (s, e) = snap_clip(&w, 0, 90, 200.0, span, &p()).unwrap();
        assert_eq!(s, 0);
        assert_eq!(e, 40);
    }

    #[test]
    fn leading_fillers_are_trimmed() {
        let mut text = String::from("Ну вот, так, ");
        for i in 0..40 {
            text.push_str(&format!("w{i} "));
        }
        text.push_str("end.");
        let w = words_from(&text, 0.4, 0.1, 0.0);
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        let (s, _) = snap_clip(&w, 0, w.len() - 1, 100.0, span, &p()).unwrap();
        assert_eq!(w[s].w, "w0");
    }

    #[test]
    fn filler_pair_is_trimmed_together() {
        // «Так вот ничего страшного…» — срезается и «Так», и «вот».
        let mut text = String::from("Конец. Так вот ничего ");
        for i in 0..40 {
            text.push_str(&format!("w{i} "));
        }
        text.push_str("end.");
        let w = words_from(&text, 0.4, 0.2, 0.0);
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        let (s, _) = snap_clip(&w, 1, w.len() - 1, 100.0, span, &p()).unwrap();
        assert_eq!(w[s].w, "ничего");
    }

    #[test]
    fn start_goes_back_to_sentence_start_beyond_window() {
        // Предложение из 14 слов (7 с), модель выбрала слово после паузы в середине.
        let mut text =
            String::from("Конец. Ну то есть у кнопки лайк есть | человек который ее изобрел и ");
        for i in 0..30 {
            text.push_str(&format!("w{i} "));
        }
        text.push_str("end.");
        let w = words_from(&text, 0.4, 0.1, 1.2);
        let s0 = w.iter().position(|x| x.w == "человек").unwrap();
        let span = ClipSpan {
            min_sec: 15.0,
            max_sec: 30.0,
        };
        let (s, _) = snap_clip(&w, s0, w.len() - 1, 100.0, span, &p()).unwrap();
        // Начало предложения «Ну то есть у кнопки…» без «Ну» и «то есть».
        assert_eq!(w[s].w, "у");
    }
}
