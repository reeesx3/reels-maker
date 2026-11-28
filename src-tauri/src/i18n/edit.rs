//! Правка роликов (этап 9): отказы команд, превью, перерендер.

use super::{Lang, tr};

pub fn too_short_no(l: Lang, min: u32) -> String {
    match l {
        Lang::Ru => format!("Клип короче {min} с — так нельзя"),
        Lang::En => format!("A clip can't be shorter than {min} s"),
    }
}

pub fn too_long_no(l: Lang, max: u32) -> String {
    match l {
        Lang::Ru => format!("Клип длиннее {max} с — так нельзя"),
        Lang::En => format!("A clip can't be longer than {max} s"),
    }
}

pub fn bounds_range(l: Lang) -> String {
    tr(
        l,
        "Границы можно двигать не дальше 10 с от исходных",
        "Bounds can move no more than 10 s from the original",
    )
}

pub fn cancelled(l: Lang) -> String {
    tr(l, "Отменено", "Cancelled")
}

pub fn no_transcript(l: Lang) -> String {
    tr(
        l,
        "Нет транскрипта задачи — править клипы нельзя",
        "The job has no transcript — clips can't be edited",
    )
}

pub fn transcript_corrupt(l: Lang) -> String {
    tr(
        l,
        "Транскрипт задачи повреждён — править клипы нельзя",
        "The job transcript is damaged — clips can't be edited",
    )
}

pub fn bad_bounds(l: Lang) -> String {
    tr(l, "Неверные границы клипа", "Invalid clip bounds")
}

pub fn line_outside(l: Lang) -> String {
    tr(l, "Строка вне клипа", "The line is outside the clip")
}

pub fn pick_start_end(l: Lang) -> String {
    tr(
        l,
        "Выберите начало и конец клипа в тексте",
        "Choose the start and end of the clip in the text",
    )
}

pub fn pick_longer(l: Lang, min: u32) -> String {
    match l {
        Lang::Ru => format!("Клип короче {min} с — выберите кусок подлиннее"),
        Lang::En => format!("The clip is shorter than {min} s — choose a longer piece"),
    }
}

pub fn pick_shorter(l: Lang, max: u32) -> String {
    match l {
        Lang::Ru => format!("Клип длиннее {max} с — выберите кусок покороче"),
        Lang::En => format!("The clip is longer than {max} s — choose a shorter piece"),
    }
}

pub fn empty_word(l: Lang) -> String {
    tr(
        l,
        "Пустое слово в тексте субтитров",
        "An empty word in the subtitle text",
    )
}

pub fn word_outside(l: Lang, w: &str) -> String {
    match l {
        Lang::Ru => format!("Слово «{w}» вне клипа"),
        Lang::En => format!("The word \"{w}\" is outside the clip"),
    }
}

pub fn words_out_of_order(l: Lang) -> String {
    tr(
        l,
        "Слова субтитров идут не по порядку",
        "Subtitle words are out of order",
    )
}

pub fn edit_breaks_list(l: Lang, why: &str) -> String {
    match l {
        Lang::Ru => format!("Правка нарушает список клипов: {why}"),
        Lang::En => format!("The edit breaks the clip list: {why}"),
    }
}

pub fn transcript_empty(l: Lang) -> String {
    tr(l, "В транскрипте нет слов", "The transcript has no words")
}

pub fn bad_range(l: Lang) -> String {
    tr(l, "Неверный кусок", "Invalid range")
}

// Превью.

pub fn preview_cancelled(l: Lang) -> String {
    tr(
        l,
        "Создание превью отменено",
        "Preview creation was cancelled",
    )
}

pub fn preview_dir_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось создать папку превью: {e}"),
        Lang::En => format!("Couldn't create the preview folder: {e}"),
    }
}

pub fn preview_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось подготовить превью: {e}"),
        Lang::En => format!("Couldn't prepare the preview: {e}"),
    }
}

pub fn preview_save_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось сохранить превью: {e}"),
        Lang::En => format!("Couldn't save the preview: {e}"),
    }
}

// Перерендер (язык задачи).

pub fn clips_unreadable(l: Lang) -> String {
    tr(
        l,
        "Список клипов не читается",
        "The clip list can't be read",
    )
}

pub fn face_not_searched(l: Lang, why: &str) -> String {
    match l {
        Lang::Ru => format!("Лицо на новом куске не искалось: {why} — там кадр по центру"),
        Lang::En => format!("Faces weren't searched in the new part: {why} — it's centered there"),
    }
}

pub fn reframe_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось пересчитать кадр: {e}"),
        Lang::En => format!("Couldn't recompute the framing: {e}"),
    }
}

pub fn subs_write_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось записать субтитры: {e}"),
        Lang::En => format!("Couldn't write the subtitles: {e}"),
    }
}

pub fn rerender_test_failure(l: Lang) -> String {
    tr(
        l,
        "Тестовый сбой перерендера (REELS_RERENDER_FAIL)",
        "Test re-render failure (REELS_RERENDER_FAIL)",
    )
}

// Причины, почему лица не искались (часть предупреждения [`face_not_searched`]).

pub fn faces_disabled(l: Lang) -> String {
    tr(
        l,
        "распознавание лиц отключено (REELS_FACETRACK=off)",
        "face detection is disabled (REELS_FACETRACK=off)",
    )
}

pub fn frames_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("кадры не извлеклись ({e})"),
        Lang::En => format!("frames weren't extracted ({e})"),
    }
}

pub fn no_frames(l: Lang) -> String {
    tr(l, "нет кадров", "no frames")
}

pub fn faces_timeout(l: Lang, secs: f64) -> String {
    match l {
        Lang::Ru => format!("распознавание лиц не ответило за {secs:.0} с"),
        Lang::En => format!("face detection didn't respond in {secs:.0} s"),
    }
}

pub fn faces_interrupted(l: Lang) -> String {
    tr(
        l,
        "распознавание лиц прервано",
        "face detection was interrupted",
    )
}
