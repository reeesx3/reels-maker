//! `<appData>/settings.json` — настройки программы (этап 10). Пишет только этот модуль:
//! атомарно, через `.part` + rename, под мьютексом.
//!
//! - **Первый запуск** (файла нет): нет ни ключей, ни скачанных моделей → мастер
//!   (`onboardingDone: false`, язык — по языку Windows); есть ключи или модели — это
//!   обновление с этапа 9 → без мастера, язык русский (интерфейс был только русским).
//! - **Повреждённый файл** (не JSON) → `settings.json.bad`, значения по умолчанию без
//!   мастера; неверные отдельные поля → значения по умолчанию только для них. Не падаем.
//! - **Патч** (`set_settings`) — JSON-объект с частью полей; проверка и нормализация здесь,
//!   отказ — текст на языке интерфейса.
//!
//! Ключей API здесь нет: они только в Credential Manager.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::folder::check_output_dir;
use crate::i18n::{Lang, settings as msg};
use crate::jobs::fsio::{rename_with_retry, with_suffix, write_atomic};
use crate::jobs::model::CropMode;

pub const SETTINGS_FILE: &str = "settings.json";
pub const SCHEMA_VERSION: u32 = 1;
pub const CLIP_COUNT_MIN: u32 = 3;
pub const CLIP_COUNT_MAX: u32 = 10;
/// `transcription.model`: рекомендованная по железу.
pub const MODEL_AUTO: &str = "auto";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptionMode {
    #[default]
    Local,
    Turbo,
}

impl TranscriptionMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "local" => Some(Self::Local),
            "turbo" => Some(Self::Turbo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcription {
    pub mode: TranscriptionMode,
    /// `"auto"` или id модели whisper из таблицы.
    pub model: String,
    /// Когда пользователь согласился, что аудио уходит в Groq (мс Unix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turbo_consent_at: Option<u64>,
}

/// Опции новых задач (строка опций Import и раздел настроек — одно и то же).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Defaults {
    pub language: String,
    pub clip_count: u32,
    pub subtitle_style: String,
    pub crop: CropMode,
}

/// Обновления программы (этап 11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Updates {
    /// Проверять обновления при запуске (release-сборка).
    pub auto_check: bool,
    /// Последняя проверка — ручная или при запуске, удачная или нет (мс Unix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check_at: Option<u64>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_check_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub schema_version: u32,
    pub onboarding_done: bool,
    pub ui_language: Lang,
    pub transcription: Transcription,
    /// `None` — `<Видео>\Reels Maker`.
    pub output_dir: Option<String>,
    pub defaults: Defaults,
    /// Нет в файлах этапа 10 — тогда значения по умолчанию (`schemaVersion` тот же).
    #[serde(default)]
    pub updates: Updates,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            onboarding_done: true,
            ui_language: Lang::Ru,
            transcription: Transcription {
                mode: TranscriptionMode::Local,
                model: MODEL_AUTO.into(),
                turbo_consent_at: None,
            },
            output_dir: None,
            defaults: Defaults {
                language: "auto".into(),
                clip_count: 5,
                subtitle_style: "classic".into(),
                crop: CropMode::Auto,
            },
            updates: Updates::default(),
        }
    }
}

/// Настройки нового файла: мастер — только если нет ни ключей, ни моделей.
pub fn initial_settings(has_keys: bool, has_models: bool, windows_lang: Lang) -> Settings {
    let upgrade = has_keys || has_models;
    Settings {
        onboarding_done: upgrade,
        ui_language: if upgrade { Lang::Ru } else { windows_lang },
        ..Settings::default()
    }
}

// --- проверки значений (общие для чтения файла и патча) ---

fn valid_language(s: &str) -> bool {
    crate::pipeline::transcribe::languages::is_known(s)
}

fn valid_style(s: &str) -> bool {
    s == "none" || crate::pipeline::subtitles::styles::SubtitleStyleId::parse(s).is_some()
}

fn valid_model(s: &str) -> bool {
    s == MODEL_AUTO || crate::models::spec(s).is_some()
}

fn parse_crop(s: &str) -> Option<CropMode> {
    match s {
        "auto" => Some(CropMode::Auto),
        "center" => Some(CropMode::Center),
        "blur" => Some(CropMode::Blur),
        _ => None,
    }
}

/// Разбор файла с допуском: каждое поле отдельно, неверное → значение по умолчанию.
/// Возвращает настройки и список исправленных полей (для лога).
pub fn parse_lenient(v: &Value) -> (Settings, Vec<String>) {
    let d = Settings::default();
    let mut bad = Vec::new();
    let obj = v.as_object().cloned().unwrap_or_default();
    let get = |o: &Map<String, Value>, k: &str| o.get(k).cloned();
    let mut note = |name: &str| bad.push(name.to_owned());

    let onboarding_done = match get(&obj, "onboardingDone") {
        Some(Value::Bool(b)) => b,
        None => d.onboarding_done,
        _ => {
            note("onboardingDone");
            d.onboarding_done
        }
    };
    let ui_language = match get(&obj, "uiLanguage").as_ref().and_then(Value::as_str) {
        Some(s) => Lang::parse(s).unwrap_or_else(|| {
            note("uiLanguage");
            d.ui_language
        }),
        None => d.ui_language,
    };
    let tr = get(&obj, "transcription")
        .and_then(|t| t.as_object().cloned())
        .unwrap_or_default();
    let mode = match tr.get("mode").and_then(Value::as_str) {
        Some(s) => TranscriptionMode::parse(s).unwrap_or_else(|| {
            note("transcription.mode");
            d.transcription.mode
        }),
        None => d.transcription.mode,
    };
    let model = match tr.get("model").and_then(Value::as_str) {
        Some(s) if valid_model(s) => s.to_owned(),
        Some(_) => {
            note("transcription.model");
            d.transcription.model.clone()
        }
        None => d.transcription.model.clone(),
    };
    let turbo_consent_at = tr.get("turboConsentAt").and_then(Value::as_u64);
    let output_dir = match get(&obj, "outputDir") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s),
        Some(Value::Null) | None => None,
        _ => {
            note("outputDir");
            None
        }
    };
    let df = get(&obj, "defaults")
        .and_then(|t| t.as_object().cloned())
        .unwrap_or_default();
    let language = match df.get("language").and_then(Value::as_str) {
        Some(s) if valid_language(s) => s.to_owned(),
        Some(_) => {
            note("defaults.language");
            d.defaults.language.clone()
        }
        None => d.defaults.language.clone(),
    };
    let clip_count = match df.get("clipCount").and_then(Value::as_u64) {
        Some(n) if (CLIP_COUNT_MIN as u64..=CLIP_COUNT_MAX as u64).contains(&n) => n as u32,
        Some(n) => {
            note("defaults.clipCount");
            (n as u32).clamp(CLIP_COUNT_MIN, CLIP_COUNT_MAX)
        }
        None => d.defaults.clip_count,
    };
    let subtitle_style = match df.get("subtitleStyle").and_then(Value::as_str) {
        Some(s) if valid_style(s) => s.to_owned(),
        Some(_) => {
            note("defaults.subtitleStyle");
            d.defaults.subtitle_style.clone()
        }
        None => d.defaults.subtitle_style.clone(),
    };
    let crop = match df.get("crop").and_then(Value::as_str) {
        Some(s) => parse_crop(s).unwrap_or_else(|| {
            note("defaults.crop");
            d.defaults.crop
        }),
        None => d.defaults.crop,
    };
    let up = get(&obj, "updates")
        .and_then(|t| t.as_object().cloned())
        .unwrap_or_default();
    let auto_check = match up.get("autoCheck") {
        Some(Value::Bool(b)) => *b,
        None => d.updates.auto_check,
        Some(_) => {
            note("updates.autoCheck");
            d.updates.auto_check
        }
    };
    let last_check_at = up.get("lastCheckAt").and_then(Value::as_u64);
    if obj.get("schemaVersion").and_then(Value::as_u64) != Some(SCHEMA_VERSION as u64) {
        bad.push("schemaVersion".into());
    }
    let mut s = Settings {
        schema_version: SCHEMA_VERSION,
        onboarding_done,
        ui_language,
        transcription: Transcription {
            mode,
            model,
            turbo_consent_at,
        },
        output_dir,
        defaults: Defaults {
            language,
            clip_count,
            subtitle_style,
            crop,
        },
        updates: Updates {
            auto_check,
            last_check_at,
        },
    };
    // Турбо без согласия не бывает (файл правили руками).
    if s.transcription.mode == TranscriptionMode::Turbo
        && s.transcription.turbo_consent_at.is_none()
    {
        s.transcription.mode = TranscriptionMode::Local;
        bad.push("transcription.mode".into());
    }
    (s, bad)
}

/// Что нужно для проверки патча.
pub struct PatchCtx<'a> {
    pub lang: Lang,
    /// Задан ли ключ Groq (Турбо без него не включается).
    pub groq_key: bool,
    /// Папки данных программы (папка роликов не может быть внутри).
    pub forbidden: &'a [PathBuf],
    pub now_ms: u64,
}

fn str_field<'a>(v: &'a Value, name: &str, l: Lang) -> Result<&'a str, String> {
    v.as_str().ok_or_else(|| msg::bad_value(l, name))
}

fn bool_field(v: &Value, name: &str, l: Lang) -> Result<bool, String> {
    v.as_bool().ok_or_else(|| msg::bad_value(l, name))
}

fn object<'a>(v: &'a Value, name: &str, l: Lang) -> Result<&'a Map<String, Value>, String> {
    v.as_object().ok_or_else(|| msg::bad_value(l, name))
}

/// Применить патч: новые настройки или отказ (текст на языке `ctx.lang`).
pub fn apply_patch(cur: &Settings, patch: &Value, ctx: &PatchCtx) -> Result<Settings, String> {
    let l = ctx.lang;
    let p = object(patch, "settings", l)?;
    let mut s = cur.clone();
    let mut turbo_requested = false;
    let mut consent = false;
    for (k, v) in p {
        match k.as_str() {
            "onboardingDone" => s.onboarding_done = bool_field(v, k, l)?,
            "uiLanguage" => {
                let raw = str_field(v, k, l)?;
                s.ui_language = Lang::parse(raw).ok_or_else(|| msg::invalid_ui_language(l, raw))?;
            }
            "turboConsent" => consent = bool_field(v, k, l)?,
            "outputDir" => {
                let raw = str_field(v, k, l)?;
                let dir = check_output_dir(raw, ctx.forbidden).map_err(|e| e.message(l))?;
                s.output_dir = Some(dir.display().to_string());
            }
            "outputDirDefault" => {
                if bool_field(v, k, l)? {
                    s.output_dir = None;
                }
            }
            "transcription" => {
                for (k2, v2) in object(v, k, l)? {
                    let name = format!("transcription.{k2}");
                    match k2.as_str() {
                        "mode" => {
                            let raw = str_field(v2, &name, l)?;
                            let m = TranscriptionMode::parse(raw)
                                .ok_or_else(|| msg::invalid_mode(l, raw))?;
                            turbo_requested = m == TranscriptionMode::Turbo
                                && cur.transcription.mode != TranscriptionMode::Turbo;
                            s.transcription.mode = m;
                        }
                        "model" => {
                            let raw = str_field(v2, &name, l)?.trim();
                            if !valid_model(raw) {
                                return Err(msg::unknown_model(l, raw));
                            }
                            s.transcription.model = raw.to_owned();
                        }
                        _ => return Err(msg::unknown_setting(l, &name)),
                    }
                }
            }
            "defaults" => {
                for (k2, v2) in object(v, k, l)? {
                    let name = format!("defaults.{k2}");
                    match k2.as_str() {
                        "language" => {
                            let raw = str_field(v2, &name, l)?.trim();
                            if !valid_language(raw) {
                                return Err(msg::invalid_video_language(l, raw));
                            }
                            s.defaults.language = raw.to_owned();
                        }
                        "clipCount" => {
                            let n = v2.as_u64().ok_or_else(|| msg::bad_value(l, &name))?;
                            if !(CLIP_COUNT_MIN as u64..=CLIP_COUNT_MAX as u64).contains(&n) {
                                return Err(msg::clip_count_range(
                                    l,
                                    CLIP_COUNT_MIN,
                                    CLIP_COUNT_MAX,
                                ));
                            }
                            s.defaults.clip_count = n as u32;
                        }
                        "subtitleStyle" => {
                            let raw = str_field(v2, &name, l)?;
                            if !valid_style(raw) {
                                return Err(msg::unknown_style(l, raw));
                            }
                            s.defaults.subtitle_style = raw.to_owned();
                        }
                        "crop" => {
                            let raw = str_field(v2, &name, l)?;
                            s.defaults.crop =
                                parse_crop(raw).ok_or_else(|| msg::invalid_crop(l, raw))?;
                        }
                        _ => return Err(msg::unknown_setting(l, &name)),
                    }
                }
            }
            "updates" => {
                for (k2, v2) in object(v, k, l)? {
                    let name = format!("updates.{k2}");
                    match k2.as_str() {
                        "autoCheck" => s.updates.auto_check = bool_field(v2, &name, l)?,
                        _ => return Err(msg::unknown_setting(l, &name)),
                    }
                }
            }
            _ => return Err(msg::unknown_setting(l, k)),
        }
    }
    if consent {
        s.transcription.turbo_consent_at = Some(ctx.now_ms);
    }
    if turbo_requested {
        if !ctx.groq_key {
            return Err(msg::turbo_needs_key(l));
        }
        if s.transcription.turbo_consent_at.is_none() {
            return Err(msg::turbo_needs_consent(l));
        }
    }
    Ok(s)
}

/// Хранилище настроек: файл + копия в памяти.
pub struct SettingsStore {
    path: Option<PathBuf>,
    state: Mutex<Settings>,
}

/// Что произошло при открытии (строка для лога приложения).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenOutcome {
    Loaded,
    /// Файла не было; `onboarding` — покажется мастер.
    Created {
        onboarding: bool,
    },
    /// Часть полей неверна — заменены значениями по умолчанию.
    Repaired(Vec<String>),
    /// Файл не JSON — переименован в `.bad`.
    Corrupt(String),
}

impl SettingsStore {
    /// Прочитать `<dir>/settings.json` или создать его (`first_run` — настройки нового файла).
    pub fn open(dir: &Path, first_run: impl FnOnce() -> Settings) -> (Self, OpenOutcome) {
        let path = dir.join(SETTINGS_FILE);
        let (settings, outcome) = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let s = first_run();
                let onboarding = !s.onboarding_done;
                (s, OpenOutcome::Created { onboarding })
            }
            Err(e) => (Settings::default(), OpenOutcome::Corrupt(e.to_string())),
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(v) => {
                    let (s, bad) = parse_lenient(&v);
                    if bad.is_empty() {
                        (s, OpenOutcome::Loaded)
                    } else {
                        (s, OpenOutcome::Repaired(bad))
                    }
                }
                Err(e) => {
                    let _ = rename_with_retry(&path, &with_suffix(&path, ".bad"));
                    (Settings::default(), OpenOutcome::Corrupt(e.to_string()))
                }
            },
        };
        let store = Self {
            path: Some(path),
            state: Mutex::new(settings.clone()),
        };
        if outcome != OpenOutcome::Loaded
            && let Err(e) = store.write(&settings)
        {
            eprintln!("[settings] can't write {SETTINGS_FILE}: {e}");
        }
        (store, outcome)
    }

    pub fn get(&self) -> Settings {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn write(&self, s: &Settings) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
        write_atomic(path, &json, ".part")
    }

    /// Изменить настройки: `f` получает текущие и возвращает новые (или отказ); запись — до
    /// обновления копии в памяти, ошибка записи — отказ на языке `l`.
    pub fn update(
        &self,
        l: Lang,
        f: impl FnOnce(&Settings) -> Result<Settings, String>,
    ) -> Result<Settings, String> {
        let mut guard = self.state.lock().map_err(|_| msg::save_failed(l, "lock"))?;
        let next = f(&guard)?;
        if next != *guard {
            self.write(&next)
                .map_err(|e| msg::save_failed(l, &e.to_string()))?;
            *guard = next.clone();
        }
        Ok(next)
    }
}

/// Мс Unix-времени.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use serde_json::json;

    fn ctx(groq_key: bool) -> PatchCtx<'static> {
        PatchCtx {
            lang: Lang::En,
            groq_key,
            forbidden: &[],
            now_ms: 1_000,
        }
    }

    #[test]
    fn defaults_roundtrip_and_shape() {
        let s = Settings::default();
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["uiLanguage"], "ru");
        assert_eq!(v["transcription"]["mode"], "local");
        assert_eq!(v["transcription"]["model"], "auto");
        assert!(v["transcription"].get("turboConsentAt").is_none());
        assert_eq!(v["outputDir"], Value::Null);
        assert_eq!(v["defaults"]["clipCount"], 5);
        assert_eq!(v["defaults"]["crop"], "auto");
        let (back, bad) = parse_lenient(&v);
        assert_eq!(back, s);
        assert!(bad.is_empty());
    }

    #[test]
    fn updates_section_defaults_migration_and_patch() {
        // По умолчанию — проверять при запуске, проверок ещё не было.
        let d = Settings::default();
        assert!(d.updates.auto_check);
        assert_eq!(d.updates.last_check_at, None);
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["updates"], serde_json::json!({ "autoCheck": true }));

        // Файл этапа 10 без раздела — значения по умолчанию, ничего не «исправлено».
        let mut stage10 = serde_json::to_value(&d).unwrap();
        stage10.as_object_mut().unwrap().remove("updates");
        let (s, bad) = parse_lenient(&stage10);
        assert_eq!(s.updates, Updates::default());
        assert!(bad.is_empty(), "{bad:?}");
        let s: Settings = serde_json::from_value(stage10).unwrap();
        assert!(s.updates.auto_check);

        // Свой раздел читается; неверный тип — по умолчанию с пометкой.
        let mut v = serde_json::to_value(&d).unwrap();
        v["updates"] =
            serde_json::json!({ "autoCheck": false, "lastCheckAt": 1_790_000_000_000u64 });
        let (s, bad) = parse_lenient(&v);
        assert!(!s.updates.auto_check);
        assert_eq!(s.updates.last_check_at, Some(1_790_000_000_000));
        assert!(bad.is_empty());
        v["updates"] = serde_json::json!({ "autoCheck": "no" });
        let (s, bad) = parse_lenient(&v);
        assert!(s.updates.auto_check);
        assert_eq!(bad, vec!["updates.autoCheck".to_owned()]);

        // Патч: только autoCheck; lastCheckAt ставит программа, не интерфейс.
        let s = apply_patch(
            &d,
            &serde_json::json!({ "updates": { "autoCheck": false } }),
            &ctx(false),
        )
        .unwrap();
        assert!(!s.updates.auto_check);
        assert!(
            apply_patch(
                &d,
                &serde_json::json!({ "updates": { "lastCheckAt": 1 } }),
                &ctx(false)
            )
            .is_err()
        );
        assert!(
            apply_patch(
                &d,
                &serde_json::json!({ "updates": { "autoCheck": 1 } }),
                &ctx(false)
            )
            .is_err()
        );
    }

    #[test]
    fn who_gets_the_wizard() {
        let fresh = initial_settings(false, false, Lang::En);
        assert!(!fresh.onboarding_done);
        assert_eq!(fresh.ui_language, Lang::En);
        // Обновление с этапа 9: ключи или модели уже есть → без мастера, по-русски.
        for (k, m) in [(true, false), (false, true), (true, true)] {
            let up = initial_settings(k, m, Lang::En);
            assert!(up.onboarding_done);
            assert_eq!(up.ui_language, Lang::Ru);
        }
    }

    #[test]
    fn lenient_parse_repairs_fields_one_by_one() {
        let v = json!({
            "schemaVersion": 1,
            "onboardingDone": "yes",
            "uiLanguage": "de",
            "transcription": { "mode": "turbo", "model": "huge" },
            "outputDir": 42,
            "defaults": { "language": "xx", "clipCount": 50, "subtitleStyle": "box", "crop": "zoom" },
            "unknown": true
        });
        let (s, bad) = parse_lenient(&v);
        assert!(s.onboarding_done);
        assert_eq!(s.ui_language, Lang::Ru);
        // Турбо без согласия → локально.
        assert_eq!(s.transcription.mode, TranscriptionMode::Local);
        assert_eq!(s.transcription.model, "auto");
        assert_eq!(s.output_dir, None);
        assert_eq!(s.defaults.language, "auto");
        assert_eq!(s.defaults.clip_count, 10);
        assert_eq!(s.defaults.subtitle_style, "box");
        assert_eq!(s.defaults.crop, CropMode::Auto);
        for f in [
            "onboardingDone",
            "uiLanguage",
            "transcription.model",
            "transcription.mode",
            "outputDir",
            "defaults.language",
            "defaults.clipCount",
            "defaults.crop",
        ] {
            assert!(bad.iter().any(|b| b == f), "{f} in {bad:?}");
        }
    }

    #[test]
    fn patch_applies_and_normalizes() {
        let cur = Settings::default();
        let s = apply_patch(
            &cur,
            &json!({ "uiLanguage": "EN", "onboardingDone": true,
                     "transcription": { "model": " small " },
                     "defaults": { "language": "ru", "clipCount": 7, "subtitleStyle": "none", "crop": "blur" } }),
            &ctx(false),
        )
        .unwrap();
        assert_eq!(s.ui_language, Lang::En);
        assert_eq!(s.transcription.model, "small");
        assert_eq!(s.defaults.language, "ru");
        assert_eq!(s.defaults.clip_count, 7);
        assert_eq!(s.defaults.subtitle_style, "none");
        assert_eq!(s.defaults.crop, CropMode::Blur);
    }

    #[test]
    fn patch_rejects_bad_values_in_ui_language() {
        let cur = Settings::default();
        let cases = [
            json!({ "uiLanguage": "de" }),
            json!({ "transcription": { "mode": "cloud" } }),
            json!({ "transcription": { "model": "large-v9" } }),
            json!({ "transcription": { "speed": 1 } }),
            json!({ "defaults": { "language": "klingon" } }),
            json!({ "defaults": { "clipCount": 2 } }),
            json!({ "defaults": { "clipCount": "5" } }),
            json!({ "defaults": { "subtitleStyle": "comic" } }),
            json!({ "defaults": { "crop": "zoom" } }),
            json!({ "theme": "light" }),
            json!("not an object"),
        ];
        for c in cases {
            let en = apply_patch(&cur, &c, &ctx(true)).unwrap_err();
            assert!(!crate::i18n::has_cyrillic(&en), "{en}");
            let ru = apply_patch(
                &cur,
                &c,
                &PatchCtx {
                    lang: Lang::Ru,
                    ..ctx(true)
                },
            )
            .unwrap_err();
            assert!(crate::i18n::has_cyrillic(&ru), "{ru}");
        }
    }

    #[test]
    fn turbo_needs_key_and_consent() {
        let cur = Settings::default();
        let turbo = json!({ "transcription": { "mode": "turbo" } });
        let e = apply_patch(&cur, &turbo, &ctx(false)).unwrap_err();
        assert!(e.contains("Groq key"), "{e}");
        let e = apply_patch(&cur, &turbo, &ctx(true)).unwrap_err();
        assert!(e.contains("Confirm"), "{e}");
        let s = apply_patch(
            &cur,
            &json!({ "transcription": { "mode": "turbo" }, "turboConsent": true }),
            &ctx(true),
        )
        .unwrap();
        assert_eq!(s.transcription.mode, TranscriptionMode::Turbo);
        assert_eq!(s.transcription.turbo_consent_at, Some(1_000));
        // Согласие помнится: выключить и снова включить — без подтверждения.
        let off = apply_patch(
            &s,
            &json!({ "transcription": { "mode": "local" } }),
            &ctx(true),
        )
        .unwrap();
        assert_eq!(off.transcription.turbo_consent_at, Some(1_000));
        assert!(apply_patch(&off, &turbo, &ctx(true)).is_ok());
    }

    #[test]
    fn output_dir_checked_and_reset() {
        let tmp = TempDir::new("settings-out");
        let dir = tmp.path().join("Ролики 'тест'");
        std::fs::create_dir_all(&dir).unwrap();
        let cur = Settings::default();
        let s = apply_patch(
            &cur,
            &json!({ "outputDir": dir.display().to_string() }),
            &ctx(false),
        )
        .unwrap();
        assert!(s.output_dir.as_deref().unwrap().ends_with("Ролики 'тест'"));
        assert!(
            apply_patch(
                &cur,
                &json!({ "outputDir": tmp.path().join("нет").display().to_string() }),
                &ctx(false)
            )
            .is_err()
        );
        let back = apply_patch(&s, &json!({ "outputDirDefault": true }), &ctx(false)).unwrap();
        assert_eq!(back.output_dir, None);
    }

    #[test]
    fn store_creates_reads_updates_and_survives_corruption() {
        let tmp = TempDir::new("settings-store");
        let (st, o) = SettingsStore::open(tmp.path(), || initial_settings(false, false, Lang::En));
        assert_eq!(o, OpenOutcome::Created { onboarding: true });
        assert!(tmp.path().join(SETTINGS_FILE).is_file());
        st.update(Lang::En, |s| {
            apply_patch(s, &json!({ "onboardingDone": true }), &ctx(false))
        })
        .unwrap();
        // Ошибка патча не меняет ни файл, ни память.
        assert!(
            st.update(Lang::En, |s| apply_patch(
                s,
                &json!({ "uiLanguage": "x" }),
                &ctx(false)
            ))
            .is_err()
        );
        drop(st);
        let (st2, o2) = SettingsStore::open(tmp.path(), || unreachable!());
        assert_eq!(o2, OpenOutcome::Loaded);
        assert!(st2.get().onboarding_done);
        assert_eq!(st2.get().ui_language, Lang::En);
        drop(st2);

        std::fs::write(tmp.path().join(SETTINGS_FILE), "{ broken").unwrap();
        let (st3, o3) = SettingsStore::open(tmp.path(), || unreachable!());
        assert!(matches!(o3, OpenOutcome::Corrupt(_)));
        assert_eq!(st3.get(), Settings::default());
        assert!(tmp.path().join("settings.json.bad").is_file());
        // Файл записан заново и читается.
        let (_, o4) = SettingsStore::open(tmp.path(), || unreachable!());
        assert_eq!(o4, OpenOutcome::Loaded);
    }

    #[test]
    fn store_repairs_bad_fields_on_disk() {
        let tmp = TempDir::new("settings-repair");
        std::fs::write(
            tmp.path().join(SETTINGS_FILE),
            r#"{"schemaVersion":1,"onboardingDone":true,"uiLanguage":"en","defaults":{"clipCount":99}}"#,
        )
        .unwrap();
        let (st, o) = SettingsStore::open(tmp.path(), || unreachable!());
        assert!(matches!(o, OpenOutcome::Repaired(_)));
        assert_eq!(st.get().defaults.clip_count, 10);
        assert_eq!(st.get().ui_language, Lang::En);
        let (_, again) = SettingsStore::open(tmp.path(), || unreachable!());
        assert_eq!(again, OpenOutcome::Loaded);
    }
}
