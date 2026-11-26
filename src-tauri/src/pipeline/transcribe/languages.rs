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
}
