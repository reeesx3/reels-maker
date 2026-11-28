//! Интеграционные тесты «Турбо» (Groq): фейковый сервер на `tokio::net` и настоящий Groq
//! на эталоне `make-tts-fixture.ps1`. Нужны бинарники ffmpeg (и для отката — whisper-cli
//! с моделью). Запуск: `cargo test -- --ignored --nocapture --test-threads=1 turbo`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::*;
use super::integration::{Setup, deltas, fixture, mp4_from_wav, percentile, read_log};
use crate::i18n::transcribe::TurboWhy;
use crate::jobs::model::JobOptions;
use crate::pipeline::audio::AudioStage;
use crate::pipeline::highlights::run::{LlmSettings, Session};
use crate::pipeline::transcribe::groq::{self, Outcome, TurboDeps};
use crate::settings::{ApiKeys, LlmProvider, MemKeyStore, TranscriptionMode};
use crate::test_util::{TempDir, run_probe, stage_ctx};

const FAKE_KEY: &str = "gsk_fake_turbo_key_0123456789abcdef";

/// Ответ фейкового Groq на очередной запрос.
#[derive(Clone)]
pub(crate) enum Fake {
    Json(u16, String, Vec<(&'static str, String)>),
    /// Не отвечать (таймаут, отмена).
    Hang,
}

pub(crate) type Seen = Arc<std::sync::Mutex<Vec<String>>>;

/// HTTP-сервер на 127.0.0.1: отвечает по сценарию (последний ответ повторяется) и
/// запоминает начало каждого запроса (заголовки + поля multipart).
pub(crate) async fn fake_groq(script: Vec<Fake>) -> (String, Seen) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Seen = Arc::default();
    let seen2 = seen.clone();
    tokio::spawn(async move {
        let mut k = 0usize;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let reply = script[k.min(script.len() - 1)].clone();
            k += 1;
            let seen = seen2.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 65536];
                let head_end = loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                while buf.len() < head_end + len {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let text =
                    String::from_utf8_lossy(&buf[..buf.len().min(head_end + 2000)]).into_owned();
                seen.lock().unwrap().push(text);
                match reply {
                    Fake::Hang => tokio::time::sleep(Duration::from_secs(600)).await,
                    Fake::Json(status, body, headers) => {
                        let mut resp = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                             content-length: {}\r\nconnection: close\r\n",
                            body.len()
                        );
                        for (h, v) in headers {
                            resp.push_str(&format!("{h}: {v}\r\n"));
                        }
                        resp.push_str("\r\n");
                        resp.push_str(&body);
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    }
                }
            });
        }
    });
    (format!("http://{addr}/openai/v1"), seen)
}

pub(crate) fn turbo_deps(base: &str, key: Option<&str>) -> TurboDeps {
    let store = match key {
        Some(k) => MemKeyStore::with(&[(LlmProvider::Groq, k)]),
        None => MemKeyStore::default(),
    };
    let keys = ApiKeys::new(Arc::new(store), Default::default());
    let mut llm = LlmSettings::new(keys, "test".into(), Arc::new(Session::default()));
    llm.groq_base = base.to_owned();
    let mut d = TurboDeps::new(llm);
    d.read_timeout = Duration::from_secs(2);
    d.server_retry_pause = Duration::from_millis(100);
    d
}

/// Ответ Groq по эталону TTS: слова эталона с его таймкодами.
pub(crate) fn groq_json_from_truth(truth: &[(String, f64)], language: &str) -> String {
    let words: Vec<serde_json::Value> = truth
        .windows(2)
        .map(|w| {
            serde_json::json!({ "word": w[0].0, "start": w[0].1, "end": w[1].1.min(w[0].1 + 0.6) })
        })
        .collect();
    let end = truth.last().map_or(1.0, |t| t.1 + 0.5);
    serde_json::json!({
        "task": "transcribe", "language": language, "duration": end, "text": "",
        "words": words,
        "segments": [{ "id": 0, "start": 0.0, "end": end, "text": " speech",
                       "avg_logprob": -0.2, "compression_ratio": 1.5, "no_speech_prob": 0.0 }]
    })
    .to_string()
}

/// Папка задачи с `audio.wav` и `source.json` эталона.
async fn turbo_job(tmp: &TempDir, lang: &str) -> Option<(PathBuf, PathBuf, Vec<(String, f64)>)> {
    let (wav, truth) = fixture(lang)?;
    let src = tmp.path().join("Видео").join("эталон.mp4");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    mp4_from_wav(&wav, &src, 0.0).await;
    let dir = tmp.path().join("Задача турбо");
    run_probe(&dir, &src).await;
    let opts = JobOptions {
        min_sec: 1.0,
        ..JobOptions::default()
    };
    let (ctx, _) = stage_ctx(&dir, Stage::Audio, &src, opts);
    AudioStage.run(&ctx).await.unwrap();
    Some((src, dir, truth))
}

fn turbo_opts() -> JobOptions {
    JobOptions {
        min_sec: 1.0,
        transcription: TranscriptionMode::Turbo,
        ..JobOptions::default()
    }
}

async fn run_turbo(dir: &Path, src: &Path, deps: &TurboDeps) -> (Outcome, String) {
    let (ctx, _) = stage_ctx(dir, Stage::Transcribe, src, turbo_opts());
    let dur = crate::pipeline::audio::read_source(dir, crate::i18n::Lang::Ru)
        .unwrap()
        .duration_sec;
    let out = groq::run(&ctx, deps, dur).await;
    (out, read_log(dir))
}

fn transcript(dir: &Path) -> Transcript {
    serde_json::from_str(&std::fs::read_to_string(dir.join(TRANSCRIPT_FILE)).unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "нужны бинарники и эталон make-tts-fixture.ps1"]
async fn turbo_fake_server_ok_retry_and_failures() {
    let tmp = TempDir::new("turbo-fake");
    let Some((src, dir, truth)) = turbo_job(&tmp, "en").await else {
        println!("нет эталона — пропуск");
        return;
    };
    let ok = Fake::Json(200, groq_json_from_truth(&truth, "English"), vec![]);

    // Успех: multipart с нужными полями, ключ только в заголовке, слова по эталону.
    let (base, seen) = fake_groq(vec![ok.clone()]).await;
    let deps = turbo_deps(&base, Some(FAKE_KEY));
    let (out, log) = run_turbo(&dir, &src, &deps).await;
    let Outcome::Done {
        words,
        language,
        parts,
        ..
    } = out
    else {
        panic!("{out:?}\n{log}");
    };
    assert_eq!(parts, 1);
    assert_eq!(language.as_deref(), Some("en"));
    assert!(
        words.len() + 3 >= truth.len(),
        "{} из {}",
        words.len(),
        truth.len()
    );
    let req = seen.lock().unwrap()[0].clone();
    let low = req.to_lowercase();
    for f in [
        "post /openai/v1/audio/transcriptions",
        "authorization: bearer",
        "multipart/form-data; boundary=",
    ] {
        assert!(low.contains(f), "{f}: {req}");
    }
    for f in [
        "whisper-large-v3-turbo",
        "verbose_json",
        "name=\"timestamp_granularities[]\"\r\n\r\nword",
        "audio/ogg",
    ] {
        assert!(req.contains(f), "{f}: {req}");
    }
    let raw = std::fs::read_to_string(dir.join(groq::RAW_FILE)).unwrap();
    assert!(!raw.contains(FAKE_KEY) && !log.contains(FAKE_KEY));
    assert!(
        !dir.join(groq::TURBO_DIR).exists(),
        "временные .ogg удалены"
    );

    // 429 с retry-after 1 → ждём и повторяем → успех.
    let (base, seen) = fake_groq(vec![
        Fake::Json(
            429,
            r#"{"error":{"message":"rate"}}"#.into(),
            vec![("retry-after", "1".into())],
        ),
        ok.clone(),
    ])
    .await;
    let t0 = Instant::now();
    let (out, log) = run_turbo(&dir, &src, &turbo_deps(&base, Some(FAKE_KEY))).await;
    assert!(matches!(out, Outcome::Done { .. }), "{out:?}\n{log}");
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(t0.elapsed() >= Duration::from_millis(900));

    // Сбои → откат с нужной причиной.
    let err = |s: u16, b: &str| Fake::Json(s, b.into(), vec![]);
    let cases: Vec<(Vec<Fake>, TurboWhy)> = vec![
        (
            vec![err(403, r#"{"error":{"message":"Forbidden"}}"#)],
            TurboWhy::Region,
        ),
        (
            vec![err(401, r#"{"error":{"message":"Invalid API Key"}}"#)],
            TurboWhy::InvalidKey,
        ),
        (
            vec![err(413, r#"{"error":{"message":"too large"}}"#)],
            TurboWhy::TooLarge,
        ),
        (
            vec![Fake::Json(
                429,
                "{}".into(),
                vec![("retry-after", "3600".into())],
            )],
            TurboWhy::RateLimit,
        ),
        (vec![err(502, "{}")], TurboWhy::Server),
        (vec![err(200, "Sure! here you go")], TurboWhy::BadResponse),
        (vec![Fake::Hang], TurboWhy::Timeout),
    ];
    for (script, want) in cases {
        let (base, _) = fake_groq(script).await;
        let deps = turbo_deps(&base, Some(FAKE_KEY));
        let (out, log) = run_turbo(&dir, &src, &deps).await;
        match out {
            Outcome::Fallback { why, detail } => {
                assert_eq!(why, want, "{detail}");
                assert!(!detail.contains(FAKE_KEY) && !log.contains(FAKE_KEY));
            }
            other => panic!("{want:?}: {other:?}"),
        }
        // Регион и ключ запоминаются в сеансе: второй запуск не идёт в сеть.
        if matches!(want, TurboWhy::Region | TurboWhy::InvalidKey) {
            let (out2, _) = run_turbo(&dir, &src, &deps).await;
            assert!(matches!(out2, Outcome::Fallback { why, .. } if why == want));
        }
    }
    // Нет сети: закрытый порт.
    let (out, _) = run_turbo(
        &dir,
        &src,
        &turbo_deps("http://127.0.0.1:9/openai/v1", Some(FAKE_KEY)),
    )
    .await;
    // На Windows закрытый порт отвечает не сразу: и «нет соединения», и таймаут — откат.
    assert!(
        matches!(
            out,
            Outcome::Fallback {
                why: TurboWhy::Network | TurboWhy::Timeout,
                ..
            }
        ),
        "{out:?}"
    );
    // Нет ключа.
    let (out, _) = run_turbo(&dir, &src, &turbo_deps("http://127.0.0.1:9", None)).await;
    assert!(
        matches!(
            out,
            Outcome::Fallback {
                why: TurboWhy::NoKey,
                ..
            }
        ),
        "{out:?}"
    );

    // Отмена посреди запроса — сразу.
    let (base, _) = fake_groq(vec![Fake::Hang]).await;
    let mut deps = turbo_deps(&base, Some(FAKE_KEY));
    deps.read_timeout = Duration::from_secs(60);
    let (ctx, _) = stage_ctx(&dir, Stage::Transcribe, &src, turbo_opts());
    let cancel = ctx.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        cancel.cancel();
    });
    let t0 = Instant::now();
    let out = groq::run(&ctx, &deps, 47.0).await;
    assert!(matches!(out, Outcome::Cancelled), "{out:?}");
    assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
}

#[tokio::test]
#[ignore = "нужны бинарники, эталон и модель whisper"]
async fn turbo_failure_falls_back_to_local_with_reason() {
    let tmp = TempDir::new("turbo-fallback");
    let Some((src, dir, _)) = turbo_job(&tmp, "en").await else {
        println!("нет эталона — пропуск");
        return;
    };
    let (base, _) = fake_groq(vec![Fake::Json(403, "{}".into(), vec![])]).await;
    let mut setup = Setup::new(&tmp).await;
    setup.turbo = Some(turbo_deps(&base, Some(FAKE_KEY)));
    let (ctx, _) = stage_ctx(&dir, Stage::Transcribe, &src, turbo_opts());
    setup.stage().run(&ctx).await.unwrap();
    let t = transcript(&dir);
    assert_ne!(t.backend, BackendKind::Groq);
    let reason = t.fallback_reason.expect("причина отката");
    assert!(
        reason.contains("Groq недоступен в вашем регионе"),
        "{reason}"
    );
    assert!(read_log(&dir).contains("turbo: fallback to local recognition"));
    // Английская задача — причина по-английски (сеанс помнит регион: в сеть не ходит).
    let (ctx, _) = stage_ctx(
        &dir,
        Stage::Transcribe,
        &src,
        JobOptions {
            ui_language: crate::i18n::Lang::En,
            ..turbo_opts()
        },
    );
    setup.stage().run(&ctx).await.unwrap();
    let reason = transcript(&dir).fallback_reason.unwrap();
    assert!(reason.starts_with("Turbo didn't work"), "{reason}");
}

#[tokio::test]
#[ignore = "нужны бинарники и эталон; делит короткое аудио на части"]
async fn turbo_parts_are_planned_sent_and_glued() {
    let tmp = TempDir::new("turbo-parts");
    let Some((src, dir, truth)) = turbo_job(&tmp, "en").await else {
        println!("нет эталона — пропуск");
        return;
    };
    // Сервер на каждую часть отвечает словами всего эталона: склейка берёт из части только
    // «свои» слова (по середине, после сдвига на начало части) — без дублей.
    let ok = Fake::Json(200, groq_json_from_truth(&truth, "English"), vec![]);
    let (base, seen) = fake_groq(vec![ok]).await;
    let mut deps = turbo_deps(&base, Some(FAKE_KEY));
    deps.limit_bytes = 50_000; // ~12 с на часть
    let (out, log) = run_turbo(&dir, &src, &deps).await;
    let Outcome::Done { parts, words, .. } = out else {
        panic!("{out:?}\n{log}");
    };
    assert!(parts >= 3, "{parts}\n{log}");
    assert_eq!(seen.lock().unwrap().len(), parts);
    println!("частей {parts}, слов {}\n{log}", words.len());
    for (k, w) in words.iter().enumerate() {
        assert_eq!(w.i, k);
        if k > 0 {
            assert!(w.start >= words[k - 1].end - 1e-9);
        }
    }
}

/// Настоящий Groq на эталоне TTS (EN и RU): ключ — `REELS_GROQ_KEY` или Credential Manager.
#[tokio::test]
#[ignore = "настоящий Groq, нужен ключ"]
async fn turbo_real_groq_tts_timing() {
    let keys = ApiKeys::system();
    if keys.key(LlmProvider::Groq).is_none() {
        println!("нет ключа Groq — пропуск");
        return;
    }
    let llm = LlmSettings::new(keys, "test".into(), Arc::new(Session::default()));
    let deps = TurboDeps::new(llm);
    for lang in ["en", "ru"] {
        let tmp = TempDir::new(&format!("turbo-real-{lang}"));
        let Some((src, dir, truth)) = turbo_job(&tmp, lang).await else {
            println!("{lang}: нет эталона — пропуск");
            continue;
        };
        let (out, log) = run_turbo(&dir, &src, &deps).await;
        let Outcome::Done {
            words, language, ..
        } = out
        else {
            panic!("{out:?}\n{log}");
        };
        assert_eq!(language.as_deref(), Some(lang));
        let mut d: Vec<f64> = deltas(&words, &truth).iter().map(|x| x.abs()).collect();
        d.sort_by(f64::total_cmp);
        let (med, p90) = (percentile(&d, 0.5), percentile(&d, 0.9));
        println!(
            "{lang}: совпало {} из {}, медиана |Δ| {med:.3} с, p90 {p90:.3} с\n{}",
            d.len(),
            truth.len(),
            words
                .iter()
                .map(|w| w.w.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert!(d.len() * 10 >= truth.len() * 8, "совпало мало слов");
        assert!(med <= 0.10 && p90 <= 0.25, "медиана {med:.3}, p90 {p90:.3}");

        // То же аудио частями (~10 с): склейка без потерь и дублей, таймкоды те же.
        let mut parted = deps.clone();
        parted.limit_bytes = 50_000;
        let (out, log) = run_turbo(&dir, &src, &parted).await;
        let Outcome::Done {
            words: pw, parts, ..
        } = out
        else {
            panic!("{out:?}\n{log}");
        };
        let mut d2: Vec<f64> = deltas(&pw, &truth).iter().map(|x| x.abs()).collect();
        d2.sort_by(f64::total_cmp);
        let (med2, p902) = (percentile(&d2, 0.5), percentile(&d2, 0.9));
        println!(
            "{lang}: частей {parts}, слов {} (целиком {}), совпало {}, медиана {med2:.3}, p90 {p902:.3}\n{}",
            pw.len(),
            words.len(),
            d2.len(),
            pw.iter()
                .map(|w| w.w.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
        for l in log.lines().filter(|l| l.contains("part(s)")) {
            println!("{l}");
        }
        for w in &pw {
            let t = super::integration::norm(&w.w);
            if let Some((_, ts)) = truth
                .iter()
                .find(|(k, ts)| *k == t && (ts - w.start).abs() < 2.0)
                && (w.start - ts).abs() > 0.25
            {
                println!(
                    "  {} {:.2} (эталон {ts:.2}, Δ {:+.2})",
                    w.w,
                    w.start,
                    w.start - ts
                );
            }
        }
        assert!(parts >= 3, "{parts}");
        assert!(
            d2.len() + 2 >= d.len(),
            "потеряны слова: {} против {}",
            d2.len(),
            d.len()
        );
        assert!(
            pw.len() <= words.len() + 2,
            "дубли: {} против {}",
            pw.len(),
            words.len()
        );
        assert!(
            med2 <= 0.10 && p902 <= 0.25,
            "медиана {med2:.3}, p90 {p902:.3}"
        );
    }
}
