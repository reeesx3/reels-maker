//! Локальная эвристика выбора моментов: без сети, детерминированно.
//!
//! Кандидаты — окна «начало предложения → конец предложения» длиной `minSec`–`maxSec`
//! (если предложений нет — по границам фраз, в крайнем случае — любые окна слов).
//! Признаки окна:
//! - плотность речи (слов в секунду относительно медианы по видео);
//! - мало длинных пауз внутри;
//! - хук в первом предложении: вопрос, цифры, короткая первая фраза, слова из словаря;
//! - окно не начинается со связки («и», «но», «а», «потому что», «and», «but»…);
//! - средняя уверенность распознавания `p`;
//! - разнесённость по видео: штраф за близость к уже выбранным.
//!
//! Score — от 30 до [`HighlightParams::heuristic_max_score`] (60): визуально ниже AI.
//! Дальше кандидаты идут в тот же [`super::select::select`].

use super::boundaries::{
    fits, is_sentence_end, normalize, pad, pause_after, phrase_end_at, phrase_start_at,
    sentence_end_at, sentence_start_at,
};
use super::params::{ClipSpan, HighlightParams};
use super::schema::{first_words, truncate_chars};
use super::select::{Candidate, ClipProvider};
use crate::i18n::{Lang, highlights as m};
use crate::pipeline::transcribe::words::Word;

/// Слова-признаки хука (нормальная форма, RU/EN).
const HOOK_WORDS: &[&str] = &[
    "почему",
    "зачем",
    "как",
    "секрет",
    "секреты",
    "никогда",
    "ошибка",
    "ошибки",
    "главное",
    "главная",
    "важно",
    "самое",
    "правда",
    "миф",
    "проблема",
    "представьте",
    "внимание",
    "запомните",
    "лучший",
    "худший",
    "деньги",
    "миллион",
    "why",
    "how",
    "never",
    "secret",
    "secrets",
    "mistake",
    "mistakes",
    "truth",
    "myth",
    "problem",
    "imagine",
    "best",
    "worst",
    "most",
    "money",
    "million",
    "stop",
];

/// Связки, с которых клип начинаться не должен (одно или два слова).
const CONNECTORS: &[&str] = &[
    "и",
    "но",
    "а",
    "или",
    "потому",
    "поэтому",
    "также",
    "тоже",
    "and",
    "but",
    "because",
    "or",
    "also",
    "so",
    "then",
];
const CONNECTORS2: &[(&str, &str)] = &[
    ("так", "вот"),
    ("потому", "что"),
    ("и", "вот"),
    ("а", "вот"),
    ("and", "then"),
];

/// Длинная пауза внутри окна.
const LONG_PAUSE: f64 = 1.0;
/// Окно разнесённости: ближе этого к выбранному — штраф.
const SPREAD_SEC: f64 = 90.0;
/// Сколько кандидатов отдавать в отбор на один нужный клип.
const CANDIDATES_PER_CLIP: usize = 3;

#[derive(Debug, Clone)]
struct Window {
    s: usize,
    e: usize,
    start: f64,
    end: f64,
    /// 0–1.
    quality: f64,
    /// Признаки окна (текст — на языке задачи, см. `i18n::highlights::trait_*`).
    traits: Vec<fn(Lang) -> &'static str>,
}

/// Медиана скорости речи (слов в секунду) по строкам-предложениям.
fn median_rate(words: &[Word], p: &HighlightParams) -> f64 {
    let mut rates = Vec::new();
    let mut first = 0;
    for i in 0..words.len() {
        if phrase_end_at(words, i, p) || i + 1 - first >= p.line_max_words {
            let dur = words[i].end - words[first].start;
            if dur > 0.3 {
                rates.push((i + 1 - first) as f64 / dur);
            }
            first = i + 1;
        }
    }
    if rates.is_empty() {
        return 2.5;
    }
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    rates[rates.len() / 2]
}

fn starts_with_connector(words: &[Word], s: usize, e: usize) -> bool {
    let a = normalize(&words[s].w);
    if CONNECTORS.contains(&a.as_str()) {
        return true;
    }
    if s < e {
        let b = normalize(&words[s + 1].w);
        return CONNECTORS2.iter().any(|(x, y)| *x == a && *y == b);
    }
    false
}

/// Конец первого предложения окна.
fn first_sentence_end(words: &[Word], s: usize, e: usize) -> usize {
    (s..=e).find(|&k| sentence_end_at(words, k)).unwrap_or(e)
}

fn evaluate(
    words: &[Word],
    s: usize,
    e: usize,
    duration: f64,
    rate_median: f64,
    p: &HighlightParams,
) -> Window {
    let (start, end) = pad(words, s, e, duration, p);
    let n = e + 1 - s;
    let speech = words[e].end - words[s].start;
    let mut traits: Vec<fn(Lang) -> &'static str> = Vec::new();

    let rate = n as f64 / speech.max(0.1);
    let f_density = ((rate / rate_median.max(0.1) - 0.7) / 0.6).clamp(0.0, 1.0);
    if f_density > 0.7 {
        traits.push(m::trait_dense);
    }

    let long_pauses = (s..e)
        .filter(|&k| pause_after(words, k) >= LONG_PAUSE)
        .count();
    let f_pause = (1.0 - long_pauses as f64 * 0.34).max(0.0);
    if long_pauses == 0 {
        traits.push(m::trait_no_pauses);
    }

    let fe = first_sentence_end(words, s, e);
    let first = &words[s..=fe];
    let mut f_hook: f64 = 0.0;
    if is_question(&words[fe].w) {
        f_hook += 0.45;
        traits.push(m::trait_question);
    }
    if first
        .iter()
        .any(|w| w.w.chars().any(|c| c.is_ascii_digit()))
    {
        f_hook += 0.3;
        traits.push(m::trait_numbers);
    }
    if first.len() <= 8 && fe < e {
        f_hook += 0.2;
        traits.push(m::trait_short_first);
    }
    if first
        .iter()
        .any(|w| HOOK_WORDS.contains(&normalize(&w.w).as_str()))
    {
        f_hook += 0.35;
        traits.push(m::trait_hook_words);
    }
    let f_hook = f_hook.min(1.0);

    let connector = starts_with_connector(words, s, e);
    let f_start = if connector { 0.0 } else { 1.0 };

    let f_conf = words[s..=e].iter().map(|w| w.p).sum::<f64>() / n as f64;

    let quality = 0.30 * f_hook
        + 0.25 * f_density
        + 0.15 * f_pause
        + 0.15 * f_conf.clamp(0.0, 1.0)
        + 0.15 * f_start;
    Window {
        s,
        e,
        start,
        end,
        quality,
        traits,
    }
}

fn is_question(w: &str) -> bool {
    is_sentence_end(w) && w.contains('?')
}

/// Все окна-кандидаты: по предложениям, иначе по фразам, иначе по словам.
fn windows(
    words: &[Word],
    duration: f64,
    span: ClipSpan,
    p: &HighlightParams,
) -> Vec<(usize, usize)> {
    let n = words.len();
    let by = |is_start: &dyn Fn(usize) -> bool, is_end: &dyn Fn(usize) -> bool| {
        let mut out = Vec::new();
        for s in (0..n).filter(|&s| is_start(s)) {
            for e in s..n {
                if !is_end(e) {
                    continue;
                }
                let (a, b) = pad(words, s, e, duration, p);
                if b - a > span.max_sec + 1e-9 {
                    break;
                }
                if fits(words, s, e, duration, span, p) {
                    out.push((s, e));
                }
            }
        }
        out
    };
    let w = by(&|s| sentence_start_at(words, s), &|e| {
        sentence_end_at(words, e)
    });
    if !w.is_empty() {
        return w;
    }
    let w = by(&|s| phrase_start_at(words, s, p), &|e| {
        phrase_end_at(words, e, p)
    });
    if !w.is_empty() {
        return w;
    }
    // Любые окна: для каждого начала — первый конец, дающий minSec.
    let mut out = Vec::new();
    let mut e = 0;
    for s in 0..n {
        e = e.max(s);
        while e < n && !fits(words, s, e, duration, span, p) {
            let (a, b) = pad(words, s, e, duration, p);
            if b - a > span.max_sec {
                break;
            }
            e += 1;
        }
        if e >= n {
            break;
        }
        if fits(words, s, e, duration, span, p) {
            out.push((s, e));
        }
    }
    out
}

/// Кандидаты эвристики (до `count × 3`), уже разнесённые по видео.
pub fn heuristic_candidates(
    words: &[Word],
    duration: f64,
    span: ClipSpan,
    count: usize,
    p: &HighlightParams,
    l: Lang,
) -> Vec<Candidate> {
    if words.is_empty() || count == 0 {
        return Vec::new();
    }
    let rate = median_rate(words, p);
    let mut pool: Vec<Window> = windows(words, duration, span, p)
        .into_iter()
        .map(|(s, e)| evaluate(words, s, e, duration, rate, p))
        .collect();

    let mut picked: Vec<Window> = Vec::new();
    let limit = count * CANDIDATES_PER_CLIP;
    while picked.len() < limit && !pool.is_empty() {
        // Штраф за близость к выбранным; пересекающиеся с выбранными — вне игры.
        let mut best: Option<(usize, f64)> = None;
        for (i, w) in pool.iter().enumerate() {
            let mut q = w.quality;
            let mut blocked = false;
            for pk in &picked {
                if w.start < pk.end && pk.start < w.end {
                    blocked = true;
                    break;
                }
                let dist = if w.start >= pk.end {
                    w.start - pk.end
                } else {
                    pk.start - w.end
                };
                if dist < SPREAD_SEC {
                    q *= 0.6 + 0.4 * dist / SPREAD_SEC;
                }
            }
            if blocked {
                continue;
            }
            if best.is_none_or(|(_, bq)| q > bq + 1e-12) {
                best = Some((i, q));
            }
        }
        let Some((i, _)) = best else { break };
        picked.push(pool.remove(i));
    }

    let max = p.heuristic_max_score.max(30);
    picked
        .into_iter()
        .map(|w| {
            let score = (30.0 + (max - 30) as f64 * w.quality).round() as u32;
            let fe = first_sentence_end(words, w.s, w.e);
            let traits = if w.traits.is_empty() {
                m::trait_complete(l).to_owned()
            } else {
                w.traits.iter().map(|t| t(l)).collect::<Vec<_>>().join(", ")
            };
            Candidate {
                start_word: w.s,
                end_word: w.e,
                title: truncate_chars(&first_words(words, w.s, w.e, 6), p.title_max_chars),
                hook: truncate_chars(&first_words(words, w.s, fe, 40), p.hook_max_chars),
                score: score.min(max),
                reason: truncate_chars(&m::auto_reason(l, &traits), p.reason_max_chars),
                provider: ClipProvider::Heuristic,
                chunk: 0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::boundaries::tests::words_from;
    use super::super::select::tests::{SPAN, sentences};
    use super::super::select::{check_invariants, select};
    use super::*;

    #[test]
    fn heuristic_is_deterministic_and_valid() {
        let p = HighlightParams::default();
        let w = sentences(120); // 10 мин
        let dur = w.last().unwrap().end + 0.5;
        let a = heuristic_candidates(&w, dur, SPAN, 5, &p, Lang::Ru);
        let b = heuristic_candidates(&w, dur, SPAN, 5, &p, Lang::Ru);
        assert_eq!(a, b);
        assert!(!a.is_empty());
        assert!(a.iter().all(|c| c.score <= 60 && c.score >= 30));
        assert!(a.iter().all(|c| c.provider == ClipProvider::Heuristic));
        assert!(
            a.iter()
                .all(|c| c.reason.starts_with("Выбрано автоматически, без AI"))
        );
        let out = select(a, &w, dur, SPAN, 5, &p);
        assert!(!out.clips.is_empty());
        assert!(check_invariants(&out.clips, &w, dur, SPAN).is_empty());
    }

    #[test]
    fn hook_question_and_connector_affect_score() {
        let p = HighlightParams::default();
        // Вопрос в начале против связки «И» в начале — одинаковой длины.
        let mut a = String::from("Почему мы ошибаемся? ");
        let mut b = String::from("И мы тогда пошли. ");
        for i in 0..36 {
            a.push_str(&format!("x{i} "));
            b.push_str(&format!("x{i} "));
        }
        a.push_str("конец.");
        b.push_str("конец.");
        let wa = words_from(&a, 0.4, 0.1, 0.0);
        let wb = words_from(&b, 0.4, 0.1, 0.0);
        let ca = heuristic_candidates(&wa, 100.0, SPAN, 1, &p, Lang::Ru);
        let cb = heuristic_candidates(&wb, 100.0, SPAN, 1, &p, Lang::Ru);
        assert!(
            ca[0].score > cb[0].score,
            "{} vs {}",
            ca[0].score,
            cb[0].score
        );
        assert!(ca[0].reason.contains("вопрос"));
    }

    #[test]
    fn works_without_punctuation() {
        let p = HighlightParams::default();
        let w = words_from(&"слово ".repeat(200), 0.4, 0.1, 0.0);
        let c = heuristic_candidates(&w, 101.0, SPAN, 3, &p, Lang::Ru);
        assert!(!c.is_empty());
    }

    #[test]
    fn spreads_over_video() {
        let p = HighlightParams::default();
        let w = sentences(240); // 20 мин
        let dur = w.last().unwrap().end + 0.5;
        let c = heuristic_candidates(&w, dur, SPAN, 5, &p, Lang::Ru);
        let out = select(c, &w, dur, SPAN, 5, &p);
        let mut starts: Vec<f64> = out.clips.iter().map(|c| c.start).collect();
        starts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        // Одинаковые окна → разнесённость решает: клипы не кучкуются.
        for pair in starts.windows(2) {
            assert!(pair[1] - pair[0] >= 30.0, "{starts:?}");
        }
    }
}
