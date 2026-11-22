//! Все пороги выбора моментов в одном месте. Калибровка — этап 12.

/// Пороги и константы этапа `highlights`.
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightParams {
    // --- Строки транскрипта для LLM ---
    /// Строка не длиннее стольких слов.
    pub line_max_words: usize,
    /// Пауза после слова, после которой начинается новая строка (и граница фразы).
    pub phrase_pause: f64,
    /// Пауза для «слабой» границы (запятая / точка с запятой + пауза).
    pub weak_pause: f64,

    // --- Привязка границ ---
    /// Окно поиска начала предложения относительно выбора модели: [-3 с; +2 с].
    pub start_window: (f64, f64),
    /// Если в окне начала предложения нет, ищем его дальше назад — до стольких секунд
    /// (раньше начала фразы по паузе): модели выбирают начало строки, а строки режутся и
    /// по паузам внутри предложения (TEDx RU: 2 из 5 клипов начинались с середины фразы).
    pub start_back_extra: f64,
    /// Граница предложения без паузы (слитная речь) хуже: в превью слышен хвост соседнего
    /// слова. При выборе ближайшей границы к расстоянию до такой добавляется штраф.
    pub prefer_gap: f64,
    pub no_gap_penalty: f64,
    /// Окно поиска конца предложения: [-3 с; +4 с].
    pub end_window: (f64, f64),
    /// Отступ перед первым словом.
    pub pad_start: f64,
    /// Отступ после последнего слова.
    pub pad_end: f64,
    /// Зазор между словами меньше этого — «сплошная речь»: граница в середине зазора.
    pub tight_gap: f64,

    // --- Валидация ответа модели ---
    /// Допуск длительности до привязки: [minSec − 5; maxSec + 8].
    pub raw_duration_slack: (f64, f64),
    pub title_max_chars: usize,
    pub hook_max_chars: usize,
    pub reason_max_chars: usize,

    // --- Отбор ---
    /// Клипы со score ниже отсекаются (если не прошёл ни один — берём один лучший).
    pub min_score: u32,
    /// Дубли из зон перекрытия частей: пересечение больше этой доли короткого клипа.
    pub dedupe_overlap: f64,

    // --- Части транскрипта ---
    /// Gemini: видео до стольких секунд — одним запросом.
    pub gemini_single_max_sec: f64,
    /// Gemini: длина части для длинных видео.
    pub gemini_chunk_sec: f64,
    pub gemini_overlap_sec: f64,
    /// Groq: бюджет входа (промпт + транскрипт) в оценочных токенах.
    pub groq_input_tokens: usize,
    /// Groq: `max_completion_tokens` (вход + это ≤ 8000 — лимит TPM бесплатного тарифа).
    pub groq_max_completion: usize,
    pub groq_overlap_sec: f64,
    /// Оценка токенов: символов на токен для кириллицы и для остального текста. Строки
    /// транскрипта с индексами плотнее прозы: по `usage` живых ответов (21.11.2026) —
    /// ≈2,4 симв./токен на кириллице и ≈2,5 на латинице у обоих API; берём с запасом.
    pub chars_per_token_cyrillic: f64,
    pub chars_per_token_other: f64,
    /// Кандидатов из части: ceil(N × доля) + `want_extra`, в пределах [want_min; want_max].
    pub want_extra: usize,
    pub want_min: usize,
    pub want_max: usize,

    // --- Эвристика ---
    pub heuristic_max_score: u32,
}

impl Default for HighlightParams {
    fn default() -> Self {
        Self {
            line_max_words: 25,
            phrase_pause: 0.5,
            weak_pause: 0.25,
            start_window: (-3.0, 2.0),
            start_back_extra: 10.0,
            prefer_gap: 0.15,
            no_gap_penalty: 1.0,
            end_window: (-3.0, 4.0),
            pad_start: 0.15,
            pad_end: 0.30,
            tight_gap: 0.05,
            raw_duration_slack: (5.0, 8.0),
            title_max_chars: 60,
            hook_max_chars: 120,
            reason_max_chars: 200,
            min_score: 40,
            dedupe_overlap: 0.5,
            gemini_single_max_sec: 25.0 * 60.0,
            gemini_chunk_sec: 20.0 * 60.0,
            gemini_overlap_sec: 60.0,
            groq_input_tokens: 4800,
            groq_max_completion: 3000,
            groq_overlap_sec: 30.0,
            chars_per_token_cyrillic: 2.2,
            chars_per_token_other: 2.4,
            want_extra: 2,
            want_min: 3,
            want_max: 10,
            heuristic_max_score: 60,
        }
    }
}

/// Длительность клипа из опций задачи.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipSpan {
    pub min_sec: f64,
    pub max_sec: f64,
}
