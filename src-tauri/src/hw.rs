//! Сведения о железе и ОС.
//!
//! TODO(этап 1): добавить GPU/энкодеры, наличие ffmpeg/whisper и т. п.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HwInfo {
    pub os: &'static str,
    pub arch: &'static str,
}

impl HwInfo {
    pub fn detect() -> Self {
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }
}
