//! Настройки приложения. Сейчас — только ключи API для выбора моментов (этап 4);
//! остальные настройки и экран — этап 10 (он использует эти же команды).
//!
//! Ключи лежат в Windows Credential Manager: служба `ReelsMaker`, записи
//! `gemini_api_key` и `groq_api_key` (в «Диспетчере учётных данных» — «Учётные данные
//! Windows» → `ReelsMaker:gemini_api_key`). Полный ключ никогда не уходит на фронтенд,
//! только маска (`AIza…x4Q`).
//!
//! Только debug: `REELS_GEMINI_KEY` / `REELS_GROQ_KEY` перекрывают хранилище.
//!
//! Ключ живёт в [`SecretKey`]: у него ручной `Debug` и `Display` без значения и нет
//! `Serialize`, поэтому случайно записать ключ в лог, JSON или текст ошибки нельзя.
//! Дополнительно [`redact`] вычищает ключи из текстов, пришедших извне (тела ответов API).

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
#[cfg(any(test, not(windows)))]
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Служба в хранилище учётных данных.
pub const KEYRING_SERVICE: &str = "ReelsMaker";

/// Служба хранилища с учётом `REELS_KEYRING_SERVICE`.
pub fn service_name() -> String {
    super::env::keyring_service_override().unwrap_or_else(|| KEYRING_SERVICE.to_owned())
}

/// Источник AI для выбора моментов.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LlmProvider {
    Gemini,
    Groq,
}

impl LlmProvider {
    pub const ALL: [LlmProvider; 2] = [LlmProvider::Gemini, LlmProvider::Groq];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::Groq => "groq",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini",
            Self::Groq => "Groq",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gemini" => Some(Self::Gemini),
            "groq" => Some(Self::Groq),
            _ => None,
        }
    }

    /// Имя записи в хранилище.
    pub fn keyring_user(self) -> &'static str {
        match self {
            Self::Gemini => "gemini_api_key",
            Self::Groq => "groq_api_key",
        }
    }

    /// Только debug: переменная окружения, перекрывающая хранилище.
    pub fn env_var(self) -> &'static str {
        match self {
            Self::Gemini => "REELS_GEMINI_KEY",
            Self::Groq => "REELS_GROQ_KEY",
        }
    }
}

impl fmt::Display for LlmProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Ключ API. Значение доступно только через [`SecretKey::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey(String);

impl SecretKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Значение ключа — только для заголовка HTTP-запроса и записи в хранилище.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn masked(&self) -> String {
        mask(&self.0)
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey({})", self.masked())
    }
}

impl fmt::Display for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

/// Маска ключа: 4 первых и 3 последних символа (`AIza…x4Q`); короткий ключ — только `…`.
pub fn mask(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 12 {
        return "…".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 3..].iter().collect();
    format!("{head}…{tail}")
}

/// Заменить в тексте все вхождения ключей на маску (тела ответов API, тексты ошибок).
pub fn redact(text: &str, keys: &[&SecretKey]) -> String {
    let mut out = text.to_owned();
    for k in keys {
        let v = k.expose();
        if v.len() >= 8 && out.contains(v) {
            out = out.replace(v, &k.masked());
        }
    }
    out
}

/// Состояние ключа для UI (`ApiKeyStatus` в ipc.ts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyStatus {
    pub provider: LlmProvider,
    pub set: bool,
    pub masked: Option<String>,
    /// Ключ взят из переменной окружения (только debug), а не из хранилища.
    pub from_env: bool,
}

/// Результат «Проверить» (`ApiKeyCheck` в ipc.ts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyCheck {
    pub ok: bool,
    /// `ok`, `invalid_key`, `region`, `quota`, `network`, `other`.
    pub code: &'static str,
    /// По-русски.
    pub message: String,
}

/// Ошибка хранилища — по-русски, без значения ключа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyStoreError(pub String);

impl fmt::Display for KeyStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyStoreError {}

/// Хранилище ключей (в тестах — [`MemKeyStore`]).
pub trait KeyStore: Send + Sync {
    fn get(&self, provider: LlmProvider) -> Result<Option<SecretKey>, KeyStoreError>;
    fn set(&self, provider: LlmProvider, key: &SecretKey) -> Result<(), KeyStoreError>;
    /// Удалить; отсутствие записи — не ошибка.
    fn delete(&self, provider: LlmProvider) -> Result<(), KeyStoreError>;
}

/// Ключи в памяти (тесты; на других ОС — вместо системного хранилища).
#[cfg(any(test, not(windows)))]
#[derive(Default)]
pub struct MemKeyStore {
    keys: Mutex<HashMap<LlmProvider, SecretKey>>,
}

#[cfg(any(test, not(windows)))]
impl MemKeyStore {
    pub fn with(keys: &[(LlmProvider, &str)]) -> Self {
        let s = Self::default();
        for (p, k) in keys {
            let _ = s.set(*p, &SecretKey::new(*k));
        }
        s
    }
}

#[cfg(any(test, not(windows)))]
impl KeyStore for MemKeyStore {
    fn get(&self, provider: LlmProvider) -> Result<Option<SecretKey>, KeyStoreError> {
        Ok(self
            .keys
            .lock()
            .ok()
            .and_then(|m| m.get(&provider).cloned()))
    }

    fn set(&self, provider: LlmProvider, key: &SecretKey) -> Result<(), KeyStoreError> {
        if let Ok(mut m) = self.keys.lock() {
            m.insert(provider, key.clone());
        }
        Ok(())
    }

    fn delete(&self, provider: LlmProvider) -> Result<(), KeyStoreError> {
        if let Ok(mut m) = self.keys.lock() {
            m.remove(&provider);
        }
        Ok(())
    }
}

/// Windows Credential Manager через `keyring-core`.
#[cfg(windows)]
pub struct WindowsKeyStore {
    store: Arc<keyring_core::CredentialStore>,
    service: String,
}

#[cfg(windows)]
impl WindowsKeyStore {
    /// Служба `ReelsMaker` или `REELS_KEYRING_SERVICE` (проверка «чистой установки»).
    pub fn new() -> Result<Self, KeyStoreError> {
        Self::with_service(&service_name())
    }

    /// Другая служба (тест пишет в `ReelsMakerTest`, не трогая настоящие ключи).
    pub fn with_service(service: &str) -> Result<Self, KeyStoreError> {
        let store = windows_native_keyring_store::Store::new().map_err(|e| store_error(&e))?;
        Ok(Self {
            store,
            service: service.to_owned(),
        })
    }

    fn entry(&self, provider: LlmProvider) -> Result<keyring_core::Entry, KeyStoreError> {
        let target = format!("{}:{}", self.service, provider.keyring_user());
        // Local: запись живёт только на этом компьютере (Enterprise — по умолчанию — уезжает
        // вместе с перемещаемым профилем домена).
        let mods = HashMap::from([("target", target.as_str()), ("persistence", "Local")]);
        keyring_core::Entry::new_in_store_with_modifiers(
            &self.store,
            &self.service,
            provider.keyring_user(),
            &mods,
        )
        .map_err(|e| store_error(&e))
    }
}

#[cfg(windows)]
impl KeyStore for WindowsKeyStore {
    fn get(&self, provider: LlmProvider) -> Result<Option<SecretKey>, KeyStoreError> {
        match self.entry(provider)?.get_password() {
            Ok(v) if v.trim().is_empty() => Ok(None),
            Ok(v) => Ok(Some(SecretKey::new(v))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(store_error(&e)),
        }
    }

    fn set(&self, provider: LlmProvider, key: &SecretKey) -> Result<(), KeyStoreError> {
        self.entry(provider)?
            .set_password(key.expose())
            .map_err(|e| store_error(&e))
    }

    fn delete(&self, provider: LlmProvider) -> Result<(), KeyStoreError> {
        match self.entry(provider)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(store_error(&e)),
        }
    }
}

/// Ошибка keyring → текст. Варианты с байтами секрета (`BadEncoding`, `BadDataFormat`)
/// нельзя форматировать как есть: их `Debug` содержит значение.
#[cfg(windows)]
fn store_error(e: &keyring_core::Error) -> KeyStoreError {
    use keyring_core::Error as E;
    let detail = match e {
        E::PlatformFailure(p) => format!("сбой хранилища Windows: {p}"),
        E::NoStorageAccess(p) => format!("нет доступа к хранилищу Windows: {p}"),
        E::NoEntry => "записи нет".into(),
        E::BadEncoding(_) | E::BadDataFormat(..) => "запись в хранилище повреждена".into(),
        E::TooLong(name, limit) => format!("слишком длинное значение {name} (максимум {limit})"),
        E::Invalid(what, why) => format!("неверный параметр {what}: {why}"),
        other => format!("ошибка хранилища: {}", short_kind(other)),
    };
    KeyStoreError(format!("Хранилище ключей Windows: {detail}"))
}

#[cfg(windows)]
fn short_kind(e: &keyring_core::Error) -> &'static str {
    use keyring_core::Error as E;
    match e {
        E::BadStoreFormat(_) => "неверный формат хранилища",
        E::Ambiguous(_) => "несколько подходящих записей",
        E::NoDefaultStore => "хранилище не настроено",
        E::NotSupportedByStore(_) => "операция не поддерживается",
        _ => "неизвестная ошибка",
    }
}

/// Ключи API: хранилище + (только debug) перекрытие из окружения.
#[derive(Clone)]
pub struct ApiKeys {
    store: Arc<dyn KeyStore>,
    /// Значения из окружения (только debug; в тестах задаются явно).
    env: HashMap<LlmProvider, SecretKey>,
}

impl ApiKeys {
    pub fn new(store: Arc<dyn KeyStore>, env: HashMap<LlmProvider, SecretKey>) -> Self {
        Self { store, env }
    }

    /// Хранилище приложения: Credential Manager + (только debug) `REELS_*_KEY`. Если
    /// хранилище не открылось, работаем с ключами из окружения, а ошибку покажет `set`.
    pub fn system() -> Self {
        #[cfg(windows)]
        let store: Arc<dyn KeyStore> = match WindowsKeyStore::new() {
            Ok(s) => Arc::new(s),
            Err(e) => {
                eprintln!("[settings] {e}");
                Arc::new(BrokenStore(e))
            }
        };
        #[cfg(not(windows))]
        let store: Arc<dyn KeyStore> = Arc::new(MemKeyStore::default());
        Self::new(store, env_keys())
    }

    /// Ключ и признак «из окружения». Ошибка хранилища → `Err` с понятным текстом.
    pub fn get(&self, provider: LlmProvider) -> Result<Option<(SecretKey, bool)>, KeyStoreError> {
        if let Some(k) = self.env.get(&provider) {
            return Ok(Some((k.clone(), true)));
        }
        Ok(self.store.get(provider)?.map(|k| (k, false)))
    }

    /// Ключ или `None` (ошибка хранилища считается отсутствием ключа и пишется в stderr).
    pub fn key(&self, provider: LlmProvider) -> Option<SecretKey> {
        match self.get(provider) {
            Ok(k) => k.map(|(k, _)| k),
            Err(e) => {
                eprintln!("[settings] {e}");
                None
            }
        }
    }

    pub fn status(&self) -> Result<Vec<ApiKeyStatus>, KeyStoreError> {
        LlmProvider::ALL
            .into_iter()
            .map(|p| {
                let k = self.get(p)?;
                Ok(ApiKeyStatus {
                    provider: p,
                    set: k.is_some(),
                    masked: k.as_ref().map(|(k, _)| k.masked()),
                    from_env: k.as_ref().is_some_and(|(_, env)| *env),
                })
            })
            .collect()
    }

    /// Сохранить (`Some`) или удалить (`None`) ключ в хранилище.
    pub fn set(&self, provider: LlmProvider, key: Option<&str>) -> Result<(), KeyStoreError> {
        match key {
            None => self.store.delete(provider),
            Some(raw) => {
                let key = validate_key(raw)?;
                self.store.set(provider, &key)
            }
        }
    }

    /// Все известные ключи (для [`redact`]).
    pub fn all_keys(&self) -> Vec<SecretKey> {
        LlmProvider::ALL
            .into_iter()
            .filter_map(|p| self.key(p))
            .collect()
    }
}

/// Хранилище, которое не открылось: чтение — «ключа нет», запись — ошибка.
#[cfg(windows)]
struct BrokenStore(KeyStoreError);

#[cfg(windows)]
impl KeyStore for BrokenStore {
    fn get(&self, _: LlmProvider) -> Result<Option<SecretKey>, KeyStoreError> {
        Ok(None)
    }
    fn set(&self, _: LlmProvider, _: &SecretKey) -> Result<(), KeyStoreError> {
        Err(self.0.clone())
    }
    fn delete(&self, _: LlmProvider) -> Result<(), KeyStoreError> {
        Err(self.0.clone())
    }
}

/// Проверка введённого ключа: без пробелов внутри, только печатные ASCII, разумная длина.
/// Формат конкретного провайдера не проверяем — это делает «Проверить».
pub fn validate_key(raw: &str) -> Result<SecretKey, KeyStoreError> {
    let k = raw.trim();
    if k.is_empty() {
        return Err(KeyStoreError("Введите ключ".into()));
    }
    if !k.chars().all(|c| c.is_ascii_graphic()) {
        return Err(KeyStoreError(
            "В ключе есть пробелы или недопустимые символы — скопируйте его целиком ещё раз".into(),
        ));
    }
    if !(20..=256).contains(&k.len()) {
        return Err(KeyStoreError(
            "Ключ слишком короткий или длинный — скопируйте его целиком ещё раз".into(),
        ));
    }
    Ok(SecretKey::new(k))
}

/// Только debug: ключи из `REELS_GEMINI_KEY` / `REELS_GROQ_KEY`.
pub fn env_keys() -> HashMap<LlmProvider, SecretKey> {
    #[cfg(debug_assertions)]
    {
        LlmProvider::ALL
            .into_iter()
            .filter_map(|p| {
                std::env::var(p.env_var())
                    .ok()
                    .map(|v| v.trim().to_owned())
                    .filter(|v| !v.is_empty())
                    .map(|v| (p, SecretKey::new(v)))
            })
            .collect()
    }
    #[cfg(not(debug_assertions))]
    {
        HashMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AIzaSyTESTtestTESTtestTESTtest1234x4Q";

    #[test]
    fn mask_shows_only_edges() {
        assert_eq!(mask(KEY), "AIza…x4Q");
        assert_eq!(mask("short"), "…");
        assert_eq!(mask(""), "…");
    }

    #[test]
    fn secret_never_formats_value() {
        let k = SecretKey::new(KEY);
        assert!(!format!("{k:?}").contains(KEY));
        assert!(!format!("{k}").contains(KEY));
        assert!(!format!("{:#?}", Some(&k)).contains(KEY));
        let st = ApiKeyStatus {
            provider: LlmProvider::Gemini,
            set: true,
            masked: Some(k.masked()),
            from_env: false,
        };
        assert!(!serde_json::to_string(&st).unwrap().contains(KEY));
        assert!(!format!("{st:?}").contains(KEY));
    }

    #[test]
    fn redact_replaces_all_occurrences() {
        let k = SecretKey::new(KEY);
        let text = format!("url?key={KEY} and again {KEY}");
        let r = redact(&text, &[&k]);
        assert!(!r.contains(KEY));
        assert_eq!(r.matches("AIza…x4Q").count(), 2);
    }

    #[test]
    fn env_overrides_store() {
        let store = Arc::new(MemKeyStore::with(&[(LlmProvider::Gemini, KEY)]));
        let env = HashMap::from([(
            LlmProvider::Groq,
            SecretKey::new("gsk_envenvenvenvenvenvenvenv"),
        )]);
        let keys = ApiKeys::new(store, env);
        let st = keys.status().unwrap();
        assert_eq!(st[0].provider, LlmProvider::Gemini);
        assert!(st[0].set && !st[0].from_env);
        assert_eq!(st[0].masked.as_deref(), Some("AIza…x4Q"));
        assert!(st[1].set && st[1].from_env);
    }

    #[test]
    fn set_validates_and_deletes() {
        let keys = ApiKeys::new(Arc::new(MemKeyStore::default()), HashMap::new());
        assert!(keys.set(LlmProvider::Groq, Some("  ")).is_err());
        assert!(keys.set(LlmProvider::Groq, Some("gsk_ abc def")).is_err());
        assert!(keys.set(LlmProvider::Groq, Some("gsk_x")).is_err());
        keys.set(LlmProvider::Groq, Some("  gsk_0123456789abcdefghij \n"))
            .unwrap();
        assert_eq!(
            keys.key(LlmProvider::Groq).unwrap().expose(),
            "gsk_0123456789abcdefghij"
        );
        keys.set(LlmProvider::Groq, None).unwrap();
        assert!(keys.key(LlmProvider::Groq).is_none());
        // Удаление отсутствующего — не ошибка.
        keys.set(LlmProvider::Groq, None).unwrap();
    }

    #[test]
    fn validation_errors_do_not_echo_key() {
        let bad = "AIzaSy secret part 1234567890";
        let e = validate_key(bad).unwrap_err();
        assert!(!e.0.contains("secret"));
    }

    /// Настоящий Credential Manager: пишет и удаляет тестовую запись.
    #[cfg(windows)]
    #[test]
    #[ignore = "пишет в Windows Credential Manager"]
    fn windows_store_roundtrip() {
        let store = WindowsKeyStore::with_service("ReelsMakerTest").unwrap();
        let p = LlmProvider::Groq;
        let k = SecretKey::new("gsk_roundtrip_test_0123456789");
        store.set(p, &k).unwrap();
        assert_eq!(store.get(p).unwrap(), Some(k));
        store.delete(p).unwrap();
        assert_eq!(store.get(p).unwrap(), None);
    }
}
