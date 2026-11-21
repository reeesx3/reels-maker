//! `whisper.json` (`-ojf`) → слова с таймкодами для `transcript.json`.
//!
//! ## Формат `-ojf` (v1.9.5)
//! `transcription[]` — сегменты: `offsets {from, to}` (мс), `text`, `tokens[]`. Токен:
//! `text` (с ведущим пробелом, если начинает слово), `offsets` (мс), `id`, `p`,
//! `t_dtw` (сотые секунды, `-1` — нет). Служебные токены — `[_BEG_]`, `[_TT_<n>]` и прочие
//! `[_…]`. Неполные UTF-8-токены whisper-cli склеивает сам, поэтому кириллица приходит
//! целыми буквами, но слово бывает разбито на несколько токенов (`" провер"` + `"ка"`).
//!
//! ## VAD
//! С `--vad` whisper распознаёт «сжатое» аудио без пауз. Сегменты в JSON он переводит
//! обратно на исходную шкалу, а `offsets` и `t_dtw` токенов — **нет**. Перевод делаем
//! сами по таблице `vad_segment_info` из stderr тем же способом, что
//! `whisper_map_token_time_segment_aware` в whisper.cpp: внутри сегмента речи — линейно,
//! в вырезанной паузе — к ближайшей границе.
//!
//! ## Время слова (выбрано замерами на синтезированной речи с известными таймкодами)
//! `t_dtw` токена оказался ближе к **концу** токена, чем к началу: «сырой» `t_dtw` первого
//! токена опаздывает на ~0,26 с (медиана), а `offsets.from` разбросан ещё сильнее. Поэтому:
//! - `end` — `t_dtw` последнего токена слова без учёта пунктуации (точка после слова
//!   часто получает время конца паузы);
//! - `start` — максимум из: конца предыдущего слова; `t_dtw` первого токена минус
//!   оценка длины этого токена (0,06 с на символ, от 0,12 до 0,6 с) — это работает после
//!   пауз, когда конец предыдущего слова далеко; начала сегмента VAD, в котором слово.
//!
//! Из всех `t_dtw` вычитается [`DTW_LAG_SEC`]. На фикстурах (EN и RU, base, DTW, VAD)
//! медиана |Δ start| — 0,04–0,07 с, 90-й перцентиль — 0,12–0,14 с (тест
//! `timing_matches_tts_truth`); на минутном эталоне `make-tts-fixture.ps1` — 0,05 с и
//! 0,14–0,17 с (интеграционный `tts_timing_*`). Без `t_dtw` берётся
//! `offsets.from`/`offsets.to`.
//!
//! Гарантии: `start < end`, слова по возрастанию времени, всё в `[0, duration]`.
//! `p` — средняя вероятность токенов слова.

use serde::{Deserialize, Serialize};

use super::filter::{FilterReport, filter_segments};
use super::stderr::VadSegment;

/// Оценка длины токена для начала слова после паузы.
const SEC_PER_CHAR: f64 = 0.06;
const MIN_TOKEN_SEC: f64 = 0.12;
const MAX_TOKEN_SEC: f64 = 0.6;
/// Систематическое запаздывание `t_dtw` относительно звука (замер на EN и RU, base:
/// без поправки RU опаздывал на ~0,065 с, EN был по центру; 0,03 с уравнивает оба).
const DTW_LAG_SEC: f64 = 0.03;
/// Минимальная длительность слова, с.
const MIN_WORD_SEC: f64 = 0.02;

#[derive(Debug, Deserialize)]
pub struct RawWhisper {
    #[serde(default)]
    pub result: Option<RawResult>,
    #[serde(default)]
    pub transcription: Vec<RawSegment>,
}

#[derive(Debug, Deserialize)]
pub struct RawResult {
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawOffsets {
    pub from: i64,
    pub to: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawSegment {
    pub offsets: RawOffsets,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tokens: Vec<RawToken>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawToken {
    pub text: String,
    #[serde(default)]
    pub offsets: Option<RawOffsets>,
    #[serde(default)]
    pub p: f64,
    #[serde(default = "minus_one")]
    pub t_dtw: i64,
}

fn minus_one() -> i64 {
    -1
}

impl RawToken {
    /// `[_BEG_]`, `[_TT_136]` и прочие служебные.
    pub fn is_special(&self) -> bool {
        let t = self.text.trim();
        t.starts_with("[_") && t.ends_with(']')
    }
}

pub fn parse_whisper_json(text: &str) -> Result<RawWhisper, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// Слово `transcript.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub i: usize,
    pub w: String,
    pub start: f64,
    pub end: f64,
    pub p: f64,
}

/// Время на сжатой шкале VAD → исходная шкала (сотые секунды).
pub fn remap_vad(t: i64, segs: &[VadSegment]) -> i64 {
    let (Some(first), Some(last)) = (segs.first(), segs.last()) else {
        return t;
    };
    if t <= first.vad_start {
        return first.orig_start;
    }
    if t >= last.vad_end {
        return last.orig_end;
    }
    for (i, s) in segs.iter().enumerate() {
        if t >= s.vad_start && t <= s.vad_end {
            let vd = s.vad_end - s.vad_start;
            if vd <= 0 {
                return s.orig_start;
            }
            return s.orig_start + (t - s.vad_start) * (s.orig_end - s.orig_start) / vd;
        }
        if let Some(next) = segs.get(i + 1)
            && t > s.vad_end
            && t < next.vad_start
        {
            let mid = (s.vad_end + next.vad_start) / 2;
            return if t <= mid {
                s.orig_end
            } else {
                next.orig_start
            };
        }
    }
    t
}

/// Начало сегмента VAD (исходная шкала, с), в котором лежит момент `t` (с).
fn vad_segment_start(t: f64, segs: &[VadSegment]) -> Option<f64> {
    let cs = (t * 100.0).round() as i64;
    segs.iter()
        .rev()
        .find(|s| s.orig_start <= cs + 1)
        .map(|s| s.orig_start as f64 / 100.0)
}

fn is_punct(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.chars().all(|c| !c.is_alphanumeric())
}

/// Открывающая пунктуация прилипает к следующему слову, остальная — к предыдущему.
fn is_opening(s: &str) -> bool {
    matches!(
        s.trim(),
        "«" | "(" | "[" | "\"" | "“" | "„" | "'" | "¿" | "¡"
    )
}

/// Токен на исходной шкале, секунды.
#[derive(Debug, Clone)]
struct Tok {
    text: String,
    /// `t_dtw` (≈ конец токена) или конец по `offsets`.
    dtw: Option<f64>,
    from: Option<f64>,
    to: Option<f64>,
    p: f64,
}

struct Group {
    toks: Vec<Tok>,
    /// Пунктуация перед словом (открывающая кавычка и т. п.).
    prefix: String,
}

/// Собрать слова из сегментов (после фильтра). `duration` — длительность аудио, с.
pub fn assemble_words(segments: &[RawSegment], vad: &[VadSegment], duration: f64) -> Vec<Word> {
    let map = |cs: i64| remap_vad(cs, vad) as f64 / 100.0;
    let mut toks = Vec::new();
    for seg in segments {
        for t in &seg.tokens {
            if t.is_special() || t.text.is_empty() {
                continue;
            }
            let (from, to) = match &t.offsets {
                Some(o) => (Some(map(o.from / 10)), Some(map(o.to / 10))),
                None => (None, None),
            };
            toks.push(Tok {
                text: t.text.clone(),
                dtw: (t.t_dtw >= 0).then(|| map(t.t_dtw) - DTW_LAG_SEC),
                from,
                to,
                p: t.p,
            });
        }
    }

    // Группы токенов по словам.
    let mut groups: Vec<Group> = Vec::new();
    let mut pending_prefix = String::new();
    for t in toks {
        let starts_word = t.text.starts_with(' ');
        let punct = is_punct(&t.text);
        if punct && is_opening(&t.text) {
            pending_prefix.push_str(t.text.trim());
            continue;
        }
        if starts_word && !punct || groups.is_empty() {
            if punct && groups.is_empty() {
                pending_prefix.push_str(t.text.trim());
                continue;
            }
            groups.push(Group {
                toks: vec![t],
                prefix: std::mem::take(&mut pending_prefix),
            });
        } else {
            // Продолжение слова или пунктуация после него (« —» тоже к предыдущему).
            if let Some(g) = groups.last_mut() {
                let mut t = t;
                if punct && starts_word {
                    t.text = format!(" {}", t.text.trim());
                }
                g.toks.push(t);
            }
        }
    }

    let mut words: Vec<Word> = Vec::with_capacity(groups.len());
    let mut prev_end = 0.0f64;
    for g in groups {
        let text: String = g.toks.iter().map(|t| t.text.as_str()).collect();
        let w = format!("{}{}", g.prefix, text.trim());
        if w.is_empty() {
            continue;
        }
        let core: Vec<&Tok> = g.toks.iter().filter(|t| !is_punct(&t.text)).collect();
        let first = &g.toks[0];
        let last_core = core.last().copied().unwrap_or(first);
        let first_end = first.dtw.or(first.to);
        let mut start = match first_end {
            Some(e) => {
                let chars = first.text.trim().chars().count() as f64;
                let len = (SEC_PER_CHAR * chars).clamp(MIN_TOKEN_SEC, MAX_TOKEN_SEC);
                let by_dtw = if first.dtw.is_some() {
                    e - len
                } else {
                    first.from.unwrap_or(e - len)
                };
                by_dtw.max(prev_end)
            }
            None => first.from.unwrap_or(prev_end).max(prev_end),
        };
        if let Some(seg_start) = first_end.and_then(|e| vad_segment_start(e, vad)) {
            start = start.max(seg_start);
        }
        let mut end = last_core.dtw.or(last_core.to).unwrap_or(start);
        start = start.clamp(0.0, duration);
        if end < start + MIN_WORD_SEC {
            end = start + MIN_WORD_SEC;
        }
        end = end.min(duration.max(MIN_WORD_SEC));
        if start >= end {
            start = (end - MIN_WORD_SEC).max(prev_end.min(end - MIN_WORD_SEC / 2.0));
        }
        let p = g.toks.iter().map(|t| t.p).sum::<f64>() / g.toks.len() as f64;
        words.push(Word {
            i: words.len(),
            w,
            start: round3(start),
            end: round3(end),
            p: round3(p.clamp(0.0, 1.0)),
        });
        prev_end = end;
    }
    enforce_invariants(&mut words, duration);
    words
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Последняя страховка после округлений: монотонность, `start < end`, границы.
fn enforce_invariants(words: &mut [Word], duration: f64) {
    let mut prev_start = 0.0f64;
    for (i, w) in words.iter_mut().enumerate() {
        w.i = i;
        w.start = w.start.max(prev_start).max(0.0);
        if duration > 0.0 {
            w.start = w.start.min(duration - 0.001_f64.min(duration));
            w.end = w.end.min(duration);
        }
        if w.end <= w.start {
            w.end = round3(w.start + 0.001);
        }
        prev_start = w.start;
    }
}

/// Итог разбора `whisper.json`.
#[derive(Debug)]
pub struct Parsed {
    pub language: Option<String>,
    pub words: Vec<Word>,
    pub filter: FilterReport,
}

/// Разобрать `whisper.json`: фильтр «галлюцинаций» по сегментам, затем слова.
pub fn words_from_whisper(raw: &RawWhisper, vad: &[VadSegment], duration: f64) -> Parsed {
    let (kept, filter) = filter_segments(&raw.transcription);
    Parsed {
        language: raw.result.as_ref().and_then(|r| r.language.clone()),
        words: assemble_words(&kept, vad, duration),
        filter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::transcribe::stderr::StderrSummary;

    const EN_VAD: &str = include_str!("fixtures/en_vad.json");
    const EN_VAD_ERR: &str = include_str!("fixtures/vk_vad_ok.stderr");
    const EN_NOVAD: &str = include_str!("fixtures/en_novad.json");
    const RU_VAD: &str = include_str!("fixtures/ru_vad.json");
    const RU_VAD_ERR: &str = include_str!("fixtures/ru_vad.stderr");
    const EN_TRUTH: &str = include_str!("fixtures/en_truth.json");
    const RU_TRUTH: &str = include_str!("fixtures/ru_truth.json");

    fn parse(json: &str, stderr: &str, duration: f64) -> Parsed {
        let raw = parse_whisper_json(json).unwrap();
        let vad = StderrSummary::from_text(stderr).vad;
        words_from_whisper(&raw, &vad, duration)
    }

    fn check_invariants(words: &[Word], duration: f64) {
        assert!(!words.is_empty());
        for (k, w) in words.iter().enumerate() {
            assert_eq!(w.i, k);
            assert!(w.start < w.end, "{w:?}");
            assert!(w.start >= 0.0 && w.end <= duration, "{w:?}");
            assert!(!w.w.starts_with(' ') && !w.w.is_empty(), "{w:?}");
            assert!((0.0..=1.0).contains(&w.p));
            if k > 0 {
                assert!(w.start >= words[k - 1].start, "{:?} {w:?}", words[k - 1]);
                assert!(
                    w.start >= words[k - 1].end - 1e-9,
                    "{:?} {w:?}",
                    words[k - 1]
                );
            }
        }
    }

    #[test]
    fn english_words_with_punctuation() {
        let p = parse(EN_VAD, EN_VAD_ERR, 21.2);
        assert_eq!(p.language.as_deref(), Some("en"));
        check_invariants(&p.words, 21.2);
        let text: Vec<&str> = p.words.iter().map(|w| w.w.as_str()).collect();
        assert_eq!(&text[..4], ["The", "quick", "brown", "fox"]);
        assert!(text.contains(&"dog."), "{text:?}");
        // Многотокенные слова склеены: " word" + "-" + "level", " timest" + "amps" + ",".
        assert!(text.contains(&"word-level"), "{text:?}");
        assert!(text.contains(&"timestamps,"), "{text:?}");
    }

    #[test]
    fn russian_multitoken_words_stay_whole() {
        let p = parse(RU_VAD, RU_VAD_ERR, 23.37);
        assert_eq!(p.language.as_deref(), Some("ru"));
        check_invariants(&p.words, 23.37);
        let text: Vec<&str> = p.words.iter().map(|w| w.w.as_str()).collect();
        assert_eq!(
            &text[..5],
            ["Привет,", "это", "проверка", "распознавания", "речи."]
        );
        assert!(text.contains(&"таймкоды"), "{text:?}");
        assert!(text.contains(&"роликах."), "{text:?}");
    }

    #[test]
    fn vad_remap_matches_whisper_cpp() {
        let segs = StderrSummary::from_text(EN_VAD_ERR).vad;
        // Внутри сегмента: «Today» на сжатой шкале 2,75 с → 3,43 с.
        assert_eq!(remap_vad(275, &segs), 343);
        assert_eq!(remap_vad(0, &segs), 10);
        // В паузе между сегментами — к ближайшей границе.
        assert_eq!(remap_vad(256, &segs), 265);
        assert_eq!(remap_vad(274, &segs), 343);
        assert_eq!(remap_vad(10_000, &segs), 1753);
        assert_eq!(remap_vad(123, &[]), 123);
    }

    #[derive(serde::Deserialize)]
    struct Truth {
        w: Option<String>,
        t: f64,
    }

    /// Медиана и 90-й перцентиль |Δ start| по совпавшим словам.
    fn timing_error(words: &[Word], truth: &str) -> (usize, f64, f64) {
        let norm = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let truth: Vec<Truth> = serde_json::from_str(truth.trim_start_matches('\u{feff}')).unwrap();
        let truth: Vec<(String, f64)> = truth
            .into_iter()
            .filter_map(|t| Some((norm(&t.w?), t.t)))
            .collect();
        let mut j = 0;
        let mut d = Vec::new();
        for w in words {
            let key = norm(&w.w);
            if let Some(k) = (j..truth.len()).find(|&k| truth[k].0 == key) {
                d.push((w.start - truth[k].1).abs());
                j = k + 1;
            }
        }
        d.sort_by(f64::total_cmp);
        let med = d[d.len() / 2];
        let p90 = d[((d.len() - 1) as f64 * 0.9) as usize];
        (d.len(), med, p90)
    }

    #[test]
    fn timing_matches_tts_truth() {
        for (name, json, err, dur, truth) in [
            ("en+vad", EN_VAD, EN_VAD_ERR, 21.2, EN_TRUTH),
            ("en", EN_NOVAD, "", 21.2, EN_TRUTH),
            ("ru+vad", RU_VAD, RU_VAD_ERR, 23.37, RU_TRUTH),
        ] {
            let p = parse(json, err, dur);
            let (n, med, p90) = timing_error(&p.words, truth);
            println!("{name}: {n} слов, медиана {med:.3}, p90 {p90:.3}");
            assert!(n >= 20, "{name}: совпало {n}");
            assert!(med <= 0.10, "{name}: медиана {med:.3}");
            assert!(p90 <= 0.20, "{name}: p90 {p90:.3}");
        }
    }

    #[test]
    fn synthetic_edge_cases() {
        let tok = |text: &str, dtw: i64, from: i64, to: i64| RawToken {
            text: text.into(),
            offsets: Some(RawOffsets { from, to }),
            p: 0.5,
            t_dtw: dtw,
        };
        let seg = RawSegment {
            offsets: RawOffsets { from: 0, to: 3000 },
            text: String::new(),
            tokens: vec![
                tok("[_BEG_]", -1, 0, 0),
                tok(" «", 10, 0, 100),
                tok(" Hi", -1, 100, 400),
                tok("»", 45, 400, 450),
                tok(" a", 50, 450, 500),
                tok(" b", 50, 500, 500),
                tok(" —", 60, 500, 600),
                tok(" end", 2900, 600, 2950),
                tok("[_TT_150]", -1, 3000, 3000),
            ],
        };
        let words = assemble_words(&[seg], &[], 2.95);
        let text: Vec<&str> = words.iter().map(|w| w.w.as_str()).collect();
        assert_eq!(text, ["«Hi»", "a", "b —", "end"]);
        check_invariants(&words, 2.95);
        // Без t_dtw у первого токена — offsets.from.
        assert!((words[0].start - 0.1).abs() < 1e-9, "{:?}", words[0]);
        assert!(words[3].end <= 2.95);
    }
}
