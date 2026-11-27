//! Кадрирование (слежение за лицом): прогресс, причины кадра по центру, предупреждение.

use super::{Lang, tr};

pub fn preparing(l: Lang) -> String {
    tr(l, "Подготовка", "Preparing")
}

pub fn save_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось сохранить результат кадрирования",
        "Couldn't save the framing result",
    )
}

pub fn video_already_vertical(l: Lang) -> String {
    tr(l, "Видео уже вертикальное", "The video is already vertical")
}

pub fn detector_off(l: Lang) -> String {
    tr(
        l,
        "модуль распознавания лиц отключён (REELS_FACETRACK=off)",
        "face detection is disabled (REELS_FACETRACK=off)",
    )
}

pub fn detector_closed(l: Lang) -> String {
    tr(
        l,
        "модуль распознавания лиц закрылся",
        "face detection closed",
    )
}

pub fn detector_stopped(l: Lang) -> String {
    tr(
        l,
        "модуль распознавания лиц перестал отвечать",
        "face detection stopped responding",
    )
}

pub fn detector_silent(l: Lang) -> String {
    tr(
        l,
        "модуль распознавания лиц не ответил",
        "face detection didn't respond",
    )
}

pub fn searching(l: Lang, done: u64, total: u64) -> String {
    match l {
        Lang::Ru => format!("Поиск лиц: {done} из {total} кадров"),
        Lang::En => format!("Finding faces: {done} of {total} frames"),
    }
}

pub fn preparing_frames(l: Lang) -> String {
    tr(l, "Подготовка кадров", "Preparing frames")
}

pub fn no_faces(l: Lang) -> String {
    tr(
        l,
        "Лица не найдены — кадрирование по центру",
        "No faces found — centered framing",
    )
}

pub fn done_clips(l: Lang, n: usize) -> String {
    match l {
        Lang::Ru => format!("Готово: {n} клипов"),
        Lang::En => format!("Done: {n} clips"),
    }
}

pub fn centered_warning(l: Lang, reason: &str, n: usize, total: usize) -> String {
    match l {
        Lang::Ru => format!(
            "Кадрирование по центру: не удалось найти лица — {reason} ({n} из {total} роликов)"
        ),
        Lang::En => {
            format!("Centered framing: faces couldn't be found — {reason} ({n} of {total} clips)")
        }
    }
}
