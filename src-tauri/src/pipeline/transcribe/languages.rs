//! Языки whisper (`-l`): коды, которые понимает whisper.cpp v1.9.5 (`g_lang`). Тот же
//! список — в `src/lib/languages.ts` (названия на экране — через `Intl.DisplayNames`).

pub const CODES: &[&str] = &[
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it",
    "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur",
    "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn", "sr", "az", "sl", "kn",
    "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si",
    "km", "sn", "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo",
    "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "haw", "ln",
    "ha", "ba", "jw", "su", "yue",
];

/// Английские названия языков в порядке [`CODES`] (как `whisper_lang_str_full`; Groq
/// возвращает в `language` такое название, а не код).
pub const NAMES: &[&str] = &[
    "english",
    "chinese",
    "german",
    "spanish",
    "russian",
    "korean",
    "french",
    "japanese",
    "portuguese",
    "turkish",
    "polish",
    "catalan",
    "dutch",
    "arabic",
    "swedish",
    "italian",
    "indonesian",
    "hindi",
    "finnish",
    "vietnamese",
    "hebrew",
    "ukrainian",
    "greek",
    "malay",
    "czech",
    "romanian",
    "danish",
    "hungarian",
    "tamil",
    "norwegian",
    "thai",
    "urdu",
    "croatian",
    "bulgarian",
    "lithuanian",
    "latin",
    "maori",
    "malayalam",
    "welsh",
    "slovak",
    "telugu",
    "persian",
    "latvian",
    "bengali",
    "serbian",
    "azerbaijani",
    "slovenian",
    "kannada",
    "estonian",
    "macedonian",
    "breton",
    "basque",
    "icelandic",
    "armenian",
    "nepali",
    "mongolian",
    "bosnian",
    "kazakh",
    "albanian",
    "swahili",
    "galician",
    "marathi",
    "punjabi",
    "sinhala",
    "khmer",
    "shona",
    "yoruba",
    "somali",
    "afrikaans",
    "occitan",
    "georgian",
    "belarusian",
    "tajik",
    "sindhi",
    "gujarati",
    "amharic",
    "yiddish",
    "lao",
    "uzbek",
    "faroese",
    "haitian creole",
    "pashto",
    "turkmen",
    "nynorsk",
    "maltese",
    "sanskrit",
    "luxembourgish",
    "myanmar",
    "tibetan",
    "tagalog",
    "malagasy",
    "assamese",
    "tatar",
    "hawaiian",
    "lingala",
    "hausa",
    "bashkir",
    "javanese",
    "sundanese",
    "cantonese",
];

/// Код языка по ответу распознавания: код как есть или английское название (`"English"`,
/// `"russian"`); неизвестное — `None`.
pub fn code_for(name_or_code: &str) -> Option<&'static str> {
    let v = name_or_code.trim().to_ascii_lowercase();
    if let Some(c) = CODES.iter().find(|c| **c == v) {
        return Some(c);
    }
    let v = match v.as_str() {
        "haitian" => "haitian creole",
        "burmese" => "myanmar",
        "castilian" => "spanish",
        "flemish" => "dutch",
        "letzeburgesch" => "luxembourgish",
        "moldavian" | "moldovan" => "romanian",
        "panjabi" => "punjabi",
        "pushto" => "pashto",
        "sinhalese" => "sinhala",
        "valencian" => "catalan",
        "mandarin" => "chinese",
        other => other,
    };
    NAMES.iter().position(|n| *n == v).map(|i| CODES[i])
}

/// `"auto"` или код из списка whisper.
pub fn is_known(code: &str) -> bool {
    code == "auto" || CODES.contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_unique_and_has_main_languages() {
        let mut v = CODES.to_vec();
        v.sort_unstable();
        v.dedup();
        assert_eq!(v.len(), CODES.len());
        assert_eq!(CODES.len(), 100);
        assert!(is_known("auto") && is_known("ru") && is_known("en") && is_known("yue"));
        assert!(!is_known("russian") && !is_known(""));
    }

    #[test]
    fn names_map_to_codes() {
        assert_eq!(NAMES.len(), CODES.len());
        assert_eq!(code_for("English"), Some("en"));
        assert_eq!(code_for("Russian"), Some("ru"));
        assert_eq!(code_for(" ru "), Some("ru"));
        assert_eq!(code_for("Haitian Creole"), Some("ht"));
        assert_eq!(code_for("haitian"), Some("ht"));
        assert_eq!(code_for("Cantonese"), Some("yue"));
        assert_eq!(code_for("Burmese"), Some("my"));
        assert_eq!(code_for("Klingon"), None);
        assert_eq!(code_for(""), None);
    }
}
