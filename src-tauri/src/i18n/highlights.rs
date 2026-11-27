//! Выбор моментов: причины отказа AI (`fallbackReason`), прогресс, ошибки этапа,
//! `reason` клипов эвристики, проверка ключа.

use super::{Lang, tr};
use crate::pipeline::highlights::providers::ProviderError;

/// Коротко, почему источник не дал клипы: «недоступен в вашем регионе».
pub fn reason(l: Lang, kind: &ProviderError) -> String {
    let (ru, en) = match kind {
        ProviderError::Region => ("недоступен в вашем регионе", "unavailable in your region"),
        ProviderError::InvalidKey => ("ключ не подходит", "the key doesn't work"),
        ProviderError::Quota => ("дневной лимит исчерпан", "daily limit reached"),
        ProviderError::RateLimited { .. } => ("лимит запросов", "rate limit"),
        ProviderError::Server => ("сервер не отвечает", "the server isn't responding"),
        ProviderError::Timeout => ("не ответил вовремя", "didn't respond in time"),
        ProviderError::Network => ("нет соединения", "no connection"),
        ProviderError::TooLarge => ("запрос слишком большой", "the request is too large"),
        ProviderError::BadResponse => ("ответ не по формату", "the response had the wrong format"),
        ProviderError::Rejected => ("запрос отклонён", "the request was rejected"),
        ProviderError::Cancelled => ("отмена", "cancelled"),
    };
    tr(l, ru, en)
}

pub fn remembered(l: Lang, reason: &str) -> String {
    match l {
        Lang::Ru => format!("{reason} (запомнено в этом сеансе)"),
        Lang::En => format!("{reason} (remembered for this session)"),
    }
}

pub fn no_key(l: Lang) -> String {
    tr(l, "ключ не задан", "no key")
}

pub fn forced_heuristic(l: Lang) -> String {
    tr(
        l,
        "Моменты выбраны автоматически, без AI (REELS_LLM_FORCE=heuristic)",
        "Moments were picked automatically, without AI (REELS_LLM_FORCE=heuristic)",
    )
}

pub fn no_keys(l: Lang) -> String {
    tr(
        l,
        "Ключи AI не заданы — моменты выбраны автоматически",
        "No AI keys set — moments were picked automatically",
    )
}

pub fn ai_unavailable(l: Lang, why: &str) -> String {
    match l {
        Lang::Ru => format!("AI недоступен ({why}) — моменты выбраны автоматически"),
        Lang::En => format!("AI is unavailable ({why}) — moments were picked automatically"),
    }
}

pub fn ai_unavailable_progress(l: Lang) -> String {
    tr(
        l,
        "AI недоступен — выбираем моменты автоматически",
        "AI is unavailable — picking moments automatically",
    )
}

pub fn part_without_ai(l: Lang, n: usize, total: usize, why: &str) -> String {
    match l {
        Lang::Ru => format!("Часть видео ({n} из {total}) обработана без AI ({why})"),
        Lang::En => format!("Part of the video ({n} of {total}) was processed without AI ({why})"),
    }
}

pub fn via_groq(l: Lang) -> String {
    tr(
        l,
        "Моменты выбраны через Groq",
        "Moments were picked with Groq",
    )
}

pub fn part_via_groq(l: Lang, n: usize, total: usize) -> String {
    match l {
        Lang::Ru => format!("Часть видео ({n} из {total}) обработана через Groq"),
        Lang::En => format!("Part of the video ({n} of {total}) was processed with Groq"),
    }
}

pub fn ai_rejected(l: Lang) -> String {
    tr(
        l,
        "Клипы от AI не прошли проверку — моменты выбраны автоматически",
        "AI clips didn't pass the checks — moments were picked automatically",
    )
}

pub fn picking(l: Lang, provider: &str, part: Option<(usize, usize)>) -> String {
    match (l, part) {
        (Lang::Ru, None) => format!("Выбор моментов — {provider}"),
        (Lang::Ru, Some((k, n))) => format!("Выбор моментов — {provider}, часть {k} из {n}"),
        (Lang::En, None) => format!("Picking moments — {provider}"),
        (Lang::En, Some((k, n))) => format!("Picking moments — {provider}, part {k} of {n}"),
    }
}

pub fn trying_next(l: Lang, provider: &str, why: &str, next: &str) -> String {
    match l {
        Lang::Ru => format!("{provider} {why} — пробуем {next}"),
        Lang::En => format!("{provider}: {why} — trying {next}"),
    }
}

pub fn waiting(l: Lang, what: &str, secs: u64) -> String {
    match l {
        Lang::Ru => format!("{what} — ждём {secs} с"),
        Lang::En => format!("{what} — waiting {secs} s"),
    }
}

pub fn rate_limit_of(l: Lang, provider: &str) -> String {
    match l {
        Lang::Ru => format!("Лимит запросов {provider}"),
        Lang::En => format!("{provider} rate limit"),
    }
}

pub fn not_responding(l: Lang, provider: &str) -> String {
    match l {
        Lang::Ru => format!("{provider} не отвечает"),
        Lang::En => format!("{provider} isn't responding"),
    }
}

pub fn picking_stage(l: Lang) -> String {
    tr(l, "Выбор моментов", "Picking moments")
}

pub fn selecting(l: Lang) -> String {
    tr(l, "Отбор клипов", "Selecting clips")
}

pub fn no_speech_window(l: Lang, min_sec: &str) -> String {
    match l {
        Lang::Ru => format!("В видео нет фрагмента речи длиннее {min_sec} с"),
        Lang::En => format!("The video has no stretch of speech longer than {min_sec} s"),
    }
}

pub fn bad_lengths(l: Lang, min: f64, max: f64) -> String {
    match l {
        Lang::Ru => {
            format!("Неверная длительность клипов: {min}–{max} с (нужно 5 ≤ мин < макс ≤ 90)")
        }
        Lang::En => format!("Invalid clip length: {min}–{max} s (need 5 ≤ min < max ≤ 90)"),
    }
}

pub fn bad_count(l: Lang, n: u32) -> String {
    match l {
        Lang::Ru => format!("Неверное число клипов: {n} (нужно от 1 до 20)"),
        Lang::En => format!("Invalid number of clips: {n} (must be from 1 to 20)"),
    }
}

pub fn no_transcript(l: Lang) -> String {
    tr(
        l,
        "Нет расшифровки речи — перезапустите обработку с распознавания",
        "There's no transcript — restart processing from speech recognition",
    )
}

pub fn transcript_corrupt(l: Lang) -> String {
    tr(
        l,
        "Расшифровка речи повреждена — перезапустите обработку с распознавания",
        "The transcript is damaged — restart processing from speech recognition",
    )
}

pub fn write_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось записать результат этапа",
        "Couldn't write the step result",
    )
}

// `reason` клипов эвристики.

pub fn trait_dense(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "плотная речь",
        Lang::En => "dense speech",
    }
}

pub fn trait_no_pauses(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "без долгих пауз",
        Lang::En => "no long pauses",
    }
}

pub fn trait_question(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "вопрос в начале",
        Lang::En => "a question at the start",
    }
}

pub fn trait_numbers(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "цифры в начале",
        Lang::En => "numbers at the start",
    }
}

pub fn trait_short_first(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "короткая первая фраза",
        Lang::En => "a short first sentence",
    }
}

pub fn trait_hook_words(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "цепляющие слова",
        Lang::En => "catchy words",
    }
}

pub fn trait_complete(l: Lang) -> &'static str {
    match l {
        Lang::Ru => "законченный фрагмент речи",
        Lang::En => "a complete piece of speech",
    }
}

pub fn auto_reason(l: Lang, traits: &str) -> String {
    match l {
        Lang::Ru => format!("Выбрано автоматически, без AI: {traits}"),
        Lang::En => format!("Picked automatically, without AI: {traits}"),
    }
}

pub fn first_window_reason(l: Lang) -> String {
    tr(
        l,
        "Выбрано автоматически, без AI: первый подходящий фрагмент речи",
        "Picked automatically, without AI: the first suitable piece of speech",
    )
}

// Проверка ключа (язык интерфейса).

pub fn key_not_set(l: Lang) -> String {
    tr(l, "Ключ не задан", "No key is set")
}

pub fn key_check_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось проверить ключ: {e}"),
        Lang::En => format!("Couldn't check the key: {e}"),
    }
}

pub fn key_ok(l: Lang) -> String {
    tr(l, "Ключ работает", "The key works")
}

pub fn key_invalid(l: Lang) -> String {
    tr(
        l,
        "Ключ не подходит — проверьте, что скопировали его целиком",
        "The key doesn't work — make sure you copied all of it",
    )
}

pub fn key_region(l: Lang, name: &str) -> String {
    match l {
        Lang::Ru => format!("{name} недоступен в вашем регионе"),
        Lang::En => format!("{name} isn't available in your region"),
    }
}

pub fn key_quota(l: Lang) -> String {
    tr(
        l,
        "Лимит бесплатных запросов исчерпан — попробуйте позже",
        "The free request limit is used up — try later",
    )
}

pub fn key_network(l: Lang, name: &str) -> String {
    match l {
        Lang::Ru => format!("Нет соединения с {name} — проверьте интернет"),
        Lang::En => format!("No connection to {name} — check your internet"),
    }
}
