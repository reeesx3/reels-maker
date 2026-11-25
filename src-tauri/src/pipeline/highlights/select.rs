//! Отбор клипов: дедупликация между частями → привязка границ → жадный отбор без
//! пересечений → порог `min_score` и топ-N → `clips.json` (чистые функции).

use serde::{Deserialize, Serialize};

use super::boundaries::{fits, pad, padded_len, sentence_end_at, sentence_start_at, snap_clip};
use super::params::{ClipSpan, HighlightParams};
use super::schema::{first_words, truncate_chars};
use crate::jobs::model::CropMode;
use crate::pipeline::transcribe::words::Word;

pub const CLIPS_FILE: &str = "clips.json";
pub const CLIPS_SCHEMA_VERSION: u32 = 1;

/// Кто выбрал клип.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipProvider {
    Gemini,
    Groq,
    Heuristic,
    /// Свой клип пользователя (этап 9).
    User,
}

impl ClipProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::Groq => "groq",
            Self::Heuristic => "heuristic",
            Self::User => "user",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipStatus {
    Candidate,
    Approved,
    Rendered,
    Error,
}

/// Откуда клип: предложен (AI или эвристика) или добавлен пользователем.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipOrigin {
    #[default]
    Ai,
    User,
}

impl ClipOrigin {
    fn is_ai(&self) -> bool {
        *self == Self::Ai
    }
}

/// Клип в исходном виде: для «Вернуть как предложил AI», пределов ручек (±10 с) и окна
/// прокси. У своего клипа — границы при создании.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipOriginal {
    pub start: f64,
    pub end: f64,
    pub start_word: usize,
    pub end_word: usize,
    pub title: String,
}

/// Ручной сдвиг кропа на сцене: `[from; to)` — шкала **видео**, с (переживает сдвиг начала
/// клипа); `x` — левый край кропа, px кадра рендера.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CropOverride {
    pub from: f64,
    pub to: f64,
    pub x: f64,
}

/// Слово субтитров после правки текста (шкала видео).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditedWord {
    pub w: String,
    pub start: f64,
    pub end: f64,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// Клип `clips.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: String,
    pub start_word: usize,
    pub end_word: usize,
    /// Секунды на шкале видео, с отступами.
    pub start: f64,
    pub end: f64,
    pub title: String,
    pub hook: String,
    /// 0–100; у своих клипов нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<u32>,
    pub reason: String,
    pub provider: ClipProvider,
    pub status: ClipStatus,

    // --- Правка (этап 9); у старых файлов полей нет ---
    #[serde(default, skip_serializing_if = "ClipOrigin::is_ai")]
    pub origin: ClipOrigin,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<ClipOriginal>,
    /// Стиль субтитров клипа вместо стиля задачи (`"none"` — без субтитров).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle_style: Option<String>,
    /// Кадрирование клипа вместо опции задачи.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<CropMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crop_overrides: Vec<CropOverride>,
    /// «Для всего клипа»: x кропа на весь клип (перекрывает трек и `crop_overrides`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_x: Option<f64>,
    /// Текст субтитров после правки (шкала видео); нет — слова транскрипта.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<EditedWord>>,
    /// Номер правки; в `out/render.json` у клипа — номер отрендеренной.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u32,
}

impl Clip {
    /// Новый предложенный клип без правок.
    #[allow(clippy::too_many_arguments)]
    pub fn proposed(
        id: String,
        start_word: usize,
        end_word: usize,
        start: f64,
        end: f64,
        title: String,
        hook: String,
        score: u32,
        reason: String,
        provider: ClipProvider,
    ) -> Self {
        Self {
            id,
            start_word,
            end_word,
            start,
            end,
            title,
            hook,
            score: Some(score),
            reason,
            provider,
            status: ClipStatus::Candidate,
            origin: ClipOrigin::Ai,
            hidden: false,
            original: None,
            subtitle_style: None,
            crop: None,
            crop_overrides: Vec::new(),
            crop_x: None,
            words: None,
            rev: 0,
        }
    }

    /// Исходный вид клипа: снимок `original` или сам клип, если правок не было.
    pub fn base(&self) -> ClipOriginal {
        self.original.clone().unwrap_or_else(|| ClipOriginal {
            start: self.start,
            end: self.end,
            start_word: self.start_word,
            end_word: self.end_word,
            title: self.title.clone(),
        })
    }

    /// Клип отличается от исходного вида (границы, заголовок, текст, кадр, стиль).
    pub fn edited(&self) -> bool {
        let b = self.base();
        b.start_word != self.start_word
            || b.end_word != self.end_word
            || b.title != self.title
            || self.words.is_some()
            || self.crop.is_some()
            || !self.crop_overrides.is_empty()
            || self.crop_x.is_some()
            || self.subtitle_style.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipsMeta {
    /// Кто реально дал клипы, по порядку частей.
    pub providers: Vec<ClipProvider>,
    pub models: Vec<String>,
    pub prompt_version: String,
    pub chunks: usize,
    /// По-русски, для UI: почему без AI или почему частично Groq.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub created_at: u64,
}

/// `clips.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipsFile {
    pub schema_version: u32,
    pub meta: ClipsMeta,
    pub clips: Vec<Clip>,
}

/// Кандидат от модели или эвристики (индексы слов как есть, до привязки).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub start_word: usize,
    pub end_word: usize,
    pub title: String,
    pub hook: String,
    pub score: u32,
    pub reason: String,
    pub provider: ClipProvider,
    /// Номер части (для лога и дедупликации).
    pub chunk: usize,
}

/// Итог отбора и записи для `job.log` (отброшенные и причины).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectOutcome {
    pub clips: Vec<Clip>,
    pub log: Vec<String>,
}

fn overlap(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.1.min(b.1) - a.0.max(b.0)).max(0.0)
}

fn raw_span(words: &[Word], c: &Candidate) -> (f64, f64) {
    (words[c.start_word].start, words[c.end_word].end)
}

fn describe(words: &[Word], c: &Candidate) -> String {
    let (a, b) = raw_span(words, c);
    format!(
        "{} ч{} [{}..{}] {:.1}–{:.1} с, score {}",
        c.provider.as_str(),
        c.chunk + 1,
        c.start_word,
        c.end_word,
        a,
        b,
        c.score
    )
}

/// Убрать дубли (из зон перекрытия частей): пересечение по времени больше
/// `dedupe_overlap` короткого клипа → остаётся клип с большим score (при равенстве —
/// из более ранней части).
pub fn dedupe(
    mut cands: Vec<Candidate>,
    words: &[Word],
    p: &HighlightParams,
) -> (Vec<Candidate>, Vec<String>) {
    cands.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(a.chunk.cmp(&b.chunk))
            .then(a.start_word.cmp(&b.start_word))
    });
    let mut kept: Vec<Candidate> = Vec::new();
    let mut log = Vec::new();
    for c in cands {
        let span = raw_span(words, &c);
        let dup = kept.iter().find(|k| {
            let ks = raw_span(words, k);
            let shorter = (span.1 - span.0).min(ks.1 - ks.0).max(1e-6);
            overlap(span, ks) > p.dedupe_overlap * shorter
        });
        match dup {
            Some(k) => log.push(format!(
                "дубль: {} (оставлен {})",
                describe(words, &c),
                describe(words, k)
            )),
            None => kept.push(c),
        }
    }
    (kept, log)
}

struct Placed {
    s: usize,
    e: usize,
    start: f64,
    end: f64,
    cand: Candidate,
}

fn conflicts(accepted: &[Placed], start: f64, end: f64) -> bool {
    accepted
        .iter()
        .any(|a| overlap((start, end), (a.start, a.end)) > 1e-6)
}

/// Подрезать клип до границ предложений так, чтобы он не пересекал принятые и остался
/// в рамках длительности. Из вариантов — самый длинный.
fn trim_to_fit(
    words: &[Word],
    s: usize,
    e: usize,
    duration: f64,
    span: ClipSpan,
    accepted: &[Placed],
    p: &HighlightParams,
) -> Option<(usize, usize)> {
    let mut options: Vec<(usize, usize)> = Vec::new();
    for k in (s..e).rev() {
        if sentence_end_at(words, k) {
            options.push((s, k));
        }
    }
    for j in s + 1..=e {
        if sentence_start_at(words, j) {
            options.push((j, e));
        }
    }
    options
        .into_iter()
        .filter(|&(a, b)| fits(words, a, b, duration, span, p))
        .filter(|&(a, b)| {
            let (st, en) = pad(words, a, b, duration, p);
            !conflicts(accepted, st, en)
        })
        .max_by(|x, y| {
            let lx = pad(words, x.0, x.1, duration, p);
            let ly = pad(words, y.0, y.1, duration, p);
            (lx.1 - lx.0)
                .partial_cmp(&(ly.1 - ly.0))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(y.0.cmp(&x.0))
        })
}

/// Полный отбор: дедупликация, привязка, пересечения, порог, топ-N.
pub fn select(
    cands: Vec<Candidate>,
    words: &[Word],
    duration: f64,
    span: ClipSpan,
    count: usize,
    p: &HighlightParams,
) -> SelectOutcome {
    let mut log = Vec::new();
    if words.is_empty() || count == 0 {
        return SelectOutcome::default();
    }
    let cands: Vec<Candidate> = cands
        .into_iter()
        .filter(|c| c.start_word <= c.end_word && c.end_word < words.len())
        .collect();
    let (mut cands, dup_log) = dedupe(cands, words, p);
    log.extend(dup_log);
    // dedupe уже отсортировал по score ↓.
    cands.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(a.chunk.cmp(&b.chunk))
            .then(a.start_word.cmp(&b.start_word))
    });

    let mut accepted: Vec<Placed> = Vec::new();
    let above = |acc: &[Placed]| acc.iter().filter(|a| a.cand.score >= p.min_score).count();
    for c in cands {
        if above(&accepted) >= count {
            break;
        }
        let (s, e) = match snap_clip(words, c.start_word, c.end_word, duration, span, p) {
            Ok(x) => x,
            Err(r) => {
                log.push(format!("отброшен: {} — {r}", describe(words, &c)));
                continue;
            }
        };
        let (start, end) = pad(words, s, e, duration, p);
        if !conflicts(&accepted, start, end) {
            accepted.push(Placed {
                s,
                e,
                start,
                end,
                cand: c,
            });
            continue;
        }
        match trim_to_fit(words, s, e, duration, span, &accepted, p) {
            Some((s2, e2)) => {
                let (start, end) = pad(words, s2, e2, duration, p);
                log.push(format!(
                    "подрезан из-за пересечения: {} → [{s2}..{e2}]",
                    describe(words, &c)
                ));
                accepted.push(Placed {
                    s: s2,
                    e: e2,
                    start,
                    end,
                    cand: c,
                });
            }
            None => log.push(format!(
                "отброшен: {} — пересекается с более сильным клипом",
                describe(words, &c)
            )),
        }
    }

    // Порог: если не прошёл ни один — один лучший.
    let total = accepted.len();
    let mut chosen: Vec<Placed> = accepted
        .iter()
        .filter(|a| a.cand.score >= p.min_score)
        .map(|a| Placed {
            s: a.s,
            e: a.e,
            start: a.start,
            end: a.end,
            cand: a.cand.clone(),
        })
        .collect();
    if chosen.is_empty() {
        if let Some(best) = accepted.into_iter().max_by(|a, b| {
            a.cand.score.cmp(&b.cand.score).then(
                b.start
                    .partial_cmp(&a.start)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
        }) {
            log.push(format!(
                "ни один клип не набрал {} — оставлен лучший (score {})",
                p.min_score, best.cand.score
            ));
            chosen.push(best);
        }
    } else if chosen.len() < total {
        log.push(format!(
            "ниже порога {} отсечено: {}",
            p.min_score,
            total - chosen.len()
        ));
    }
    chosen.sort_by(|a, b| {
        b.cand.score.cmp(&a.cand.score).then(
            a.start
                .partial_cmp(&b.start)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    chosen.truncate(count);

    let clips = chosen
        .into_iter()
        .enumerate()
        .map(|(i, a)| {
            // У эвристики заголовок и хук — из текста; после привязки границ берём их
            // заново по итоговому клипу.
            let (title, hook) = if a.cand.provider == ClipProvider::Heuristic {
                let fe = (a.s..=a.e)
                    .find(|&k| sentence_end_at(words, k))
                    .unwrap_or(a.e);
                (
                    truncate_chars(&first_words(words, a.s, a.e, 6), p.title_max_chars),
                    truncate_chars(&first_words(words, a.s, fe, 40), p.hook_max_chars),
                )
            } else {
                (a.cand.title, a.cand.hook)
            };
            Clip::proposed(
                format!("c{:02}", i + 1),
                a.s,
                a.e,
                a.start,
                a.end,
                title,
                hook,
                a.cand.score,
                a.cand.reason,
                a.cand.provider,
            )
        })
        .collect();
    SelectOutcome { clips, log }
}

/// Любое окно речи нужной длины: для каждого начала — самый короткий конец, при
/// котором длительность ≥ `minSec` (длительность с отступами растёт с концом, поэтому
/// если окно существует, такой конец его найдёт). `None` — в видео нет фрагмента речи
/// длиной `minSec`.
pub fn any_window(
    words: &[Word],
    duration: f64,
    span: ClipSpan,
    p: &HighlightParams,
) -> Option<(usize, usize)> {
    let n = words.len();
    let mut e = 0;
    for s in 0..n {
        e = e.max(s);
        while e < n && padded_len(words, s, e, duration, p) < span.min_sec - 1e-9 {
            e += 1;
        }
        if e >= n {
            return None;
        }
        if fits(words, s, e, duration, span, p) {
            return Some((s, e));
        }
    }
    None
}

/// Проверка инвариантов контракта `clips.json`. Пустой список — всё в порядке.
pub fn check_invariants(
    clips: &[Clip],
    words: &[Word],
    duration: f64,
    span: ClipSpan,
) -> Vec<String> {
    let mut errs = Vec::new();
    let eps = 1e-6;
    for (i, c) in clips.iter().enumerate() {
        let tag = &c.id;
        if c.id != format!("c{:02}", i + 1) {
            errs.push(format!("{tag}: id не по порядку"));
        }
        if i > 0 && clips[i - 1].score < c.score {
            errs.push(format!("{tag}: не отсортированы по score"));
        }
        if c.start_word > c.end_word || c.end_word >= words.len() {
            errs.push(format!("{tag}: индексы слов вне транскрипта"));
            continue;
        }
        let len = c.end - c.start;
        if len < span.min_sec - eps || len > span.max_sec + eps {
            errs.push(format!("{tag}: длительность {len:.3} с вне рамок"));
        }
        let (s, e) = (c.start_word, c.end_word);
        if c.start > words[s].start + eps {
            errs.push(format!("{tag}: начало позже первого слова"));
        }
        if s > 0 && c.start < words[s - 1].end - eps {
            errs.push(format!("{tag}: начало раньше конца предыдущего слова"));
        }
        if c.end < words[e].end - eps {
            errs.push(format!("{tag}: конец раньше конца последнего слова"));
        }
        if let Some(next) = words.get(e + 1)
            && c.end > next.start + eps
        {
            errs.push(format!("{tag}: конец позже начала следующего слова"));
        }
        if c.start < -eps || c.end > duration + eps {
            errs.push(format!("{tag}: вне видео"));
        }
        if c.score.is_some_and(|s| s > 100) {
            errs.push(format!("{tag}: score > 100"));
        }
        for d in &clips[..i] {
            if overlap((c.start, c.end), (d.start, d.end)) > eps {
                errs.push(format!("{tag}: пересекается с {}", d.id));
            }
        }
    }
    errs
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::boundaries::tests::words_from;
    use super::*;

    pub const SPAN: ClipSpan = ClipSpan {
        min_sec: 15.0,
        max_sec: 30.0,
    };

    /// `n` предложений по 10 слов (5 с каждое).
    pub fn sentences(n: usize) -> Vec<Word> {
        let mut text = String::new();
        for i in 0..n * 10 {
            text.push_str(&format!("w{i}"));
            text.push_str(if i % 10 == 9 { ". " } else { " " });
        }
        words_from(&text, 0.4, 0.1, 0.0)
    }

    pub fn cand(s: usize, e: usize, score: u32, chunk: usize) -> Candidate {
        Candidate {
            start_word: s,
            end_word: e,
            title: format!("t{s}"),
            hook: "h".into(),
            score,
            reason: "r".into(),
            provider: ClipProvider::Gemini,
            chunk,
        }
    }

    #[test]
    fn dedupe_keeps_higher_score() {
        let w = sentences(40);
        let p = HighlightParams::default();
        let (kept, log) = dedupe(
            vec![
                cand(100, 149, 60, 0),
                cand(110, 159, 80, 1),
                cand(300, 349, 50, 1),
            ],
            &w,
            &p,
        );
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].score, 80);
        assert_eq!(log.len(), 1);
        // Пересечение меньше половины — не дубль.
        let (kept, _) = dedupe(vec![cand(100, 149, 60, 0), cand(130, 179, 80, 1)], &w, &p);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn overlap_is_trimmed_or_dropped() {
        let w = sentences(40);
        let p = HighlightParams::default();
        let dur = w.last().unwrap().end + 1.0;
        // Второй клип наезжает на первый на одно предложение → подрезается.
        let out = select(
            vec![cand(100, 149, 90, 0), cand(140, 199, 70, 0)],
            &w,
            dur,
            SPAN,
            5,
            &p,
        );
        assert_eq!(out.clips.len(), 2, "{:?}", out.log);
        assert!(out.log.iter().any(|l| l.contains("подрезан")));
        assert!(check_invariants(&out.clips, &w, dur, SPAN).is_empty());
        // Целиком внутри сильного клипа → отброшен.
        let out = select(
            vec![cand(100, 149, 90, 0), cand(110, 140, 70, 0)],
            &w,
            dur,
            SPAN,
            5,
            &p,
        );
        assert_eq!(out.clips.len(), 1);
    }

    #[test]
    fn threshold_top_n_and_minimum_one() {
        let w = sentences(80);
        let p = HighlightParams::default();
        let dur = w.last().unwrap().end + 1.0;
        let cands: Vec<Candidate> = (0..8)
            .map(|i| cand(i * 80, i * 80 + 39, 30 + i as u32 * 10, 0))
            .collect();
        let out = select(cands.clone(), &w, dur, SPAN, 3, &p);
        assert_eq!(out.clips.len(), 3);
        assert_eq!(
            out.clips.iter().map(|c| c.score).collect::<Vec<_>>(),
            vec![Some(100), Some(90), Some(80)]
        );
        assert_eq!(out.clips[0].id, "c01");
        assert!(out.clips.iter().all(|c| c.status == ClipStatus::Candidate));
        // Все ниже порога → один лучший.
        let low: Vec<Candidate> = (0..4)
            .map(|i| cand(i * 80, i * 80 + 39, 10 + i as u32, 0))
            .collect();
        let out = select(low, &w, dur, SPAN, 5, &p);
        assert_eq!(out.clips.len(), 1);
        assert_eq!(out.clips[0].score, Some(13));
    }

    #[test]
    fn any_window_finds_or_reports_none() {
        let p = HighlightParams::default();
        let w = sentences(4); // 20 с
        let dur = w.last().unwrap().end + 1.0;
        let (s, e) = any_window(&w, dur, SPAN, &p).unwrap();
        assert!(fits(&w, s, e, dur, SPAN, &p));
        let w = sentences(2); // 10 с
        assert!(any_window(&w, 11.0, SPAN, &p).is_none());
    }

    #[test]
    fn clips_json_shape() {
        let f = ClipsFile {
            schema_version: CLIPS_SCHEMA_VERSION,
            meta: ClipsMeta {
                providers: vec![ClipProvider::Gemini, ClipProvider::Heuristic],
                models: vec!["gemini-3.1-flash-lite".into()],
                prompt_version: "4.1".into(),
                chunks: 2,
                fallback_reason: None,
                created_at: 1,
            },
            clips: vec![],
        };
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["meta"]["providers"][1], "heuristic");
        assert_eq!(v["meta"]["promptVersion"], "4.1");
        assert!(v["meta"].get("fallbackReason").is_none());
    }
}
