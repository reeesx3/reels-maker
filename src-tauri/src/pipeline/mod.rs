//! Стадии пайплайна обработки видео. Реализованы probe, audio, transcribe, highlights и
//! subtitles; остальные этапы — заглушки в `jobs::stages`.

/// Чтение метаданных исходника (ffprobe) → `source.json`.
pub mod probe;

/// Прогресс ffmpeg (`-progress pipe:1`) и ETA.
pub mod progress;

/// Извлечение аудиодорожки → audio.wav.
pub mod audio;

/// Распознавание речи → transcript.json.
pub mod transcribe;

/// Поиск ярких моментов → clips.json.
pub mod highlights;

/// Слежение за лицом: кадры и склейки → рамки лиц (WebView) → track/<clipId>.json.
pub mod facetrack;

/// Генерация субтитров → subs/<clipId>.ass.
pub mod subtitles;

/// Рендер вертикальных роликов 9:16 → out/<clipId>.mp4 + out/render.json.
pub mod render;
