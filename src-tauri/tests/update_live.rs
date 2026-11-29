//! Интеграционные тесты обновления (этап 11): настоящий `tauri-plugin-updater` в mock-приложении
//! Tauri против локального `latest.json` — есть обновление / нет / неверная подпись / сервер
//! недоступен / ошибка сервера / установка во время обработки. Подпись — тестовой парой
//! ключей из `src/update/fixtures` (не ключ релизов).
//!
//! Отдельная цель тестов, а не модуль библиотеки: mock-рантайму нужен манифест Common
//! Controls v6, а `build.rs` может встроить его только в цели `tests/` (`rustc-link-arg-tests`).
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use reels_maker_lib::update_api::*;

const PUBKEY: &str = include_str!("../src/update/fixtures/test-only.minisign-pub");
const PAYLOAD: &[u8] = include_bytes!("../src/update/fixtures/payload.bin");
const SIGNATURE: &str = include_str!("../src/update/fixtures/payload.bin.sig");

#[derive(Clone)]
struct Route {
    status: u16,
    body: Vec<u8>,
}

fn latest_json(base: &str, version: &str, signature: &str) -> Route {
    let platform =
        serde_json::json!({ "signature": signature, "url": format!("{base}/payload.bin") });
    let body = serde_json::json!({
        "version": version,
        "notes": format!("• Новое\n\n{NOTES_EN_MARKER}\n\n• New"),
        "pub_date": "2026-12-05T10:00:00Z",
        "platforms": { "windows-x86_64": platform, "windows-x86_64-nsis": platform }
    });
    Route {
        status: 200,
        body: serde_json::to_vec(&body).unwrap(),
    }
}

fn app(endpoint: &str) -> tauri::App<tauri::test::MockRuntime> {
    let mut ctx = tauri::test::mock_context(tauri::test::noop_assets());
    ctx.config_mut().version = Some("0.11.0".into());
    ctx.package_info_mut().version = "0.11.0".parse().unwrap();
    ctx.config_mut().plugins.0.insert(
        "updater".into(),
        serde_json::json!({
            "pubkey": PUBKEY.trim(),
            "endpoints": [endpoint],
            "dangerousInsecureTransportProtocol": true
        }),
    );
    tauri::test::mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(ctx)
        .unwrap()
}

/// Порт, на котором никто не слушает.
async fn dead_endpoint() -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    format!("http://{addr}/latest.json")
}

/// Простой HTTP/1.1-сервер: `/latest.json` (ссылается на этот же сервер) и `/payload.bin`.
async fn server_with(version: &str, signature: &str, latest_status: u16) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let mut latest = latest_json(&base, version, signature);
    latest.status = latest_status;
    let payload = Route {
        status: 200,
        body: PAYLOAD.to_vec(),
    };
    let routes = Arc::new((latest, payload));
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let r = if path.starts_with("/latest.json") {
                    routes.0.clone()
                } else {
                    routes.1.clone()
                };
                let head = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    r.status,
                    r.body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&r.body).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("{base}/latest.json")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "локальный HTTP-сервер и плагин обновлений (cargo test -- --ignored)"]
async fn update_available_and_signature_ok() {
    let ep = server_with("0.11.1", SIGNATURE.trim(), 200).await;
    let app = app(&ep);
    let svc = UpdateService::new(Some(ep.clone()));
    let info = svc
        .check(app.handle(), Lang::Ru)
        .await
        .unwrap()
        .expect("есть обновление");
    assert_eq!(info.version, "0.11.1");
    assert_eq!(info.current_version, "0.11.0");
    assert_eq!(info.notes, "• Новое");
    assert_eq!(info.date.as_deref(), Some("2026-12-05T10:00:00Z"));
    let en = svc.check(app.handle(), Lang::En).await.unwrap().unwrap();
    assert_eq!(en.notes, "• New");
    // Подпись сходится: загрузка проходит проверку (install не вызываем).
    let update = svc.found_update().expect("найдено");
    let bytes = update.download(|_, _| {}, || {}).await.unwrap();
    assert_eq!(bytes, PAYLOAD);
    let st = svc.state("0.11.0", None, Lang::Ru);
    assert_eq!(st.available.unwrap().version, "0.11.1");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "локальный HTTP-сервер и плагин обновлений (cargo test -- --ignored)"]
async fn no_update_for_same_version() {
    let ep = server_with("0.11.0", SIGNATURE.trim(), 200).await;
    let app = app(&ep);
    let svc = UpdateService::new(Some(ep));
    assert_eq!(svc.check(app.handle(), Lang::Ru).await.unwrap(), None);
    // Старая версия на сервере — тоже не обновление (отката нет).
    let ep = server_with("0.10.0", SIGNATURE.trim(), 200).await;
    let svc = UpdateService::new(Some(ep));
    assert_eq!(svc.check(app.handle(), Lang::Ru).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "локальный HTTP-сервер и плагин обновлений (cargo test -- --ignored)"]
async fn wrong_signature_is_rejected_on_download() {
    // Подпись от другого файла: берём подпись тестовой пары и портим одну букву base64.
    let mut sig = SIGNATURE.trim().to_owned();
    let i = sig.len() / 2;
    let c = if &sig[i..=i] == "A" { "B" } else { "A" };
    sig.replace_range(i..=i, c);
    let ep = server_with("0.11.1", &sig, 200).await;
    let app = app(&ep);
    let svc = UpdateService::new(Some(ep));
    svc.check(app.handle(), Lang::Ru)
        .await
        .unwrap()
        .expect("версия новее");
    let err = svc
        .install(app.handle(), Lang::Ru, || None)
        .await
        .unwrap_err();
    assert!(err.contains("Подпись"), "{err}");
    // После сбоя снова можно запускать обработку.
    assert!(svc.guard(Lang::Ru).is_ok());
    assert_eq!(svc.state("0.11.0", None, Lang::Ru).phase, "idle");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "локальный HTTP-сервер и плагин обновлений (cargo test -- --ignored)"]
async fn server_down_and_server_error() {
    let ep = dead_endpoint().await;
    let app = app(&ep);
    let svc = UpdateService::new(Some(ep));
    let err = svc.check(app.handle(), Lang::Ru).await.unwrap_err();
    assert!(err.contains("Нет подключения"), "{err}");
    let err = svc.check(app.handle(), Lang::En).await.unwrap_err();
    assert!(err.contains("No internet"), "{err}");

    let ep = server_with("0.11.1", SIGNATURE.trim(), 500).await;
    let svc = UpdateService::new(Some(ep));
    let err = svc.check(app.handle(), Lang::Ru).await.unwrap_err();
    assert!(err.contains("GitHub"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "локальный HTTP-сервер и плагин обновлений (cargo test -- --ignored)"]
async fn install_refused_while_busy() {
    let ep = server_with("0.11.1", SIGNATURE.trim(), 200).await;
    let app = app(&ep);
    let svc = UpdateService::new(Some(ep));
    svc.check(app.handle(), Lang::Ru).await.unwrap().unwrap();
    let err = svc
        .install(app.handle(), Lang::Ru, || {
            Some(Block::Pipeline {
                file_name: "talk.mp4".into(),
            })
        })
        .await
        .unwrap_err();
    assert!(err.contains("talk.mp4"), "{err}");
    assert_eq!(svc.state("0.11.0", None, Lang::Ru).phase, "idle");
}
