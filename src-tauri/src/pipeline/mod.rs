//! Стадии пайплайна обработки видео. Пока пустые модули.

/// Чтение метаданных исходника (ffprobe).
pub mod probe {}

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
