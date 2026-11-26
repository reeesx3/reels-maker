//! Файлы этапа `facetrack` (контракты — `claude/project-context.md`).

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;
/// Сводка этапа: `track/index.json` (пишется последним).
pub const INDEX_FILE: &str = "index.json";

/// Рамка лица в долях кадра 0–1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FaceBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub score: f64,
}

impl FaceBox {
    pub fn cx(&self) -> f64 {
        self.x + self.w / 2.0
    }

    pub fn cy(&self) -> f64 {
        self.y + self.h / 2.0
    }
}

/// Рамки лиц одного кадра детекции.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceFrame {
    /// Время от начала клипа, с.
    pub t: f64,
    pub faces: Vec<FaceBox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delegate {
    Gpu,
    Cpu,
}

/// `track/<clipId>.faces.json` — сырые рамки (выход этапа).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FacesFile {
    pub schema_version: u32,
    pub clip_id: String,
    /// Размер кадра детекции.
    pub frame_w: u32,
    pub frame_h: u32,
    /// Кадр рендера (после поворота и квадратного пикселя).
    pub src_w: u32,
    pub src_h: u32,
    pub model: String,
    pub delegate: Delegate,
    /// Склейки, с от начала клипа.
    pub cuts: Vec<f64>,
    pub frames: Vec<FaceFrame>,
    /// Начало клипа на шкале видео, от которого считаются `t` и `cuts`, и длина участка с
    /// кадрами (этап 9; у старых файлов нет — исходные границы клипа).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub len: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackMode {
    Track,
    Blur,
}

/// Ключевой кадр кропа.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    /// Время от начала клипа, с.
    pub t: f64,
    /// Левый край кропа в пикселях кадра `srcW×srcH`.
    pub x: f64,
}

/// `track/<clipId>.json` — трек кропа (выход этапа, читает рендер).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackFile {
    pub schema_version: u32,
    pub clip_id: String,
    pub src_w: u32,
    pub src_h: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub mode: TrackMode,
    /// Пусто при `blur`.
    pub keyframes: Vec<Keyframe>,
    /// Доля времени клипа с найденным главным лицом, 0–1.
    pub face_share: f64,
    pub cuts: Vec<f64>,
    /// Начало клипа на шкале видео, от которого считается `t` (этап 9; у старых файлов нет —
    /// исходное начало клипа).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
}

/// Как кадрируется клип.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipCrop {
    Center,
    Track,
    Blur,
}

/// Запись клипа в `track/index.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexClip {
    pub clip_id: String,
    pub mode: ClipCrop,
    /// Почему центр (по-русски, для `job.log` и предупреждения): исходник уже 9:16,
    /// нет ответа детектора и т. п.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `track/index.json` — сводка этапа (пишется последним).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexFile {
    pub schema_version: u32,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<Delegate>,
    /// Детектор не ответил или упал (по-русски): клипы без трека — по центру.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub clips: Vec<IndexClip>,
}
