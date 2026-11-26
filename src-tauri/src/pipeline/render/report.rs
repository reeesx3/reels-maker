//! `out/render.json` — отчёт этапа (пишется последним, атомарно). Этапы 7 и 9 читают
//! статусы клипов отсюда (`clips.json` рендер не меняет).

use serde::{Deserialize, Serialize};

use super::encoder::Encoder;
use super::loudness::LoudnessReport;
use crate::pipeline::facetrack::model::ClipCrop;
use crate::pipeline::probe::Hdr;

pub const OUT_DIR: &str = "out";
pub const REPORT_FILE: &str = "render.json";
pub const REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipStatus {
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipReport {
    pub id: String,
    pub status: ClipStatus,
    /// `"out/c01.mp4"` относительно папки задачи.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub file: Option<String>,
    /// Кто реально дал файл.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub encoder: Option<Encoder>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub height: Option<u32>,
    /// Дробью: `"30000/1001"`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fps: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub duration_sec: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub size_bytes: Option<u64>,
    /// Средний битрейт файла, бит/с.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bitrate: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub loudness: Option<LoudnessReport>,
    /// HDR исходника (`null` — SDR).
    #[serde(default)]
    pub hdr: Option<Hdr>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tonemapped: Option<bool>,
    /// Кадрирование: центр, трек лица или размытый фон (этап 8; у старых отчётов нет).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crop: Option<ClipCrop>,
    /// Время рендера клипа, включая замер громкости.
    pub ms: u64,
    /// По-русски; подробности — в `job.log`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
    /// `rev` клипа (`clips.json`), из которой сделан ролик (этап 9; нет — 0).
    #[serde(skip_serializing_if = "is_zero", default)]
    pub rev: u32,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

impl ClipReport {
    pub fn error(id: &str, message: impl Into<String>, ms: u64) -> Self {
        Self {
            rev: 0,
            id: id.to_owned(),
            status: ClipStatus::Error,
            file: None,
            encoder: None,
            width: None,
            height: None,
            fps: None,
            duration_sec: None,
            size_bytes: None,
            bitrate: None,
            loudness: None,
            hdr: None,
            tonemapped: None,
            crop: None,
            ms,
            error: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderReport {
    pub schema_version: u32,
    pub created_at: u64,
    /// Выбранный по `hw` (или `REELS_RENDER_ENCODER`).
    pub encoder: Encoder,
    /// Размер пула.
    pub parallel: usize,
    /// По-русски, для UI.
    pub warnings: Vec<String>,
    pub clips: Vec<ClipReport>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::render::loudness::LoudnessMode;

    #[test]
    fn json_shape_matches_contract() {
        let done = ClipReport {
            rev: 0,
            id: "c01".into(),
            status: ClipStatus::Done,
            file: Some("out/c01.mp4".into()),
            encoder: Some(Encoder::Amf),
            width: Some(1080),
            height: Some(1920),
            fps: Some("30000/1001".into()),
            duration_sec: Some(22.62),
            size_bytes: Some(8_400_000),
            bitrate: Some(2_970_000),
            loudness: Some(LoudnessReport {
                mode: LoudnessMode::Dynamic,
                input_i: Some(-25.2),
                output_i: Some(-14.3),
                true_peak: Some(-2.0),
            }),
            hdr: None,
            tonemapped: Some(false),
            crop: Some(ClipCrop::Track),
            ms: 7400,
            error: None,
        };
        let r = RenderReport {
            schema_version: REPORT_SCHEMA_VERSION,
            created_at: 1,
            encoder: Encoder::Amf,
            parallel: 3,
            warnings: vec!["Часть роликов сделана на libx264".into()],
            clips: vec![
                done,
                ClipReport::error("c02", "Ролик получился без звука", 1200),
            ],
        };
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(
            json,
            r#"{"schemaVersion":1,"createdAt":1,"encoder":"h264_amf","parallel":3,"warnings":["Часть роликов сделана на libx264"],"clips":[{"id":"c01","status":"done","file":"out/c01.mp4","encoder":"h264_amf","width":1080,"height":1920,"fps":"30000/1001","durationSec":22.62,"sizeBytes":8400000,"bitrate":2970000,"loudness":{"mode":"dynamic","inputI":-25.2,"outputI":-14.3,"truePeak":-2.0},"hdr":null,"tonemapped":false,"crop":"track","ms":7400},{"id":"c02","status":"error","hdr":null,"ms":1200,"error":"Ролик получился без звука"}]}"#
        );
        let back: RenderReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
    }
}
