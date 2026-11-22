//! Оркестратор выбора моментов: части → цепочка источников по каждой части
//! (Gemini → Groq → эвристика) → кандидаты. Отбор и запись — в `super` (этап).
//!
//! Правила (решения 1 и 10 промпта этапа 4):
//! - нет ключа → источник пропускается без сетевого запроса;
//! - регион / неверный ключ / дневная квота → без повторов, сразу следующий источник;
//!   сбой запоминается до конца сеанса приложения ([`Session`]);
//! - 429 / 5xx / таймаут → до 2 повторов с паузой (`Retry-After` / `RetryInfo`, иначе
//!   2 → 6 с), потом следующий источник;
//! - нет соединения → без повторов; с первого сетевого сбоя у всех следующих запросов
//!   общий бюджет [`LlmSettings::offline_budget`] (~20 с), потом эвристика;
//! - ответ не разобрался → один повтор «исправь» с текстом ошибки, потом следующий источник;
//! - Groq 413 → часть делится пополам; перед запросом Groq ждём, если по
//!   `x-ratelimit-*` токенов в минуте не хватит;
//! - все отказали → эвристика по этой части. Это не ошибка задачи.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::chunk::{
    Chunk, Line, chunk_by_time, chunk_by_tokens, chunk_tokens, estimate_tokens, split_by_tokens,
    split_chunk, want_for,
};
use super::heuristic::heuristic_candidates;
use super::params::{ClipSpan, HighlightParams};
use super::prompt::{PromptCtx, build_prompt, user_header};
use super::providers::gemini::GeminiClient;
use super::providers::groq::GroqClient;
use super::providers::{
    self, ChunkRequest, FailMode, Provider, ProviderError, ProviderFailure, ProviderFuture,
    RateInfo, RawResponse, Usage,
};
use super::schema::{parse_response, response_schema};
use super::select::{Candidate, ClipProvider};
use crate::pipeline::transcribe::words::Word;
use crate::settings::{ApiKeys, LlmProvider, SecretKey, redact};
use crate::sidecar::CancellationToken;

/// Ожидание с отменой (в тестах — без настоящего сна).
pub trait Sleeper: Send + Sync {
    /// `Err(())` — отмена.
    fn sleep<'a>(
        &'a self,
        d: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), ()>> + Send + 'a>>;
}

pub struct TokioSleeper;

impl Sleeper for TokioSleeper {
    fn sleep<'a>(
        &'a self,
        d: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), ()>> + Send + 'a>> {
        Box::pin(async move {
            tokio::select! {
                _ = cancel.cancelled() => Err(()),
                _ = tokio::time::sleep(d) => Ok(()),
            }
        })
    }
}

/// Только debug: использовать только этот источник (`REELS_LLM_FORCE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Force {
    Gemini,
    Groq,
    Heuristic,
}

impl Force {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gemini" => Some(Self::Gemini),
            "groq" => Some(Self::Groq),
            "heuristic" => Some(Self::Heuristic),
            _ => None,
        }
    }
}

/// Почему источник недоступен до конца сеанса.
#[derive(Debug, Clone, PartialEq)]
pub struct Blocked {
    pub kind: ProviderError,
    pub message: String,
}

/// Состояние на время работы приложения: источники, которые отказали по региону,
/// ключу или квоте (чтобы не стучаться в них на каждой части и в каждой задаче).
/// Смена ключа снимает блокировку этого источника ([`Session::unblock`]).
#[derive(Debug, Default)]
pub struct Session {
    blocked: Mutex<HashMap<LlmProvider, Blocked>>,
}

impl Session {
    pub fn blocked(&self, p: LlmProvider) -> Option<Blocked> {
        self.blocked.lock().ok()?.get(&p).cloned()
    }

    pub fn block(&self, p: LlmProvider, b: Blocked) {
        if let Ok(mut m) = self.blocked.lock() {
            m.insert(p, b);
        }
    }

    pub fn unblock(&self, p: LlmProvider) {
        if let Ok(mut m) = self.blocked.lock() {
            m.remove(&p);
        }
    }
}

/// Настройки источников (зависимости этапа; тесты подменяют адреса, часы и ключи).
#[derive(Clone)]
pub struct LlmSettings {
    pub keys: ApiKeys,
    pub user_agent: String,
    pub gemini_base: String,
    pub groq_base: String,
    pub gemini_model: String,
    pub groq_model: String,
    pub gemini_thinking: String,
    pub force: Option<Force>,
    pub fail: Vec<(LlmProvider, FailMode)>,
    /// После первого сетевого сбоя — не дольше стольких секунд до эвристики.
    pub offline_budget: Duration,
    /// Паузы перед повторами без `Retry-After`.
    pub retry_pauses: [Duration; 2],
    /// `Retry-After` больше этого — не ждём, а идём к следующему источнику.
    pub max_wait: Duration,
    pub gemini_timeout: Duration,
    pub groq_timeout: Duration,
    pub sleeper: Arc<dyn Sleeper>,
    pub session: Arc<Session>,
}

impl LlmSettings {
    /// Настройки приложения. Отладочные переменные — только в debug.
    pub fn new(keys: ApiKeys, user_agent: String, session: Arc<Session>) -> Self {
        let mut s = Self {
            keys,
            user_agent,
            gemini_base: providers::GEMINI_BASE_URL.into(),
            groq_base: providers::GROQ_BASE_URL.into(),
            gemini_model: providers::GEMINI_MODEL.into(),
            groq_model: providers::GROQ_MODEL.into(),
            gemini_thinking: providers::GEMINI_THINKING.into(),
            force: None,
            fail: Vec::new(),
            offline_budget: Duration::from_secs(20),
            retry_pauses: [Duration::from_secs(2), Duration::from_secs(6)],
            max_wait: Duration::from_secs(90),
            gemini_timeout: providers::GEMINI_TIMEOUT,
            groq_timeout: providers::GROQ_TIMEOUT,
            sleeper: Arc::new(TokioSleeper),
            session,
        };
        #[cfg(debug_assertions)]
        s.apply_debug_env();
        s
    }

    /// `REELS_GEMINI_MODEL`, `REELS_GROQ_MODEL`, `REELS_LLM_FORCE`,
    /// `REELS_LLM_BASE_URL_GEMINI`, `REELS_LLM_BASE_URL_GROQ`, `REELS_LLM_FAIL`.
    #[cfg(debug_assertions)]
    fn apply_debug_env(&mut self) {
        let var = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        if let Some(v) = var("REELS_GEMINI_MODEL") {
            self.gemini_model = v;
        }
        if let Some(v) = var("REELS_GROQ_MODEL") {
            self.groq_model = v;
        }
        if let Some(v) = var("REELS_GEMINI_THINKING") {
            self.gemini_thinking = v;
        }
        if let Some(v) = var("REELS_LLM_BASE_URL_GEMINI") {
            self.gemini_base = v;
        }
        if let Some(v) = var("REELS_LLM_BASE_URL_GROQ") {
            self.groq_base = v;
        }
        self.force = var("REELS_LLM_FORCE").and_then(|v| Force::parse(&v));
        if let Some(v) = var("REELS_LLM_FAIL") {
            self.fail = providers::parse_fail_spec(&v);
        }
    }

    fn model_of(&self, p: LlmProvider) -> &str {
        match p {
            LlmProvider::Gemini => &self.gemini_model,
            LlmProvider::Groq => &self.groq_model,
        }
    }

    /// Клиент источника с этим ключом.
    pub fn client(&self, p: LlmProvider, key: SecretKey) -> Result<Arc<dyn Provider>, String> {
        if let Some((_, mode)) = self.fail.iter().find(|(fp, _)| *fp == p) {
            return Ok(Arc::new(Simulated {
                id: p,
                model: self.model_of(p).to_owned(),
                mode: *mode,
            }));
        }
        let http = crate::net::http_client(&self.user_agent, providers::CONNECT_TIMEOUT, None)?;
        Ok(match p {
            LlmProvider::Gemini => Arc::new(
                GeminiClient::new(
                    http,
                    &self.gemini_base,
                    key,
                    &self.gemini_model,
                    &self.gemini_thinking,
                )
                .with_timeout(self.gemini_timeout),
            ),
            LlmProvider::Groq => Arc::new(
                GroqClient::new(
                    http,
                    &self.groq_base,
                    key,
                    &self.groq_model,
                    providers::GROQ_REASONING,
                )
                .with_timeout(self.groq_timeout),
            ),
        })
    }
}

/// Только debug: источник, который вместо сети возвращает заданный сбой.
struct Simulated {
    id: LlmProvider,
    model: String,
    mode: FailMode,
}

impl Provider for Simulated {
    fn id(&self) -> LlmProvider {
        self.id
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn select<'a>(
        &'a self,
        _: &'a ChunkRequest,
        _: &'a CancellationToken,
    ) -> ProviderFuture<'a, RawResponse> {
        Box::pin(async move { self.mode.result() })
    }
    fn check_key<'a>(&'a self, _: &'a CancellationToken) -> ProviderFuture<'a, ()> {
        Box::pin(async move { self.mode.result().map(|_| ()) })
    }
    fn simulated(&self) -> bool {
        true
    }
}

/// Сообщения оркестратора этапу.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Progress {
        pct: f64,
        message: String,
    },
    /// Начать отсчёт ETA заново с этого процента (до и после паузы).
    Rebase(f64),
    Log(String),
}

/// Запись `highlights.raw.json` по одному запросу (без ключа и без транскрипта).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RawEntry {
    pub provider: LlmProvider,
    pub model: String,
    /// Часть: «2/3», подчасть Groq — «2/3 · 1».
    pub chunk: String,
    pub attempt: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub sec: f64,
    pub usage: Usage,
    /// `ok`, `invalid` или вид сбоя.
    pub outcome: String,
    /// Оценка токенов промпта (для калибровки коэффициентов).
    pub estimated_input_tokens: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Мс Unix-времени.
    pub at: u64,
}

/// Что собрал оркестратор.
#[derive(Debug, Clone, Default)]
pub struct Gathered {
    pub candidates: Vec<Candidate>,
    /// Источник по каждой части (по порядку).
    pub chunk_providers: Vec<ClipProvider>,
    /// Модели, которые дали клипы (по порядку первого использования).
    pub models: Vec<String>,
    pub chunks: usize,
    /// По-русски, для UI; `None` — всё от первого источника цепочки.
    pub fallback_reason: Option<String>,
    pub raw: Vec<RawEntry>,
    /// Какие источники использовались (для строки о конфиденциальности).
    pub used: Vec<LlmProvider>,
}

pub struct Cancelled;

/// Вход оркестратора.
pub struct Input<'a> {
    pub words: &'a [Word],
    pub lines: &'a [Line],
    pub duration: f64,
    pub span: ClipSpan,
    pub count: usize,
    pub language: &'a str,
    pub params: &'a HighlightParams,
}

/// Почему источник не дал клипы части.
#[derive(Debug, Clone)]
struct ChainFail {
    kind: Option<ProviderError>,
    /// По-русски, коротко: «недоступен в вашем регионе», «лимит запросов».
    reason: String,
}

fn reason_text(kind: &ProviderError) -> &'static str {
    match kind {
        ProviderError::Region => "недоступен в вашем регионе",
        ProviderError::InvalidKey => "ключ не подходит",
        ProviderError::Quota => "дневной лимит исчерпан",
        ProviderError::RateLimited { .. } => "лимит запросов",
        ProviderError::Server => "сервер не отвечает",
        ProviderError::Timeout => "не ответил вовремя",
        ProviderError::Network => "нет соединения",
        ProviderError::TooLarge => "запрос слишком большой",
        ProviderError::BadResponse => "ответ не по формату",
        ProviderError::Rejected => "запрос отклонён",
        ProviderError::Cancelled => "отмена",
    }
}

struct Run<'a> {
    input: &'a Input<'a>,
    cfg: &'a LlmSettings,
    cancel: &'a CancellationToken,
    report: &'a (dyn Fn(Event) + Send + Sync),
    keys: Vec<SecretKey>,
    raw: Mutex<Vec<RawEntry>>,
    /// Момент первого сетевого сбоя (бюджет до эвристики).
    net_fail_at: Mutex<Option<Instant>>,
    /// Последнее состояние лимита Groq и когда оно получено.
    groq_rate: Mutex<Option<(RateInfo, Instant)>>,
    /// Текущий процент (для пауз).
    pct: Mutex<f64>,
}

const GROQ_EXPECTED_OUTPUT: usize = 1500;

impl Run<'_> {
    fn log(&self, s: impl Into<String>) {
        (self.report)(Event::Log(redact(&s.into(), &self.key_refs())));
    }

    fn key_refs(&self) -> Vec<&SecretKey> {
        self.keys.iter().collect()
    }

    fn progress(&self, pct: f64, message: impl Into<String>) {
        if let Ok(mut p) = self.pct.lock() {
            *p = pct;
        }
        (self.report)(Event::Progress {
            pct,
            message: message.into(),
        });
    }

    fn current_pct(&self) -> f64 {
        self.pct.lock().map(|p| *p).unwrap_or(0.0)
    }

    /// Пауза с обратным отсчётом в сообщении прогресса; ETA на время паузы скрыт.
    async fn wait(&self, d: Duration, what: &str) -> Result<(), Cancelled> {
        let pct = self.current_pct();
        (self.report)(Event::Rebase(pct));
        let total = d.as_secs_f64();
        let mut left = total;
        while left > 0.0 {
            let step = left.min(1.0);
            (self.report)(Event::Progress {
                pct,
                message: format!("{what} — ждём {} с", left.ceil() as u64),
            });
            self.cfg
                .sleeper
                .sleep(Duration::from_secs_f64(step), self.cancel)
                .await
                .map_err(|_| Cancelled)?;
            left -= step;
        }
        (self.report)(Event::Rebase(pct));
        Ok(())
    }

    fn push_raw(&self, e: RawEntry) {
        if let Ok(mut r) = self.raw.lock() {
            r.push(e);
        }
    }

    fn chunk_label(&self, chunk: &Chunk, total: usize, sub: Option<usize>) -> String {
        match sub {
            Some(k) => format!("{}/{} · {}", chunk.index + 1, total, k + 1),
            None => format!("{}/{}", chunk.index + 1, total),
        }
    }

    /// Бюджет без сети: сколько осталось (если сетевой сбой уже был).
    fn offline_left(&self) -> Option<Duration> {
        let at = (*self.net_fail_at.lock().ok()?)?;
        Some(self.cfg.offline_budget.saturating_sub(at.elapsed()))
    }

    /// Один запрос с повторами (429 / 5xx / таймаут, «исправь»).
    #[allow(clippy::too_many_arguments)]
    async fn request(
        &self,
        prov: &dyn Provider,
        chunk: &Chunk,
        chunks_total: usize,
        label: &str,
    ) -> Result<Result<Vec<Candidate>, ChainFail>, Cancelled> {
        let inp = self.input;
        let ctx = PromptCtx {
            words: inp.words,
            lines: inp.lines,
            span: inp.span,
            language: inp.language,
            total_dur: inp.duration,
            chunks_total,
        };
        let schema = response_schema();
        let max_output = match prov.id() {
            LlmProvider::Gemini => 8192,
            LlmProvider::Groq => inp.params.groq_max_completion,
        };
        let mut fix: Option<String> = None;
        let mut fixed_once = false;
        // Годные клипы первого ответа, если повтор «исправь» был из-за того, что
        // отброшенных больше, чем годных: объединяются с ответом на повтор.
        let mut kept: Vec<Candidate> = Vec::new();
        let mut retries = 0usize;
        let mut attempt = 0u32;
        loop {
            if self.cancel.is_cancelled() {
                return Err(Cancelled);
            }
            attempt += 1;
            let prompt = build_prompt(&ctx, chunk, fix.as_deref());
            let est = estimate_tokens(&prompt.system, inp.params)
                + estimate_tokens(&prompt.user, inp.params);
            if prov.id() == LlmProvider::Groq {
                self.groq_pace(est).await?;
            }
            let req = ChunkRequest {
                prompt,
                schema: schema.clone(),
                max_output_tokens: max_output,
            };

            let result = match self.offline_left() {
                Some(left) if left.is_zero() => Err(ProviderFailure::new(
                    ProviderError::Network,
                    "нет сети: бюджет ожидания исчерпан",
                )),
                Some(left) => {
                    match tokio::time::timeout(left, prov.select(&req, self.cancel)).await {
                        Ok(r) => r,
                        Err(_) => Err(ProviderFailure::new(
                            ProviderError::Network,
                            "нет сети: бюджет ожидания исчерпан",
                        )),
                    }
                }
                None => prov.select(&req, self.cancel).await,
            };
            let at = crate::jobs::clock::now_ms();
            match result {
                Ok(resp) => {
                    if let Ok(mut n) = self.net_fail_at.lock() {
                        *n = None;
                    }
                    if prov.id() == LlmProvider::Groq
                        && let Ok(mut g) = self.groq_rate.lock()
                    {
                        *g = Some((resp.rate, Instant::now()));
                    }
                    let parsed = parse_response(
                        &resp.text, chunk, inp.lines, inp.words, inp.span, inp.params,
                    );
                    self.log(format!(
                        "{} {} · часть {label}, попытка {attempt}: HTTP {} за {:.1} с, токены: {}",
                        prov.id().label(),
                        prov.model(),
                        resp.status,
                        resp.elapsed.as_secs_f64(),
                        resp.usage.describe()
                    ));
                    let ok = parsed.is_ok();
                    self.push_raw(RawEntry {
                        provider: prov.id(),
                        model: prov.model().into(),
                        chunk: label.into(),
                        attempt,
                        status: Some(resp.status),
                        sec: round2(resp.elapsed.as_secs_f64()),
                        usage: resp.usage,
                        outcome: if ok { "ok" } else { "invalid" }.into(),
                        estimated_input_tokens: est,
                        text: Some(redact(&resp.text, &self.key_refs())),
                        error: parsed.as_ref().err().map(|e| e.to_string()),
                        at,
                    });
                    match parsed {
                        Ok(p) => {
                            for n in &p.notes {
                                self.log(format!("  {n}"));
                            }
                            for r in &p.rejected {
                                self.log(format!("  отброшен ответ модели: {r}"));
                            }
                            let provider = match prov.id() {
                                LlmProvider::Gemini => ClipProvider::Gemini,
                                LlmProvider::Groq => ClipProvider::Groq,
                            };
                            let rejected = p.rejected.clone();
                            let cands: Vec<Candidate> = p
                                .clips
                                .into_iter()
                                .map(|c| Candidate {
                                    start_word: c.start_word,
                                    end_word: c.end_word,
                                    title: c.title,
                                    hook: c.hook,
                                    score: c.score,
                                    reason: c.reason,
                                    provider,
                                    chunk: chunk.index,
                                })
                                .collect();
                            if !fixed_once && rejected.len() > cands.len() {
                                fixed_once = true;
                                fix = Some(format!(
                                    "{} of your {} clips were rejected: {}. Every clip must last {}-{} seconds. Return the full list again with all clips within this duration.",
                                    rejected.len(),
                                    rejected.len() + cands.len(),
                                    rejected.join("; "),
                                    inp.span.min_sec,
                                    inp.span.max_sec
                                ));
                                self.log(format!(
                                    "  отброшено больше, чем годных ({} из {}) — повтор с просьбой исправить",
                                    rejected.len(),
                                    rejected.len() + cands.len()
                                ));
                                kept = cands;
                                continue;
                            }
                            kept.extend(cands);
                            return Ok(Ok(kept));
                        }
                        Err(e) => {
                            self.log(format!("  ответ не прошёл проверку: {e}"));
                            if fixed_once && !kept.is_empty() {
                                return Ok(Ok(kept));
                            }
                            if fixed_once {
                                return Ok(Err(ChainFail {
                                    kind: Some(ProviderError::BadResponse),
                                    reason: reason_text(&ProviderError::BadResponse).into(),
                                }));
                            }
                            fixed_once = true;
                            fix = Some(e.to_string());
                            self.log("  повтор с просьбой исправить ответ");
                            continue;
                        }
                    }
                }
                Err(f) => {
                    self.push_raw(RawEntry {
                        provider: prov.id(),
                        model: prov.model().into(),
                        chunk: label.into(),
                        attempt,
                        status: f.status,
                        sec: round2(f.elapsed.as_secs_f64()),
                        usage: Usage::default(),
                        outcome: f.kind.label().into(),
                        estimated_input_tokens: est,
                        text: None,
                        error: Some(redact(&f.detail, &self.key_refs())),
                        at,
                    });
                    self.log(format!(
                        "{} {} · часть {label}, попытка {attempt}: {}{} — {}",
                        prov.id().label(),
                        prov.model(),
                        f.kind.label(),
                        f.status.map(|s| format!(" (HTTP {s})")).unwrap_or_default(),
                        first_line(&redact(&f.detail, &self.key_refs()), 300)
                    ));
                    match &f.kind {
                        ProviderError::Cancelled => return Err(Cancelled),
                        ProviderError::Region
                        | ProviderError::InvalidKey
                        | ProviderError::Quota => {
                            self.cfg.session.block(
                                prov.id(),
                                Blocked {
                                    kind: f.kind.clone(),
                                    message: reason_text(&f.kind).into(),
                                },
                            );
                            return Ok(Err(ChainFail {
                                kind: Some(f.kind.clone()),
                                reason: reason_text(&f.kind).into(),
                            }));
                        }
                        ProviderError::Network => {
                            if let Ok(mut n) = self.net_fail_at.lock() {
                                n.get_or_insert_with(Instant::now);
                            }
                            return Ok(Err(ChainFail {
                                kind: Some(ProviderError::Network),
                                reason: reason_text(&ProviderError::Network).into(),
                            }));
                        }
                        ProviderError::TooLarge | ProviderError::Rejected => {
                            return Ok(Err(ChainFail {
                                kind: Some(f.kind.clone()),
                                reason: reason_text(&f.kind).into(),
                            }));
                        }
                        ProviderError::BadResponse => {
                            if fixed_once && !kept.is_empty() {
                                return Ok(Ok(kept));
                            }
                            if fixed_once {
                                return Ok(Err(ChainFail {
                                    kind: Some(f.kind.clone()),
                                    reason: reason_text(&f.kind).into(),
                                }));
                            }
                            fixed_once = true;
                            fix = Some(first_line(&f.detail, 300));
                            continue;
                        }
                        ProviderError::RateLimited { retry_after } => {
                            if retries >= self.cfg.retry_pauses.len() {
                                return Ok(Err(ChainFail {
                                    kind: Some(f.kind.clone()),
                                    reason: reason_text(&f.kind).into(),
                                }));
                            }
                            let pause = retry_after
                                .unwrap_or(self.cfg.retry_pauses[retries])
                                .max(Duration::from_millis(200));
                            if pause > self.cfg.max_wait {
                                self.log(format!(
                                    "  ждать {} с — слишком долго, следующий источник",
                                    pause.as_secs()
                                ));
                                return Ok(Err(ChainFail {
                                    kind: Some(f.kind.clone()),
                                    reason: reason_text(&f.kind).into(),
                                }));
                            }
                            retries += 1;
                            self.log(format!(
                                "  повтор {retries} через {:.1} с (лимит запросов)",
                                pause.as_secs_f64()
                            ));
                            self.wait(pause, &format!("Лимит запросов {}", prov.id().label()))
                                .await?;
                        }
                        ProviderError::Server | ProviderError::Timeout => {
                            if retries >= self.cfg.retry_pauses.len() {
                                return Ok(Err(ChainFail {
                                    kind: Some(f.kind.clone()),
                                    reason: reason_text(&f.kind).into(),
                                }));
                            }
                            let pause = self.cfg.retry_pauses[retries];
                            retries += 1;
                            self.log(format!(
                                "  повтор {retries} через {:.0} с ({})",
                                pause.as_secs_f64(),
                                f.kind.label()
                            ));
                            self.wait(pause, &format!("{} не отвечает", prov.id().label()))
                                .await?;
                        }
                    }
                }
            }
        }
    }

    /// Перед запросом Groq: если по последним `x-ratelimit-*` токенов в минуте не
    /// хватит на этот запрос, ждём сброса.
    async fn groq_pace(&self, est_input: usize) -> Result<(), Cancelled> {
        let need = (est_input + GROQ_EXPECTED_OUTPUT) as u64;
        let wait = {
            let g = self.groq_rate.lock().ok().and_then(|g| *g);
            match g {
                Some((rate, at)) => match (rate.remaining_tokens, rate.reset_tokens) {
                    (Some(rem), Some(reset)) if rem < need => reset.checked_sub(at.elapsed()),
                    _ => None,
                },
                None => None,
            }
        };
        if let Some(w) = wait.filter(|w| !w.is_zero()) {
            let w = w + Duration::from_millis(500);
            self.log(format!(
                "Groq: до лимита токенов в минуту не хватает — ждём {:.1} с",
                w.as_secs_f64()
            ));
            self.wait(w, "Лимит запросов Groq").await?;
            if let Ok(mut g) = self.groq_rate.lock() {
                *g = None;
            }
        }
        Ok(())
    }

    /// Groq по части: подчасти по бюджету токенов, 413 → пополам.
    async fn groq_chunk(
        &self,
        prov: &dyn Provider,
        chunk: &Chunk,
        chunks_total: usize,
    ) -> Result<(Vec<Candidate>, Option<ChainFail>), Cancelled> {
        let inp = self.input;
        let p = inp.params;
        // Бюджет на транскрипт: вход минус системная инструкция, заголовок и схема.
        let overhead = estimate_tokens(
            &super::prompt::system_text(chunk.want, inp.span, inp.language),
            p,
        ) + estimate_tokens(&user_header(chunk, chunks_total, inp.duration), p)
            + estimate_tokens(&response_schema().to_string(), p)
            + 120;
        let budget = p.groq_input_tokens.saturating_sub(overhead).max(500);
        let want_of = |d: f64| want_for(inp.count, d, inp.duration, p);
        let mut queue: Vec<Chunk> = if chunk_tokens(chunk, inp.words, inp.lines, p) <= budget {
            vec![chunk.clone()]
        } else {
            split_by_tokens(
                chunk,
                inp.words,
                inp.lines,
                budget,
                p.groq_overlap_sec,
                p,
                want_of,
            )
        };
        let subs = queue.len() > 1;
        let mut out = Vec::new();
        let mut k = 0usize;
        while !queue.is_empty() {
            let sub = queue.remove(0);
            let label = self.chunk_label(chunk, chunks_total, subs.then_some(k));
            match self.request(prov, &sub, chunks_total, &label).await? {
                Ok(c) => {
                    out.extend(c);
                    k += 1;
                }
                Err(f) if f.kind == Some(ProviderError::TooLarge) => {
                    match split_chunk(
                        &sub,
                        inp.lines,
                        p.groq_overlap_sec,
                        inp.count,
                        inp.duration,
                        p,
                    ) {
                        Some((a, b)) => {
                            self.log(format!("  часть {label} слишком большая — делим пополам"));
                            queue.insert(0, b);
                            queue.insert(0, a);
                        }
                        None => return Ok((out, Some(f))),
                    }
                }
                Err(f) => return Ok((out, Some(f))),
            }
        }
        Ok((out, None))
    }
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn first_line(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > max {
        let mut t: String = line.chars().take(max).collect();
        t.push('…');
        t
    } else {
        line.to_owned()
    }
}

/// Источники цепочки (с учётом `REELS_LLM_FORCE`, ключей и блокировок сеанса) и
/// причины, по которым остальные пропущены.
/// Доступные источники и пропущенные (с причиной).
type Chain = (Vec<Arc<dyn Provider>>, Vec<(LlmProvider, String)>);

fn chain(cfg: &LlmSettings) -> Chain {
    let order: Vec<LlmProvider> = match cfg.force {
        Some(Force::Heuristic) => vec![],
        Some(Force::Gemini) => vec![LlmProvider::Gemini],
        Some(Force::Groq) => vec![LlmProvider::Groq],
        None => vec![LlmProvider::Gemini, LlmProvider::Groq],
    };
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for p in order {
        if let Some(b) = cfg.session.blocked(p) {
            skipped.push((p, format!("{} (запомнено в этом сеансе)", b.message)));
            continue;
        }
        let simulated = cfg.fail.iter().any(|(fp, _)| *fp == p);
        let key = cfg.keys.key(p);
        let key = match (key, simulated) {
            (Some(k), _) => k,
            (None, true) => SecretKey::new("simulated-key-0000000000"),
            (None, false) => {
                skipped.push((p, "ключ не задан".into()));
                continue;
            }
        };
        match cfg.client(p, key) {
            Ok(c) => out.push(c),
            Err(e) => skipped.push((p, e)),
        }
    }
    (out, skipped)
}

/// Собрать кандидатов по всем частям.
pub async fn gather(
    input: &Input<'_>,
    cfg: &LlmSettings,
    cancel: &CancellationToken,
    report: &(dyn Fn(Event) + Send + Sync),
) -> Result<Gathered, Cancelled> {
    let run = Run {
        input,
        cfg,
        cancel,
        report,
        keys: cfg.keys.all_keys(),
        raw: Mutex::new(Vec::new()),
        net_fail_at: Mutex::new(None),
        groq_rate: Mutex::new(None),
        pct: Mutex::new(0.0),
    };
    let p = input.params;
    let (providers, skipped) = chain(cfg);
    for (prov, why) in &skipped {
        run.log(format!("{} пропущен: {why}", prov.label()));
    }
    let mut g = Gathered::default();

    // Без источников — эвристика по всему видео.
    if providers.is_empty() {
        let reason = if cfg.force == Some(Force::Heuristic) {
            "Моменты выбраны автоматически, без AI (REELS_LLM_FORCE=heuristic)".to_owned()
        } else if skipped.iter().all(|(_, w)| w == "ключ не задан") {
            "Ключи AI не заданы — моменты выбраны автоматически".to_owned()
        } else {
            format!(
                "AI недоступен ({}) — моменты выбраны автоматически",
                skipped
                    .iter()
                    .map(|(p, w)| format!("{}: {w}", p.label()))
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        };
        run.progress(10.0, "AI недоступен — выбираем моменты автоматически");
        run.log(&reason);
        g.candidates =
            heuristic_candidates(input.words, input.duration, input.span, input.count, p);
        g.chunk_providers = vec![ClipProvider::Heuristic];
        g.chunks = 1;
        g.fallback_reason = Some(reason);
        return Ok(g);
    }

    // План частей — по первому источнику цепочки.
    let primary = providers[0].id();
    let plan = match primary {
        LlmProvider::Gemini => chunk_by_time(input.lines, input.count, p),
        LlmProvider::Groq => {
            // Вся Groq-логика бюджета — в groq_chunk; план по времени с «бесконечной» частью
            // тоже сработал бы, но так прогресс показывает настоящие части.
            let overhead = 1600;
            chunk_by_tokens(
                input.words,
                input.lines,
                p.groq_input_tokens.saturating_sub(overhead).max(500),
                p.groq_overlap_sec,
                input.count,
                p,
            )
        }
    };
    let total = plan.len();
    g.chunks = total;
    run.log(format!(
        "Частей: {total} (план по {}), кандидатов на часть: {}",
        primary.label(),
        plan.iter()
            .map(|c| c.want.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ));

    let mut fails: Vec<(LlmProvider, String)> = Vec::new();
    let mut heuristic_chunks = 0usize;
    for (ci, chunk) in plan.iter().enumerate() {
        let base_pct = 100.0 * ci as f64 / total as f64;
        let part = if total > 1 {
            format!(", часть {} из {total}", ci + 1)
        } else {
            String::new()
        };
        let mut got: Option<ClipProvider> = None;
        let mut partial: Vec<Candidate> = Vec::new();
        for (pi, prov) in providers.iter().enumerate() {
            if let Some(b) = cfg.session.blocked(prov.id()) {
                fails.push((prov.id(), b.message));
                continue;
            }
            run.progress(
                base_pct,
                format!("Выбор моментов — {}{part}", prov.id().label()),
            );
            if !prov.simulated() && !g.used.contains(&prov.id()) {
                g.used.push(prov.id());
            }
            let res = match prov.id() {
                LlmProvider::Gemini => {
                    let label = run.chunk_label(chunk, total, None);
                    run.request(prov.as_ref(), chunk, total, &label)
                        .await?
                        .map(|c| (c, None))
                        .unwrap_or_else(|f| (Vec::new(), Some(f)))
                }
                LlmProvider::Groq => run.groq_chunk(prov.as_ref(), chunk, total).await?,
            };
            match res {
                (c, None) => {
                    let provider = match prov.id() {
                        LlmProvider::Gemini => ClipProvider::Gemini,
                        LlmProvider::Groq => ClipProvider::Groq,
                    };
                    g.candidates.extend(c);
                    got = Some(provider);
                    let model = prov.model().to_owned();
                    if !g.models.contains(&model) {
                        g.models.push(model);
                    }
                    break;
                }
                (c, Some(f)) => {
                    partial.extend(c);
                    fails.push((prov.id(), f.reason.clone()));
                    if let Some(next) = providers[pi + 1..]
                        .iter()
                        .find(|n| cfg.session.blocked(n.id()).is_none())
                    {
                        run.progress(
                            base_pct,
                            format!(
                                "{} {} — пробуем {}",
                                prov.id().label(),
                                f.reason,
                                next.id().label()
                            ),
                        );
                    }
                }
            }
        }
        match got {
            Some(prov) => g.chunk_providers.push(prov),
            None => {
                heuristic_chunks += 1;
                run.progress(base_pct, "AI недоступен — выбираем моменты автоматически");
                g.candidates.extend(partial);
                let lo = chunk.first_word;
                let hi = chunk.last_word;
                let local = &input.words[lo..=hi];
                let dur = input.duration;
                let mut c = heuristic_candidates(local, dur, input.span, chunk.want, p);
                for x in &mut c {
                    x.start_word += lo;
                    x.end_word += lo;
                    x.chunk = chunk.index;
                }
                run.log(format!(
                    "часть {}: AI не ответил — эвристика, кандидатов {}",
                    ci + 1,
                    c.len()
                ));
                g.candidates.extend(c);
                g.chunk_providers.push(ClipProvider::Heuristic);
            }
        }
    }

    // Причина для UI.
    let uniq = |v: &[(LlmProvider, String)]| {
        let mut seen: Vec<(LlmProvider, String)> = Vec::new();
        for x in v {
            if !seen.contains(x) {
                seen.push(x.clone());
            }
        }
        seen.iter()
            .map(|(p, w)| format!("{}: {w}", p.label()))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let mut all_fails = skipped.clone();
    all_fails.extend(fails);
    if heuristic_chunks == total {
        g.fallback_reason = Some(format!(
            "AI недоступен ({}) — моменты выбраны автоматически",
            uniq(&all_fails)
        ));
    } else if heuristic_chunks > 0 {
        g.fallback_reason = Some(format!(
            "Часть видео ({heuristic_chunks} из {total}) обработана без AI ({})",
            uniq(&all_fails)
        ));
    } else if cfg.force.is_none()
        && g.chunk_providers.contains(&ClipProvider::Groq)
        && !all_fails.is_empty()
    {
        let n = g
            .chunk_providers
            .iter()
            .filter(|p| **p == ClipProvider::Groq)
            .count();
        let scope = if n == total {
            "Моменты выбраны через Groq".to_owned()
        } else {
            format!("Часть видео ({n} из {total}) обработана через Groq")
        };
        g.fallback_reason = Some(format!("{scope} ({})", uniq(&all_fails)));
    }
    if let Some(r) = &g.fallback_reason {
        run.log(r);
    }
    g.raw = run.raw.into_inner().unwrap_or_default();
    Ok(g)
}

/// «Проверить» ключ: лёгкий запрос без расхода токенов.
pub async fn check_key(cfg: &LlmSettings, p: LlmProvider) -> crate::settings::ApiKeyCheck {
    use crate::settings::ApiKeyCheck;
    let res = |ok: bool, code: &'static str, message: String| ApiKeyCheck { ok, code, message };
    let Some(key) = cfg.keys.key(p) else {
        return res(false, "other", "Ключ не задан".into());
    };
    let client = match cfg.client(p, key) {
        Ok(c) => c,
        Err(e) => return res(false, "other", format!("Не удалось проверить ключ: {e}")),
    };
    let cancel = CancellationToken::new();
    let name = p.label();
    match client.check_key(&cancel).await {
        Ok(()) => {
            cfg.session.unblock(p);
            res(true, "ok", "Ключ работает".into())
        }
        Err(f) => match f.kind {
            ProviderError::InvalidKey => res(
                false,
                "invalid_key",
                "Ключ не подходит — проверьте, что скопировали его целиком".into(),
            ),
            ProviderError::Region => res(
                false,
                "region",
                format!("{name} недоступен в вашем регионе"),
            ),
            ProviderError::Quota | ProviderError::RateLimited { .. } => res(
                false,
                "quota",
                "Лимит бесплатных запросов исчерпан — попробуйте позже".into(),
            ),
            ProviderError::Network | ProviderError::Timeout => res(
                false,
                "network",
                format!("Нет соединения с {name} — проверьте интернет"),
            ),
            other => res(
                false,
                "other",
                format!(
                    "Не удалось проверить ключ: {}{}",
                    other.label(),
                    f.status.map(|s| format!(" (HTTP {s})")).unwrap_or_default()
                ),
            ),
        },
    }
}
