//! Общий HTTP-клиент приложения: `reqwest` с native-tls (на Windows — Schannel: корневые
//! сертификаты из хранилища Windows, в том числе корпоративные) и системным прокси.
//! Им пользуются загрузка моделей (этап 3) и клиенты LLM (этап 4).

use std::time::Duration;

/// `ReelsMaker/<версия>`.
pub fn user_agent(app_version: &str) -> String {
    format!("ReelsMaker/{app_version}")
}

/// Клиент с таймаутом соединения и (необязательным) таймаутом тишины в потоке.
/// Таймаут всего запроса задаётся на запросе (`RequestBuilder::timeout`).
pub fn http_client(
    user_agent: &str,
    connect_timeout: Duration,
    read_timeout: Option<Duration>,
) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder()
        .user_agent(user_agent)
        .connect_timeout(connect_timeout);
    if let Some(t) = read_timeout {
        b = b.read_timeout(t);
    }
    b.build().map_err(|e| format!("HTTP-клиент: {e}"))
}

/// Ошибка reqwest с цепочкой причин (там бывает «connection refused», «certificate» и т. п.).
pub fn describe_reqwest(e: &reqwest::Error) -> String {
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
