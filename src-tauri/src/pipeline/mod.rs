//! Стадии пайплайна обработки видео. Пока пустые модули.

/// Чтение метаданных исходника (ffprobe).
/// До этапа 2 вызывается только из debug-команды `probe_file`.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub mod probe;

/// Прогресс ffmpeg (`-progress pipe:1`) и ETA.
// TODO(этап 2, шаг 3): убрать allow, когда раннер задач начнёт пользоваться модулем.
#[allow(dead_code)]
pub mod progress;

/// Извлечение аудиодорожки.
pub mod audio {}

/// Распознавание речи → transcript.json.
pub mod transcribe {}

/// Поиск ярких моментов → clips.json.
pub mod highlights {}

/// Генерация субтитров.
pub mod subtitles {}

/// Рендер вертикальных роликов 9:16.
pub mod render {}
