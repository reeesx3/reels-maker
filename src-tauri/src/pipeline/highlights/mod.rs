//! Этап `highlights`: `transcript.json` → выбор моментов (Gemini → Groq → эвристика) →
//! `clips.json` (+ `highlights.raw.json` — сырые ответы для отладки и калибровки).
//!
//! Модули:
//! - [`chunk`] — строки транскрипта с индексами слов, части с перекрытием, оценка токенов;
//! - [`prompt`] (+ `prompt.txt`), [`schema`] — промпт, JSON-схема, разбор и валидация;
//! - [`providers`] — клиенты Gemini и Groq;
//! - [`run`] — цепочка источников по частям, повторы, лимиты;
//! - [`boundaries`], [`select`], [`heuristic`] — привязка границ, отбор, эвристика.
//!
//! Отказ всех AI — не ошибка задачи: клипы выбирает эвристика, а `meta.fallbackReason`
//! объясняет пользователю, почему без AI. Ошибка этапа — только если в видео нет
//! фрагмента речи длиной `minSec` или не читается транскрипт.

pub mod boundaries;
pub mod chunk;
pub mod heuristic;
pub mod params;
#[cfg(any(debug_assertions, test))]
pub mod preview;
pub mod prompt;
pub mod providers;
pub mod run;
pub mod schema;
pub mod select;

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;

use std::path::Path;

use serde::Serialize;

use params::{ClipSpan, HighlightParams};
use run::{Event, Gathered, Input, LlmSettings};
use select::{
    CLIPS_FILE, CLIPS_SCHEMA_VERSION, Candidate, Clip, ClipProvider, ClipStatus, ClipsFile,
    ClipsMeta, SelectOutcome,
};

use crate::jobs::clock::now_ms;
use crate::jobs::fsio::write_output;
use crate::jobs::model::{JobOptions, Stage};
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::pipeline::audio::read_source;
use crate::pipeline::transcribe::words::Word;
use crate::pipeline::transcribe::{TRANSCRIPT_FILE, Transcript};
use crate::settings::LlmProvider;

pub const RAW_FILE: &str = "highlights.raw.json";

/// Строка о конфиденциальности (решение 14; онбординг этапа 10 скажет это явно).
pub const PRIVACY_NOTE: &str = "Gemini, бесплатный тариф: присланный текст транскрипта Google может использовать для улучшения своих продуктов. Аудио в облако не отправляется";

/// Зависимости этапа (подменяются в тестах).
#[derive(Clone)]
pub struct HighlightDeps {
    pub llm: LlmSettings,
    pub params: HighlightParams,
}

pub struct HighlightStage {
    deps: HighlightDeps,
}

impl HighlightStage {
    pub fn new(deps: HighlightDeps) -> Self {
        Self { deps }
    }
}

/// `highlights.raw.json`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RawFile<'a> {
    pub prompt_version: &'a str,
    pub created_at: u64,
    pub requests: &'a [run::RawEntry],
}

/// Проверка опций задачи: `5 ≤ minSec < maxSec ≤ 90`, `1 ≤ clipCount ≤ 20`.
pub fn validate_options(o: &JobOptions) -> Result<(ClipSpan, usize), StageError> {
    let ok = o.min_sec.is_finite()
        && o.max_sec.is_finite()
        && o.min_sec >= 5.0
        && o.min_sec < o.max_sec
        && o.max_sec <= 90.0;
    if !ok {
        return Err(StageError::failed(format!(
            "Неверная длительность клипов: {}–{} с (нужно 5 ≤ мин < макс ≤ 90)",
            o.min_sec, o.max_sec
        )));
    }
    if !(1..=20).contains(&o.clip_count) {
        return Err(StageError::failed(format!(
            "Неверное число клипов: {} (нужно от 1 до 20)",
            o.clip_count
        )));
    }
    Ok((
        ClipSpan {
            min_sec: o.min_sec,
            max_sec: o.max_sec,
        },
        o.clip_count as usize,
    ))
}

fn fmt_sec(x: f64) -> String {
    if (x - x.round()).abs() < 1e-9 {
        format!("{}", x.round() as i64)
    } else {
        format!("{x:.1}")
    }
}

fn read_transcript(dir: &Path) -> Result<Transcript, StageError> {
    let text = std::fs::read_to_string(dir.join(TRANSCRIPT_FILE)).map_err(|e| {
        StageError::with_detail(
            "Нет расшифровки речи — перезапустите обработку с распознавания",
            format!("{TRANSCRIPT_FILE}: {e}"),
        )
    })?;
    serde_json::from_str(&text).map_err(|e| {
        StageError::with_detail(
            "Расшифровка речи повреждена — перезапустите обработку с распознавания",
            format!("{TRANSCRIPT_FILE}: {e}"),
        )
    })
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), StageError> {
    let bytes = serde_json::to_vec_pretty(v).map_err(|e| {
        StageError::with_detail("Не удалось записать результат этапа", e.to_string())
    })?;
    write_output(path, &bytes).map_err(|e| {
        StageError::with_detail(
            "Не удалось записать результат этапа",
            format!("{}: {e}", path.display()),
        )
    })
}

/// Строка лога по итоговому клипу.
pub fn clip_line(c: &Clip, words: &[Word]) -> String {
    format!(
        "{} {:.2}–{:.2} ({:.1} с) score {} [{}] «{}»",
        c.id,
        c.start,
        c.end,
        c.end - c.start,
        c.score,
        c.provider.as_str(),
        schema::first_words(words, c.start_word, c.end_word, 8)
    )
}

impl StageRunner for HighlightStage {
    fn stage(&self) -> Stage {
        Stage::Highlights
    }

    fn outputs(&self) -> Vec<String> {
        vec![RAW_FILE.into(), CLIPS_FILE.into()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            let p = &self.deps.params;
            let (span, count) = validate_options(&ctx.job.options)?;
            let tr = read_transcript(&ctx.dir)?;
            let source = read_source(&ctx.dir)?;
            let duration = if source.duration_sec > 0.0 {
                source
                    .duration_sec
                    .max(tr.words.last().map_or(0.0, |w| w.end))
            } else {
                tr.duration
            };
            let words = &tr.words;
            let log = |s: &str| ctx.log.write(Some(Stage::Highlights), s);
            log(&format!(
                "слов {}, длительность {:.1} с, язык {}, клипов до {count}, {}–{} с, промпт {}",
                words.len(),
                duration,
                tr.language,
                fmt_sec(span.min_sec),
                fmt_sec(span.max_sec),
                prompt::PROMPT_VERSION
            ));
            if select::any_window(words, duration, span, p).is_none() {
                return Err(StageError::failed(format!(
                    "В видео нет фрагмента речи длиннее {} с",
                    fmt_sec(span.min_sec)
                )));
            }
            ctx.progress.report(0.0, Some("Выбор моментов"));

            let lines = chunk::build_lines(words, p);
            let input = Input {
                words,
                lines: &lines,
                duration,
                span,
                count,
                language: &tr.language,
                params: p,
            };
            let report = |e: Event| match e {
                Event::Progress { pct, message } => {
                    // Последние проценты — на отбор и запись.
                    ctx.progress.report(pct * 0.95, Some(&message));
                }
                Event::Rebase(pct) => ctx.progress.rebase(pct * 0.95),
                Event::Log(s) => log(&s),
            };
            let gathered: Gathered = run::gather(&input, &self.deps.llm, &ctx.cancel, &report)
                .await
                .map_err(|_| StageError::Cancelled)?;
            if gathered.used.contains(&LlmProvider::Gemini) {
                log(PRIVACY_NOTE);
            }
            ctx.progress.report(95.0, Some("Отбор клипов"));

            let (out, fell_back) =
                choose_clips(gathered.candidates.clone(), words, duration, span, count, p);
            for l in &out.log {
                log(l);
            }
            let mut meta = ClipsMeta {
                providers: gathered.chunk_providers.clone(),
                models: gathered.models.clone(),
                prompt_version: prompt::PROMPT_VERSION.into(),
                chunks: gathered.chunks,
                fallback_reason: gathered.fallback_reason.clone(),
                created_at: now_ms(),
            };
            if fell_back && meta.providers.iter().any(|p| *p != ClipProvider::Heuristic) {
                meta.providers = vec![ClipProvider::Heuristic];
                meta.models.clear();
                meta.fallback_reason =
                    Some("Клипы от AI не прошли проверку — моменты выбраны автоматически".into());
                log("клипы от AI не прошли проверку — эвристика");
            }
            for e in select::check_invariants(&out.clips, words, duration, span) {
                log(&format!("нарушен инвариант clips.json: {e}"));
            }
            if out.clips.is_empty() {
                return Err(StageError::failed(format!(
                    "В видео нет фрагмента речи длиннее {} с",
                    fmt_sec(span.min_sec)
                )));
            }
            let file = ClipsFile {
                schema_version: CLIPS_SCHEMA_VERSION,
                meta,
                clips: out.clips,
            };
            let raw = RawFile {
                prompt_version: prompt::PROMPT_VERSION,
                created_at: now_ms(),
                requests: &gathered.raw,
            };
            write_json(&ctx.dir.join(RAW_FILE), &raw)?;
            write_json(&ctx.dir.join(CLIPS_FILE), &file)?;
            log(&format!(
                "клипов: {} (источники по частям: {})",
                file.clips.len(),
                file.meta
                    .providers
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            for c in &file.clips {
                log(&format!("  {}", clip_line(c, words)));
            }
            ctx.progress.report(100.0, None);
            Ok(())
        })
    }
}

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
