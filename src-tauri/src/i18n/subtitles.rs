//! Субтитры: названия стилей, ошибки этапа.

use super::{Lang, tr};
use crate::pipeline::subtitles::styles::SubtitleStyleId;

pub fn style_name(l: Lang, id: SubtitleStyleId) -> String {
    let (ru, en) = match id {
        SubtitleStyleId::Classic => ("Классика", "Classic"),
        SubtitleStyleId::Box => ("Плашка", "Box"),
        SubtitleStyleId::Minimal => ("Минимал", "Minimal"),
    };
    tr(l, ru, en)
}

pub fn clips_empty(l: Lang) -> String {
    tr(
        l,
        "Список клипов пуст — субтитры делать не для чего",
        "The clip list is empty — there's nothing to subtitle",
    )
}

pub fn no_transcript(l: Lang) -> String {
    tr(
        l,
        "Нет транскрипта — перезапустите распознавание речи",
        "There's no transcript — run speech recognition again",
    )
}

pub fn transcript_corrupt(l: Lang) -> String {
    tr(
        l,
        "Транскрипт повреждён — перезапустите распознавание речи",
        "The transcript is damaged — run speech recognition again",
    )
}

pub fn dir_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось создать папку субтитров",
        "Couldn't create the subtitles folder",
    )
}

pub fn clips_mismatch(l: Lang) -> String {
    tr(
        l,
        "Клипы не совпадают с транскриптом — перезапустите выбор моментов",
        "The clips don't match the transcript — run moment picking again",
    )
}

pub fn write_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось записать субтитры",
        "Couldn't write the subtitles",
    )
}
