//! Gemini API: `POST {base}/models/<model>:generateContent`, ключ — в заголовке
//! `x-goog-api-key` (не в URL), `responseMimeType: application/json` +
//! `responseJsonSchema`, `thinkingConfig.thinkingLevel`. `temperature` не задаём (для
//! Gemini 3 Google советует значение по умолчанию).
//!
//! Ошибки (сверено с живыми ответами 21.11.2026, регион — по документации):
//! - 400 `API_KEY_INVALID`, 403 `PERMISSION_DENIED` → неверный ключ;
//! - 400 `FAILED_PRECONDITION` «User location is not supported» → регион;
//! - 429 `RESOURCE_EXHAUSTED` + `RetryInfo.retryDelay` → ждать; квота на день → `Quota`;
//! - 5xx → сервер; прочие 4xx → `Rejected`.

use std::time::Duration;

use serde_json::{Value, json};

use super::{
    ChunkRequest, HttpReply, Provider, ProviderError, ProviderFailure, ProviderFuture, RateInfo,
    RawResponse, Usage, clip_body, parse_go_duration, retry_after_header, send,
};
use crate::settings::{LlmProvider, SecretKey};
use crate::sidecar::CancellationToken;

pub struct GeminiClient {
    http: reqwest::Client,
    base: String,
    key: SecretKey,
    model: String,
    thinking: String,
    timeout: Duration,
}

impl GeminiClient {
    pub fn new(
        http: reqwest::Client,
        base: &str,
        key: SecretKey,
        model: &str,
        thinking: &str,
    ) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            key,
            model: model.to_owned(),
            thinking: thinking.to_owned(),
            timeout: super::GEMINI_TIMEOUT,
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

/// Тело запроса.
pub fn request_body(req: &ChunkRequest, thinking: &str) -> Value {
    let mut gc = json!({
        "responseMimeType": "application/json",
        "responseJsonSchema": req.schema,
        "maxOutputTokens": req.max_output_tokens,
    });
    if !thinking.is_empty() {
        gc["thinkingConfig"] = json!({ "thinkingLevel": thinking });
    }
    json!({
        "systemInstruction": { "parts": [{ "text": req.prompt.system }] },
        "contents": [{ "role": "user", "parts": [{ "text": req.prompt.user }] }],
        "generationConfig": gc,
    })
}

fn error_obj(body: &str) -> Option<Value> {
    serde_json::from_str::<Value>(body)
        .ok()?
        .get("error")
        .cloned()
}

/// `RetryInfo.retryDelay` из тела ошибки.
pub fn retry_info(err: &Value) -> Option<Duration> {
    err.get("details")?.as_array()?.iter().find_map(|d| {
        let t = d.get("@type")?.as_str()?;
        if t.ends_with("google.rpc.RetryInfo") {
            parse_go_duration(d.get("retryDelay")?.as_str()?)
        } else {
            None
        }
    })
}

fn has_reason(err: &Value, reason: &str) -> bool {
    err.get("details")
        .and_then(Value::as_array)
        .is_some_and(|ds| {
            ds.iter()
                .any(|d| d.get("reason").and_then(Value::as_str) == Some(reason))
        })
}

fn daily_quota(err: &Value) -> bool {
    err.get("details")
        .and_then(Value::as_array)
        .is_some_and(|ds| {
            ds.iter().any(|d| {
                d.get("violations")
                    .and_then(Value::as_array)
                    .is_some_and(|vs| {
                        vs.iter().any(|v| {
                            v.get("quotaId")
                                .and_then(Value::as_str)
                                .is_some_and(|q| q.contains("PerDay"))
                        })
                    })
            })
        })
}

/// Классифицировать ошибочный ответ.
pub fn classify_error(
    status: u16,
    body: &str,
    headers: &reqwest::header::HeaderMap,
) -> ProviderError {
    let err = error_obj(body).unwrap_or(Value::Null);
    let rpc_status = err.get("status").and_then(Value::as_str).unwrap_or("");
    let message = err
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if message.contains("location is not supported") || rpc_status == "FAILED_PRECONDITION" {
        return ProviderError::Region;
    }
    if has_reason(&err, "API_KEY_INVALID")
        || message.contains("api key not valid")
        || message.contains("api key expired")
        || message.contains("reported as leaked")
        || status == 401
        || (status == 403 && rpc_status == "PERMISSION_DENIED")
    {
        return ProviderError::InvalidKey;
    }
    match status {
        429 => {
            if daily_quota(&err) {
                ProviderError::Quota
            } else {
                ProviderError::RateLimited {
                    retry_after: retry_info(&err).or_else(|| retry_after_header(headers)),
                }
            }
        }
        500..=599 => ProviderError::Server,
        408 => ProviderError::Timeout,
        _ => ProviderError::Rejected,
    }
}

/// Текст ответа и токены из успешного `generateContent`.
pub fn parse_success(body: &str) -> Result<(String, Usage), (ProviderError, String)> {
    let v: Value = serde_json::from_str(body).map_err(|e| {
        (
            ProviderError::BadResponse,
            format!("API response isn't JSON: {e}"),
        )
    })?;
    let usage = parse_usage(&v);
    if let Some(block) = v
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        return Err((
            ProviderError::BadResponse,
            format!("request blocked: {block}"),
        ));
    }
    let cand = v.pointer("/candidates/0").ok_or((
        ProviderError::BadResponse,
        "no candidates in the response".into(),
    ))?;
    let finish = cand
        .get("finishReason")
        .and_then(Value::as_str)
        .unwrap_or("");
    let text: String = cand
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    match finish {
        "MAX_TOKENS" => Err((
            ProviderError::BadResponse,
            "response truncated (MAX_TOKENS)".into(),
        )),
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => Err((
            ProviderError::BadResponse,
            format!("response stopped by a filter ({finish})"),
        )),
        _ if text.trim().is_empty() => Err((ProviderError::BadResponse, "empty response".into())),
        _ => Ok((text, usage)),
    }
}

pub fn parse_usage(v: &Value) -> Usage {
    let g = |k: &str| {
        v.pointer(&format!("/usageMetadata/{k}"))
            .and_then(Value::as_u64)
    };
    Usage {
        input: g("promptTokenCount"),
        output: g("candidatesTokenCount"),
        thinking: g("thoughtsTokenCount"),
        total: g("totalTokenCount"),
    }
}

impl Provider for GeminiClient {
    fn id(&self) -> LlmProvider {
        LlmProvider::Gemini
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
            let url = format!("{}/models/{}:generateContent", self.base, self.model);
            let builder = self
                .http
                .post(url)
                .header("x-goog-api-key", self.key.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(request_body(req, &self.thinking).to_string());
            let reply = send(builder, self.timeout, cancel, &[&self.key]).await?;
            if reply.status != 200 {
                return Err(self.fail(&reply));
            }
            match parse_success(&reply.body) {
                Ok((text, usage)) => Ok(RawResponse {
                    status: reply.status,
                    text,
                    usage,
                    elapsed: reply.elapsed,
                    rate: RateInfo::default(),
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
            let url = format!("{}/models/{}", self.base, self.model);
            let builder = self
                .http
                .get(url)
                .header("x-goog-api-key", self.key.expose());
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
        assert_eq!(classify("gemini_invalid_key"), ProviderError::InvalidKey);
        assert_eq!(classify("gemini_region"), ProviderError::Region);
        assert_eq!(
            classify("gemini_429"),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(37))
            }
        );
        assert_eq!(classify("gemini_bad_request"), ProviderError::Rejected);
        let h = reqwest::header::HeaderMap::new();
        assert_eq!(classify_error(503, "{}", &h), ProviderError::Server);
        assert_eq!(
            classify_error(
                403,
                r#"{"error":{"code":403,"status":"PERMISSION_DENIED"}}"#,
                &h
            ),
            ProviderError::InvalidKey
        );
        let daily = r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier"}]}]}}"#;
        assert_eq!(classify_error(429, daily, &h), ProviderError::Quota);
    }

    #[test]
    fn success_from_fixture() {
        let (st, _, body) = fixture("gemini_ok");
        assert_eq!(st, 200);
        let (text, usage) = parse_success(&body).unwrap();
        assert!(text.trim_start().starts_with('{'));
        assert_eq!(usage.input, Some(1680));
        assert_eq!(usage.output, Some(374));
        assert_eq!(usage.thinking, None);
    }

    #[test]
    fn truncated_and_blocked_answers() {
        let max = r#"{"candidates":[{"content":{"parts":[{"text":"{\"clips\":["}]},"finishReason":"MAX_TOKENS"}]}"#;
        assert_eq!(
            parse_success(max).unwrap_err().0,
            ProviderError::BadResponse
        );
        let blocked = r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#;
        assert!(parse_success(blocked).unwrap_err().1.contains("SAFETY"));
        // Части-размышления пропускаются.
        let thought = r#"{"candidates":[{"content":{"parts":[{"text":"hmm","thought":true},{"text":"{}"}]},"finishReason":"STOP"}]}"#;
        assert_eq!(parse_success(thought).unwrap().0, "{}");
    }

    #[test]
    fn body_has_schema_and_thinking() {
        let req = ChunkRequest {
            prompt: super::super::super::prompt::Prompt {
                system: "S".into(),
                user: "U".into(),
            },
            schema: json!({"type": "object"}),
            max_output_tokens: 8192,
        };
        let b = request_body(&req, "minimal");
        assert_eq!(
            b["generationConfig"]["responseMimeType"],
            "application/json"
        );
        assert_eq!(
            b["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "minimal"
        );
        assert_eq!(
            b["generationConfig"]["responseJsonSchema"]["type"],
            "object"
        );
        assert!(b["generationConfig"].get("temperature").is_none());
        assert_eq!(b["systemInstruction"]["parts"][0]["text"], "S");
    }
}
