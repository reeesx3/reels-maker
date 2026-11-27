//! Тесты менеджера моделей. Загрузка проверяется против маленького HTTP-сервера на
//! `tokio::net::TcpListener` прямо в тесте: докачка, обрыв посреди потока, неверный
//! хэш, переход на второй источник, отмена.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::hw::model::MODEL_RULES;
use crate::sidecar::CancellationToken;
use crate::test_util::TempDir;

#[test]
fn table_covers_model_rules() {
    for rule in MODEL_RULES {
        let m = spec(rule.model).unwrap_or_else(|| panic!("нет модели {}", rule.model));
        assert!(m.file.starts_with("ggml-") && m.file.ends_with(".bin"));
        assert_eq!(m.sha256.len(), 64);
        assert!(
            m.sha256
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(m.revision, MODELS_REVISION);
    }
}

#[test]
fn urls_use_pinned_revision() {
    let m = spec("small").unwrap();
    assert_eq!(
        m.url("https://hf-mirror.com/"),
        "https://hf-mirror.com/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.bin"
    );
}

#[test]
fn sha256_of_known_data() {
    let tmp = TempDir::new("sha");
    let p = tmp.path().join("abc.bin");
    std::fs::write(&p, b"abc").unwrap();
    assert_eq!(
        sha256_file(&p, |_| {}).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn choose_falls_back_to_base() {
    assert_eq!(choose_model("small", "auto").id, "small");
    assert_eq!(choose_model("no-such-model", "auto").id, "base");
}

#[test]
fn settings_choice_beats_hardware_recommendation() {
    assert_eq!(choose_model("small", "base").id, "base");
    assert_eq!(
        choose_model("small", "large-v3-turbo-q5_0").id,
        "large-v3-turbo-q5_0"
    );
    assert_eq!(choose_model("small", "bogus").id, "small");
    let m = ModelManager::new(PathBuf::from("x"), vec![], "1");
    assert_eq!(m.choose("small").id, "small");
    m.set_preference("base");
    assert_eq!(m.choose("small").id, "base");
    let list = m.list("small");
    let small = list.iter().find(|i| i.id == "small").unwrap();
    let base = list.iter().find(|i| i.id == "base").unwrap();
    assert!(small.recommended && !small.effective && !small.selected);
    assert!(!base.recommended && base.effective && base.selected);
}

#[test]
fn error_texts() {
    let e = ModelError::DiskFull {
        drive: "C:".into(),
        need_bytes: 631_445_314,
        free_bytes: 100_000_000,
    };
    use crate::i18n::Lang;
    assert_eq!(
        e.message(Lang::Ru),
        "Не хватает места на диске C:: для модели нужно 602 МБ, свободно 95 МБ"
    );
    assert_eq!(
        e.to_string(),
        "Not enough space on drive C:: the model needs 602 MB, 95 MB free"
    );
    assert_eq!(
        ModelError::WrongFile("small".into()).message(Lang::Ru),
        "Это не файл модели small"
    );
    assert_eq!(
        ModelError::WrongFile("small".into()).message(Lang::En),
        "This isn't the small model file"
    );
}

// --- Тестовая модель и сервер ---

const SIZE: usize = 300_000;

fn content() -> Vec<u8> {
    (0..SIZE).map(|i| (i * 31 % 251) as u8).collect()
}

fn test_spec(id: &str) -> &'static ModelSpec {
    let sha = Box::leak(hex(&Sha256::digest(content())).into_boxed_str());
    let id: &'static str = Box::leak(id.to_owned().into_boxed_str());
    let file: &'static str = Box::leak(format!("ggml-{id}.bin").into_boxed_str());
    Box::leak(Box::new(ModelSpec {
        id,
        file,
        size: SIZE as u64,
        sha256: sha,
        dtw: "base",
        revision: "rev123",
    }))
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Good,
    /// Первые N ответов обрываются на середине.
    DropFirst(u32),
    /// Тот же размер, другое содержимое.
    WrongContent,
    NotFound,
    /// Игнорирует Range, всегда отдаёт 200 целиком.
    IgnoreRange,
    /// Медленно: 10 КБ каждые 50 мс.
    Slow,
}

struct Server {
    base: String,
    requests: Arc<AtomicU32>,
    ranges: Arc<Mutex<Vec<Option<String>>>>,
    user_agents: Arc<Mutex<Vec<String>>>,
}

async fn serve(mode: Mode) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicU32::new(0));
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let user_agents = Arc::new(Mutex::new(Vec::new()));
    let (req_c, ranges_c, ua_c) = (requests.clone(), ranges.clone(), user_agents.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let n = req_c.fetch_add(1, Ordering::SeqCst);
            let (ranges, uas) = (ranges_c.clone(), ua_c.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(k) = sock.read(&mut tmp).await else {
                        return;
                    };
                    if k == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let header = |name: &str| {
                    head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
                    })
                };
                let range = header("range");
                ranges.lock().unwrap().push(range.clone());
                uas.lock()
                    .unwrap()
                    .push(header("user-agent").unwrap_or_default());

                if mode == Mode::NotFound {
                    let _ = sock
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }
                let mut body = content();
                if mode == Mode::WrongContent {
                    body.iter_mut().for_each(|b| *b = b.wrapping_add(1));
                }
                let from = match (mode, range.as_deref()) {
                    (Mode::IgnoreRange, _) | (_, None) => 0,
                    (_, Some(r)) => r
                        .trim_start_matches("bytes=")
                        .trim_end_matches('-')
                        .parse::<usize>()
                        .unwrap_or(0),
                };
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let slice = &body[from..];
                let headers = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                if sock.write_all(headers.as_bytes()).await.is_err() {
                    return;
                }
                match mode {
                    Mode::DropFirst(k) if n < k => {
                        let _ = sock.write_all(&slice[..slice.len() / 2]).await;
                        let _ = sock.flush().await;
                        // Обрыв: закрываем сокет, не дописав тело.
                    }
                    Mode::Slow => {
                        for c in slice.chunks(10_000) {
                            if sock.write_all(c).await.is_err() {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                    _ => {
                        let _ = sock.write_all(slice).await;
                    }
                }
                let _ = sock.shutdown().await;
            });
        }
    });
    Server {
        base,
        requests,
        ranges,
        user_agents,
    }
}

fn fast_opts(cancel: CancellationToken) -> DownloadOptions {
    DownloadOptions {
        cancel,
        connect_timeout: Duration::from_secs(2),
        idle_timeout: Duration::from_secs(2),
        attempts: 3,
        retry_pause: Duration::from_millis(10),
    }
}

fn manager(tmp: &TempDir, bases: &[&str]) -> ModelManager {
    ModelManager::new(
        tmp.path().join("Модели с пробелом"),
        bases.iter().map(|s| (*s).to_owned()).collect(),
        "9.9.9",
    )
}

async fn ensure(m: &ModelManager, s: &'static ModelSpec) -> Result<PathBuf, ModelError> {
    m.ensure(s, &fast_opts(CancellationToken::new()), &|_| {})
        .await
}

/// Адрес, на котором точно никто не слушает.
async fn dead_base() -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    base
}

#[tokio::test]
async fn downloads_verifies_and_marks() {
    let tmp = TempDir::new("models-dl");
    let srv = serve(Mode::Good).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("good");
    let events = Mutex::new(Vec::new());
    let path = m
        .ensure(s, &fast_opts(CancellationToken::new()), &|e| {
            events.lock().unwrap().push(e)
        })
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), content());
    assert!(m.verified(s) && m.installed(s));
    assert!(!m.part_path(s).exists());
    assert_eq!(srv.user_agents.lock().unwrap()[0], "ReelsMaker/9.9.9");
    let ev = events.into_inner().unwrap();
    assert!(ev.iter().any(|e| matches!(e, EnsureEvent::Download(DownloadEvent::Progress { done, .. }) if *done == SIZE as u64)));
    assert!(
        ev.iter()
            .any(|e| matches!(e, EnsureEvent::Verifying { .. }))
    );

    // Повторный вызов: сеть не нужна (сервера нет), хэш не пересчитывается.
    let m2 = manager(&tmp, &[&dead_base().await]);
    let events = Mutex::new(Vec::new());
    m2.ensure(s, &fast_opts(CancellationToken::new()), &|e| {
        events.lock().unwrap().push(e)
    })
    .await
    .unwrap();
    assert!(events.into_inner().unwrap().is_empty());
    assert_eq!(srv.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn resumes_with_range() {
    let tmp = TempDir::new("models-range");
    let srv = serve(Mode::Good).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("range");
    std::fs::create_dir_all(m.dir()).unwrap();
    std::fs::write(m.part_path(s), &content()[..100_000]).unwrap();
    ensure(&m, s).await.unwrap();
    assert_eq!(
        srv.ranges.lock().unwrap().as_slice(),
        [Some("bytes=100000-".to_owned())]
    );
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
}

#[tokio::test]
async fn server_ignoring_range_rewrites_file() {
    let tmp = TempDir::new("models-norange");
    let srv = serve(Mode::IgnoreRange).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("norange");
    std::fs::create_dir_all(m.dir()).unwrap();
    std::fs::write(m.part_path(s), &content()[..1000]).unwrap();
    ensure(&m, s).await.unwrap();
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
}

#[tokio::test]
async fn drop_mid_stream_retries_and_resumes() {
    let tmp = TempDir::new("models-drop");
    let srv = serve(Mode::DropFirst(2)).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("drop");
    ensure(&m, s).await.unwrap();
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
    let ranges = srv.ranges.lock().unwrap().clone();
    assert_eq!(ranges.len(), 3, "{ranges:?}");
    assert_eq!(ranges[0], None);
    // Вторая и третья попытки продолжают с места обрыва.
    assert!(ranges[1].as_deref().is_some_and(|r| r != "bytes=0-"));
    assert!(ranges[2].is_some());
}

#[tokio::test]
async fn wrong_hash_falls_back_to_second_source() {
    let tmp = TempDir::new("models-hash");
    let bad = serve(Mode::WrongContent).await;
    let good = serve(Mode::Good).await;
    let m = manager(&tmp, &[&bad.base, &good.base]);
    let s = test_spec("hash");
    ensure(&m, s).await.unwrap();
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
    assert_eq!(bad.requests.load(Ordering::SeqCst), 1);
    assert_eq!(good.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn wrong_hash_everywhere_is_corrupt() {
    let tmp = TempDir::new("models-corrupt");
    let bad = serve(Mode::WrongContent).await;
    let m = manager(&tmp, &[&bad.base]);
    let s = test_spec("corrupt");
    let err = ensure(&m, s).await.unwrap_err();
    assert!(matches!(err, ModelError::Corrupt(_)), "{err:?}");
    assert!(!m.part_path(s).exists());
    assert!(!m.installed(s));
}

#[tokio::test]
async fn not_found_goes_to_next_source_without_retries() {
    let tmp = TempDir::new("models-404");
    let missing = serve(Mode::NotFound).await;
    let good = serve(Mode::Good).await;
    let m = manager(&tmp, &[&missing.base, &good.base]);
    let s = test_spec("nf");
    ensure(&m, s).await.unwrap();
    assert_eq!(missing.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn no_network_is_download_error() {
    let tmp = TempDir::new("models-offline");
    let m = manager(&tmp, &[&dead_base().await, &dead_base().await]);
    let s = test_spec("offline");
    // Windows отвечает «соединение отклонено» на localhost только через ~2 с, поэтому
    // здесь одна попытка на источник.
    let opts = DownloadOptions {
        attempts: 1,
        ..fast_opts(CancellationToken::new())
    };
    let err = m.ensure(s, &opts, &|_| {}).await.unwrap_err();
    assert!(matches!(err, ModelError::Download(_)), "{err:?}");
    assert!(
        err.message(crate::i18n::Lang::Ru)
            .contains("проверьте подключение")
    );
}

#[tokio::test]
async fn cancel_keeps_part_and_next_run_resumes() {
    let tmp = TempDir::new("models-cancel");
    let srv = serve(Mode::Slow).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("cancel");
    let token = CancellationToken::new();
    let t = token.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        t.cancel();
    });
    let started = std::time::Instant::now();
    let err = m.ensure(s, &fast_opts(token), &|_| {}).await.unwrap_err();
    canceller.await.unwrap();
    assert_eq!(err, ModelError::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
    let have = std::fs::metadata(m.part_path(s)).unwrap().len();
    assert!(have > 0 && have < SIZE as u64, "{have}");

    let good = serve(Mode::Good).await;
    let m2 = manager(&tmp, &[&good.base]);
    ensure(&m2, s).await.unwrap();
    assert_eq!(
        good.ranges.lock().unwrap().as_slice(),
        [Some(format!("bytes={have}-"))]
    );
    assert_eq!(std::fs::read(m2.path(s)).unwrap(), content());
}

#[tokio::test]
async fn truncated_model_is_redownloaded() {
    let tmp = TempDir::new("models-trunc");
    let srv = serve(Mode::Good).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("trunc");
    ensure(&m, s).await.unwrap();
    // Обрезали файл: размер не сходится — модель перекачивается.
    std::fs::write(m.path(s), &content()[..SIZE / 3]).unwrap();
    assert!(!m.installed(s));
    ensure(&m, s).await.unwrap();
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
    assert_eq!(srv.requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn same_size_wrong_content_without_mark_is_redownloaded() {
    let tmp = TempDir::new("models-nomark");
    let srv = serve(Mode::Good).await;
    let m = manager(&tmp, &[&srv.base]);
    let s = test_spec("nomark");
    std::fs::create_dir_all(m.dir()).unwrap();
    std::fs::write(m.path(s), vec![0u8; SIZE]).unwrap();
    ensure(&m, s).await.unwrap();
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
}

#[tokio::test]
async fn import_checks_size_and_hash() {
    let tmp = TempDir::new("models-import");
    let m = manager(&tmp, &[]);
    let s = test_spec("imp");
    let src_dir = tmp.path().join("Загрузки");
    std::fs::create_dir_all(&src_dir).unwrap();

    let wrong_size = src_dir.join("короткий.bin");
    std::fs::write(&wrong_size, b"abc").unwrap();
    assert_eq!(
        m.import(s, &wrong_size).await.unwrap_err(),
        ModelError::WrongFile("imp".into())
    );

    let wrong_hash = src_dir.join("чужой файл.bin");
    std::fs::write(&wrong_hash, vec![7u8; SIZE]).unwrap();
    assert_eq!(
        m.import(s, &wrong_hash).await.unwrap_err(),
        ModelError::WrongFile("imp".into())
    );
    assert!(!m.installed(s));

    let right = src_dir.join("модель whisper.bin");
    std::fs::write(&right, content()).unwrap();
    std::fs::create_dir_all(m.dir()).unwrap();
    std::fs::write(m.part_path(s), b"old partial").unwrap();
    m.import(s, &right).await.unwrap();
    assert!(m.installed(s) && m.verified(s));
    assert!(right.exists(), "исходный файл не трогаем");
    assert!(!m.part_path(s).exists());
    let info = m.info(s, "imp");
    assert!(info.installed && info.recommended);

    m.delete(s).await.unwrap();
    assert!(!m.installed(s) && !m.verified(s));
}

#[tokio::test]
async fn disk_full_is_reported_before_download() {
    // Модель «размером» больше любого диска.
    let tmp = TempDir::new("models-disk");
    let srv = serve(Mode::Good).await;
    let m = manager(&tmp, &[&srv.base]);
    let s: &'static ModelSpec = Box::leak(Box::new(ModelSpec {
        size: u64::MAX / 4,
        ..*test_spec("huge")
    }));
    let err = ensure(&m, s).await.unwrap_err();
    assert!(matches!(err, ModelError::DiskFull { .. }), "{err:?}");
    assert_eq!(srv.requests.load(Ordering::SeqCst), 0);
}

// --- Общие загрузки (этап 10) ---

fn sink_phases(m: &ModelManager) -> Arc<Mutex<Vec<&'static str>>> {
    let phases = Arc::new(Mutex::new(Vec::new()));
    let p = phases.clone();
    m.set_sink(Arc::new(move |e: shared::ModelEvent| {
        let mut v = p.lock().unwrap();
        if v.last() != Some(&e.phase) {
            v.push(e.phase);
        }
    }));
    phases
}

#[tokio::test]
async fn shared_download_is_one_request_and_job_joins_it() {
    let tmp = TempDir::new("models-shared");
    let srv = serve(Mode::Slow).await;
    let m = Arc::new(manager(&tmp, &[&srv.base]));
    let phases = sink_phases(&m);
    let s = test_spec("shared");
    let ui = {
        let m = m.clone();
        tokio::spawn(async move { m.ensure_shared(s, &CancellationToken::new(), &|_| {}).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(m.downloading(s.id));
    assert!(m.download_state(s.id).is_some());
    // Задача подхватывает ту же загрузку и видит её прогресс.
    let progress = Arc::new(AtomicU32::new(0));
    let p = progress.clone();
    let job = m
        .ensure_shared(s, &CancellationToken::new(), &move |e| {
            if matches!(e, EnsureEvent::Download(DownloadEvent::Progress { .. })) {
                p.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await
        .unwrap();
    assert_eq!(ui.await.unwrap().unwrap(), job);
    assert_eq!(
        srv.requests.load(Ordering::SeqCst),
        1,
        "одна загрузка на модель"
    );
    assert!(progress.load(Ordering::SeqCst) > 0);
    assert_eq!(phases.lock().unwrap().last(), Some(&"done"));
    assert!(!m.downloading(s.id));
    assert_eq!(std::fs::read(m.path(s)).unwrap(), content());
}

#[tokio::test]
async fn job_cancel_leaves_ui_download_running() {
    let tmp = TempDir::new("models-shared-cancel");
    let srv = serve(Mode::Slow).await;
    let m = Arc::new(manager(&tmp, &[&srv.base]));
    let s = test_spec("shared2");
    let ui = {
        let m = m.clone();
        tokio::spawn(async move { m.ensure_shared(s, &CancellationToken::new(), &|_| {}).await })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    let job_token = CancellationToken::new();
    let t = job_token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        t.cancel();
    });
    let job = m.ensure_shared(s, &job_token, &|_| {}).await;
    assert_eq!(job.unwrap_err(), ModelError::Cancelled);
    assert!(m.downloading(s.id), "загрузка из настроек продолжается");
    ui.await.unwrap().unwrap();
    assert_eq!(srv.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn last_participant_cancel_stops_download_and_keeps_part() {
    let tmp = TempDir::new("models-shared-last");
    let srv = serve(Mode::Slow).await;
    let m = Arc::new(manager(&tmp, &[&srv.base]));
    let phases = sink_phases(&m);
    let s = test_spec("shared3");
    let token = CancellationToken::new();
    let t = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        t.cancel();
    });
    assert_eq!(
        m.ensure_shared(s, &token, &|_| {}).await.unwrap_err(),
        ModelError::Cancelled
    );
    for _ in 0..50 {
        if !m.downloading(s.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!m.downloading(s.id));
    assert!(std::fs::metadata(m.part_path(s)).unwrap().len() > 0);
    assert_eq!(phases.lock().unwrap().last(), Some(&"cancelled"));
}

#[tokio::test]
async fn in_use_or_downloading_model_cannot_be_deleted_or_cancelled() {
    let tmp = TempDir::new("models-in-use");
    let good = serve(Mode::Good).await;
    let m = Arc::new(manager(&tmp, &[&good.base]));
    let s = test_spec("busy");
    m.ensure_shared(s, &CancellationToken::new(), &|_| {})
        .await
        .unwrap();
    {
        let _g = m.mark_in_use(s);
        assert!(m.in_use(s.id) && m.info(s, "x").in_use);
        assert!(matches!(m.delete(s).await, Err(ModelError::Busy(_))));
        assert!(m.cancel_download(s).is_err());
    }
    assert!(!m.in_use(s.id));
    m.delete(s).await.unwrap();

    // Скачивается — удалить нельзя; явная отмена останавливает.
    let slow = serve(Mode::Slow).await;
    let m = Arc::new(manager(&TempDir::new("models-busy-dl"), &[&slow.base]));
    let ui = {
        let m = m.clone();
        tokio::spawn(async move { m.ensure_shared(s, &CancellationToken::new(), &|_| {}).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(matches!(m.delete(s).await, Err(ModelError::Busy(_))));
    m.cancel_download(s).unwrap();
    assert_eq!(ui.await.unwrap().unwrap_err(), ModelError::Cancelled);
}
