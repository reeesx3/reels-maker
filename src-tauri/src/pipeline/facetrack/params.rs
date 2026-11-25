//! Параметры этапа `facetrack` — одна структура для калибровки (этап 12).

/// Извлечение кадров и поиск склеек.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractParams {
    /// Частота кадров для детекции лиц, к/с. 4, а не 5: бюджет времени этапа (замер на
    /// TED/TEDx в release) — медиана по 3 кадрам = 0,75 с, траектория не страдает.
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
            fps: 4.0,
            width: 320,
            jpeg_q: 4,
            scene_width: 160,
            scene_threshold: 10.0,
            min_scene_sec: 0.5,
            parallel: 3,
        }
    }
}

/// Трек кропа: отбор лиц, выбор главного лица сцены, «штатив с доводкой», режим клипа.
/// Доли «cw» — от ширины кропа.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackParams {
    /// Минимальная уверенность детектора (замер этапа 8: full-range, порог 0,7 убирает
    /// ложные лица на общих планах и почти не трогает крупные и средние).
    pub min_score: f64,
    /// Рамка слабее `min_score`, но не ниже этого, только продолжает уже начатую дорожку
    /// (у говорящего на среднем плане уверенность проседает до 0,45–0,7 на секунду).
    pub keep_score: f64,
    /// Минимальная ширина лица, доля ширины кадра.
    pub min_face_w: f64,
    /// Кадры детекции ближе этого к склейке не используются (кадр 4 к/с мог попасть на
    /// любую сторону склейки), с.
    pub cut_guard_sec: f64,
    /// Рамка продолжает дорожку, если центр сместился не больше чем на столько ширин лица…
    pub link_dist: f64,
    /// …размер изменился не больше чем во столько раз…
    pub link_size_ratio: f64,
    /// …и дорожка прерывалась не дольше, с.
    pub link_gap_sec: f64,
    /// Дорожки короче отбрасываются (мелькнувшие лица), с.
    pub min_track_sec: f64,
    /// Неподвижное лицо (фото на слайде): медианный сдвиг за кадр меньше этой доли ширины
    /// лица и медианное изменение размера меньше `static_size`, дорожка не короче
    /// `static_min_sec`. Замер на TED: фото 0–0,054 и 0, живые лица ≥ 0,10 и ≥ 0,02.
    pub static_step: f64,
    pub static_size: f64,
    pub static_min_sec: f64,
    /// Множитель веса неподвижного лица.
    pub static_weight: f64,
    /// Медиана по стольким детекциям главного лица (шум рамки).
    pub median_window: usize,
    /// Пропуск детекций короче — центр лица интерполируется, длиннее — держится, с.
    pub interp_gap_sec: f64,
    /// Начальное положение сцены — медиана центра лица за это время от первой детекции, с.
    pub scene_start_sec: f64,
    /// Мёртвая зона: кроп стоит, пока лицо ближе к его центру, доля cw.
    pub dead_zone: f64,
    /// Доводка заканчивается ближе этого, доля cw.
    pub settle: f64,
    /// Лицо дальше от центра кропа — быстрая доводка, доля cw.
    pub edge_zone: f64,
    /// Скорость доводки, cw/с.
    pub v_max: f64,
    /// Скорость, когда лицо у края, cw/с.
    pub v_fast: f64,
    /// Ускорение и торможение, cw/с².
    pub accel: f64,
    /// Частота симуляции «камеры», к/с.
    pub sim_fps: f64,
    /// Доля времени с главным лицом, ниже которой весь клип — `blur`. Замер на TED/TEDx:
    /// клипы со слайдами — 0,29, говорящий с общими планами сцены (лицо там не находится) —
    /// 0,25–0,49, говорящий крупно — 0,55–1,0. 0,5 отправил бы в `blur` почти весь TEDx.
    pub track_share: f64,
    /// Допуск упрощения ключевых кадров, px.
    pub simplify_px: f64,
}

impl Default for TrackParams {
    fn default() -> Self {
        Self {
            min_score: 0.7,
            keep_score: 0.45,
            min_face_w: 0.015,
            cut_guard_sec: 0.06,
            link_dist: 1.0,
            link_size_ratio: 1.8,
            link_gap_sec: 1.0,
            min_track_sec: 0.6,
            static_step: 0.07,
            static_size: 0.01,
            static_min_sec: 1.0,
            static_weight: 0.3,
            median_window: 3,
            interp_gap_sec: 0.5,
            scene_start_sec: 0.6,
            dead_zone: 0.15,
            settle: 0.03,
            edge_zone: 0.33,
            v_max: 0.6,
            v_fast: 1.5,
            accel: 1.5,
            sim_fps: 50.0,
            track_share: 0.35,
            simplify_px: 1.0,
        }
    }
}

/// Все параметры этапа.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FacetrackParams {
    pub extract: ExtractParams,
    pub track: TrackParams,
}
