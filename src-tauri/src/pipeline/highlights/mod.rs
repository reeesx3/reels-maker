//! Этап `highlights`: `transcript.json` → выбор моментов (Gemini → Groq → эвристика) →
//! `clips.json`.

// TODO(этап 4): убрать, когда оркестратор начнёт пользоваться модулями.
#![allow(dead_code)]

pub mod boundaries;
pub mod chunk;
pub mod params;
pub mod prompt;
pub mod schema;
