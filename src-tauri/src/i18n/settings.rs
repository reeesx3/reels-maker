//! Настройки: отказы `set_settings`, проверка папки роликов.

use super::Lang;

pub fn unknown_setting(l: Lang, name: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестная настройка «{name}»"),
        Lang::En => format!("Unknown setting \"{name}\""),
    }
}

pub fn bad_value(l: Lang, name: &str) -> String {
    match l {
        Lang::Ru => format!("Неверное значение настройки «{name}»"),
        Lang::En => format!("Invalid value for setting \"{name}\""),
    }
}

pub fn invalid_ui_language(l: Lang, v: &str) -> String {
    match l {
        Lang::Ru => {
            format!("Язык интерфейса «{v}» не поддерживается — доступны русский и английский")
        }
        Lang::En => {
            format!("Interface language \"{v}\" is not supported — choose Russian or English")
        }
    }
}

pub fn invalid_mode(l: Lang, v: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестный режим распознавания «{v}»"),
        Lang::En => format!("Unknown speech recognition mode \"{v}\""),
    }
}

pub fn unknown_model(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестная модель распознавания «{id}»"),
        Lang::En => format!("Unknown speech recognition model \"{id}\""),
    }
}

pub fn turbo_needs_key(l: Lang) -> String {
    super::tr(
        l,
        "Для режима «Турбо» нужен ключ Groq — добавьте его в разделе «Ключи AI»",
        "Turbo mode needs a Groq key — add it under \"AI keys\"",
    )
}

pub fn turbo_needs_consent(l: Lang) -> String {
    super::tr(
        l,
        "Подтвердите, что аудио будет отправляться в Groq, — без этого «Турбо» не включается",
        "Confirm that audio will be sent to Groq — Turbo can't be turned on without it",
    )
}

pub fn invalid_video_language(l: Lang, code: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестный язык видео «{code}»"),
        Lang::En => format!("Unknown video language \"{code}\""),
    }
}

pub fn clip_count_range(l: Lang, min: u32, max: u32) -> String {
    match l {
        Lang::Ru => format!("Роликов можно сделать от {min} до {max}"),
        Lang::En => format!("The number of clips must be from {min} to {max}"),
    }
}

pub fn unknown_style(l: Lang, s: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестный стиль субтитров «{s}»"),
        Lang::En => format!("Unknown subtitle style \"{s}\""),
    }
}

pub fn invalid_crop(l: Lang, v: &str) -> String {
    match l {
        Lang::Ru => format!("Неизвестный режим кадра «{v}»"),
        Lang::En => format!("Unknown framing mode \"{v}\""),
    }
}

pub fn save_failed(l: Lang, err: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось сохранить настройки: {err}"),
        Lang::En => format!("Couldn't save settings: {err}"),
    }
}

// Папка роликов.

pub fn folder_empty(l: Lang) -> String {
    super::tr(l, "Выберите папку", "Choose a folder")
}

pub fn folder_missing(l: Lang) -> String {
    super::tr(
        l,
        "Такой папки нет — выберите существующую",
        "This folder doesn't exist — choose an existing one",
    )
}

pub fn folder_not_dir(l: Lang) -> String {
    super::tr(l, "Это не папка", "This is not a folder")
}

pub fn folder_not_writable(l: Lang) -> String {
    super::tr(
        l,
        "В эту папку нельзя записывать — выберите другую",
        "Can't write to this folder — choose another one",
    )
}

pub fn folder_inside_app(l: Lang) -> String {
    super::tr(
        l,
        "Это папка данных программы — выберите другую, например в «Видео» или «Документах»",
        "This is the app's data folder — choose another one, for example in Videos or Documents",
    )
}

pub fn folder_drive_root(l: Lang) -> String {
    super::tr(
        l,
        "Корень диска не подходит — выберите или создайте папку",
        "A drive root can't be used — choose or create a folder",
    )
}

pub fn folder_too_long(l: Lang, max: usize) -> String {
    match l {
        Lang::Ru => format!(
            "Слишком длинный путь — нужно не больше {max} символов, иначе имена роликов не поместятся"
        ),
        Lang::En => {
            format!("The path is too long — keep it under {max} characters so clip names fit")
        }
    }
}

pub fn folder_unavailable(l: Lang) -> String {
    super::tr(
        l,
        "Папка роликов не определена — выберите её в настройках",
        "The clips folder isn't set — choose it in Settings",
    )
}

pub fn folder_create_failed(l: Lang, err: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось создать папку роликов: {err}"),
        Lang::En => format!("Couldn't create the clips folder: {err}"),
    }
}
