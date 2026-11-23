//! Параметры этапа `facetrack` — одна структура для калибровки (этап 12).

/// Извлечение кадров и поиск склеек.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractParams {
    /// Частота кадров для детекции лиц, к/с.
    pub fps: f64,
    /// Ширина кадра для детекции, px (высота — по пропорциям, чётная).
    pub width: u32,
    /// Качество JPEG (`-q:v`, 2 — лучшее, 31 — худшее).
    pub jpeg_q: u32,
    /// Ширина уменьшенной копии для поиска склеек, px.
    pub scene_width: u32,
    /// Порог `scdet` (0–100): выше — склейка.
    pub scene_threshold: f64,
    /// Склейки ближе этого друг к другу (и к краям клипа) сливаются, с.
    pub min_scene_sec: f64,
    /// Сколько клипов извлекать одновременно.
    pub parallel: usize,
}

impl Default for ExtractParams {
    fn default() -> Self {
        Self {
            fps: 5.0,
            width: 320,
            jpeg_q: 4,
            scene_width: 160,
            scene_threshold: 10.0,
            min_scene_sec: 0.5,
            parallel: 3,
        }
    }
}
