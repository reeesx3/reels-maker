//! Этап `highlights`: `transcript.json` → выбор моментов (Gemini → Groq → эвристика) →
//! `clips.json`.

// TODO(этап 4): убрать, когда оркестратор начнёт пользоваться модулями.
#![allow(dead_code)]

pub mod boundaries;
pub mod chunk;
pub mod heuristic;
pub mod params;
pub mod prompt;
pub mod providers;
pub mod schema;
pub mod select;

#[cfg(test)]
mod tests;

use params::{ClipSpan, HighlightParams};
use select::{Candidate, Clip, ClipProvider, ClipStatus, SelectOutcome};

use crate::pipeline::transcribe::words::Word;

/// Итоговый отбор: кандидаты моделей → [`select::select`]; если не осталось ни одного
/// клипа — эвристика; если и она ничего не дала — любое окно речи нужной длины.
/// Второе значение — пришлось ли откатиться на эвристику.
///
/// Пустой результат — только если в транскрипте нет фрагмента речи длиной `minSec`.
pub fn choose_clips(
    cands: Vec<Candidate>,
    words: &[Word],
    duration: f64,
    span: ClipSpan,
    count: usize,
    p: &HighlightParams,
) -> (SelectOutcome, bool) {
    let had_cands = !cands.is_empty();
    let out = select::select(cands, words, duration, span, count, p);
    if !out.clips.is_empty() {
        return (out, false);
    }
    let mut log = out.log;
    if had_cands {
        log.push("ни один клип от AI не прошёл отбор — выбираем автоматически".into());
    }
    let heur = heuristic::heuristic_candidates(words, duration, span, count, p);
    let out2 = select::select(heur, words, duration, span, count, p);
    log.extend(out2.log);
    if !out2.clips.is_empty() {
        return (
            SelectOutcome {
                clips: out2.clips,
                log,
            },
            true,
        );
    }
    let Some((s, e)) = select::any_window(words, duration, span, p) else {
        return (
            SelectOutcome {
                clips: Vec::new(),
                log,
            },
            true,
        );
    };
    let (start, end) = boundaries::pad(words, s, e, duration, p);
    log.push(format!("взято первое окно речи нужной длины: [{s}..{e}]"));
    let clip = Clip {
        id: "c01".into(),
        start_word: s,
        end_word: e,
        start,
        end,
        title: schema::truncate_chars(&schema::first_words(words, s, e, 6), p.title_max_chars),
        hook: schema::truncate_chars(&schema::first_words(words, s, e, 20), p.hook_max_chars),
        score: 30,
        reason: "Выбрано автоматически, без AI: первый подходящий фрагмент речи".into(),
        provider: ClipProvider::Heuristic,
        status: ClipStatus::Candidate,
    };
    (
        SelectOutcome {
            clips: vec![clip],
            log,
        },
        true,
    )
}
