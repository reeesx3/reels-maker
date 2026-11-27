//! Прототип «Турбо»: аудио → Ogg Opus → Groq `audio/transcriptions` → сырой ответ.
//!
//! ```text
//! cargo run --example groq_asr_proto -- send <wav|видео> <папка вывода> [--lang ru]
//!     [--start S --dur S] [--bitrate 32k]
//! ```
//!
//! Ключ Groq — как в приложении (Credential Manager, в debug его перекрывает
//! `REELS_GROQ_KEY`); в вывод и файлы не попадает. Пишет `<папка>/part.opus`,
//! `<папка>/groq-raw.json` (тело ответа) и `<папка>/groq-meta.json` (код, заголовки лимита,
//! время, размер).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use reels_maker_lib::groq_asr_api::{
    ApiKeys, LlmProvider, describe_reqwest, http_client, redact, user_agent,
};

const MODEL: &str = "whisper-large-v3-turbo";
const URL: &str = "https://api.groq.com/openai/v1/audio/transcriptions";

fn ffmpeg() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries/ffmpeg/ffmpeg.exe")
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// Тело multipart/form-data вручную: текстовые поля + файл.
fn multipart(boundary: &str, fields: &[(&str, &str)], file_name: &str, file: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(file.len() + 1024);
    for (k, v) in fields {
        b.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    b.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: audio/ogg\r\n\r\n"
        )
        .as_bytes(),
    );
    b.extend_from_slice(file);
    b.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    b
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("send") || args.len() < 3 {
        eprintln!("usage: send <wav> <out_dir> [--lang xx] [--start S --dur S] [--bitrate 32k]");
        std::process::exit(2);
    }
    let src = PathBuf::from(&args[1]);
    let out = PathBuf::from(&args[2]);
    std::fs::create_dir_all(&out).unwrap();
    let lang = arg_value(&args, "--lang");
    let bitrate = arg_value(&args, "--bitrate").unwrap_or_else(|| "32k".into());

    // 1. Сжатие.
    let opus = out.join("part.opus");
    let mut cmd = std::process::Command::new(ffmpeg());
    cmd.args(["-y", "-hide_banner", "-loglevel", "error"]);
    if let Some(s) = arg_value(&args, "--start") {
        cmd.args(["-ss", &s]);
    }
    if let Some(d) = arg_value(&args, "--dur") {
        cmd.args(["-t", &d]);
    }
    cmd.arg("-i").arg(&src).args([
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
        &bitrate,
        "-application",
        "voip",
        "-vbr",
        "constrained",
        "-f",
        "ogg",
    ]);
    cmd.arg(&opus);
    let t0 = Instant::now();
    let st = cmd.status().expect("ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    let encode_ms = t0.elapsed().as_millis();
    let bytes = std::fs::read(&opus).unwrap();
    println!(
        "opus: {} байт ({:.2} МБ), сжатие {encode_ms} мс",
        bytes.len(),
        bytes.len() as f64 / 1e6
    );

    // 2. Запрос.
    let keys = ApiKeys::system();
    let key = keys.key(LlmProvider::Groq).expect("нет ключа Groq");
    let boundary = format!("reels{:x}", std::process::id() as u64 * 7919 + 12345);
    let mut fields: Vec<(&str, &str)> = vec![
        ("model", MODEL),
        ("response_format", "verbose_json"),
        ("timestamp_granularities[]", "word"),
        ("timestamp_granularities[]", "segment"),
        ("temperature", "0"),
    ];
    if let Some(l) = lang.as_deref() {
        fields.push(("language", l));
    }
    let body = multipart(&boundary, &fields, "part.opus", &bytes);
    let client = http_client(
        &user_agent("0.1.0-proto"),
        Duration::from_secs(15),
        Some(Duration::from_secs(180)),
    )
    .unwrap();
    let t1 = Instant::now();
    let resp = client
        .post(URL)
        .bearer_auth(key.expose())
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await;
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            eprintln!("сеть: {}", redact(&describe_reqwest(&e), &[&key]));
            std::process::exit(1);
        }
    };
    let status = resp.status().as_u16();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter(|(k, _)| {
            let k = k.as_str();
            k.starts_with("x-ratelimit") || k == "retry-after" || k.starts_with("x-groq")
        })
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("?").to_owned()))
        .collect();
    let text = resp.text().await.unwrap_or_default();
    let request_ms = t1.elapsed().as_millis();
    let text = redact(&text, &[&key]);
    std::fs::write(out.join("groq-raw.json"), &text).unwrap();
    let meta = serde_json::json!({
        "status": status,
        "opusBytes": bytes.len(),
        "encodeMs": encode_ms,
        "requestMs": request_ms,
        "headers": headers,
        "lang": lang,
        "bitrate": bitrate,
    });
    std::fs::write(
        out.join("groq-meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();
    println!("HTTP {status}, запрос {request_ms} мс; заголовки: {headers:?}");
    if status != 200 {
        println!("{}", &text[..text.len().min(2000)]);
    }
}
