//! Клиенты LLM: тонкие обёртки над `reqwest` + `serde_json`, без SDK.
//!
//! Клиент делает один запрос и классифицирует ответ ([`ProviderError`]); повторы,
//! паузы и переход к следующему источнику — в оркестраторе (`super::run`).
//! Отмена — через `tokio::select!` с токеном: запрос прерывается сразу.

pub mod gemini;
pub mod groq;

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::prompt::Prompt;
use crate::net::describe_reqwest;
use crate::settings::{LlmProvider, SecretKey, redact};
use crate::sidecar::CancellationToken;

/// Модели по умолчанию (только debug: `REELS_GEMINI_MODEL`, `REELS_GROQ_MODEL`).
pub const GEMINI_MODEL: &str = "gemini-3.1-flash-lite";
pub const GROQ_MODEL: &str = "openai/gpt-oss-120b";
/// Уровень размышлений Gemini 3. Сравнение на реальном транскрипте (21.11.2026, по 3
/// прогона): low — +~120 токенов размышлений, то же время (~2,6 с), реже клипы мимо
/// длительности и границ, чем minimal.
pub const GEMINI_THINKING: &str = "low";
/// Groq gpt-oss: уровень рассуждений.
pub const GROQ_REASONING: &str = "low";

pub const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";

/// Таймауты: соединение и весь запрос.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const GEMINI_TIMEOUT: Duration = Duration::from_secs(90);
pub const GROQ_TIMEOUT: Duration = Duration::from_secs(60);

/// Сколько символов тела ответа хранить в `highlights.raw.json` и тексте ошибки.
const BODY_KEEP: usize = 4000;

/// Запрос одной части.
#[derive(Debug, Clone)]
pub struct ChunkRequest {
    pub prompt: Prompt,
    pub schema: Value,
    /// Предел ответа (у Groq он же входит в лимит токенов в минуту).
    pub max_output_tokens: usize,
}

/// Токены из ответа.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// Размышления (Gemini `thoughtsTokenCount`, Groq `reasoning_tokens`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

impl Usage {
    pub fn describe(&self) -> String {
        let f = |v: Option<u64>| v.map_or("?".into(), |v| v.to_string());
        let mut s = format!("вход {}, выход {}", f(self.input), f(self.output));
        if let Some(t) = self.thinking {
            s.push_str(&format!(" (размышления {t})"));
        }
        s
    }
}

/// Состояние лимита токенов Groq из заголовков `x-ratelimit-*`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RateInfo {
    pub remaining_tokens: Option<u64>,
    pub reset_tokens: Option<Duration>,
    pub remaining_requests: Option<u64>,
}

/// Успешный ответ.
#[derive(Debug, Clone)]
pub struct RawResponse {
    pub status: u16,
    pub text: String,
    pub usage: Usage,
    pub elapsed: Duration,
    pub rate: RateInfo,
}

/// Вид сбоя.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderError {
    /// 429 и т. п.: подождать `retry_after` и повторить.
    RateLimited {
        retry_after: Option<Duration>,
    },
    /// Дневная квота исчерпана — повторять сегодня бесполезно.
    Quota,
    /// 5xx.
    Server,
    Timeout,
    /// Нет соединения (DNS, отказ, обрыв).
    Network,
    /// Источник недоступен в регионе пользователя.
    Region,
    /// Неверный или отозванный ключ.
    InvalidKey,
    /// Запрос больше лимита (Groq 413) — делить часть.
    TooLarge,
    /// Ответ не годится: обрезан, заблокирован, не по схеме API.
    BadResponse,
    /// Запрос отклонён (4xx: неизвестная модель, неверный параметр) — повтор не поможет.
    Rejected,
    Cancelled,
}

impl ProviderError {
    pub fn label(&self) -> &'static str {
        match self {
            Self::RateLimited { .. } => "лимит запросов",
            Self::Quota => "дневная квота исчерпана",
            Self::Server => "ошибка сервера",
            Self::Timeout => "таймаут",
            Self::Network => "нет соединения",
            Self::Region => "недоступен в регионе",
            Self::InvalidKey => "неверный ключ",
            Self::TooLarge => "запрос слишком большой",
            Self::BadResponse => "плохой ответ",
            Self::Rejected => "запрос отклонён",
            Self::Cancelled => "отмена",
        }
    }
}

/// Сбой запроса: вид, HTTP-код, урезанное тело (без ключей), время.
#[derive(Debug, Clone)]
pub struct ProviderFailure {
    pub kind: ProviderError,
    pub status: Option<u16>,
    pub detail: String,
    pub elapsed: Duration,
}

impl ProviderFailure {
    pub fn new(kind: ProviderError, detail: impl Into<String>) -> Self {
        Self {
            kind,
            status: None,
            detail: detail.into(),
            elapsed: Duration::ZERO,
        }
    }
}

pub type ProviderFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, ProviderFailure>> + Send + 'a>>;

/// Источник AI.
pub trait Provider: Send + Sync {
    fn id(&self) -> LlmProvider;
    fn model(&self) -> &str;
    /// Выбрать моменты в части.
    fn select<'a>(
        &'a self,
        req: &'a ChunkRequest,
        cancel: &'a CancellationToken,
    ) -> ProviderFuture<'a, RawResponse>;
    /// Лёгкий запрос для проверки ключа.
    fn check_key<'a>(&'a self, cancel: &'a CancellationToken) -> ProviderFuture<'a, ()>;
    /// Имитация сбоя (`REELS_LLM_FAIL`): текст никуда не отправляется.
    fn simulated(&self) -> bool {
        false
    }
}

/// Ответ HTTP как есть.
pub struct HttpReply {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: String,
    pub elapsed: Duration,
}

/// Выполнить запрос с таймаутом и отменой. Ошибка — уже классифицированная.
pub async fn send(
    req: reqwest::RequestBuilder,
    timeout: Duration,
    cancel: &CancellationToken,
    keys: &[&SecretKey],
) -> Result<HttpReply, ProviderFailure> {
    let started = Instant::now();
    let fut = async {
        let resp = req.timeout(timeout).send().await?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.text().await?;
        Ok::<_, reqwest::Error>((status, headers, body))
    };
    let res = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(ProviderFailure {
                kind: ProviderError::Cancelled,
                status: None,
                detail: "отмена".into(),
                elapsed: started.elapsed(),
            });
        }
        r = fut => r,
    };
    let elapsed = started.elapsed();
    match res {
        Ok((status, headers, body)) => Ok(HttpReply {
            status,
            headers,
            body,
            elapsed,
        }),
        Err(e) => {
            let kind = if e.is_timeout() {
                ProviderError::Timeout
            } else {
                ProviderError::Network
            };
            Err(ProviderFailure {
                kind,
                status: None,
                detail: redact(&describe_reqwest(&e), keys),
                elapsed,
            })
        }
    }
}

/// Урезать тело для лога и вычистить ключи.
pub fn clip_body(body: &str, keys: &[&SecretKey]) -> String {
    let b = redact(body, keys);
    if b.chars().count() <= BODY_KEEP {
        return b;
    }
    let mut s: String = b.chars().take(BODY_KEEP).collect();
    s.push_str("…[обрезано]");
    s
}

/// `Retry-After` (секунды или дата не поддерживаем — только секунды).
pub fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(Duration::from_secs_f64)
}

/// Длительность Go/Google: `37s`, `1.5s`, `2m59.56s`, `7.66s`, `120ms`, `1h2m`.
pub fn parse_go_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut total = 0.0f64;
    let mut num = String::new();
    let mut chars = s.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let v: f64 = num.parse().ok()?;
        num.clear();
        let mult = match c {
            'h' => 3600.0,
            'm' if chars.peek() == Some(&'s') => {
                chars.next();
                0.001
            }
            'm' => 60.0,
            's' => 1.0,
            _ => return None,
        };
        total += v * mult;
        any = true;
    }
    if !num.is_empty() {
        // Число без единицы — секунды.
        total += num.parse::<f64>().ok()?;
        any = true;
    }
    any.then(|| Duration::from_secs_f64(total.max(0.0)))
}

/// Только debug: имитация сбоев (`REELS_LLM_FAIL=gemini:429,groq:region`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailMode {
    RateLimit,
    Server,
    Region,
    BadKey,
    BadJson,
    Timeout,
}

impl FailMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "429" => Self::RateLimit,
            "500" => Self::Server,
            "region" => Self::Region,
            "badkey" => Self::BadKey,
            "badjson" => Self::BadJson,
            "timeout" => Self::Timeout,
            _ => return None,
        })
    }

    /// Ответ вместо сетевого запроса.
    pub fn result(self) -> Result<RawResponse, ProviderFailure> {
        let fail = |kind, status: Option<u16>, detail: &str| {
            Err(ProviderFailure {
                kind,
                status,
                detail: format!("REELS_LLM_FAIL: {detail}"),
                elapsed: Duration::from_millis(1),
            })
        };
        match self {
            Self::RateLimit => fail(
                ProviderError::RateLimited {
                    retry_after: Some(Duration::from_secs(1)),
                },
                Some(429),
                "429",
            ),
            Self::Server => fail(ProviderError::Server, Some(500), "500"),
            Self::Region => fail(ProviderError::Region, Some(403), "регион"),
            Self::BadKey => fail(ProviderError::InvalidKey, Some(401), "неверный ключ"),
            Self::Timeout => fail(ProviderError::Timeout, None, "таймаут"),
            Self::BadJson => Ok(RawResponse {
                status: 200,
                text: "Sure! Here are the clips: [start 10, end 40]".into(),
                usage: Usage::default(),
                elapsed: Duration::from_millis(1),
                rate: RateInfo::default(),
            }),
        }
    }
}

/// Разобрать `REELS_LLM_FAIL`.
pub fn parse_fail_spec(spec: &str) -> Vec<(LlmProvider, FailMode)> {
    spec.split(',')
        .filter_map(|part| {
            let (p, m) = part.split_once(':')?;
            Some((LlmProvider::parse(p)?, FailMode::parse(m)?))
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn fixture(name: &str) -> (u16, Vec<(String, String)>, String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/pipeline/highlights/fixtures")
        .join(format!("{name}.json"));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let headers = v["headers"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
                .collect()
        })
        .unwrap_or_default();
    (
        v["status"].as_u64().unwrap() as u16,
        headers,
        v["body"].as_str().unwrap().to_owned(),
    )
}

#[cfg(test)]
pub(crate) fn header_map(h: &[(String, String)]) -> reqwest::header::HeaderMap {
    let mut m = reqwest::header::HeaderMap::new();
    for (k, v) in h {
        m.insert(
            reqwest::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            reqwest::header::HeaderValue::from_str(v).unwrap(),
        );
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_durations() {
        assert_eq!(parse_go_duration("37s"), Some(Duration::from_secs(37)));
        assert_eq!(parse_go_duration("1.5s"), Some(Duration::from_millis(1500)));
        assert_eq!(
            parse_go_duration("2m59.56s"),
            Some(Duration::from_secs_f64(179.56))
        );
        assert_eq!(parse_go_duration("120ms"), Some(Duration::from_millis(120)));
        assert_eq!(parse_go_duration("1h2m"), Some(Duration::from_secs(3720)));
        assert_eq!(parse_go_duration("26"), Some(Duration::from_secs(26)));
        assert_eq!(parse_go_duration(""), None);
        assert_eq!(parse_go_duration("abc"), None);
    }

    #[test]
    fn fail_spec() {
        assert_eq!(
            parse_fail_spec("gemini:429, groq:region,bogus:1,groq:nope"),
            vec![
                (LlmProvider::Gemini, FailMode::RateLimit),
                (LlmProvider::Groq, FailMode::Region)
            ]
        );
    }

    #[test]
    fn body_is_clipped_and_redacted() {
        let k = SecretKey::new("gsk_0123456789abcdefghijklmnop");
        let body = format!("{}{}", "x".repeat(5000), k.expose());
        let c = clip_body(&body, &[&k]);
        assert!(c.ends_with("[обрезано]"));
        let c = clip_body(&format!("key {}", k.expose()), &[&k]);
        assert!(!c.contains(k.expose()));
    }
}
