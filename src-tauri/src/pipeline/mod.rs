//! Стадии пайплайна обработки видео. Пока реализован только probe; остальные этапы —
//! заглушки в `jobs::stages`.

/// Чтение метаданных исходника (ffprobe) → `source.json`.
pub mod probe;

/// Прогресс ffmpeg (`-progress pipe:1`) и ETA.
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
