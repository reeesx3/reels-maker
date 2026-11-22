//! Этап `render`: `clips.json` + `source.json` + `subs/<clipId>.ass` → `out/<clipId>.mp4`
//! (1080×1920 H.264 High, AAC 48 кГц стерео, −14 LUFS) и отчёт `out/render.json`.

pub mod args;
pub mod encoder;
pub mod fallback;
pub mod graph;
pub mod loudness;
pub mod params;
pub mod pool;
pub mod verify;
