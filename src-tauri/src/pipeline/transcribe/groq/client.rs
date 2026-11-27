//! Запрос к Groq `audio/transcriptions`: multipart вручную (без feature `multipart` у
//! `reqwest`, она тянет `mime_guess`), файл — потоком с подсчётом отправленных байтов
//! (прогресс «Отправка … из …» и отмена посреди отправки).

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, ReadBuf};

use crate::net::describe_reqwest;
use crate::settings::{SecretKey, redact};
use crate::sidecar::CancellationToken;

pub const MODEL: &str = "whisper-large-v3-turbo";
/// Путь от базового адреса Groq (`…/openai/v1`, его же подменяет `REELS_LLM_BASE_URL_GROQ`).
pub const PATH: &str = "/audio/transcriptions";
const CHUNK: usize = 64 * 1024;
/// Сколько тела ответа хранить в тексте ошибки.
const DETAIL_KEEP: usize = 2000;

/// Вид сбоя.
#[derive(Debug, Clone, PartialEq)]
pub enum AsrError {
    InvalidKey,
    Region,
    TooLarge,
    RateLimited(Option<Duration>),
    Server(u16),
    /// Другие 4xx (неверный параметр, неизвестная модель): повтор не поможет.
    Rejected(u16),
    Network,
    Timeout,
    Cancelled,
}

impl AsrError {
    pub fn label(&self) -> String {
        match self {
            Self::InvalidKey => "invalid key".into(),
            Self::Region => "region".into(),
            Self::TooLarge => "too large".into(),
            Self::RateLimited(r) => format!("rate limited (retry-after {r:?})"),
            Self::Server(s) => format!("server error {s}"),
            Self::Rejected(s) => format!("rejected {s}"),
            Self::Network => "network".into(),
            Self::Timeout => "timeout".into(),
            Self::Cancelled => "cancelled".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    pub ms: u64,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub kind: AsrError,
    pub status: Option<u16>,
    /// Без ключа (`redact`).
    pub detail: String,
}

/// Что отправить.
pub struct Request<'a> {
    pub url: String,
    pub key: &'a SecretKey,
    pub file: &'a [u8],
    pub file_name: &'a str,
    /// Код языка, если задан в опциях задачи.
    pub language: Option<&'a str>,
    /// Таймаут всего запроса.
    pub timeout: Duration,
}

/// Тело multipart/form-data: поля + файл.
pub fn multipart_body(boundary: &str, req: &Request) -> Vec<u8> {
    let mut fields: Vec<(&str, &str)> = vec![
        ("model", MODEL),
        ("response_format", "verbose_json"),
        ("timestamp_granularities[]", "word"),
        ("timestamp_granularities[]", "segment"),
        ("temperature", "0"),
    ];
    if let Some(l) = req.language {
        fields.push(("language", l));
    }
    let mut b = Vec::with_capacity(req.file.len() + 1024);
    for (k, v) in fields {
        b.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    b.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\nContent-Type: audio/ogg\r\n\r\n",
            req.file_name
        )
        .as_bytes(),
    );
    b.extend_from_slice(req.file);
    b.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    b
}

/// Источник тела, считающий отданные байты.
struct Counting {
    data: Arc<Vec<u8>>,
    pos: usize,
    sent: Arc<AtomicU64>,
}

impl AsyncRead for Counting {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let left = self.data.len() - self.pos;
        let n = left.min(buf.remaining()).min(CHUNK);
        let start = self.pos;
        buf.put_slice(&self.data[start..start + n]);
        self.pos += n;
        self.sent.fetch_add(n as u64, Ordering::Relaxed);
        Poll::Ready(Ok(()))
    }
}

fn retry_after(h: &reqwest::header::HeaderMap) -> Option<Duration> {
    h.get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(Duration::from_secs_f64)
}

/// Код ответа → вид сбоя (`None` — успех).
pub fn classify(status: u16, headers: &reqwest::header::HeaderMap) -> Option<AsrError> {
    match status {
        200..=299 => None,
        401 => Some(AsrError::InvalidKey),
        403 => Some(AsrError::Region),
        413 => Some(AsrError::TooLarge),
        429 => Some(AsrError::RateLimited(retry_after(headers))),
        500..=599 => Some(AsrError::Server(status)),
        s => Some(AsrError::Rejected(s)),
    }
}

/// Отправить. `sent` — счётчик отданных байтов тела (для прогресса).
pub async fn send(
    client: &reqwest::Client,
    req: &Request<'_>,
    cancel: &CancellationToken,
    sent: Arc<AtomicU64>,
) -> Result<Reply, Failure> {
    let started = Instant::now();
    let ms = || started.elapsed().as_millis() as u64;
    let boundary = format!("reelsmaker{:016x}", rand_u64());
    let body = Arc::new(multipart_body(&boundary, req));
    let len = body.len();
    let stream = tokio_util::io::ReaderStream::with_capacity(
        Counting {
            data: body,
            pos: 0,
            sent,
        },
        CHUNK,
    );
    let fail = |kind: AsrError, status: Option<u16>, detail: String| Failure {
        kind,
        status,
        detail: redact(&detail, &[req.key]),
    };
    let fut = client
        .post(&req.url)
        .bearer_auth(req.key.expose())
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(reqwest::header::CONTENT_LENGTH, len)
        .timeout(req.timeout)
        .body(reqwest::Body::wrap_stream(stream))
        .send();
    let resp = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(fail(AsrError::Cancelled, None, "cancelled".into())),
        r = fut => r,
    };
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            let kind = if e.is_timeout() {
                AsrError::Timeout
            } else {
                AsrError::Network
            };
            return Err(fail(kind, None, describe_reqwest(&e)));
        }
    };
    let status = resp.status().as_u16();
    let kind = classify(status, resp.headers());
    let text = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(fail(AsrError::Cancelled, Some(status), "cancelled".into())),
        t = resp.text() => t,
    };
    let text = match text {
        Ok(t) => t,
        Err(e) => {
            let kind = if e.is_timeout() {
                AsrError::Timeout
            } else {
                AsrError::Network
            };
            return Err(fail(kind, Some(status), describe_reqwest(&e)));
        }
    };
    match kind {
        None => Ok(Reply {
            status,
            body: redact(&text, &[req.key]),
            ms: ms(),
        }),
        Some(k) => Err(fail(
            k,
            Some(status),
            text.chars().take(DETAIL_KEEP).collect(),
        )),
    }
}

/// Только debug: `REELS_GROQ_ASR_FAIL=429|413|region|badkey|badjson|timeout|network` —
/// ответ без сети.
pub fn simulated(spec: &str) -> Option<Result<Reply, Failure>> {
    let f = |kind: AsrError, status: Option<u16>| {
        Some(Err(Failure {
            kind,
            status,
            detail: format!("simulated ({spec})"),
        }))
    };
    match spec.trim() {
        "429" => f(
            AsrError::RateLimited(Some(Duration::from_secs(3600))),
            Some(429),
        ),
        "413" => f(AsrError::TooLarge, Some(413)),
        "region" => f(AsrError::Region, Some(403)),
        "badkey" => f(AsrError::InvalidKey, Some(401)),
        "timeout" => f(AsrError::Timeout, None),
        "network" => f(AsrError::Network, None),
        "badjson" => Some(Ok(Reply {
            status: 200,
            body: "Sure! Here is your transcript: hello world".into(),
            ms: 0,
        })),
        _ => None,
    }
}

/// Граница multipart: время + адрес стека (без крейта `rand`).
fn rand_u64() -> u64 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let x = 0u8;
    t ^ (std::ptr::addr_of!(x) as u64).rotate_left(17)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_has_fields_and_file() {
        let key = SecretKey::new("gsk_test_0123456789abcdefghij");
        let req = Request {
            url: "http://x".into(),
            key: &key,
            file: b"OggS...",
            file_name: "part_01.ogg",
            language: Some("ru"),
            timeout: Duration::from_secs(1),
        };
        let b = String::from_utf8(multipart_body("BND", &req)).unwrap();
        for part in [
            "name=\"model\"\r\n\r\nwhisper-large-v3-turbo\r\n",
            "name=\"response_format\"\r\n\r\nverbose_json\r\n",
            "name=\"timestamp_granularities[]\"\r\n\r\nword\r\n",
            "name=\"timestamp_granularities[]\"\r\n\r\nsegment\r\n",
            "name=\"temperature\"\r\n\r\n0\r\n",
            "name=\"language\"\r\n\r\nru\r\n",
            "filename=\"part_01.ogg\"\r\nContent-Type: audio/ogg\r\n\r\nOggS...\r\n--BND--\r\n",
        ] {
            assert!(b.contains(part), "{part:?} in {b}");
        }
        assert!(!b.contains(key.expose()));
        let no_lang = Request {
            language: None,
            ..req
        };
        assert!(
            !String::from_utf8(multipart_body("B", &no_lang))
                .unwrap()
                .contains("language")
        );
    }

    #[test]
    fn status_classification() {
        let mut h = reqwest::header::HeaderMap::new();
        assert_eq!(classify(200, &h), None);
        assert_eq!(classify(401, &h), Some(AsrError::InvalidKey));
        assert_eq!(classify(403, &h), Some(AsrError::Region));
        assert_eq!(classify(413, &h), Some(AsrError::TooLarge));
        assert_eq!(classify(429, &h), Some(AsrError::RateLimited(None)));
        h.insert("retry-after", "37".parse().unwrap());
        assert_eq!(
            classify(429, &h),
            Some(AsrError::RateLimited(Some(Duration::from_secs(37))))
        );
        assert_eq!(classify(503, &h), Some(AsrError::Server(503)));
        assert_eq!(classify(400, &h), Some(AsrError::Rejected(400)));
    }

    #[test]
    fn simulated_specs() {
        for s in [
            "429", "413", "region", "badkey", "timeout", "network", "badjson",
        ] {
            assert!(simulated(s).is_some(), "{s}");
        }
        assert!(simulated("nope").is_none());
    }
}
