//! Транскрипт для LLM: строки с индексами слов и деление на части с перекрытием.
//!
//! Строка — отрезок по концу предложения или паузе ≥ `phrase_pause`, не длиннее
//! `line_max_words` слов. Формат: `[<индекс первого слова> <мм:сс>] текст` (приём AutoClip:
//! модель возвращает индексы слов, а не таймкоды).

use super::boundaries::{pause_after, sentence_end_at};
use super::params::HighlightParams;
use crate::pipeline::transcribe::words::Word;

/// Строка транскрипта: слова `first..=last`.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub first: usize,
    pub last: usize,
    pub start: f64,
    pub end: f64,
}

/// Порезать слова на строки.
pub fn build_lines(words: &[Word], p: &HighlightParams) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut first = 0;
    for i in 0..words.len() {
        let len = i + 1 - first;
        let brk = sentence_end_at(words, i)
            || pause_after(words, i) >= p.phrase_pause
            || len >= p.line_max_words;
        if brk {
            lines.push(Line {
                first,
                last: i,
                start: words[first].start,
                end: words[i].end,
            });
            first = i + 1;
        }
    }
    lines
}

/// `мм:сс` (или `ч:мм:сс` для часа и больше).
pub fn clock(t: f64) -> String {
    let s = t.max(0.0).floor() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Текст строки для промпта.
pub fn line_text(words: &[Word], line: &Line) -> String {
    let mut out = format!("[{} {}]", line.first, clock(line.start));
    for w in &words[line.first..=line.last] {
        out.push(' ');
        // Переводы строк внутри слова сломали бы формат.
        out.push_str(&w.w.replace(['\n', '\r'], " "));
    }
    out
}

/// Консервативная оценка числа токенов: кириллица ≈ 3 символа на токен, остальное ≈ 4.
pub fn estimate_tokens(text: &str, p: &HighlightParams) -> usize {
    let (mut cyr, mut other) = (0usize, 0usize);
    for c in text.chars() {
        if ('\u{0400}'..='\u{04FF}').contains(&c) {
            cyr += 1;
        } else {
            other += 1;
        }
    }
    (cyr as f64 / p.chars_per_token_cyrillic + other as f64 / p.chars_per_token_other).ceil()
        as usize
}

/// Часть транскрипта: строки `lines[line_from..line_to]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// Номер части (с 0).
    pub index: usize,
    pub line_from: usize,
    pub line_to: usize,
    pub first_word: usize,
    pub last_word: usize,
    pub start: f64,
    pub end: f64,
    /// Сколько кандидатов просить у модели.
    pub want: usize,
}

impl Chunk {
    fn new(index: usize, lines: &[Line], from: usize, to: usize) -> Self {
        Self {
            index,
            line_from: from,
            line_to: to,
            first_word: lines[from].first,
            last_word: lines[to - 1].last,
            start: lines[from].start,
            end: lines[to - 1].end,
            want: 0,
        }
    }

    pub fn duration(&self) -> f64 {
        self.end - self.start
    }

    /// Номер первого слова каждой строки части (для валидации `end_word`).
    pub fn line_starts<'a>(&self, lines: &'a [Line]) -> impl Iterator<Item = usize> + 'a {
        lines[self.line_from..self.line_to].iter().map(|l| l.first)
    }

    /// Текст части в формате строк.
    pub fn text(&self, words: &[Word], lines: &[Line]) -> String {
        let mut out = String::new();
        for l in &lines[self.line_from..self.line_to] {
            out.push_str(&line_text(words, l));
            out.push('\n');
        }
        out
    }
}

/// Сколько кандидатов просить из части: `ceil(N × доля) + extra` в `[min; max]`.
pub fn want_for(clip_count: usize, chunk_dur: f64, total_dur: f64, p: &HighlightParams) -> usize {
    let share = if total_dur > 0.0 {
        (chunk_dur / total_dur).clamp(0.0, 1.0)
    } else {
        1.0
    };
    ((clip_count as f64 * share).ceil() as usize + p.want_extra).clamp(p.want_min, p.want_max)
}

fn assign_want(chunks: &mut [Chunk], clip_count: usize, p: &HighlightParams) {
    let total: f64 = match (chunks.first(), chunks.last()) {
        (Some(a), Some(b)) => b.end - a.start,
        _ => 0.0,
    };
    for c in chunks.iter_mut() {
        c.want = want_for(clip_count, c.duration(), total, p);
    }
}

/// Первая строка следующей части: та, что начинается не раньше `end − overlap`, но
/// строго после `from` (часть всегда продвигается вперёд).
fn overlap_start(lines: &[Line], from: usize, to: usize, overlap: f64) -> usize {
    let t = lines[to - 1].end - overlap;
    (from + 1..to).find(|&i| lines[i].start >= t).unwrap_or(to)
}

/// Деление по времени (Gemini): до `single_max` — одна часть, иначе части по ~`chunk_sec`
/// с перекрытием `overlap`.
pub fn chunk_by_time(lines: &[Line], clip_count: usize, p: &HighlightParams) -> Vec<Chunk> {
    if lines.is_empty() {
        return Vec::new();
    }
    let total = lines[lines.len() - 1].end - lines[0].start;
    let mut chunks = Vec::new();
    if total <= p.gemini_single_max_sec {
        chunks.push(Chunk::new(0, lines, 0, lines.len()));
    } else {
        // Равные части не длиннее chunk_sec: 26 мин → 2 по 13, а не 20 + 6.
        let n = (total / p.gemini_chunk_sec).ceil().max(1.0);
        let target = total / n;
        let mut from = 0;
        while from < lines.len() {
            let t_end = lines[from].start + target;
            let mut to = from + 1;
            while to < lines.len() && lines[to].end <= t_end + 1e-9 {
                to += 1;
            }
            // Хвост короче трети части приклеиваем к последней.
            if to < lines.len() && lines[lines.len() - 1].end - lines[to].start < target / 3.0 {
                to = lines.len();
            }
            chunks.push(Chunk::new(chunks.len(), lines, from, to));
            if to >= lines.len() {
                break;
            }
            from = overlap_start(lines, from, to, p.gemini_overlap_sec);
        }
    }
    assign_want(&mut chunks, clip_count, p);
    chunks
}

/// Деление по бюджету токенов (Groq): текст части ≤ `budget` оценочных токенов,
/// перекрытие `overlap` секунд.
pub fn chunk_by_tokens(
    words: &[Word],
    lines: &[Line],
    budget: usize,
    overlap: f64,
    clip_count: usize,
    p: &HighlightParams,
) -> Vec<Chunk> {
    let costs: Vec<usize> = lines
        .iter()
        .map(|l| estimate_tokens(&line_text(words, l), p) + 1)
        .collect();
    let mut chunks: Vec<Chunk> = token_ranges(&costs, lines, 0, lines.len(), budget, overlap)
        .into_iter()
        .enumerate()
        .map(|(i, (from, to))| Chunk::new(i, lines, from, to))
        .collect();
    assign_want(&mut chunks, clip_count, p);
    chunks
}

/// Строки `from..to`, порезанные по бюджету токенов с перекрытием.
fn token_ranges(
    costs: &[usize],
    lines: &[Line],
    start: usize,
    end: usize,
    budget: usize,
    overlap: f64,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = start;
    while from < end {
        let mut to = from;
        let mut sum = 0;
        while to < end && (to == from || sum + costs[to] <= budget) {
            sum += costs[to];
            to += 1;
        }
        out.push((from, to));
        if to >= end {
            break;
        }
        from = overlap_start(lines, from, to, overlap);
    }
    out
}

/// Оценка токенов текста части.
pub fn chunk_tokens(chunk: &Chunk, words: &[Word], lines: &[Line], p: &HighlightParams) -> usize {
    lines[chunk.line_from..chunk.line_to]
        .iter()
        .map(|l| estimate_tokens(&line_text(words, l), p) + 1)
        .sum()
}

/// Порезать часть (например, 20-минутную часть Gemini, которую подхватывает Groq) на
/// подчасти по бюджету токенов. Номер части сохраняется; `want_of(длительность)` —
/// сколько кандидатов просить.
pub fn split_by_tokens(
    chunk: &Chunk,
    words: &[Word],
    lines: &[Line],
    budget: usize,
    overlap: f64,
    p: &HighlightParams,
    want_of: impl Fn(f64) -> usize,
) -> Vec<Chunk> {
    let mut costs = vec![0usize; lines.len()];
    for (i, cost) in costs
        .iter_mut()
        .enumerate()
        .take(chunk.line_to)
        .skip(chunk.line_from)
    {
        *cost = estimate_tokens(&line_text(words, &lines[i]), p) + 1;
    }
    token_ranges(
        &costs,
        lines,
        chunk.line_from,
        chunk.line_to,
        budget,
        overlap,
    )
    .into_iter()
    .map(|(from, to)| {
        let mut c = Chunk::new(chunk.index, lines, from, to);
        c.want = want_of(c.duration());
        c
    })
    .collect()
}

/// Разделить часть пополам (Groq 413 / слишком большой запрос). Половины перекрываются
/// на `overlap` секунд. `None`, если в части одна строка.
pub fn split_chunk(
    chunk: &Chunk,
    lines: &[Line],
    overlap: f64,
    clip_count: usize,
    total_dur: f64,
    p: &HighlightParams,
) -> Option<(Chunk, Chunk)> {
    let n = chunk.line_to - chunk.line_from;
    if n < 2 {
        return None;
    }
    let mid = chunk.line_from + n / 2;
    let mut a = Chunk::new(chunk.index, lines, chunk.line_from, mid);
    let b_from = overlap_start(lines, chunk.line_from, mid, overlap).min(mid);
    let mut b = Chunk::new(chunk.index, lines, b_from, chunk.line_to);
    a.want = want_for(clip_count, a.duration(), total_dur, p);
    b.want = want_for(clip_count, b.duration(), total_dur, p);
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::super::boundaries::tests::words_from;
    use super::*;

    fn p() -> HighlightParams {
        HighlightParams::default()
    }

    #[test]
    fn lines_break_on_sentence_pause_and_length() {
        let p = p();
        let mut text = String::from("Привет, мир. Это | вторая строка ");
        for i in 0..30 {
            text.push_str(&format!("w{i} "));
        }
        let w = words_from(&text, 0.3, 0.1, 0.8);
        let lines = build_lines(&w, &p);
        assert_eq!((lines[0].first, lines[0].last), (0, 1)); // «Привет, мир.»
        assert_eq!((lines[1].first, lines[1].last), (2, 2)); // «Это» + пауза
        assert_eq!(lines[2].first, 3);
        assert_eq!(lines[2].last - lines[2].first + 1, 25); // предел длины
        // Строки подряд покрывают все слова.
        for pair in lines.windows(2) {
            assert_eq!(pair[0].last + 1, pair[1].first);
        }
        assert_eq!(lines.last().unwrap().last, w.len() - 1);
        assert_eq!(line_text(&w, &lines[0]), "[0 00:00] Привет, мир.");
    }

    #[test]
    fn clock_formats() {
        assert_eq!(clock(0.0), "00:00");
        assert_eq!(clock(83.9), "01:23");
        assert_eq!(clock(3725.0), "1:02:05");
    }

    #[test]
    fn token_estimate_is_conservative() {
        let p = p();
        assert_eq!(estimate_tokens("", &p), 0);
        assert_eq!(estimate_tokens("abcdefghijkl", &p), 5); // 12 / 2.4
        assert_eq!(estimate_tokens("абвгдеёжзийк", &p), 6); // 12 / 2.2 → ceil(5.45)
        assert_eq!(estimate_tokens("абвгде abcd", &p), 5); // 6/2.2 + 5/2.4 → ceil(4.81)
    }

    fn long_lines(minutes: f64) -> (Vec<Word>, Vec<Line>) {
        // Предложения по 10 слов (5 с), всего minutes минут.
        let n = (minutes * 60.0 / 0.5) as usize;
        let mut text = String::new();
        for i in 0..n {
            text.push_str(&format!("слово{i}"));
            text.push_str(if i % 10 == 9 { ". " } else { " " });
        }
        let w = words_from(&text, 0.4, 0.1, 0.0);
        let lines = build_lines(&w, &p());
        (w, lines)
    }

    #[test]
    fn time_chunks_single_and_overlapping() {
        let p = p();
        let (_, lines) = long_lines(10.0);
        let c = chunk_by_time(&lines, 5, &p);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].want, 7); // 5 + 2

        let (_, lines) = long_lines(61.0);
        let c = chunk_by_time(&lines, 5, &p);
        assert_eq!(c.len(), 4);
        for pair in c.windows(2) {
            let ov = pair[0].end - pair[1].start;
            assert!((55.0..=66.0).contains(&ov), "перекрытие {ov}");
            assert!(pair[1].line_from > pair[0].line_from);
        }
        assert_eq!(c[0].line_from, 0);
        assert_eq!(c.last().unwrap().line_to, lines.len());
        for ch in &c {
            assert!(
                ch.duration() <= p.gemini_chunk_sec + 1.0,
                "{}",
                ch.duration()
            );
            assert!((3..=10).contains(&ch.want));
        }
    }

    #[test]
    fn token_chunks_fit_budget_and_overlap() {
        let p = p();
        let (w, lines) = long_lines(60.0);
        let c = chunk_by_tokens(&w, &lines, 3000, 30.0, 5, &p);
        assert!(c.len() > 3);
        for ch in &c {
            let t = estimate_tokens(&ch.text(&w, &lines), &p);
            assert!(t <= 3000, "{t}");
        }
        for pair in c.windows(2) {
            let ov = pair[0].end - pair[1].start;
            assert!((25.0..=36.0).contains(&ov), "перекрытие {ov}");
        }
        assert_eq!(c.last().unwrap().line_to, lines.len());
        // Индексы частей подряд.
        assert!(c.iter().enumerate().all(|(i, ch)| ch.index == i));
    }

    #[test]
    fn split_in_halves_with_overlap() {
        let p = p();
        let (_, lines) = long_lines(10.0);
        let c = chunk_by_time(&lines, 5, &p).remove(0);
        let (a, b) = split_chunk(&c, &lines, 30.0, 5, 600.0, &p).unwrap();
        assert_eq!(a.line_from, c.line_from);
        assert_eq!(b.line_to, c.line_to);
        assert!(b.line_from < a.line_to);
        assert!(a.end - b.start >= 25.0);
        let one = Chunk::new(0, &lines, 0, 1);
        assert!(split_chunk(&one, &lines, 30.0, 5, 600.0, &p).is_none());
    }

    #[test]
    fn want_bounds() {
        let p = p();
        assert_eq!(want_for(5, 600.0, 600.0, &p), 7);
        assert_eq!(want_for(10, 600.0, 600.0, &p), 10);
        assert_eq!(want_for(1, 60.0, 3600.0, &p), 3);
        assert_eq!(want_for(5, 1200.0, 3600.0, &p), 4); // ceil(1.67)+2
    }
}
