//! Задачи: названия этапов, ошибки команд задач, состояние исходника, итог экспорта.

use super::{Lang, tr};
use crate::jobs::model::Stage;

/// Название этапа для сообщений пользователю.
pub fn stage_label(l: Lang, s: Stage) -> &'static str {
    match (l, s) {
        (Lang::Ru, Stage::Probe) => "Анализ видео",
        (Lang::Ru, Stage::Audio) => "Извлечение звука",
        (Lang::Ru, Stage::Transcribe) => "Распознавание речи",
        (Lang::Ru, Stage::Highlights) => "Выбор лучших моментов",
        (Lang::Ru, Stage::Facetrack) => "Кадрирование",
        (Lang::Ru, Stage::Subtitles) => "Субтитры",
        (Lang::Ru, Stage::Render) => "Создание роликов",
        (Lang::En, Stage::Probe) => "Analyzing video",
        (Lang::En, Stage::Audio) => "Extracting audio",
        (Lang::En, Stage::Transcribe) => "Speech recognition",
        (Lang::En, Stage::Highlights) => "Picking the best moments",
        (Lang::En, Stage::Facetrack) => "Framing",
        (Lang::En, Stage::Subtitles) => "Subtitles",
        (Lang::En, Stage::Render) => "Making clips",
    }
}

pub fn stage_failed_see_log(l: Lang, s: Stage) -> String {
    let n = stage_label(l, s);
    match l {
        Lang::Ru => format!("Не удалось выполнить этап «{n}». Подробности — в job.log"),
        Lang::En => format!("The \"{n}\" step failed. Details are in job.log"),
    }
}

pub fn stage_failed(l: Lang, s: Stage) -> String {
    let n = stage_label(l, s);
    match l {
        Lang::Ru => format!("Не удалось выполнить этап «{n}»"),
        Lang::En => format!("The \"{n}\" step failed"),
    }
}

pub fn program_missing(l: Lang, program: &str) -> String {
    match l {
        Lang::Ru => format!("Не найден {program} — переустановите приложение"),
        Lang::En => format!("{program} is missing — reinstall the app"),
    }
}

#[cfg(test)]
pub fn stub_failure(l: Lang, s: Stage) -> String {
    let n = stage_label(l, s);
    match l {
        Lang::Ru => format!("Тестовый сбой этапа «{n}» (REELS_STUB_FAIL)"),
        Lang::En => format!("Test failure of the \"{n}\" step (REELS_STUB_FAIL)"),
    }
}

// Опции задачи.

pub fn clip_count_1_10(l: Lang) -> String {
    tr(
        l,
        "Роликов можно сделать от 1 до 10",
        "The number of clips must be from 1 to 10",
    )
}

pub fn bad_clip_length(l: Lang) -> String {
    tr(l, "Неверная длина роликов", "Invalid clip length")
}

// Команды задач.

pub fn job_not_found(l: Lang) -> String {
    tr(l, "Задача не найдена", "Job not found")
}

pub fn still_processing(l: Lang) -> String {
    tr(
        l,
        "Задача ещё обрабатывается — дождитесь окончания",
        "The job is still being processed — wait until it finishes",
    )
}

pub fn edit_while_processing(l: Lang) -> String {
    tr(
        l,
        "Задача ещё обрабатывается — править ролики можно после окончания",
        "The job is still being processed — you can edit clips when it finishes",
    )
}

pub fn copy_unavailable(l: Lang) -> String {
    tr(l, "Копирование недоступно", "Copying is unavailable")
}

pub fn rerender_unavailable(l: Lang) -> String {
    tr(
        l,
        "Перерендер клипов недоступен",
        "Re-rendering clips is unavailable",
    )
}

pub fn no_clips_list(l: Lang) -> String {
    tr(
        l,
        "Нет списка клипов — сначала нужно выбрать моменты",
        "There is no clip list yet — moments have to be picked first",
    )
}

pub fn clips_list_corrupt(l: Lang) -> String {
    tr(
        l,
        "Список клипов повреждён — перезапустите выбор моментов",
        "The clip list is damaged — run moment picking again",
    )
}

pub fn edit_save_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось сохранить правку: {e}"),
        Lang::En => format!("Couldn't save the edit: {e}"),
    }
}

pub fn delete_while_running(l: Lang) -> String {
    tr(
        l,
        "Нельзя удалить задачу во время обработки — сначала отмените её",
        "A job can't be deleted while it's being processed — cancel it first",
    )
}

pub fn rerender_running(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => format!("Обновляются ролики «{file}» — дождитесь окончания или отмените"),
        Lang::En => format!("Clips of \"{file}\" are being updated — wait or cancel"),
    }
}

pub fn rerender_running_wait(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => format!("Обновляются ролики «{file}» — дождитесь окончания"),
        Lang::En => format!("Clips of \"{file}\" are being updated — wait until it finishes"),
    }
}

pub fn this_job_running(l: Lang) -> String {
    tr(
        l,
        "Эта задача уже обрабатывается",
        "This job is already being processed",
    )
}

pub fn other_job_running(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => format!("Уже идёт обработка «{file}»"),
        Lang::En => format!("\"{file}\" is already being processed"),
    }
}

pub fn apply_while_pipeline(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => {
            format!("Идёт обработка «{file}» — применить правку можно, когда она закончится")
        }
        Lang::En => {
            format!("\"{file}\" is being processed — the edit can be applied when it finishes")
        }
    }
}

pub fn copying_to_folder(l: Lang) -> String {
    tr(l, "Копирование в папку", "Copying to the folder")
}

pub fn clip_ready_not_copied(l: Lang, why: &str) -> String {
    match l {
        Lang::Ru => format!("Ролик готов, но не скопирован в папку: {why}"),
        Lang::En => format!("The clip is ready but wasn't copied to the folder: {why}"),
    }
}

pub fn copy_failed_see_log(l: Lang) -> String {
    tr(
        l,
        "Не удалось скопировать ролики в папку. Подробности — в job.log",
        "Couldn't copy the clips to the folder. Details are in job.log",
    )
}

// Хранилище задач (ошибки команд).

pub fn file_not_found(l: Lang, path: &str) -> String {
    match l {
        Lang::Ru => format!("Файл не найден: {path}"),
        Lang::En => format!("File not found: {path}"),
    }
}

pub fn jobs_dir_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось создать папку задач: {e}"),
        Lang::En => format!("Couldn't create the jobs folder: {e}"),
    }
}

pub fn job_dir_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось создать папку задачи: {e}"),
        Lang::En => format!("Couldn't create the job folder: {e}"),
    }
}

pub fn job_state_write_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось записать состояние задачи: {e}"),
        Lang::En => format!("Couldn't write the job state: {e}"),
    }
}

pub fn job_dir_name_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось подобрать имя папки задачи",
        "Couldn't pick a name for the job folder",
    )
}

pub fn job_state_corrupt(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Файл состояния задачи повреждён: {e}"),
        Lang::En => format!("The job state file is damaged: {e}"),
    }
}

pub fn job_delete_failed(l: Lang, e: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось удалить задачу: {e}"),
        Lang::En => format!("Couldn't delete the job: {e}"),
    }
}

// Исходник.

pub fn source_changed(l: Lang) -> String {
    tr(
        l,
        "Исходный файл изменился после создания задачи — обработайте его заново",
        "The source file changed after the job was created — process it again",
    )
}

pub fn source_missing(l: Lang, path: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Исходный файл не найден: {path}. Если он на флешке или сетевом диске — подключите его и нажмите «Повторить»"
        ),
        Lang::En => format!(
            "Source file not found: {path}. If it's on a USB drive or a network drive, connect it and click \"Retry\""
        ),
    }
}

pub fn edit_source_changed(l: Lang, path: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Исходный файл {path} изменился — править ролики этой задачи нельзя. Обработайте видео заново."
        ),
        Lang::En => format!(
            "The source file {path} has changed — clips of this job can't be edited. Process the video again."
        ),
    }
}

pub fn edit_source_missing(l: Lang, path: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Для правки нужен исходный файл: {path} — он перемещён или удалён. Верните его на место (или подключите диск)."
        ),
        Lang::En => format!(
            "Editing needs the source file: {path} — it was moved or deleted. Put it back (or connect the drive)."
        ),
    }
}

// Результаты.

pub fn clip_file_missing(l: Lang) -> String {
    tr(
        l,
        "Файл ролика не найден — повторите создание роликов",
        "The clip file is missing — make the clips again",
    )
}

pub fn clip_not_rendered(l: Lang) -> String {
    tr(l, "Ролик не создан", "The clip wasn't made")
}

pub fn job_log_missing(l: Lang) -> String {
    tr(l, "Журнал задачи не найден", "The job log wasn't found")
}
