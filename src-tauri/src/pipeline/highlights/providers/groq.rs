//! Groq (OpenAI-совместимый API): `POST {base}/chat/completions`, модель
//! `openai/gpt-oss-120b`, `response_format: json_schema` со `strict: true`,
//! `reasoning_effort: low`, `include_reasoning: false` (у gpt-oss `reasoning_format` не
//! поддерживается). Рассуждения расходуют `max_completion_tokens` и лимит токенов.
//!
//! Ошибки (сверено с живыми ответами 21.11.2026, регион — по документации):
//! - 401 `invalid_api_key` → неверный ключ; 403 (часто HTML Cloudflare) → регион;
//! - 413 «Request too large» (и 429 с тем же текстом) → `TooLarge`, часть делится;
//! - 429 «tokens per minute» + `retry-after` → ждать; «per day» → `Quota`;
//! - 400 `json_validate_failed` → `BadResponse`; 498 / 5xx → сервер.

use std::time::Duration;

use serde_json::{Value, json};

use super::{
    ChunkRequest, HttpReply, Provider, ProviderError, ProviderFailure, ProviderFuture, RateInfo,
    RawResponse, Usage, clip_body, parse_go_duration, retry_after_header, send,
};
use crate::settings::{LlmProvider, SecretKey};
use crate::sidecar::CancellationToken;

pub struct GroqClient {
    http: reqwest::Client,
    base: String,
    key: SecretKey,
    model: String,
    reasoning: String,
    timeout: Duration,
}

impl GroqClient {
    pub fn new(
        http: reqwest::Client,
        base: &str,
        key: SecretKey,
        model: &str,
        reasoning: &str,
    ) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            key,
            model: model.to_owned(),
            reasoning: reasoning.to_owned(),
            timeout: super::GROQ_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    fn fail(&self, reply: &HttpReply) -> ProviderFailure {
        ProviderFailure {
            kind: classify_error(reply.status, &reply.body, &reply.headers),
            status: Some(reply.status),
            detail: clip_body(&reply.body, &[&self.key]),
            elapsed: reply.elapsed,
        }
    }
}

pub fn request_body(req: &ChunkRequest, model: &str, reasoning: &str) -> Value {
    let mut b = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": req.prompt.system },
            { "role": "user", "content": req.prompt.user }
        ],
        "response_format": {
            "type": "json_schema",
            "json_schema": { "name": "clips", "strict": true, "schema": req.schema }
        },
        "max_completion_tokens": req.max_output_tokens,
    });
    if model.contains("gpt-oss") {
        b["reasoning_effort"] = json!(reasoning);
        b["include_reasoning"] = json!(false);
    }
    b
}

/// «Please try again in 25.1325s» из текста ошибки.
fn try_again_in(message: &str) -> Option<Duration> {
    let i = message.find("try again in ")?;
    let rest = &message[i + "try again in ".len()..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.')
        .collect();
    parse_go_duration(token.trim_end_matches('.'))
}

/// Классифицировать ошибочный ответ.
pub fn classify_error(
    status: u16,
    body: &str,
    headers: &reqwest::header::HeaderMap,
) -> ProviderError {
    let v: Option<Value> = serde_json::from_str(body).ok();
    let err = v.as_ref().and_then(|v| v.get("error"));
    let message = err
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let code = err
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let lower = message.to_ascii_lowercase();
    match status {
        401 => ProviderError::InvalidKey,
        403 => {
            if code == "invalid_api_key" || lower.contains("api key") {
                ProviderError::InvalidKey
            } else {
                // Groq не обслуживает часть стран: 403, чаще всего HTML Cloudflare.
                ProviderError::Region
            }
        }
        413 => ProviderError::TooLarge,
        429 => {
            if lower.contains("request too large") {
                ProviderError::TooLarge
            } else if lower.contains("per day") {
                ProviderError::Quota
            } else {
                ProviderError::RateLimited {
                    retry_after: retry_after_header(headers).or_else(|| try_again_in(message)),
                }
            }
        }
        400 if code == "json_validate_failed" => ProviderError::BadResponse,
        498 | 500..=599 => ProviderError::Server,
        408 => ProviderError::Timeout,
        _ => ProviderError::Rejected,
    }
}

pub fn parse_rate(headers: &reqwest::header::HeaderMap) -> RateInfo {
    let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).map(str::trim);
    RateInfo {
        remaining_tokens: get("x-ratelimit-remaining-tokens").and_then(|v| v.parse().ok()),
        reset_tokens: get("x-ratelimit-reset-tokens").and_then(parse_go_duration),
        remaining_requests: get("x-ratelimit-remaining-requests").and_then(|v| v.parse().ok()),
    }
}

pub fn parse_success(body: &str) -> Result<(String, Usage), (ProviderError, String)> {
    let v: Value = serde_json::from_str(body).map_err(|e| {
        (
            ProviderError::BadResponse,
            format!("API response isn't JSON: {e}"),
        )
    })?;
    let usage = Usage {
        input: v.pointer("/usage/prompt_tokens").and_then(Value::as_u64),
        output: v
            .pointer("/usage/completion_tokens")
            .and_then(Value::as_u64),
        thinking: v
            .pointer("/usage/completion_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64),
        total: v.pointer("/usage/total_tokens").and_then(Value::as_u64),
    };
    let choice = v.pointer("/choices/0").ok_or((
        ProviderError::BadResponse,
        "no choices in the response".into(),
    ))?;
    let finish = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("");
    let text = choice
        .pointer("/message/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    match finish {
        "length" => Err((
            ProviderError::BadResponse,
            "response truncated (max_completion_tokens)".into(),
        )),
        "content_filter" => Err((
            ProviderError::BadResponse,
            "response stopped by a filter".into(),
        )),
        _ if text.trim().is_empty() => Err((ProviderError::BadResponse, "empty response".into())),
        _ => Ok((text, usage)),
    }
}

impl Provider for GroqClient {
    fn id(&self) -> LlmProvider {
        LlmProvider::Groq
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn select<'a>(
        &'a self,
        req: &'a ChunkRequest,
        cancel: &'a CancellationToken,
    ) -> ProviderFuture<'a, RawResponse> {
        Box::pin(async move {
            let builder = self
                .http
                .post(format!("{}/chat/completions", self.base))
                .bearer_auth(self.key.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(request_body(req, &self.model, &self.reasoning).to_string());
            let reply = send(builder, self.timeout, cancel, &[&self.key]).await?;
            let rate = parse_rate(&reply.headers);
            if reply.status != 200 {
                return Err(self.fail(&reply));
            }
            match parse_success(&reply.body) {
                Ok((text, usage)) => Ok(RawResponse {
                    status: reply.status,
                    text,
                    usage,
                    elapsed: reply.elapsed,
                    rate,
                }),
                Err((kind, detail)) => Err(ProviderFailure {
                    kind,
                    status: Some(reply.status),
                    detail: format!("{detail}; {}", clip_body(&reply.body, &[&self.key])),
                    elapsed: reply.elapsed,
                }),
            }
        })
    }

    fn check_key<'a>(&'a self, cancel: &'a CancellationToken) -> ProviderFuture<'a, ()> {
        Box::pin(async move {
            let builder = self
                .http
                .get(format!("{}/models", self.base))
                .bearer_auth(self.key.expose());
            let reply = send(builder, Duration::from_secs(20), cancel, &[&self.key]).await?;
            if reply.status == 200 {
                Ok(())
            } else {
                Err(self.fail(&reply))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{fixture, header_map};
    use super::*;

    fn classify(name: &str) -> ProviderError {
        let (st, h, body) = fixture(name);
        classify_error(st, &body, &header_map(&h))
    }

    #[test]
    fn errors_from_fixtures() {
        assert_eq!(classify("groq_invalid_key"), ProviderError::InvalidKey);
        assert_eq!(classify("groq_region"), ProviderError::Region);
        assert_eq!(classify("groq_413"), ProviderError::TooLarge);
        assert_eq!(
            classify("groq_429_tpm"),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(26))
            }
        );
        let h = reqwest::header::HeaderMap::new();
        // Без заголовка — время из текста.
        let (_, _, body) = fixture("groq_429_tpm");
        assert_eq!(
            classify_error(429, &body, &h),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs_f64(25.1325))
            }
        );
        let too_large = r#"{"error":{"message":"Request too large for model on tokens per minute (TPM): Limit 8000, Requested 9000","type":"tokens","code":"rate_limit_exceeded"}}"#;
        assert_eq!(classify_error(429, too_large, &h), ProviderError::TooLarge);
        let per_day = r#"{"error":{"message":"Rate limit reached for model on tokens per day (TPD): Limit 200000","type":"tokens","code":"rate_limit_exceeded"}}"#;
        assert_eq!(classify_error(429, per_day, &h), ProviderError::Quota);
        let json_fail = r#"{"error":{"message":"Failed to generate JSON","type":"invalid_request_error","code":"json_validate_failed"}}"#;
        assert_eq!(
            classify_error(400, json_fail, &h),
            ProviderError::BadResponse
        );
        assert_eq!(classify_error(502, "<html>", &h), ProviderError::Server);
    }

    #[test]
    fn success_and_rate_from_fixture() {
        let (_, h, body) = fixture("groq_ok");
        let (text, usage) = parse_success(&body).unwrap();
        assert!(text.contains("\"clips\""));
        assert_eq!(usage.input, Some(1657));
        assert_eq!(usage.thinking, Some(453));
        let rate = parse_rate(&header_map(&h));
        assert_eq!(rate.remaining_tokens, Some(6036));
        assert_eq!(rate.reset_tokens, Some(Duration::from_secs_f64(14.73)));
    }

    #[test]
    fn body_has_strict_schema_and_reasoning() {
        let req = ChunkRequest {
            prompt: super::super::super::prompt::Prompt {
                system: "S".into(),
                user: "U".into(),
            },
            schema: json!({"type": "object"}),
            max_output_tokens: 3000,
        };
        let b = request_body(&req, "openai/gpt-oss-120b", "low");
        assert_eq!(b["response_format"]["json_schema"]["strict"], true);
        assert_eq!(b["reasoning_effort"], "low");
        assert_eq!(b["include_reasoning"], false);
        assert!(b.get("reasoning_format").is_none());
        assert_eq!(b["max_completion_tokens"], 3000);
    }
}
