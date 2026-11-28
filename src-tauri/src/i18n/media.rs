//! Этапы `probe` и `audio`: исходник и звук.

use super::{Lang, tr};

pub fn reading_metadata(l: Lang) -> String {
    tr(l, "Чтение метаданных", "Reading metadata")
}

pub fn save_video_info_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось сохранить сведения о видео",
        "Couldn't save the video information",
    )
}

pub fn not_a_video(l: Lang) -> String {
    tr(
        l,
        "Файл не похож на видео или повреждён",
        "The file doesn't look like a video or is damaged",
    )
}

pub fn no_video_track(l: Lang) -> String {
    tr(
        l,
        "В файле нет видеодорожки — это не видео",
        "The file has no video track — it isn't a video",
    )
}

pub fn read_video_info_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось прочитать сведения о видео",
        "Couldn't read the video information",
    )
}

pub fn no_audio(l: Lang) -> String {
    tr(
        l,
        "В видео нет звука — нечего распознавать",
        "The video has no sound — there's nothing to recognize",
    )
}

pub fn too_short(l: Lang, min_sec: f64) -> String {
    match l {
        Lang::Ru => format!("Видео короче {min_sec} с — из него не сделать ролик"),
        Lang::En => format!("The video is shorter than {min_sec} s — no clip can be made from it"),
    }
}

pub fn audio_incomplete(l: Lang) -> String {
    tr(
        l,
        "Не удалось извлечь звук целиком",
        "Couldn't extract the whole audio",
    )
}

pub fn no_video_info(l: Lang) -> String {
    tr(
        l,
        "Нет сведений о видео — перезапустите обработку",
        "Video information is missing — restart processing",
    )
}

pub fn disk_full(l: Lang, drive: &str, need: &str, free: &str) -> String {
    match l {
        Lang::Ru => format!("Не хватает места на диске {drive} — нужно {need}, свободно {free}"),
        Lang::En => format!("Not enough space on drive {drive} — {need} needed, {free} free"),
    }
}

pub fn save_audio_failed(l: Lang) -> String {
    tr(l, "Не удалось сохранить звук", "Couldn't save the audio")
}
