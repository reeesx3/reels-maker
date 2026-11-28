//! Оркестратор против локального HTTP-сервера на `tokio::net::TcpListener`: повторы,
//! переходы между источниками, эвристика, деление частей, таймауты, отмена, утечки ключа.
//! Часы подменены ([`FakeSleeper`]): тесты не спят по-настоящему.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::chunk::build_lines;
use super::params::{ClipSpan, HighlightParams};
use super::providers::fixture;
use super::run::{Event, Force, Gathered, Input, LlmSettings, Session, Sleeper, gather};
use super::select::{ClipProvider, check_invariants};
use super::{choose_clips, providers};
use crate::pipeline::transcribe::Transcript;
use crate::settings::{ApiKeys, KeyStore, LlmProvider, MemKeyStore, SecretKey};
use crate::sidecar::CancellationToken;

const GKEY: &str = "AIzaSyTEST_gemini_key_0123456789abcdef";
const QKEY: &str = "gsk_TEST_groq_key_0123456789abcdefghijkl";

#[derive(Clone)]
enum Reply {
    Http {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    },
    /// Не отвечать (таймаут, отмена).
    Hang,
}

fn fx(name: &str) -> Reply {
    let (status, headers, body) = fixture(name);
    Reply::Http {
        status,
        headers,
        body,
    }
}

fn http(status: u16, body: &str) -> Reply {
    Reply::Http {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.into(),
    }
}

fn with_header(r: Reply, k: &str, v: &str) -> Reply {
    match r {
        Reply::Http {
            status,
            mut headers,
            body,
        } => {
            headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(k));
            headers.push((k.into(), v.into()));
            Reply::Http {
                status,
                headers,
                body,
            }
        }
        other => other,
    }
}

/// Записанный запрос.
#[derive(Clone, Debug)]
struct Seen {
    provider: &'static str,
    head: String,
    body: String,
}

struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn count(&self, provider: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.provider == provider)
            .count()
    }

    fn bodies(&self, provider: &str) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.provider == provider)
            .map(|s| s.body.clone())
            .collect()
    }
}

/// Сервер: запросы Gemini (`:generateContent`, `/models/`) и Groq (`/chat/completions`,
/// `/models`) получают ответы из своих очередей; пустая очередь — 500.
async fn serve(gemini: Vec<Reply>, groq: Vec<Reply>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let queues: Arc<Mutex<HashMap<&'static str, VecDeque<Reply>>>> =
        Arc::new(Mutex::new(HashMap::from([
            ("gemini", gemini.into()),
            ("groq", groq.into()),
        ])));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_c = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (queues, seen) = (queues.clone(), seen_c.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let head_end = loop {
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(k) => buf.extend_from_slice(&tmp[..k]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + len {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(k) => buf.extend_from_slice(&tmp[..k]),
                    }
                }
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                let first = head.lines().next().unwrap_or("");
                let provider = if first.contains("/gemini/") {
                    "gemini"
                } else {
                    "groq"
                };
                seen.lock().unwrap().push(Seen {
                    provider,
                    head: head.clone(),
                    body,
                });
                let reply = queues
                    .lock()
                    .unwrap()
                    .get_mut(provider)
                    .and_then(|q| q.pop_front())
                    .unwrap_or_else(|| http(500, r#"{"error":{"message":"queue empty"}}"#));
                match reply {
                    Reply::Hang => {
                        tokio::time::sleep(Duration::from_secs(600)).await;
                    }
                    Reply::Http {
                        status,
                        headers,
                        body,
                    } => {
                        let mut resp = format!("HTTP/1.1 {status} X\r\n");
                        for (k, v) in &headers {
                            resp.push_str(&format!("{k}: {v}\r\n"));
                        }
                        resp.push_str(&format!(
                            "Content-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        ));
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.write_all(body.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    }
                }
            });
        }
    });
    Server { base, seen }
}

/// Часы для тестов: записывают паузы и сразу возвращают.
#[derive(Default)]
struct FakeSleeper {
    slept: Mutex<Vec<Duration>>,
}

impl FakeSleeper {
    fn total(&self) -> Duration {
        self.slept.lock().unwrap().iter().sum()
    }
}

impl Sleeper for FakeSleeper {
    fn sleep<'a>(
        &'a self,
        d: Duration,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), ()>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(());
            }
            self.slept.lock().unwrap().push(d);
            tokio::task::yield_now().await;
            Ok(())
        })
    }
}

fn transcript() -> Transcript {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/pipeline/highlights/fixtures/synthetic_ru.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

struct Setup {
    cfg: LlmSettings,
    sleeper: Arc<FakeSleeper>,
}

fn setup(server: &Server, keys: &[(LlmProvider, &str)]) -> Setup {
    let sleeper = Arc::new(FakeSleeper::default());
    let store: Arc<dyn KeyStore> = Arc::new(MemKeyStore::with(keys));
    let mut cfg = LlmSettings::new(
        ApiKeys::new(store, HashMap::new()),
        "ReelsMaker/test".into(),
        Arc::new(Session::default()),
    );
    // Отладочные переменные окружения в тестах не действуют.
    cfg.force = None;
    cfg.fail = Vec::new();
    cfg.gemini_model = providers::GEMINI_MODEL.into();
    cfg.groq_model = providers::GROQ_MODEL.into();
    cfg.gemini_base = format!("{}/gemini", server.base);
    cfg.groq_base = format!("{}/groq", server.base);
    cfg.sleeper = sleeper.clone();
    cfg.gemini_timeout = Duration::from_secs(10);
    cfg.groq_timeout = Duration::from_secs(10);
    Setup { cfg, sleeper }
}

fn both_keys() -> Vec<(LlmProvider, &'static str)> {
    vec![(LlmProvider::Gemini, GKEY), (LlmProvider::Groq, QKEY)]
}

const SPAN: ClipSpan = ClipSpan {
    min_sec: 15.0,
    max_sec: 30.0,
};

struct RunResult {
    gathered: Gathered,
    events: Vec<Event>,
}

async fn run(cfg: &LlmSettings) -> RunResult {
    run_with(cfg, &HighlightParams::default(), &CancellationToken::new())
        .await
        .unwrap_or_else(|_| panic!("неожиданная отмена"))
}

async fn run_with(
    cfg: &LlmSettings,
    p: &HighlightParams,
    cancel: &CancellationToken,
) -> Result<RunResult, ()> {
    let tr = transcript();
    let lines = build_lines(&tr.words, p);
    let input = Input {
        words: &tr.words,
        lines: &lines,
        duration: tr.duration,
        span: SPAN,
        count: 5,
        language: &tr.language,
        params: p,
        lang: crate::i18n::Lang::Ru,
    };
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    let report = move |e: Event| ev.lock().unwrap().push(e);
    let gathered = gather(&input, cfg, cancel, &report).await.map_err(|_| ())?;
    // Итоговый отбор всегда даёт валидные клипы.
    let (out, _) = choose_clips(
        gathered.candidates.clone(),
        &tr.words,
        tr.duration,
        SPAN,
        5,
        p,
        crate::i18n::Lang::Ru,
    );
    assert!(!out.clips.is_empty());
    assert!(check_invariants(&out.clips, &tr.words, tr.duration, SPAN).is_empty());
    let events = events.lock().unwrap().clone();
    Ok(RunResult { gathered, events })
}

fn messages(r: &RunResult) -> Vec<String> {
    r.events
        .iter()
        .filter_map(|e| match e {
            Event::Progress { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

fn logs(r: &RunResult) -> String {
    r.events
        .iter()
        .filter_map(|e| match e {
            Event::Log(s) => Some(s.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn gemini_success() {
    let srv = serve(vec![fx("gemini_ok")], vec![]).await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 1);
    assert_eq!(srv.count("groq"), 0);
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Gemini]);
    assert_eq!(r.gathered.models, vec!["gemini-3.1-flash-lite"]);
    assert!(r.gathered.fallback_reason.is_none());
    assert!(r.gathered.candidates.len() >= 3);
    assert_eq!(r.gathered.raw.len(), 1);
    assert_eq!(r.gathered.raw[0].usage.input, Some(1680));
    // Ключ — в заголовке, не в URL.
    let seen = srv.seen.lock().unwrap();
    let head = &seen[0].head;
    assert!(head.contains(&format!("x-goog-api-key: {GKEY}")));
    assert!(!head.lines().next().unwrap().contains(GKEY));
    assert!(head.contains("ReelsMaker/test"));
    assert!(messages(&r).iter().any(|m| m == "Выбор моментов — Gemini"));
}

#[tokio::test]
async fn rate_limit_with_retry_after_and_retry_info() {
    let srv = serve(
        vec![
            with_header(http(429, r#"{"error":{"code":429}}"#), "retry-after", "3"),
            fx("gemini_429"),
            fx("gemini_ok"),
        ],
        vec![],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 3);
    assert_eq!(srv.count("groq"), 0);
    // 3 с из Retry-After + 37 с из RetryInfo (с шагом в секунду для обратного отсчёта).
    assert_eq!(s.sleeper.total(), Duration::from_secs(40));
    assert!(
        messages(&r)
            .iter()
            .any(|m| m == "Лимит запросов Gemini — ждём 37 с")
    );
    // До и после паузы ETA начинается заново.
    assert!(r.events.iter().any(|e| matches!(e, Event::Rebase(_))));
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Gemini]);
}

#[tokio::test]
async fn server_errors_three_times_then_groq() {
    let srv = serve(
        vec![http(500, "{}"), http(503, "{}"), http(502, "{}")],
        vec![fx("groq_ok")],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 3);
    assert_eq!(srv.count("groq"), 1);
    assert_eq!(s.sleeper.total(), Duration::from_secs(8)); // 2 + 6
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Groq]);
    let reason = r.gathered.fallback_reason.clone().unwrap();
    assert!(
        reason.contains("Groq") && reason.contains("сервер"),
        "{reason}"
    );
}

#[tokio::test]
async fn region_goes_to_groq_at_once_and_is_remembered() {
    let srv = serve(
        vec![fx("gemini_region")],
        vec![fx("groq_ok"), fx("groq_ok")],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 1);
    assert_eq!(srv.count("groq"), 1);
    assert_eq!(s.sleeper.total(), Duration::ZERO);
    assert!(
        messages(&r)
            .iter()
            .any(|m| m == "Gemini недоступен в вашем регионе — пробуем Groq")
    );
    // Следующая задача в том же сеансе: Gemini уже не вызывается.
    let r2 = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 1);
    assert_eq!(srv.count("groq"), 2);
    assert!(logs(&r2).contains("Gemini skipped: недоступен в вашем регионе"));
}

#[tokio::test]
async fn invalid_key_skips_without_retries() {
    let srv = serve(vec![fx("gemini_invalid_key")], vec![fx("groq_ok")]).await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 1);
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Groq]);
    assert!(
        r.gathered
            .fallback_reason
            .unwrap()
            .contains("ключ не подходит")
    );
}

#[tokio::test]
async fn bad_json_then_fixed() {
    let srv = serve(vec![fx("gemini_bad_schema"), fx("gemini_ok")], vec![]).await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 2);
    let bodies = srv.bodies("gemini");
    assert!(!bodies[0].contains("previous answer was rejected"));
    assert!(bodies[1].contains("previous answer was rejected"));
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Gemini]);
    assert_eq!(r.gathered.raw[0].outcome, "invalid");
    assert_eq!(r.gathered.raw[1].outcome, "ok");
    assert!(logs(&r).contains("retrying with a request to fix the answer"));
}

#[tokio::test]
async fn bad_json_twice_goes_to_groq() {
    let srv = serve(
        vec![fx("gemini_bad_schema"), fx("gemini_bad_schema")],
        vec![fx("groq_ok")],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 2);
    assert_eq!(srv.count("groq"), 1);
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Groq]);
}

#[tokio::test]
async fn all_fail_gives_heuristic_with_reason() {
    let srv = serve(vec![fx("gemini_region")], vec![fx("groq_region")]).await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Heuristic]);
    let reason = r.gathered.fallback_reason.clone().unwrap();
    assert!(reason.starts_with("AI недоступен"), "{reason}");
    assert!(
        reason.contains("Gemini: недоступен в вашем регионе"),
        "{reason}"
    );
    assert!(
        reason.contains("Groq: недоступен в вашем регионе"),
        "{reason}"
    );
    assert!(
        r.gathered
            .candidates
            .iter()
            .all(|c| c.provider == ClipProvider::Heuristic)
    );
    assert!(
        messages(&r)
            .iter()
            .any(|m| m == "AI недоступен — выбираем моменты автоматически")
    );
}

#[tokio::test]
async fn no_keys_no_requests() {
    let srv = serve(vec![], vec![]).await;
    let s = setup(&srv, &[]);
    let r = run(&s.cfg).await;
    assert_eq!(srv.seen.lock().unwrap().len(), 0);
    assert_eq!(
        r.gathered.fallback_reason.as_deref(),
        Some("Ключи AI не заданы — моменты выбраны автоматически")
    );
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Heuristic]);
}

#[tokio::test]
async fn groq_413_splits_chunk() {
    let srv = serve(vec![], vec![fx("groq_413"), fx("groq_ok"), fx("groq_ok")]).await;
    let mut s = setup(&srv, &both_keys());
    s.cfg.force = Some(Force::Groq);
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("groq"), 3);
    assert_eq!(srv.count("gemini"), 0);
    assert!(logs(&r).contains("is too large — splitting in half"));
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Groq]);
    // Ответы фикстуры — на весь транскрипт: часть индексов вне половин, отброшены, но
    // годные остались.
    assert!(!r.gathered.candidates.is_empty());
}

#[tokio::test]
async fn groq_waits_for_token_budget() {
    // После первого ответа осталось 100 токенов, сброс через 12 с → ждём перед вторым.
    let low = with_header(
        with_header(fx("groq_ok"), "x-ratelimit-remaining-tokens", "100"),
        "x-ratelimit-reset-tokens",
        "12s",
    );
    let srv = serve(vec![], vec![low, fx("groq_ok"), fx("groq_ok")]).await;
    let mut s = setup(&srv, &both_keys());
    s.cfg.force = Some(Force::Groq);
    // Маленький бюджет — несколько подчастей.
    let p = HighlightParams {
        groq_input_tokens: 2600,
        ..HighlightParams::default()
    };
    let r = run_with(&s.cfg, &p, &CancellationToken::new())
        .await
        .unwrap_or_else(|_| panic!("неожиданная отмена"));
    assert!(srv.count("groq") >= 2, "{}", srv.count("groq"));
    assert!(s.sleeper.total() >= Duration::from_secs(12));
    assert!(
        messages(&r)
            .iter()
            .any(|m| m.starts_with("Лимит запросов Groq — ждём"))
    );
}

#[tokio::test]
async fn timeout_retries_then_next() {
    let srv = serve(
        vec![Reply::Hang, Reply::Hang, Reply::Hang],
        vec![fx("groq_ok")],
    )
    .await;
    let mut s = setup(&srv, &both_keys());
    s.cfg.gemini_timeout = Duration::from_millis(300);
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 3);
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Groq]);
    assert!(r.gathered.raw.iter().any(|e| e.outcome == "timeout"));
}

#[tokio::test]
async fn cancel_during_request_is_fast() {
    let srv = serve(vec![Reply::Hang], vec![]).await;
    let s = setup(&srv, &both_keys());
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c2.cancel();
    });
    let t0 = Instant::now();
    let res = run_with(&s.cfg, &HighlightParams::default(), &cancel).await;
    assert!(res.is_err(), "ожидалась отмена");
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
}

#[tokio::test]
async fn no_network_goes_to_heuristic_fast() {
    // Порт, который никто не слушает: соединение отклоняется сразу.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let srv = Server {
        base: format!("http://{dead}"),
        seen: Arc::new(Mutex::new(Vec::new())),
    };
    let s = setup(&srv, &both_keys());
    let t0 = Instant::now();
    let r = run(&s.cfg).await;
    assert!(t0.elapsed() < Duration::from_secs(20));
    assert_eq!(s.sleeper.total(), Duration::ZERO, "без повторов");
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Heuristic]);
    assert!(
        r.gathered
            .fallback_reason
            .unwrap()
            .contains("нет соединения")
    );
}

#[tokio::test]
async fn simulated_failures_without_network() {
    let srv = serve(vec![], vec![]).await;
    let mut s = setup(&srv, &both_keys());
    s.cfg.fail = providers::parse_fail_spec("gemini:badjson,groq:region");
    let r = run(&s.cfg).await;
    assert_eq!(srv.seen.lock().unwrap().len(), 0);
    let l = logs(&r);
    assert!(
        l.contains("retrying with a request to fix the answer"),
        "{l}"
    );
    assert!(l.contains("unavailable in the region"), "{l}");
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Heuristic]);
}

#[tokio::test]
async fn keys_never_leak() {
    // Ошибки, в тексте которых сервер «эхом» вернул ключ.
    let echo_g = http(
        400,
        &format!(
            r#"{{"error":{{"code":400,"message":"bad key {GKEY}","status":"INVALID_ARGUMENT"}}}}"#
        ),
    );
    let echo_q = http(
        500,
        &format!(r#"{{"error":{{"message":"oops Bearer {QKEY}"}}}}"#),
    );
    let srv = serve(vec![echo_g], vec![echo_q.clone(), echo_q.clone(), echo_q]).await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    let raw = serde_json::to_string(&r.gathered.raw).unwrap();
    let all = format!(
        "{}\n{}\n{:?}\n{}",
        logs(&r),
        raw,
        r.gathered.fallback_reason,
        messages(&r).join("\n")
    );
    for k in [GKEY, QKEY] {
        assert!(!all.contains(k), "ключ утёк");
    }
    assert!(raw.contains("AIza…def"));
    // Ключ не попадает и в Debug настроек.
    let dbg = format!("{:?}", SecretKey::new(GKEY));
    assert!(!dbg.contains(GKEY));
}

#[tokio::test]
async fn check_key_classifies() {
    let srv = serve(
        vec![
            http(200, "{}"),
            fx("gemini_invalid_key"),
            fx("gemini_region"),
        ],
        vec![fx("groq_429_tpm")],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let c = super::run::check_key(&s.cfg, LlmProvider::Gemini).await;
    assert!(c.ok, "{c:?}");
    let c = super::run::check_key(&s.cfg, LlmProvider::Gemini).await;
    assert_eq!(c.code, "invalid_key");
    let c = super::run::check_key(&s.cfg, LlmProvider::Gemini).await;
    assert_eq!(c.code, "region");
    let c = super::run::check_key(&s.cfg, LlmProvider::Groq).await;
    assert_eq!(c.code, "quota");
    // Нет сети.
    let mut s2 = setup(&srv, &both_keys());
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    s2.cfg.groq_base = format!("http://{dead}");
    let c = super::run::check_key(&s2.cfg, LlmProvider::Groq).await;
    assert_eq!(c.code, "network");
    // Нет ключа.
    let s3 = setup(&srv, &[]);
    let c = super::run::check_key(&s3.cfg, LlmProvider::Gemini).await;
    assert!(!c.ok);
    assert_eq!(c.message, "Ключ не задан");
}

/// Настоящие API на синтетическом транскрипте (нужны `REELS_GEMINI_KEY` / `REELS_GROQ_KEY`).
async fn live(provider: LlmProvider, transcript_file: &str) {
    let key = std::env::var(provider.env_var())
        .unwrap_or_else(|_| panic!("нужна переменная {}", provider.env_var()));
    let store: Arc<dyn KeyStore> = Arc::new(MemKeyStore::with(&[(provider, key.trim())]));
    let mut cfg = LlmSettings::new(
        ApiKeys::new(store, HashMap::new()),
        crate::net::user_agent("test"),
        Arc::new(Session::default()),
    );
    cfg.fail = Vec::new();
    cfg.gemini_base = providers::GEMINI_BASE_URL.into();
    cfg.groq_base = providers::GROQ_BASE_URL.into();
    cfg.force = Some(match provider {
        LlmProvider::Gemini => Force::Gemini,
        LlmProvider::Groq => Force::Groq,
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/pipeline/highlights/fixtures")
        .join(transcript_file);
    let tr: Transcript = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let p = HighlightParams::default();
    let lines = build_lines(&tr.words, &p);
    let input = Input {
        words: &tr.words,
        lines: &lines,
        duration: tr.duration,
        span: SPAN,
        count: 5,
        language: &tr.language,
        params: &p,
        lang: crate::i18n::Lang::Ru,
    };
    let report = |e: Event| {
        if let Event::Log(s) = e {
            eprintln!("{s}");
        }
    };
    let g = gather(&input, &cfg, &CancellationToken::new(), &report)
        .await
        .unwrap_or_else(|_| panic!("отмена"));
    let expected = match provider {
        LlmProvider::Gemini => ClipProvider::Gemini,
        LlmProvider::Groq => ClipProvider::Groq,
    };
    assert_eq!(g.chunk_providers, vec![expected], "{:?}", g.fallback_reason);
    let (out, fell_back) = choose_clips(
        g.candidates,
        &tr.words,
        tr.duration,
        SPAN,
        5,
        &p,
        crate::i18n::Lang::Ru,
    );
    assert!(!fell_back);
    assert!(out.clips.len() >= 2, "{:?}", out.log);
    assert!(out.clips.iter().all(|c| c.provider == expected));
    assert!(check_invariants(&out.clips, &tr.words, tr.duration, SPAN).is_empty());
    for c in &out.clips {
        eprintln!(
            "{} {:.1}–{:.1} score {} {}",
            c.id,
            c.start,
            c.end,
            c.score.unwrap_or(0),
            c.title
        );
    }
}

#[tokio::test]
#[ignore = "настоящий Gemini API, нужен REELS_GEMINI_KEY"]
async fn live_gemini_ru() {
    live(LlmProvider::Gemini, "synthetic_ru.json").await;
}

#[tokio::test]
#[ignore = "настоящий Gemini API, нужен REELS_GEMINI_KEY"]
async fn live_gemini_en() {
    live(LlmProvider::Gemini, "synthetic_en.json").await;
}

#[tokio::test]
#[ignore = "настоящий Groq API, нужен REELS_GROQ_KEY"]
async fn live_groq_ru() {
    live(LlmProvider::Groq, "synthetic_ru.json").await;
}

fn gemini_answer(clips: &[(usize, usize)]) -> Reply {
    let list: Vec<serde_json::Value> = clips
        .iter()
        .map(|(s, e)| {
            serde_json::json!({"start_word": s, "end_word": e, "title": "T", "hook": "H", "score": 70, "reason": "R"})
        })
        .collect();
    let text = serde_json::json!({ "clips": list }).to_string();
    http(
        200,
        &serde_json::json!({"candidates": [{"content": {"parts": [{"text": text}]}, "finishReason": "STOP"}]})
            .to_string(),
    )
}

#[tokio::test]
async fn mostly_rejected_answer_is_retried_and_merged() {
    // 1 годный клип и 3 короче 10 с → повтор «исправь»; годный из первого ответа сохраняется.
    let srv = serve(
        vec![
            gemini_answer(&[(0, 54), (100, 105), (120, 125), (200, 203)]),
            fx("gemini_ok"),
        ],
        vec![],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 2);
    assert!(srv.bodies("gemini")[1].contains("3 of your 4 clips were rejected"));
    // 1 из первого ответа + 5 из второго.
    assert_eq!(r.gathered.candidates.len(), 6);
    assert_eq!(r.gathered.chunk_providers, vec![ClipProvider::Gemini]);
}

#[tokio::test]
async fn partial_retry_keeps_first_clips_if_second_answer_is_bad() {
    let srv = serve(
        vec![
            gemini_answer(&[(0, 54), (100, 105), (120, 125)]),
            fx("gemini_bad_schema"),
        ],
        vec![fx("groq_ok")],
    )
    .await;
    let s = setup(&srv, &both_keys());
    let r = run(&s.cfg).await;
    assert_eq!(srv.count("gemini"), 2);
    assert_eq!(srv.count("groq"), 0);
    assert_eq!(r.gathered.candidates.len(), 1);
}
