//! Распознавание «Турбо» — Groq `whisper-large-v3-turbo` в облаке (этап 10).
//!
//! `audio.wav` → части по паузам ([`plan`]) → Ogg Opus моно 32 кбит/с (`turbo/part_NN.ogg`)
//! → `POST {groq}/audio/transcriptions` ([`client`]) → разбор ([`parse`]) → склейка на
//! шкалу видео → те же инварианты, что у локального пути. Сырые ответы — `groq-asr.json`
//! (без ключа). Временные файлы — папка `turbo/`, удаляется после этапа.
//!
//! **Любой сбой → [`Outcome::Fallback`]:** этап распознаёт всё аудио локально (источники в
//! одном транскрипте не смешиваются), причина — в `transcript.json.fallbackReason` и
//! `job.log`. Регион и неверный ключ запоминаются до конца сеанса (общий `Session` с
//! выбором моментов). 429 с `retry-after` ≤ 60 с — ждём и повторяем (до 2 раз), дольше —
//! локально; 5xx — один повтор через 3 с. Видео длиннее 7200 с — сразу локально.

pub mod client;
pub mod parse;
pub mod plan;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::i18n::transcribe::{self as m, TurboWhy};
use crate::jobs::model::Stage;
use crate::jobs::stages::{StageCtx, StageError};
use crate::pipeline::audio::AUDIO_FILE;
use crate::pipeline::highlights::providers::ProviderError;
use crate::pipeline::highlights::run::{Blocked, LlmSettings};
use crate::settings::{LlmProvider, SecretKey};
use crate::sidecar::{RunOptions, Sidecar};
use client::{AsrError, Failure, Reply, Request};
use parse::PartWord;
use plan::Part;

pub use crate::pipeline::transcribe::words::Word;

pub const RAW_FILE: &str = "groq-asr.json";
pub const TURBO_DIR: &str = "turbo";
pub const MODEL_ID: &str = client::MODEL;

/// Часовой лимит Groq — 7200 с аудио: видео длиннее сразу распознаётся локально.
pub const MAX_DURATION_SEC: f64 = 7200.0;

/// Доли прогресса этапа: сжатие, отправка, ожидание ответа, разбор.
const SHARE_ENCODE: f64 = 10.0;
const SHARE_UPLOAD: f64 = 50.0;
const SHARE_WAIT: f64 = 35.0;

/// Зависимости «Турбо».
#[derive(Clone)]
pub struct TurboDeps {
    /// Ключи, базовый адрес Groq, User-Agent, сеанс (запомненные отказы).
    pub llm: LlmSettings,
    /// Лимит файла части (по умолчанию 25 МБ; debug `REELS_GROQ_ASR_PART_MB`).
    pub limit_bytes: u64,
    /// Только debug: `REELS_GROQ_ASR_FAIL`.
    pub fail: Option<String>,
    /// Дольше этого лимит не ждём — локально.
    pub max_rate_wait: Duration,
    pub max_rate_waits: u32,
    pub server_retry_pause: Duration,
    pub connect_timeout: Duration,
    /// Тишина в ответе дольше — таймаут.
    pub read_timeout: Duration,
}

impl TurboDeps {
    pub fn new(llm: LlmSettings) -> Self {
        Self {
            llm,
            limit_bytes: plan::LIMIT_BYTES,
            fail: None,
            max_rate_wait: Duration::from_secs(60),
            max_rate_waits: 2,
            server_retry_pause: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(120),
        }
    }

    /// С отладочными переменными (только debug): `REELS_GROQ_ASR_PART_MB`,
    /// `REELS_GROQ_ASR_FAIL`.
    pub fn from_env(llm: LlmSettings) -> Self {
        let mut d = Self::new(llm);
        if cfg!(debug_assertions) {
            if let Some(mb) = std::env::var("REELS_GROQ_ASR_PART_MB")
                .ok()
                .and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok())
                .filter(|v| *v > 0.0)
            {
                d.limit_bytes = (mb * 1_000_000.0) as u64;
            }
            d.fail = std::env::var("REELS_GROQ_ASR_FAIL")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty());
        }
        d
    }
}

/// Чем кончился «Турбо».
#[derive(Debug)]
pub enum Outcome {
    Done {
        words: Vec<Word>,
        /// Код языка whisper (из названия в ответе), если пришёл.
        language: Option<String>,
        parts: usize,
        bytes: u64,
    },
    Fallback {
        why: TurboWhy,
        detail: String,
    },
    Cancelled,
}

/// Что делать после сбоя запроса.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Retry(Duration),
    Fallback(TurboWhy),
    Cancel,
}

/// Решение по сбою (чистая функция): `rate_waits` / `server_retries` — уже сделано.
pub fn decide(e: &AsrError, rate_waits: u32, server_retries: u32, d: &TurboDeps) -> Action {
    match e {
        AsrError::Cancelled => Action::Cancel,
        AsrError::InvalidKey => Action::Fallback(TurboWhy::InvalidKey),
        AsrError::Region => Action::Fallback(TurboWhy::Region),
        AsrError::TooLarge => Action::Fallback(TurboWhy::TooLarge),
        AsrError::RateLimited(after) => match after {
            Some(a) if *a <= d.max_rate_wait && rate_waits < d.max_rate_waits => {
                Action::Retry((*a).max(Duration::from_millis(200)))
            }
            _ => Action::Fallback(TurboWhy::RateLimit),
        },
        AsrError::Server(_) if server_retries < 1 => Action::Retry(d.server_retry_pause),
        AsrError::Server(_) => Action::Fallback(TurboWhy::Server),
        AsrError::Network => Action::Fallback(TurboWhy::Network),
        AsrError::Timeout => Action::Fallback(TurboWhy::Timeout),
        AsrError::Rejected(_) => Action::Fallback(TurboWhy::BadResponse),
    }
}

/// Запись `groq-asr.json` по части.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RawPart {
    index: usize,
    start: f64,
    end: f64,
    own_start: f64,
    own_end: f64,
    bytes: u64,
    attempts: Vec<RawAttempt>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RawAttempt {
    status: Option<u16>,
    ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    response: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    schema_version: u32,
    model: &'static str,
    created_at: u64,
    parts: Vec<RawPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback: Option<String>,
}

fn fallback(why: TurboWhy, detail: impl Into<String>) -> Outcome {
    Outcome::Fallback {
        why,
        detail: detail.into(),
    }
}

/// Паузы около целевых границ (окна ±60 с), `silencedetect`.
async fn silences(
    ctx: &StageCtx,
    wav: &Path,
    duration: f64,
    n: usize,
    max_part: f64,
) -> Vec<(f64, f64)> {
    let window = plan::search_sec(max_part);
    let mut out = Vec::new();
    for k in 1..n {
        let target = duration * k as f64 / n as f64;
        let from = (target - window).max(0.0);
        let args: Vec<OsString> = vec![
            "-hide_banner".into(),
            "-nostdin".into(),
            "-nostats".into(),
            "-ss".into(),
            format!("{from:.3}").into(),
            "-t".into(),
            format!("{:.3}", 2.0 * window).into(),
            "-i".into(),
            wav.as_os_str().to_owned(),
            "-af".into(),
            format!("silencedetect=n=-35dB:d={}", plan::MIN_PAUSE_SEC).into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ];
        match ctx
            .sidecars
            .run(
                Sidecar::Ffmpeg,
                &args,
                &RunOptions::with_timeout(Duration::from_secs(60)),
            )
            .await
        {
            Ok(o) => out.extend(plan::parse_silences(&o.stderr_text(), from)),
            Err(e) => ctx.log.write(
                Some(Stage::Transcribe),
                &format!("silencedetect failed: {e}"),
            ),
        }
    }
    out
}

fn encode_args(wav: &Path, part: &Part, out: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["-hide_banner", "-nostdin", "-y", "-ss"]
        .into_iter()
        .map(OsString::from)
        .collect();
    a.push(format!("{:.3}", part.start).into());
    a.push("-t".into());
    a.push(format!("{:.3}", part.len()).into());
    a.push("-i".into());
    a.push(wav.as_os_str().to_owned());
    for x in [
        "-vn",
        "-map_metadata",
        "-1",
        "-ac",
        "1",
        "-ar",
        "16000",
        "-c:a",
        "libopus",
        "-b:a",
        "32k",
        "-application",
        "voip",
        "-vbr",
        "constrained",
        "-f",
        "ogg",
    ] {
        a.push(x.into());
    }
    a.push(out.as_os_str().to_owned());
    for x in ["-progress", "pipe:1", "-nostats"] {
        a.push(x.into());
    }
    a
}

fn mb(bytes: u64) -> String {
    let v = bytes as f64 / 1_000_000.0;
    format!("{v:.1}")
}

/// Запустить «Турбо». `duration` — длина видео (шкала `audio.wav`).
pub async fn run(ctx: &StageCtx, deps: &TurboDeps, duration: f64) -> Outcome {
    let l = ctx.lang();
    let log = |t: &str| {
        ctx.log
            .write(Some(Stage::Transcribe), &format!("turbo: {t}"))
    };
    if duration > MAX_DURATION_SEC {
        return fallback(TurboWhy::TooLong, format!("duration {duration:.0} s"));
    }
    if let Some(b) = deps.llm.session.blocked(LlmProvider::Groq) {
        let why = match b.kind {
            ProviderError::Region => Some(TurboWhy::Region),
            ProviderError::InvalidKey => Some(TurboWhy::InvalidKey),
            _ => None,
        };
        if let Some(why) = why {
            return fallback(why, format!("remembered in this session: {}", b.message));
        }
    }
    let key = match (deps.llm.keys.key(LlmProvider::Groq), &deps.fail) {
        (Some(k), _) => k,
        (None, Some(_)) => SecretKey::new("simulated-key-0000000000"),
        (None, None) => return fallback(TurboWhy::NoKey, "no Groq key"),
    };

    // 1. План частей.
    let wav = ctx.dir.join(AUDIO_FILE);
    let max_part = plan::max_part_sec(deps.limit_bytes);
    let n = plan::part_count(duration, max_part);
    let sil = if n > 1 {
        silences(ctx, &wav, duration, n, max_part).await
    } else {
        Vec::new()
    };
    let cuts = plan::cut_points(duration, n, &sil, max_part);
    let parts = plan::plan(duration, &cuts);
    log(&format!(
        "{} part(s) (limit {} MB, ≤ {:.0} s per part); cuts {:?}",
        parts.len(),
        mb(deps.limit_bytes),
        max_part,
        cuts
    ));

    // 2. Сжатие.
    let dir = ctx.dir.join(TURBO_DIR);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fallback(TurboWhy::Encode, format!("{}: {e}", dir.display()));
    }
    let total_len: f64 = parts.iter().map(Part::len).sum::<f64>().max(1e-9);
    let mut done_len = 0.0;
    let msg_encode = m::turbo_compressing(l);
    ctx.progress.report(0.0, Some(&msg_encode));
    let mut files = Vec::new();
    for p in &parts {
        let out = dir.join(format!("part_{:02}.ogg", p.index + 1));
        let base = done_len;
        let res = ctx
            .run_ffmpeg(&encode_args(&wav, p, &out), p.len(), |pct| {
                let f = (base + p.len() * pct / 100.0) / total_len;
                ctx.progress.report(SHARE_ENCODE * f, Some(&msg_encode));
                Ok(())
            })
            .await;
        match res {
            Ok(_) => {}
            Err(StageError::Cancelled) => return Outcome::Cancelled,
            Err(e) => return fallback(TurboWhy::Encode, format!("{e:?}")),
        }
        done_len += p.len();
        let bytes = match std::fs::read(&out) {
            Ok(b) => b,
            Err(e) => return fallback(TurboWhy::Encode, format!("{}: {e}", out.display())),
        };
        if bytes.len() as u64 > deps.limit_bytes {
            return fallback(
                TurboWhy::TooLarge,
                format!("part {} is {} bytes", p.index + 1, bytes.len()),
            );
        }
        files.push(bytes);
    }
    let total_bytes: u64 = files.iter().map(|f| f.len() as u64).sum();
    log(&format!(
        "compressed: {} bytes ({} MB) for {duration:.1} s",
        total_bytes,
        mb(total_bytes)
    ));

    // 3. Запросы.
    let client = match crate::net::http_client(
        &deps.llm.user_agent,
        deps.connect_timeout,
        Some(deps.read_timeout),
    ) {
        Ok(c) => c,
        Err(e) => return fallback(TurboWhy::Network, e),
    };
    let url = format!(
        "{}{}",
        deps.llm.groq_base.trim_end_matches('/'),
        client::PATH
    );
    let language = Some(ctx.job.options.language.trim()).filter(|s| *s != "auto" && !s.is_empty());
    let mut raw = RawFile {
        schema_version: 1,
        model: MODEL_ID,
        created_at: crate::jobs::clock::now_ms(),
        parts: Vec::new(),
        fallback: None,
    };
    let write_raw = |raw: &RawFile| {
        if let Ok(json) = serde_json::to_vec_pretty(raw) {
            let _ = crate::jobs::fsio::write_output(&ctx.dir.join(RAW_FILE), &json);
        }
    };
    let mut all: Vec<PartWord> = Vec::new();
    let mut detected: Option<String> = None;
    let mut filter_lines = Vec::new();
    let (mut rate_waits, mut server_retries) = (0u32, 0u32);
    let mut sent_before = 0u64;
    let count = parts.len();
    for (p, file) in parts.iter().zip(&files) {
        let part_no = (count > 1).then_some((p.index + 1, count));
        let mut entry = RawPart {
            index: p.index,
            start: p.start,
            end: p.end,
            own_start: p.own_start,
            own_end: p.own_end,
            bytes: file.len() as u64,
            attempts: Vec::new(),
        };
        let file_name = format!("part_{:02}.ogg", p.index + 1);
        let reply: Reply = loop {
            let sent = Arc::new(AtomicU64::new(0));
            let req = Request {
                url: url.clone(),
                key: &key,
                file,
                file_name: &file_name,
                language,
                // Отправка ~1 МБ/с в худшем разумном случае + ответ.
                timeout: Duration::from_secs(120 + file.len() as u64 / 1_000_000),
            };
            let started = Instant::now();
            let res = match deps.fail.as_deref().and_then(client::simulated) {
                Some(r) => r,
                None => {
                    let fut = client::send(&client, &req, &ctx.cancel, sent.clone());
                    tokio::pin!(fut);
                    let mut tick = tokio::time::interval(Duration::from_millis(250));
                    let body = file.len() as u64 + 1024;
                    let expected_wait = (p.len() / 150.0).max(1.5);
                    let mut upload_done: Option<Instant> = None;
                    loop {
                        tokio::select! {
                            r = &mut fut => break r,
                            _ = tick.tick() => {
                                let s = sent.load(Ordering::Relaxed).min(body);
                                let up = (sent_before + s) as f64 / (total_bytes + 1024 * count as u64) as f64;
                                if s < body {
                                    ctx.progress.report(
                                        SHARE_ENCODE + SHARE_UPLOAD * up.min(1.0),
                                        Some(&m::turbo_uploading(l, &mb(s.min(file.len() as u64)), &mb(file.len() as u64), part_no)),
                                    );
                                } else {
                                    let t0 = *upload_done.get_or_insert_with(Instant::now);
                                    let w = t0.elapsed().as_secs_f64() / expected_wait;
                                    let creep = 1.0 - (-w).exp();
                                    let part_share = p.len() / total_len;
                                    let before: f64 = parts[..p.index].iter().map(Part::len).sum::<f64>() / total_len;
                                    ctx.progress.report(
                                        SHARE_ENCODE + SHARE_UPLOAD * up.min(1.0)
                                            + SHARE_WAIT * (before + part_share * creep * 0.95),
                                        Some(&m::turbo_recognizing(l)),
                                    );
                                }
                            }
                        }
                    }
                }
            };
            let ms = started.elapsed().as_millis() as u64;
            match res {
                Ok(r) => {
                    log(&format!(
                        "part {}: HTTP {} in {:.1} s, {} bytes",
                        p.index + 1,
                        r.status,
                        ms as f64 / 1000.0,
                        file.len()
                    ));
                    break r;
                }
                Err(Failure {
                    kind,
                    status,
                    detail,
                    ..
                }) => {
                    log(&format!(
                        "part {}: {} {} in {:.1} s — {}",
                        p.index + 1,
                        kind.label(),
                        status.map(|s| format!("(HTTP {s})")).unwrap_or_default(),
                        ms as f64 / 1000.0,
                        detail.lines().next().unwrap_or("")
                    ));
                    entry.attempts.push(RawAttempt {
                        status,
                        ms,
                        response: None,
                        error: Some(format!("{}: {detail}", kind.label())),
                    });
                    match decide(&kind, rate_waits, server_retries, deps) {
                        Action::Cancel => return Outcome::Cancelled,
                        Action::Retry(pause) => {
                            if matches!(kind, AsrError::RateLimited(_)) {
                                rate_waits += 1;
                            } else {
                                server_retries += 1;
                            }
                            let pct = SHARE_ENCODE
                                + SHARE_UPLOAD * sent_before as f64 / total_bytes.max(1) as f64;
                            ctx.progress.rebase(pct);
                            let until = Instant::now() + pause;
                            while Instant::now() < until {
                                let left = until.saturating_duration_since(Instant::now());
                                ctx.progress.report(
                                    pct,
                                    Some(&m::turbo_rate_wait(l, left.as_secs_f64().ceil() as u64)),
                                );
                                tokio::select! {
                                    () = ctx.cancel.cancelled() => return Outcome::Cancelled,
                                    () = tokio::time::sleep(left.min(Duration::from_secs(1))) => {}
                                }
                            }
                            ctx.progress.rebase(pct);
                        }
                        Action::Fallback(why) => {
                            if matches!(why, TurboWhy::Region | TurboWhy::InvalidKey) {
                                deps.llm.session.block(
                                    LlmProvider::Groq,
                                    Blocked {
                                        kind: if why == TurboWhy::Region {
                                            ProviderError::Region
                                        } else {
                                            ProviderError::InvalidKey
                                        },
                                        message: kind.label(),
                                    },
                                );
                            }
                            raw.parts.push(entry);
                            raw.fallback = Some(format!("{why:?}: {}", kind.label()));
                            write_raw(&raw);
                            return fallback(why, format!("{}: {detail}", kind.label()));
                        }
                    }
                }
            }
        };
        sent_before += file.len() as u64;
        ctx.progress.report(
            SHARE_ENCODE
                + SHARE_UPLOAD
                + SHARE_WAIT * (p.own_end.min(duration) / duration.max(1e-9)),
            Some(&m::turbo_parsing(l)),
        );
        let value = serde_json::from_str::<serde_json::Value>(&reply.body).ok();
        entry.attempts.push(RawAttempt {
            status: Some(reply.status),
            ms: reply.ms,
            response: value.clone(),
            error: value
                .is_none()
                .then(|| reply.body.chars().take(2000).collect()),
        });
        raw.parts.push(entry);
        let resp = match parse::parse_response(&reply.body) {
            Ok(r) => r,
            Err(e) => {
                raw.fallback = Some(format!("BadResponse: {e}"));
                write_raw(&raw);
                return fallback(TurboWhy::BadResponse, e);
            }
        };
        let pw = parse::part_words(&resp, p.len());
        filter_lines.extend(pw.filter.log_lines());
        if pw.beyond_end > 0 {
            filter_lines.push(format!(
                "part {}: {} word(s) beyond the end of the audio dropped",
                p.index + 1,
                pw.beyond_end
            ));
        }
        if detected.is_none() {
            detected = pw.language.clone();
        }
        let last = p.index + 1 == count;
        all.extend(
            pw.words
                .into_iter()
                .map(|w| PartWord {
                    start: w.start + p.start,
                    end: w.end + p.start,
                    ..w
                })
                .filter(|w| plan::owns(p, last, w.start, w.end)),
        );
    }
    write_raw(&raw);
    for line in &filter_lines {
        log(line);
    }
    let words = parse::assemble(all, duration);
    if words.is_empty() {
        return fallback(TurboWhy::Empty, "no words after filtering");
    }
    let _ = crate::jobs::fsio::remove_any(&dir);
    let language = detected
        .as_deref()
        .and_then(crate::pipeline::transcribe::languages::code_for)
        .map(str::to_owned);
    if detected.is_some() && language.is_none() {
        log(&format!("unknown language in the response: {detected:?}"));
    }
    Outcome::Done {
        words,
        language,
        parts: count,
        bytes: total_bytes,
    }
}

#[cfg(test)]
mod tests;
