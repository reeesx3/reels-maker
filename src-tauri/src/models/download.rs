//! Загрузка одного файла с одного источника: поток в `*.part`, докачка через `Range`,
//! таймауты и повторы.
//!
//! - Соединение — не дольше [`DownloadOptions::connect_timeout`] (~15 с), тишина в
//!   потоке — не дольше [`DownloadOptions::idle_timeout`] (~30 с).
//! - До [`DownloadOptions::attempts`] попыток с паузой; каждая следующая попытка
//!   продолжает с места обрыва. Ответ 4xx (кроме 408/429) — повторять бесполезно, сразу
//!   следующий источник.
//! - Сервер проигнорировал `Range` (ответ 200) — пишем файл заново.
//! - Отмена прерывает загрузку, `.part` остаётся.
//!
//! HTTP-клиент — `reqwest` с native-tls (Schannel) и системным прокси Windows.

use std::path::Path;
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;

use crate::sidecar::CancellationToken;

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub cancel: CancellationToken,
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
    pub attempts: u32,
    /// Пауза перед повтором (растёт: ×1, ×2, ×3…).
    pub retry_pause: Duration,
}

impl DownloadOptions {
    pub fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            connect_timeout: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(30),
            attempts: 3,
            retry_pause: Duration::from_secs(2),
        }
    }
}

/// Ход загрузки.
#[derive(Debug, Clone, PartialEq)]
pub enum DownloadEvent {
    /// Начата попытка: источник (хост), с какого байта.
    Started {
        host: String,
        from: u64,
    },
    Progress {
        done: u64,
        total: u64,
    },
    /// Попытка не удалась, будет повтор.
    Retry {
        attempt: u32,
        error: String,
    },
}

#[derive(Debug)]
pub enum DownloadError {
    Cancelled,
    /// Повторять с этим источником бесполезно (404, неверный размер и т. п.).
    Permanent(String),
    /// Попытки кончились (сеть, таймауты, 5xx).
    Exhausted(String),
    /// Локальная ошибка записи — другой источник не поможет.
    Io(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "отмена"),
            Self::Permanent(e) | Self::Exhausted(e) | Self::Io(e) => f.write_str(e),
        }
    }
}

/// Ошибка одной попытки.
enum AttemptError {
    Cancelled,
    Retry(String),
    Permanent(String),
    Io(String),
}

pub fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Скачать `url` в `part` (докачивая то, что уже есть) до размера `size`.
pub async fn download(
    url: &str,
    part: &Path,
    size: u64,
    user_agent: &str,
    opts: &DownloadOptions,
    on_event: &(dyn Fn(DownloadEvent) + Send + Sync),
) -> Result<(), DownloadError> {
    let client = reqwest::Client::builder()
        .user_agent(user_agent)
        .connect_timeout(opts.connect_timeout)
        .read_timeout(opts.idle_timeout)
        .build()
        .map_err(|e| DownloadError::Permanent(format!("HTTP-клиент: {e}")))?;

    let mut last_error = String::new();
    for attempt in 1..=opts.attempts.max(1) {
        if attempt > 1 {
            on_event(DownloadEvent::Retry {
                attempt,
                error: last_error.clone(),
            });
            let pause = opts.retry_pause * (attempt - 1);
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                _ = opts.cancel.cancelled() => return Err(DownloadError::Cancelled),
            }
        }
        match attempt_once(&client, url, part, size, opts, on_event).await {
            Ok(()) => return Ok(()),
            Err(AttemptError::Cancelled) => return Err(DownloadError::Cancelled),
            Err(AttemptError::Permanent(e)) => return Err(DownloadError::Permanent(e)),
            Err(AttemptError::Io(e)) => return Err(DownloadError::Io(e)),
            Err(AttemptError::Retry(e)) => last_error = e,
        }
    }
    Err(DownloadError::Exhausted(format!(
        "{} попытки: {last_error}",
        opts.attempts
    )))
}

async fn attempt_once(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    size: u64,
    opts: &DownloadOptions,
    on_event: &(dyn Fn(DownloadEvent) + Send + Sync),
) -> Result<(), AttemptError> {
    let mut have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if have > size {
        let _ = std::fs::remove_file(part);
        have = 0;
    }
    if have == size {
        return Ok(());
    }
    on_event(DownloadEvent::Started {
        host: host_of(url),
        from: have,
    });

    let mut req = client.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let send =
        async { tokio::time::timeout(opts.connect_timeout + opts.idle_timeout, req.send()).await };
    let resp = tokio::select! {
        r = send => r,
        _ = opts.cancel.cancelled() => return Err(AttemptError::Cancelled),
    };
    let mut resp = match resp {
        Err(_) => return Err(AttemptError::Retry("нет ответа от сервера".into())),
        Ok(Err(e)) => return Err(AttemptError::Retry(describe_reqwest(&e))),
        Ok(Ok(r)) => r,
    };

    let status = resp.status();
    let append = match status.as_u16() {
        206 => true,
        200 => false,
        // Range за концом файла: локальный кусок не от этого файла — начинаем заново.
        416 => {
            let _ = std::fs::remove_file(part);
            return Err(AttemptError::Retry("HTTP 416, начинаем заново".into()));
        }
        408 | 429 => return Err(AttemptError::Retry(format!("HTTP {status}"))),
        400..=499 => return Err(AttemptError::Permanent(format!("HTTP {status}"))),
        _ => return Err(AttemptError::Retry(format!("HTTP {status}"))),
    };
    let start = if append { have } else { 0 };
    // Сервер сообщил размер — он должен сойтись с закреплённым.
    if let Some(len) = resp.content_length()
        && start + len != size
    {
        return Err(AttemptError::Permanent(format!(
            "сервер отдаёт {} байт вместо {size}",
            start + len
        )));
    }

    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(part)
        .await
        .map_err(|e| AttemptError::Io(format!("{}: {e}", part.display())))?;

    let mut done = start;
    on_event(DownloadEvent::Progress { done, total: size });
    let mut last_report = Instant::now();
    loop {
        let chunk = tokio::select! {
            c = tokio::time::timeout(opts.idle_timeout, resp.chunk()) => c,
            _ = opts.cancel.cancelled() => {
                let _ = file.flush().await;
                return Err(AttemptError::Cancelled);
            }
        };
        let chunk = match chunk {
            Err(_) => {
                let _ = file.flush().await;
                return Err(AttemptError::Retry(format!(
                    "нет данных {} с",
                    opts.idle_timeout.as_secs()
                )));
            }
            Ok(Err(e)) => {
                let _ = file.flush().await;
                return Err(AttemptError::Retry(describe_reqwest(&e)));
            }
            Ok(Ok(None)) => break,
            Ok(Ok(Some(c))) => c,
        };
        if done + chunk.len() as u64 > size {
            let _ = file.flush().await;
            drop(file);
            let _ = std::fs::remove_file(part);
            return Err(AttemptError::Permanent(format!(
                "сервер отдаёт больше {size} байт"
            )));
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| AttemptError::Io(format!("{}: {e}", part.display())))?;
        done += chunk.len() as u64;
        if last_report.elapsed() >= Duration::from_millis(100) {
            last_report = Instant::now();
            on_event(DownloadEvent::Progress { done, total: size });
        }
    }
    file.flush()
        .await
        .map_err(|e| AttemptError::Io(format!("{}: {e}", part.display())))?;
    on_event(DownloadEvent::Progress { done, total: size });
    if done < size {
        return Err(AttemptError::Retry(format!(
            "соединение оборвалось на {done} из {size} байт"
        )));
    }
    Ok(())
}

/// Ошибка reqwest с причинами (там бывает «connection refused», «certificate» и т. п.).
fn describe_reqwest(e: &reqwest::Error) -> String {
    use std::error::Error;
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}
