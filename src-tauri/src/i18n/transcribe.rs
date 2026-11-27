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
