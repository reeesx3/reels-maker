//! Ответ Groq (`verbose_json`, `word` + `segment`) → слова `transcript.json`.
//!
//! Что показал прототип (TTS EN/RU, TED, TEDx — `Claude outputs/stage-10-settings/proto/`):
//! - пунктуация уже в `words[].word` (`dog.`, `Привет,`, `тайм-коды`, `It's`); отдельные `—`
//!   приклеиваются к предыдущему слову через пробел — как у локального пути (`"b —"`);
//! - `language` — английское название (`"English"`) → код через `languages::code_for`;
//! - слова идут встык: начало слова = конец предыдущего. На синтезированной речи такие
//!   начала раньше эталона на ~0,09 с; полная поправка — подгонка под TTS (на живой речи
//!   начала Groq совпадают с локальными), поэтому половинная: `+min(0,04 с; ½ длины слова)`
//!   (согласовано);
//! - `avg_logprob` и `compression_ratio` у Groq общие на 30-секундное окно, `no_speech_prob`
//!   всегда 0 → `p = exp(avg_logprob) × (1 − no_speech_prob)` сегмента: та же шкала
//!   «вероятность токена», что у локального пути, только грубее (медиана 0,84–0,90 против
//!   0,98–0,99);
//! - «галлюцинации»: тот же фильтр сегментов, что у локального пути, + сегменты из 1–3 слов,
//!   где слово тянется дольше 2,5 с (`Reviewer Gopal` на музыкальной заставке TED: слово
//!   3,4 с), + слова за концом аудио (`Продолжение следует...` на 51–81 с при 55 с аудио).

use serde::Deserialize;

use crate::pipeline::transcribe::filter::{FilterReport, filter_segments};
use crate::pipeline::transcribe::words::{RawOffsets, RawSegment, Word};

/// Поправка начала слова «встык».
pub const CONTIGUOUS_SHIFT_SEC: f64 = 0.04;
/// Слово короче не бывает.
const MIN_WORD_SEC: f64 = 0.02;
/// Слово длиннее — признак выдумки на тишине или музыке (если в сегменте мало слов).
const STRETCHED_WORD_SEC: f64 = 2.5;
const STRETCHED_MAX_WORDS: usize = 3;
/// Пороги whisper для сегментов «не речь» и зацикливания.
const NO_SPEECH_PROB: f64 = 0.6;
const LOW_LOGPROB: f64 = -1.0;
const MAX_COMPRESSION: f64 = 2.4;
/// `p` по умолчанию, если у сегмента нет `avg_logprob`.
const DEFAULT_P: f64 = 0.8;

#[derive(Debug, Clone, Deserialize)]
pub struct Response {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub words: Vec<RespWord>,
    #[serde(default)]
    pub segments: Vec<RespSegment>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RespWord {
    pub word: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RespSegment {
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub avg_logprob: Option<f64>,
    #[serde(default)]
    pub no_speech_prob: Option<f64>,
    #[serde(default)]
    pub compression_ratio: Option<f64>,
}

pub fn parse_response(text: &str) -> Result<Response, String> {
    let r: Response = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    if r.words.is_empty() && !r.segments.is_empty() {
        return Err("no words[] in the response (word timestamps missing)".into());
    }
    Ok(r)
}

/// Слово части (время — от начала части).
#[derive(Debug, Clone, PartialEq)]
pub struct PartWord {
    pub w: String,
    pub start: f64,
    pub end: f64,
    pub p: f64,
}

/// Итог разбора части.
#[derive(Debug, Clone, Default)]
pub struct PartWords {
    pub words: Vec<PartWord>,
    pub language: Option<String>,
    /// Удалённые сегменты (фильтр «галлюцинаций» и наши правила) — для `job.log`.
    pub filter: FilterReport,
    /// Слов отброшено за концом аудио.
    pub beyond_end: usize,
    /// Слов поправлено «встык».
    pub shifted: usize,
}

fn seg_p(s: &RespSegment) -> f64 {
    let base = s.avg_logprob.map_or(DEFAULT_P, f64::exp);
    (base * (1.0 - s.no_speech_prob.unwrap_or(0.0))).clamp(0.0, 1.0)
}

/// Индекс сегмента слова: содержит середину слова, иначе ближайший.
fn seg_of(segs: &[RespSegment], start: f64, end: f64) -> Option<usize> {
    let mid = (start + end) / 2.0;
    segs.iter()
        .position(|s| s.start - 0.05 <= mid && mid <= s.end + 0.05)
        .or_else(|| {
            segs.iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    let da = (a.start - mid).abs().min((a.end - mid).abs());
                    let db = (b.start - mid).abs().min((b.end - mid).abs());
                    da.total_cmp(&db)
                })
                .map(|(i, _)| i)
        })
}

/// Разобрать одну часть: `len` — её длина, с.
pub fn part_words(r: &Response, len: f64) -> PartWords {
    let mut out = PartWords {
        language: r.language.clone(),
        ..PartWords::default()
    };
    // Слова по сегментам.
    let seg_idx: Vec<Option<usize>> = r
        .words
        .iter()
        .map(|w| seg_of(&r.segments, w.start, w.end))
        .collect();
    let mut removed = vec![false; r.segments.len()];

    // 1. Фильтр локального пути (известные фразы, пометки, повторы).
    let raw: Vec<RawSegment> = r
        .segments
        .iter()
        .map(|s| RawSegment {
            offsets: RawOffsets {
                from: (s.start * 1000.0).round() as i64,
                to: (s.end * 1000.0).round() as i64,
            },
            text: s.text.clone(),
            tokens: Vec::new(),
        })
        .collect();
    let (_, report) = filter_segments(&raw);
    for (_, text, s, e) in &report.removed {
        if let Some(i) = r.segments.iter().enumerate().position(|(i, seg)| {
            !removed[i]
                && seg.text == *text
                && (seg.start - s).abs() < 0.01
                && (seg.end - e).abs() < 0.01
        }) {
            removed[i] = true;
        }
    }
    out.filter = report;

    // 2. Правила по метрикам сегмента и растянутым словам.
    for (i, s) in r.segments.iter().enumerate() {
        if removed[i] {
            continue;
        }
        let why = if s.no_speech_prob.unwrap_or(0.0) > NO_SPEECH_PROB
            && s.avg_logprob.unwrap_or(0.0) < LOW_LOGPROB
        {
            Some("no speech (no_speech_prob)")
        } else if s.compression_ratio.unwrap_or(0.0) > MAX_COMPRESSION {
            Some("repetitive (compression_ratio)")
        } else {
            let words: Vec<&RespWord> = r
                .words
                .iter()
                .zip(&seg_idx)
                .filter(|(_, si)| **si == Some(i))
                .map(|(w, _)| w)
                .collect();
            (!words.is_empty()
                && words.len() <= STRETCHED_MAX_WORDS
                && words.iter().any(|w| w.end - w.start > STRETCHED_WORD_SEC))
            .then_some("stretched word on silence or music")
        };
        if let Some(why) = why {
            removed[i] = true;
            out.filter
                .removed
                .push((why.into(), s.text.clone(), s.start, s.end));
        }
    }

    // 3. Слова.
    for (w, si) in r.words.iter().zip(&seg_idx) {
        if si.is_some_and(|i| removed[i]) {
            continue;
        }
        let text = w.word.trim();
        if text.is_empty() {
            continue;
        }
        if !w.start.is_finite() || !w.end.is_finite() || w.start >= len {
            out.beyond_end += 1;
            continue;
        }
        if !text.chars().any(char::is_alphanumeric) {
            // «—», «…»: к предыдущему слову, как у локального пути.
            if let Some(prev) = out.words.last_mut() {
                prev.w.push(' ');
                prev.w.push_str(text);
            }
            continue;
        }
        let mut start = w.start.max(0.0);
        let end = w.end.min(len).max(start);
        if let Some(prev) = out.words.last()
            && (start - prev.end).abs() < 0.005
        {
            start += CONTIGUOUS_SHIFT_SEC.min(0.5 * (end - start).max(0.0));
            out.shifted += 1;
        }
        out.words.push(PartWord {
            w: text.to_owned(),
            start,
            end,
            p: si.map_or(DEFAULT_P, |i| seg_p(&r.segments[i])),
        });
    }
    out
}

/// Слова всех частей (время — уже на шкале видео) → слова `transcript.json`: по
/// возрастанию, без наложений, `start < end`, в `[0, duration]`, `i` подряд.
pub fn assemble(mut words: Vec<PartWord>, duration: f64) -> Vec<Word> {
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out: Vec<Word> = Vec::with_capacity(words.len());
    for w in words {
        let prev_end = out.last().map_or(0.0, |p| p.end);
        let start = w.start.max(prev_end).max(0.0);
        if start >= duration - MIN_WORD_SEC / 2.0 {
            continue;
        }
        let end = w.end.max(start + MIN_WORD_SEC).min(duration);
        if end <= start {
            continue;
        }
        let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
        out.push(Word {
            i: out.len(),
            w: w.w,
            start: r3(start),
            end: r3(end).max(r3(start) + 0.001),
            p: (w.p * 1000.0).round() / 1000.0,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(words: &[(&str, f64, f64)], segs: &[(f64, f64, &str)]) -> Response {
        Response {
            language: Some("Russian".into()),
            words: words
                .iter()
                .map(|(w, s, e)| RespWord {
                    word: (*w).into(),
                    start: *s,
                    end: *e,
                })
                .collect(),
            segments: segs
                .iter()
                .map(|(s, e, t)| RespSegment {
                    start: *s,
                    end: *e,
                    text: (*t).into(),
                    avg_logprob: Some(-0.1),
                    no_speech_prob: Some(0.0),
                    compression_ratio: Some(1.5),
                })
                .collect(),
        }
    }

    #[test]
    fn punctuation_kept_dashes_attached_contiguous_shifted() {
        let r = resp(
            &[
                ("Привет,", 0.68, 1.38),
                ("это", 1.38, 1.78),
                ("тайм-коды", 1.9, 2.4),
                ("—", 2.4, 2.5),
                ("It's", 2.6, 2.9),
                ("57-ю?", 2.9, 3.4),
                ("don't.", 3.4, 3.42),
            ],
            &[(0.0, 3.5, " Привет, это тайм-коды — It's 57-ю? don't.")],
        );
        let p = part_words(&r, 10.0);
        let w: Vec<&str> = p.words.iter().map(|w| w.w.as_str()).collect();
        assert_eq!(
            w,
            ["Привет,", "это", "тайм-коды —", "It's", "57-ю?", "don't."]
        );
        // «это» встык за «Привет,» — +0,04 с; «тайм-коды» после паузы — без поправки.
        assert!((p.words[1].start - 1.42).abs() < 1e-9);
        assert!((p.words[2].start - 1.9).abs() < 1e-9);
        // Короткое слово встык — не больше половины длины.
        assert!((p.words[5].start - 3.41).abs() < 1e-9);
        assert_eq!(p.shifted, 3);
        let expected_p = (-0.1f64).exp();
        assert!(p.words.iter().all(|w| (w.p - expected_p).abs() < 1e-9));
    }

    #[test]
    fn hallucinations_are_removed() {
        let r = resp(
            &[
                ("Reviewer", 0.02, 3.38),
                ("Gopal", 3.38, 4.1),
                ("The", 13.98, 14.2),
                ("voice.", 14.2, 14.5),
                ("Продолжение", 51.48, 81.3),
                ("следует...", 81.3, 81.32),
            ],
            &[
                (0.0, 7.0, " Reviewer Gopal"),
                (14.0, 16.0, " The voice."),
                (51.48, 81.46, " Продолжение следует..."),
            ],
        );
        let p = part_words(&r, 55.35);
        let w: Vec<&str> = p.words.iter().map(|w| w.w.as_str()).collect();
        assert_eq!(w, ["The", "voice."]);
        assert_eq!(p.filter.removed.len(), 2, "{:?}", p.filter.removed);
        let lines = p.filter.log_lines().join("\n");
        assert!(
            lines.contains("stretched") && lines.contains("known phrase"),
            "{lines}"
        );
    }

    #[test]
    fn real_speech_with_long_word_is_kept() {
        // Протяжное слово в обычном сегменте (много слов) — не выдумка.
        let r = resp(
            &[
                ("Это", 0.0, 0.3),
                ("так", 0.3, 0.6),
                ("заманчиво.", 0.6, 3.4),
                ("Правда", 3.5, 3.9),
            ],
            &[(0.0, 4.0, " Это так заманчиво. Правда")],
        );
        assert_eq!(part_words(&r, 10.0).words.len(), 4);
    }

    #[test]
    fn segment_metrics_drop_non_speech() {
        let mut r = resp(
            &[("ммм", 1.0, 1.5), ("да", 5.0, 5.3)],
            &[(0.0, 2.0, " ммм"), (4.0, 6.0, " да")],
        );
        r.segments[0].no_speech_prob = Some(0.9);
        r.segments[0].avg_logprob = Some(-1.5);
        r.segments[1].compression_ratio = Some(1.2);
        let p = part_words(&r, 10.0);
        assert_eq!(p.words.len(), 1);
        assert_eq!(p.words[0].w, "да");
        // p с no_speech_prob — меньше.
        let mut r2 = resp(&[("да", 1.0, 1.2)], &[(0.0, 2.0, " да")]);
        r2.segments[0].no_speech_prob = Some(0.5);
        assert!((part_words(&r2, 5.0).words[0].p - 0.5 * (-0.1f64).exp()).abs() < 1e-9);
    }

    #[test]
    fn assemble_keeps_invariants() {
        let words = vec![
            PartWord {
                w: "b".into(),
                start: 2.0,
                end: 2.5,
                p: 0.9,
            },
            PartWord {
                w: "a".into(),
                start: 1.0,
                end: 2.2,
                p: 0.9,
            },
            PartWord {
                w: "c".into(),
                start: 2.4,
                end: 2.4,
                p: 0.9,
            },
            PartWord {
                w: "late".into(),
                start: 9.995,
                end: 10.5,
                p: 0.9,
            },
        ];
        let out = assemble(words, 10.0);
        let names: Vec<&str> = out.iter().map(|w| w.w.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        for (k, w) in out.iter().enumerate() {
            assert_eq!(w.i, k);
            assert!(w.start < w.end && w.start >= 0.0 && w.end <= 10.0, "{w:?}");
            if k > 0 {
                assert!(w.start >= out[k - 1].end - 1e-9, "{w:?}");
            }
        }
    }

    #[test]
    fn empty_and_bad_responses() {
        assert!(parse_response("not json").is_err());
        assert!(
            parse_response(r#"{"text":"x","segments":[{"start":0,"end":1,"text":"x"}]}"#).is_err()
        );
        let r =
            parse_response(r#"{"language":"english","text":"","words":[],"segments":[]}"#).unwrap();
        assert!(part_words(&r, 5.0).words.is_empty());
    }

    #[test]
    fn real_groq_fixture_parses() {
        // Сокращённый настоящий ответ прототипа (TTS EN).
        let text = r#"{"task":"transcribe","language":"English","duration":47.6,"text":" The quick brown fox.",
          "words":[{"word":"The","start":0.58,"end":0.7},{"word":"quick","start":0.7,"end":0.88},
                   {"word":"brown","start":0.88,"end":1.22},{"word":"fox.","start":1.22,"end":1.58}],
          "segments":[{"id":0,"seek":0,"start":0,"end":3.02,"text":" The quick brown fox.","tokens":[1],
                       "temperature":0,"avg_logprob":-0.165,"compression_ratio":1.52,"no_speech_prob":0}]}"#;
        let r = parse_response(text).unwrap();
        let p = part_words(&r, 47.6);
        assert_eq!(p.words.len(), 4);
        assert_eq!(
            crate::pipeline::transcribe::languages::code_for(p.language.as_deref().unwrap()),
            Some("en")
        );
        let words = assemble(p.words, 47.6);
        assert_eq!(words[3].w, "fox.");
        assert!((words[1].start - 0.74).abs() < 1e-9);
    }
}
