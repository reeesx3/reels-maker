//! Распознавание речи: ошибки этапа, прогресс, откат «Турбо».

use super::{Lang, tr};

pub fn no_speech(l: Lang) -> String {
    tr(
        l,
        "Речь не распознана — в видео нет слов или язык не поддерживается",
        "No speech recognized — the video has no words or the language isn't supported",
    )
}

pub fn gpu_fallback(l: Lang) -> String {
    tr(
        l,
        "Видеокарта недоступна — распознаём на процессоре, это дольше",
        "The graphics card is unavailable — recognizing on the CPU, it takes longer",
    )
}

pub fn failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось распознать речь. Подробности — в job.log",
        "Speech recognition failed. Details are in job.log",
    )
}

pub fn hung(l: Lang) -> String {
    tr(
        l,
        "Распознавание речи зависло — попробуйте ещё раз",
        "Speech recognition hung — try again",
    )
}

pub fn save_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось сохранить результат распознавания",
        "Couldn't save the recognition result",
    )
}

pub fn on_cpu(l: Lang) -> String {
    tr(
        l,
        "Распознавание речи — процессор",
        "Speech recognition — CPU",
    )
}

pub fn on_device(l: Lang, device: &str) -> String {
    match l {
        Lang::Ru => format!("Распознавание речи — {device}"),
        Lang::En => format!("Speech recognition — {device}"),
    }
}

pub fn no_audio_file(l: Lang) -> String {
    tr(
        l,
        "Нет извлечённого звука — перезапустите обработку с начала",
        "The extracted audio is missing — restart processing from the beginning",
    )
}

pub fn read_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось прочитать результат распознавания",
        "Couldn't read the recognition result",
    )
}

pub fn parse_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось разобрать результат распознавания",
        "Couldn't parse the recognition result",
    )
}

pub fn transcript_save_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось сохранить транскрипцию",
        "Couldn't save the transcript",
    )
}

// «Турбо» (Groq): прогресс.

pub fn turbo_compressing(l: Lang) -> String {
    tr(l, "Сжатие аудио для Groq", "Compressing audio for Groq")
}

pub fn turbo_uploading(l: Lang, sent: &str, total: &str, part: Option<(usize, usize)>) -> String {
    match (l, part) {
        (Lang::Ru, None) => format!("Отправка в Groq — {sent} из {total}"),
        (Lang::Ru, Some((k, n))) => {
            format!("Отправка в Groq, часть {k} из {n} — {sent} из {total}")
        }
        (Lang::En, None) => format!("Uploading to Groq — {sent} of {total}"),
        (Lang::En, Some((k, n))) => {
            format!("Uploading to Groq, part {k} of {n} — {sent} of {total}")
        }
    }
}

pub fn turbo_recognizing(l: Lang) -> String {
    tr(
        l,
        "Распознавание в облаке Groq…",
        "Recognizing in the Groq cloud…",
    )
}

pub fn turbo_rate_wait(l: Lang, secs: u64) -> String {
    match l {
        Lang::Ru => format!("Ожидание лимита Groq — {secs} с"),
        Lang::En => format!("Waiting for the Groq limit — {secs} s"),
    }
}

pub fn turbo_parsing(l: Lang) -> String {
    tr(l, "Разбор ответа Groq", "Reading the Groq response")
}

/// Почему «Турбо» не сработал.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurboWhy {
    NoKey,
    InvalidKey,
    Region,
    TooLarge,
    RateLimit,
    Server,
    Network,
    Timeout,
    BadResponse,
    Empty,
    TooLong,
    Encode,
}

/// Предупреждение: «Турбо» не сработал — распознано на компьютере (`transcript.json`).
pub fn turbo_fallback(l: Lang, why: TurboWhy) -> String {
    use TurboWhy::*;
    let (ru, en) = match why {
        NoKey => ("не задан ключ Groq", "no Groq key is set"),
        InvalidKey => ("ключ Groq не подходит", "the Groq key doesn't work"),
        Region => (
            "Groq недоступен в вашем регионе",
            "Groq isn't available in your region",
        ),
        TooLarge => (
            "аудио больше лимита файла Groq",
            "the audio is over the Groq file limit",
        ),
        RateLimit => (
            "исчерпан бесплатный лимит Groq (около 2 ч аудио в час)",
            "the free Groq limit is used up (about 2 h of audio per hour)",
        ),
        Server => (
            "сервер Groq не отвечает",
            "the Groq server isn't responding",
        ),
        Network => ("нет соединения с Groq", "no connection to Groq"),
        Timeout => ("Groq не ответил вовремя", "Groq didn't respond in time"),
        BadResponse => (
            "ответ Groq не удалось разобрать",
            "the Groq response couldn't be read",
        ),
        Empty => ("Groq не нашёл речи", "Groq found no speech"),
        TooLong => (
            "видео длиннее 2 ч — больше часового лимита Groq",
            "the video is longer than 2 h — over the hourly Groq limit",
        ),
        Encode => ("не удалось сжать аудио", "couldn't compress the audio"),
    };
    match l {
        Lang::Ru => format!("Турбо не сработал: {ru} — речь распознана на компьютере"),
        Lang::En => format!("Turbo didn't work: {en} — speech was recognized on this computer"),
    }
}
