//! Решение об откате «Турбо» по каждому виду сбоя.

use std::time::Duration;

use super::client::AsrError;
use super::*;
use crate::i18n::transcribe::TurboWhy;

fn deps() -> TurboDeps {
    let keys = crate::settings::ApiKeys::new(
        std::sync::Arc::new(crate::settings::MemKeyStore::default()),
        Default::default(),
    );
    TurboDeps::new(LlmSettings::new(
        keys,
        "test".into(),
        std::sync::Arc::new(crate::pipeline::highlights::run::Session::default()),
    ))
}

#[test]
fn every_failure_has_an_action() {
    let d = deps();
    let fb = |w| Action::Fallback(w);
    assert_eq!(decide(&AsrError::Cancelled, 0, 0, &d), Action::Cancel);
    assert_eq!(
        decide(&AsrError::InvalidKey, 0, 0, &d),
        fb(TurboWhy::InvalidKey)
    );
    assert_eq!(decide(&AsrError::Region, 0, 0, &d), fb(TurboWhy::Region));
    assert_eq!(
        decide(&AsrError::TooLarge, 0, 0, &d),
        fb(TurboWhy::TooLarge)
    );
    assert_eq!(decide(&AsrError::Network, 0, 0, &d), fb(TurboWhy::Network));
    assert_eq!(decide(&AsrError::Timeout, 0, 0, &d), fb(TurboWhy::Timeout));
    assert_eq!(
        decide(&AsrError::Rejected(400), 0, 0, &d),
        fb(TurboWhy::BadResponse)
    );
    // 429: короткое ожидание — ждём (не больше 2 раз), длинное или без retry-after — локально.
    let short = AsrError::RateLimited(Some(Duration::from_secs(40)));
    assert_eq!(
        decide(&short, 0, 0, &d),
        Action::Retry(Duration::from_secs(40))
    );
    assert_eq!(
        decide(&short, 1, 0, &d),
        Action::Retry(Duration::from_secs(40))
    );
    assert_eq!(decide(&short, 2, 0, &d), fb(TurboWhy::RateLimit));
    let long = AsrError::RateLimited(Some(Duration::from_secs(61)));
    assert_eq!(decide(&long, 0, 0, &d), fb(TurboWhy::RateLimit));
    assert_eq!(
        decide(&AsrError::RateLimited(None), 0, 0, &d),
        fb(TurboWhy::RateLimit)
    );
    // 5xx: один повтор.
    assert_eq!(
        decide(&AsrError::Server(502), 0, 0, &d),
        Action::Retry(Duration::from_secs(3))
    );
    assert_eq!(
        decide(&AsrError::Server(502), 0, 1, &d),
        fb(TurboWhy::Server)
    );
}

#[test]
fn fallback_texts_in_both_languages() {
    use crate::i18n::Lang;
    for w in [
        TurboWhy::NoKey,
        TurboWhy::InvalidKey,
        TurboWhy::Region,
        TurboWhy::TooLarge,
        TurboWhy::RateLimit,
        TurboWhy::Server,
        TurboWhy::Network,
        TurboWhy::Timeout,
        TurboWhy::BadResponse,
        TurboWhy::Empty,
        TurboWhy::TooLong,
        TurboWhy::Encode,
    ] {
        let ru = crate::i18n::transcribe::turbo_fallback(Lang::Ru, w);
        let en = crate::i18n::transcribe::turbo_fallback(Lang::En, w);
        assert!(ru.starts_with("Турбо не сработал") && en.starts_with("Turbo didn't work"));
        assert!(!crate::i18n::has_cyrillic(&en), "{en}");
    }
}
