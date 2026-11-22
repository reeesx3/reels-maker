//! Все числа субтитров в одном месте: холст, безопасная зона, разбивка на строки, время,
//! «прыжок». Калибровка — этап 12.

/// Прямоугольник на холсте ASS (px), края включительно.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn center_x(&self) -> f64 {
        (self.x0 + self.x1) / 2.0
    }
}

/// Параметры генератора субтитров.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleParams {
    // --- Холст и позиция ---
    /// `PlayResX` × `PlayResY`.
    pub play_res: (u32, u32),
    /// Безопасная зона для текста вместе с обводкой, тенью, плашкой и пиком «прыжка».
    /// Консервативное объединение гайдов: Meta Reels (сверху 269, снизу 672, по бокам 65 px)
    /// и YouTube Shorts (сверху 288, снизу 672, слева 48, справа 192 px) на кадре 1080×1920.
    pub safe: Rect,
    /// Центр строки по вертикали (~60 % высоты кадра).
    pub center_y: f64,
    /// Запас к ширине слов по метрикам TTF (шейпинг HarfBuzz, округления растеризации).
    pub width_margin: f64,

    // --- Разбивка на строки ---
    pub max_words: usize,
    /// Пауза перед словом (с) — обязательный разрыв строки.
    pub pause_break: f64,
    /// Строка из 2+ слов не длиннее (от начала первого до конца последнего слова), с.
    pub max_line_sec: f64,
    /// Стоимость строки в динамическом программировании разбивки: база (меньше строк —
    /// лучше) и надбавки за число слов (1, 2, 3, 4).
    pub line_cost: f64,
    pub words_cost: [f64; 4],
    /// Строка из одного слова в конце предложения («сирота») — дополнительный штраф.
    pub orphan_cost: f64,
    /// Разрыв сразу после запятой (точки с запятой, двоеточия, тире) — бонус.
    pub comma_bonus: f64,
    /// Запятая внутри строки (а не на её конце) — штраф.
    pub inner_comma_cost: f64,

    // --- Время ---
    /// Строка держится после конца последнего слова, с.
    pub hold_sec: f64,
    /// Зазор до следующей строки меньше этого — строка тянется до неё (без мигания), с.
    pub bridge_sec: f64,

    // --- «Прыжок» активного слова («Классика») ---
    /// Пиковый масштаб.
    pub bounce_peak: f64,
    /// Рост до пика и возврат к 100 %, мс от начала подсветки слова.
    pub bounce_up_ms: u32,
    pub bounce_end_ms: u32,
}

impl Default for SubtitleParams {
    fn default() -> Self {
        Self {
            play_res: (1080, 1920),
            safe: Rect {
                x0: 192.0,
                y0: 288.0,
                x1: 888.0,
                y1: 1248.0,
            },
            center_y: 1150.0,
            width_margin: 0.03,
            max_words: 4,
            pause_break: 0.35,
            max_line_sec: 2.5,
            line_cost: 2.0,
            words_cost: [0.0, 0.3, 0.0, 0.4],
            orphan_cost: 3.0,
            comma_bonus: 0.8,
            inner_comma_cost: 0.5,
            hold_sec: 0.25,
            bridge_sec: 0.30,
            bounce_peak: 1.12,
            bounce_up_ms: 40,
            bounce_end_ms: 100,
        }
    }
}
