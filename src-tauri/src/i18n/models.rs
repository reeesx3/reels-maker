//! Модели распознавания: ошибки загрузки и импорта, прогресс скачивания.

use super::{Lang, tr};

/// Мегабайты как в Проводнике: `465 МБ` / `465 MB`.
pub fn mb(l: Lang, mib: u64) -> String {
    match l {
        Lang::Ru => format!("{mib} МБ"),
        Lang::En => format!("{mib} MB"),
    }
}

pub fn unknown_model(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестная модель {id}"),
        Lang::En => format!("Unknown model {id}"),
    }
}

pub fn download_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось скачать модель распознавания речи — проверьте подключение к интернету",
        "Couldn't download the speech recognition model — check your internet connection",
    )
}

pub fn corrupt(l: Lang) -> String {
    tr(
        l,
        "Скачанная модель повреждена — попробуйте ещё раз или укажите файл модели",
        "The downloaded model is damaged — try again or choose the model file",
    )
}

pub fn disk_full(l: Lang, drive: &str, need: &str, free: &str) -> String {
    match l {
        Lang::Ru => {
            format!("Не хватает места на диске {drive}: для модели нужно {need}, свободно {free}")
        }
        Lang::En => {
            format!("Not enough space on drive {drive}: the model needs {need}, {free} free")
        }
    }
}

pub fn wrong_file(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => format!("Это не файл модели {id}"),
        Lang::En => format!("This isn't the {id} model file"),
    }
}

pub fn io(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Ошибка работы с файлом модели: {e}"),
        Lang::En => format!("Model file error: {e}"),
    }
}

pub fn cancelled(l: Lang) -> String {
    tr(l, "Отменено", "Cancelled")
}

// Прогресс этапа распознавания.

pub fn waiting_other_download(l: Lang) -> String {
    tr(
        l,
        "Ожидание другой загрузки модели",
        "Waiting for another model download",
    )
}

pub fn downloading(l: Lang, id: &str, done: &str, total: &str) -> String {
    match l {
        Lang::Ru => format!("Скачивание модели {id} — {done} из {total}"),
        Lang::En => format!("Downloading the {id} model — {done} of {total}"),
    }
}

pub fn verifying(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => format!("Проверка модели {id}"),
        Lang::En => format!("Checking the {id} model"),
    }
}

pub fn in_use(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Модель {id} нужна идущей обработке — отмените её на экране обработки или дождитесь окончания"
        ),
        Lang::En => format!(
            "The {id} model is needed by the running job — cancel it on the processing screen or wait until it finishes"
        ),
    }
}

pub fn downloading_now(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => format!("Модель {id} сейчас скачивается — сначала отмените загрузку"),
        Lang::En => format!("The {id} model is downloading — cancel the download first"),
    }
}
