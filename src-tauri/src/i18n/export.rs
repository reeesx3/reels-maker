//! Копирование роликов в папку пользователя (`export.json`, прогресс).

use super::{Lang, tr};

pub fn nothing_to_copy(l: Lang) -> String {
    tr(
        l,
        "Нет готовых роликов для копирования",
        "There are no finished clips to copy",
    )
}

pub fn cancelled(l: Lang) -> String {
    tr(
        l,
        "Копирование отменено — ролики остались в папке программы",
        "Copying was cancelled — the clips stayed in the app's folder",
    )
}

pub fn no_folders(l: Lang) -> String {
    tr(
        l,
        "Папка роликов и «Документы» недоступны — ролики остались в папке программы",
        "The clips folder and Documents are unavailable — the clips stayed in the app's folder",
    )
}

pub fn test_failure(l: Lang) -> String {
    tr(
        l,
        "Тестовый сбой копирования (REELS_EXPORT_FAIL)",
        "Test copy failure (REELS_EXPORT_FAIL)",
    )
}

pub fn disk_full(l: Lang, drive: &str, need: &str, free: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Не хватает места на диске {drive} — нужно {need}, свободно {free}. Ролики остались в папке программы"
        ),
        Lang::En => format!(
            "Not enough space on drive {drive} — {need} needed, {free} free. The clips stayed in the app's folder"
        ),
    }
}

pub fn path_too_long(l: Lang) -> String {
    tr(
        l,
        "Слишком длинный путь к папке роликов — ролики остались в папке программы",
        "The clips folder path is too long — the clips stayed in the app's folder",
    )
}

pub fn copying(l: Lang, k: usize, n: usize) -> String {
    match l {
        Lang::Ru => format!("Копирование в папку — {k} из {n}"),
        Lang::En => format!("Copying to the folder — {k} of {n}"),
    }
}

pub fn copy_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось скопировать ролики в папку: {e}"),
        Lang::En => format!("Couldn't copy the clips to the folder: {e}"),
    }
}

pub fn copied(l: Lang, n: usize) -> String {
    match l {
        Lang::Ru => format!("Скопировано {n} из {n}"),
        Lang::En => format!("Copied {n} of {n}"),
    }
}
