//! JSON-схема ответа модели, терпимый разбор и валидация.
//!
//! Схема одна на оба API и содержит только то, что понимают оба в строгом режиме:
//! `type`, `properties`, `required` (все поля), `additionalProperties: false`, `items`.
//! Ограничения (`minimum`, `maxLength`, число клипов) Groq в строгом режиме не
//! гарантирует, а Gemini часть из них игнорирует — поэтому они проверяются здесь.
//!
//! Ответ целиком невалиден, если JSON не разбирается, не проходит схему или в нём 0
//! годных клипов. Отдельный клип отбрасывается (с причиной), если индексы вне части,
//! `start_word ≥ end_word` или длительность до привязки вне `[minSec − 5, maxSec + 8]`.

use serde_json::{Map, Value, json};

use super::chunk::{Chunk, Line};
use super::params::{ClipSpan, HighlightParams};
use crate::pipeline::transcribe::words::Word;

pub const FIELDS: [&str; 6] = ["start_word", "end_word", "title", "hook", "score", "reason"];

/// Схема ответа `{ clips: [...] }`.
pub fn response_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "clips": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "start_word": { "type": "integer" },
                        "end_word": { "type": "integer" },
                        "title": { "type": "string" },
                        "hook": { "type": "string" },
                        "score": { "type": "integer" },
                        "reason": { "type": "string" }
                    },
                    "required": FIELDS,
                    "additionalProperties": false
                }
            }
        },
        "required": ["clips"],
        "additionalProperties": false
    })
}

/// Клип из ответа модели после валидации.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelClip {
    pub start_word: usize,
    pub end_word: usize,
    pub title: String,
    pub hook: String,
    pub score: u32,
    pub reason: String,
}

/// Результат разбора: годные клипы и отброшенные (с причиной — для `job.log`).
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub clips: Vec<ModelClip>,
    pub rejected: Vec<String>,
    /// Замечания, не мешающие разбору (лишние поля, обрезанные тексты).
    pub notes: Vec<String>,
}

/// Ответ целиком невалиден. Текст уходит в повтор «исправь» и в `job.log`.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    NotJson(String),
    Schema(String),
    NoValidClips(Vec<String>),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotJson(e) => write!(f, "the answer is not valid JSON ({e})"),
            Self::Schema(e) => write!(f, "the answer does not match the schema: {e}"),
            Self::NoValidClips(r) => {
                write!(f, "no valid clips")?;
                if !r.is_empty() {
                    write!(f, ": {}", r.join("; "))?;
                }
                Ok(())
            }
        }
    }
}

/// Вырезать JSON из ответа: обёртка ```json … ```, текст до и после.
pub fn extract_json(text: &str) -> &str {
    let t = text.trim().trim_start_matches('\u{feff}');
    if let Some(rest) = t.strip_prefix("```") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        let body = rest.rsplit_once("```").map_or(rest, |(b, _)| b);
        return body.trim();
    }
    match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if b > a => &t[a..=b],
        _ => t,
    }
}

fn int_field(o: &Map<String, Value>, k: &str, i: usize) -> Result<i64, ParseError> {
    match o.get(k) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.fract() == 0.0 && f.abs() < 1e15)
                    .map(|f| f as i64)
            })
            .ok_or_else(|| ParseError::Schema(format!("clips[{i}].{k} must be an integer"))),
        Some(_) => Err(ParseError::Schema(format!(
            "clips[{i}].{k} must be an integer"
        ))),
        None => Err(ParseError::Schema(format!("clips[{i}].{k} is missing"))),
    }
}

fn str_field(o: &Map<String, Value>, k: &str, i: usize) -> Result<String, ParseError> {
    match o.get(k) {
        Some(Value::String(s)) => Ok(s.trim().to_owned()),
        Some(_) => Err(ParseError::Schema(format!(
            "clips[{i}].{k} must be a string"
        ))),
        None => Err(ParseError::Schema(format!("clips[{i}].{k} is missing"))),
    }
}

/// Обрезать до `max` символов (по символам, а не байтам), с многоточием.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out = out.trim_end().to_owned();
    out.push('…');
    out
}

/// Разобрать и проверить ответ модели для части `chunk`.
pub fn parse_response(
    text: &str,
    chunk: &Chunk,
    lines: &[Line],
    words: &[Word],
    span: ClipSpan,
    p: &HighlightParams,
) -> Result<Parsed, ParseError> {
    let json = extract_json(text);
    let v: Value = serde_json::from_str(json).map_err(|e| ParseError::NotJson(e.to_string()))?;
    let root = v
        .as_object()
        .ok_or_else(|| ParseError::Schema("the root must be an object".into()))?;
    let arr = root
        .get("clips")
        .ok_or_else(|| ParseError::Schema("\"clips\" is missing".into()))?
        .as_array()
        .ok_or_else(|| ParseError::Schema("\"clips\" must be an array".into()))?;

    let mut notes = Vec::new();
    let mut raw = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let o = item
            .as_object()
            .ok_or_else(|| ParseError::Schema(format!("clips[{i}] must be an object")))?;
        let extra: Vec<&str> = o
            .keys()
            .map(String::as_str)
            .filter(|k| !FIELDS.contains(k))
            .collect();
        if !extra.is_empty() {
            notes.push(format!("clips[{i}]: лишние поля {extra:?} пропущены"));
        }
        raw.push((
            int_field(o, "start_word", i)?,
            int_field(o, "end_word", i)?,
            str_field(o, "title", i)?,
            str_field(o, "hook", i)?,
            int_field(o, "score", i)?,
            str_field(o, "reason", i)?,
        ));
    }

    let line_starts: Vec<usize> = chunk.line_starts(lines).collect();
    let (lo, hi) = (chunk.first_word as i64, chunk.last_word as i64);
    let mut clips = Vec::new();
    let mut rejected = Vec::new();
    for (i, (s, e, title, hook, score, reason)) in raw.into_iter().enumerate() {
        let tag = format!("clips[{i}] {s}..{e}");
        // «Индекс следующей строки» для последней строки части — это последнее слово + 1
        // (модели так и отвечают): считаем концом части.
        let e = if e == hi + 1 { hi } else { e };
        if s < lo || s > hi || e < lo || e > hi {
            rejected.push(format!("{tag}: indices outside {lo}..{hi}"));
            continue;
        }
        let (s, mut e) = (s as usize, e as usize);
        // `end_word` = начало следующей строки → это конец предыдущей.
        if e > s && e > chunk.first_word && line_starts.binary_search(&e).is_ok() {
            e -= 1;
        }
        if s >= e {
            rejected.push(format!("{tag}: start_word >= end_word"));
            continue;
        }
        let dur = words[e].end - words[s].start;
        let (lo_d, hi_d) = (
            span.min_sec - p.raw_duration_slack.0,
            span.max_sec + p.raw_duration_slack.1,
        );
        if dur < lo_d || dur > hi_d {
            rejected.push(format!(
                "{tag}: duration {dur:.1}s outside {lo_d:.0}..{hi_d:.0}s"
            ));
            continue;
        }
        let title = if title.is_empty() {
            first_words(words, s, e, 6)
        } else {
            title
        };
        let hook = if hook.is_empty() {
            first_words(words, s, e, 12)
        } else {
            hook
        };
        if title.chars().count() > p.title_max_chars
            || hook.chars().count() > p.hook_max_chars
            || reason.chars().count() > p.reason_max_chars
        {
            notes.push(format!("{tag}: длинные тексты обрезаны"));
        }
        clips.push(ModelClip {
            start_word: s,
            end_word: e,
            title: truncate_chars(&title, p.title_max_chars),
            hook: truncate_chars(&hook, p.hook_max_chars),
            score: score.clamp(0, 100) as u32,
            reason: truncate_chars(&reason, p.reason_max_chars),
        });
    }
    if clips.is_empty() {
        return Err(ParseError::NoValidClips(rejected));
    }
    Ok(Parsed {
        clips,
        rejected,
        notes,
    })
}

/// Первые `n` слов отрезка `s..=e` через пробел.
pub fn first_words(words: &[Word], s: usize, e: usize, n: usize) -> String {
    words[s..=e.min(words.len() - 1)]
        .iter()
        .take(n)
        .map(|w| w.w.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::boundaries::tests::words_from;
    use super::super::chunk::{build_lines, chunk_by_time};
    use super::*;

    struct Fx {
        words: Vec<Word>,
        lines: Vec<Line>,
        chunk: Chunk,
    }

    /// 60 предложений по 10 слов (5 с каждое) = 300 с; строки по 10 слов.
    fn fx() -> Fx {
        let p = HighlightParams::default();
        let mut text = String::new();
        for i in 0..600 {
            text.push_str(&format!("w{i}"));
            text.push_str(if i % 10 == 9 { ". " } else { " " });
        }
        let words = words_from(&text, 0.4, 0.1, 0.0);
        let lines = build_lines(&words, &p);
        let chunk = chunk_by_time(&lines, 5, &p).remove(0);
        Fx {
            words,
            lines,
            chunk,
        }
    }

    const SPAN: ClipSpan = ClipSpan {
        min_sec: 15.0,
        max_sec: 30.0,
    };

    fn parse(text: &str) -> Result<Parsed, ParseError> {
        let f = fx();
        parse_response(
            text,
            &f.chunk,
            &f.lines,
            &f.words,
            SPAN,
            &HighlightParams::default(),
        )
    }

    fn clip(s: i64, e: i64) -> String {
        format!(
            r#"{{"start_word":{s},"end_word":{e},"title":"T","hook":"H","score":70,"reason":"R"}}"#
        )
    }

    #[test]
    fn schema_is_strict_compatible() {
        let s = response_schema();
        let item = &s["properties"]["clips"]["items"];
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(item["required"].as_array().unwrap().len(), 6);
        assert_eq!(s["additionalProperties"], false);
    }

    #[test]
    fn parses_plain_and_fenced() {
        let body = format!(r#"{{"clips":[{}]}}"#, clip(100, 149));
        let a = parse(&body).unwrap();
        assert_eq!(a.clips[0].start_word, 100);
        assert_eq!(a.clips[0].end_word, 149);
        let fenced = format!("```json\n{body}\n```");
        assert_eq!(parse(&fenced).unwrap().clips, a.clips);
        let chatty = format!("Here you go:\n{body}\nHope it helps");
        assert_eq!(parse(&chatty).unwrap().clips, a.clips);
    }

    #[test]
    fn end_word_at_next_line_start_means_previous_line_end() {
        // Строки по 10 слов: 150 — начало строки → конец 149.
        let r = parse(&format!(r#"{{"clips":[{}]}}"#, clip(100, 150))).unwrap();
        assert_eq!(r.clips[0].end_word, 149);
        // Последнее слово + 1 (у последней строки нет «следующей») → конец части.
        let r = parse(&format!(r#"{{"clips":[{}]}}"#, clip(550, 600))).unwrap();
        assert_eq!(r.clips[0].end_word, 599);
    }

    #[test]
    fn truncated_json_and_wrong_types_are_errors() {
        assert!(matches!(
            parse(r#"{"clips":[{"start_word":1"#),
            Err(ParseError::NotJson(_))
        ));
        assert!(matches!(
            parse(r#"{"clips":{}}"#),
            Err(ParseError::Schema(_))
        ));
        assert!(matches!(parse(r#"[1,2]"#), Err(ParseError::Schema(_))));
        let bad = r#"{"clips":[{"start_word":"10","end_word":60,"title":"T","hook":"H","score":70,"reason":"R"}]}"#;
        assert!(matches!(parse(bad), Err(ParseError::Schema(_))));
        let missing =
            r#"{"clips":[{"start_word":10,"end_word":60,"title":"T","hook":"H","score":70}]}"#;
        assert!(matches!(parse(missing), Err(ParseError::Schema(_))));
        // 70.0 — целое, годится.
        let float = r#"{"clips":[{"start_word":100,"end_word":149,"title":"T","hook":"H","score":70.0,"reason":"R"}]}"#;
        assert!(parse(float).is_ok());
    }

    #[test]
    fn extra_fields_are_ignored_with_note() {
        let body = r#"{"clips":[{"start_word":100,"end_word":149,"title":"T","hook":"H","score":70,"reason":"R","start_time":"01:00"}]}"#;
        let r = parse(body).unwrap();
        assert_eq!(r.clips.len(), 1);
        assert_eq!(r.notes.len(), 1);
    }

    #[test]
    fn bad_clips_are_rejected_individually() {
        let body = format!(
            r#"{{"clips":[{},{},{},{},{}]}}"#,
            clip(100, 149), // годный
            clip(590, 700), // вне диапазона
            clip(200, 200), // start == end
            clip(300, 305), // 3 с
            clip(300, 500)  // 100 с
        );
        let r = parse(&body).unwrap();
        assert_eq!(r.clips.len(), 1);
        assert_eq!(r.rejected.len(), 4, "{:?}", r.rejected);
        // Все плохие → ответ невалиден.
        let all_bad = format!(r#"{{"clips":[{}]}}"#, clip(300, 305));
        let e = parse(&all_bad).unwrap_err();
        assert!(matches!(e, ParseError::NoValidClips(_)));
        assert!(e.to_string().contains("duration"));
        assert!(matches!(
            parse(r#"{"clips":[]}"#),
            Err(ParseError::NoValidClips(_))
        ));
    }

    #[test]
    fn texts_are_truncated_and_score_clamped() {
        let long = "я".repeat(300);
        let body = format!(
            r#"{{"clips":[{{"start_word":100,"end_word":149,"title":"{long}","hook":"","score":150,"reason":"{long}"}}]}}"#
        );
        let r = parse(&body).unwrap();
        let c = &r.clips[0];
        assert_eq!(c.title.chars().count(), 60);
        assert!(c.title.ends_with('…'));
        assert_eq!(c.reason.chars().count(), 200);
        assert_eq!(c.score, 100);
        assert!(c.hook.starts_with("w100"));
    }
}
