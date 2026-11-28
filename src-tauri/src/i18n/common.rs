//! Общие тексты: открытие файлов и ссылок, «О программе», ключи API, запрос питания.

use super::{Lang, tr};

// Открыть файл / папку / ссылку.

pub fn open_not_allowed(l: Lang) -> String {
    tr(
        l,
        "Открывать можно только ролики и папки программы",
        "Only clips and the app's folders can be opened",
    )
}

pub fn path_not_found(l: Lang) -> String {
    tr(
        l,
        "Файл или папка не найдены",
        "The file or folder wasn't found",
    )
}

pub fn url_not_allowed(l: Lang) -> String {
    tr(l, "Эту ссылку открыть нельзя", "This link can't be opened")
}

pub fn open_failed(l: Lang, what: &str, code: usize) -> String {
    match l {
        Lang::Ru => format!("Не удалось открыть {what} (код {code})"),
        Lang::En => format!("Couldn't open {what} (code {code})"),
    }
}

pub fn reveal_not_found(l: Lang, path: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось найти {path}"),
        Lang::En => format!("Couldn't find {path}"),
    }
}

pub fn explorer_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось открыть Проводник: {e}"),
        Lang::En => format!("Couldn't open File Explorer: {e}"),
    }
}

#[cfg_attr(windows, allow(dead_code))] // только не-Windows сборки
pub fn windows_only(l: Lang) -> String {
    tr(l, "Только для Windows", "Windows only")
}

// Запрос питания (виден в `powercfg /requests`).

pub fn power_reason(l: Lang) -> String {
    tr(
        l,
        "Reels Maker обрабатывает видео",
        "Reels Maker is processing a video",
    )
}

// «О программе».

pub fn license_title(l: Lang, file: &str) -> String {
    let (ru, en) = match file {
        "NOTICE.txt" => ("Сторонние программы", "Third-party software"),
        "GPL-3.0.txt" => ("GNU GPL версии 3 (FFmpeg)", "GNU GPL version 3 (FFmpeg)"),
        "GPL-2.0.txt" => ("GNU GPL версии 2 (x264)", "GNU GPL version 2 (x264)"),
        "Montserrat-OFL.txt" => (
            "SIL OFL 1.1 (шрифт Montserrat)",
            "SIL OFL 1.1 (Montserrat font)",
        ),
        "Inter-OFL.txt" => ("SIL OFL 1.1 (шрифт Inter)", "SIL OFL 1.1 (Inter font)"),
        "whisper.cpp-MIT.txt" => ("MIT (whisper.cpp)", "MIT (whisper.cpp)"),
        "silero-vad-MIT.txt" => ("MIT (Silero VAD)", "MIT (Silero VAD)"),
        "MediaPipe-Apache-2.0.txt" => ("Apache 2.0 (MediaPipe)", "Apache 2.0 (MediaPipe)"),
        other => (other, other),
    };
    tr(l, ru, en)
}

pub fn font_name(l: Lang, name: &str) -> String {
    match l {
        Lang::Ru => format!("Шрифт {name}"),
        Lang::En => format!("{name} font"),
    }
}

pub fn font_file(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => format!("файл fonts\\{file}"),
        Lang::En => format!("file fonts\\{file}"),
    }
}

pub fn x264_name(l: Lang) -> String {
    tr(l, "x264 (в составе FFmpeg)", "x264 (part of FFmpeg)")
}

pub fn x264_version(l: Lang) -> String {
    tr(
        l,
        "версия закреплена в скриптах сборки BtbN",
        "version pinned in the BtbN build scripts",
    )
}

pub fn x264_build(l: Lang) -> String {
    tr(l, "статически внутри avcodec", "statically inside avcodec")
}

pub fn whisper_build(l: Lang) -> String {
    tr(
        l,
        "собран из исходников: Vulkan + CPU",
        "built from source: Vulkan + CPU",
    )
}

pub fn revision(l: Lang, rev: &str) -> String {
    match l {
        Lang::Ru => format!("ревизия {rev}"),
        Lang::En => format!("revision {rev}"),
    }
}

pub fn vad_build(l: Lang) -> String {
    tr(
        l,
        "модель ggml из ggml-org/whisper-vad",
        "ggml model from ggml-org/whisper-vad",
    )
}

pub fn mediapipe_build(l: Lang) -> String {
    tr(
        l,
        "WASM и модель внутри программы (без сети)",
        "WASM and model inside the app (no network)",
    )
}

pub fn licenses_missing(l: Lang, dir: &str, files: &str) -> String {
    match l {
        Lang::Ru => format!("не найдены файлы лицензий в {dir}: {files}"),
        Lang::En => format!("license files not found in {dir}: {files}"),
    }
}

// Ключи API.

pub fn key_store(l: Lang, detail: &str) -> String {
    match l {
        Lang::Ru => format!("Хранилище ключей Windows: {detail}"),
        Lang::En => format!("Windows key storage: {detail}"),
    }
}

pub fn key_enter(l: Lang) -> String {
    tr(l, "Введите ключ", "Enter the key")
}

pub fn key_bad_chars(l: Lang) -> String {
    tr(
        l,
        "В ключе есть пробелы или недопустимые символы — скопируйте его целиком ещё раз",
        "The key has spaces or invalid characters — copy the whole key again",
    )
}

pub fn key_bad_length(l: Lang) -> String {
    tr(
        l,
        "Ключ слишком короткий или длинный — скопируйте его целиком ещё раз",
        "The key is too short or too long — copy the whole key again",
    )
}

pub fn no_subtitles(l: Lang) -> String {
    tr(l, "Без субтитров", "No subtitles")
}

pub fn clip_not_in_job(l: Lang, clip_id: &str) -> String {
    match l {
        Lang::Ru => format!("Клипа {clip_id} нет в задаче"),
        Lang::En => format!("Clip {clip_id} isn't in this job"),
    }
}
