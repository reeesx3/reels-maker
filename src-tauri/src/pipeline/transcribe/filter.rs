//! Защита от «галлюцинаций» whisper — фраз, которые модель выдумывает на тишине, музыке
//! и шуме (она училась на субтитрах, где такие строки обычны).
//!
//! Первая линия — Silero VAD (`--vad`): на тишину и музыку whisper просто не попадает.
//! Вторая — этот постфильтр по сегментам:
//! - известная фраза из чёрного списка удаляется, только если весь сегмент — эта фраза
//!   (сравнение без регистра, пунктуации и пробелов; `ё` = `е`). В обычной речи такие
//!   слова остаются;
//! - сегмент только из пометок (`[Музыка]`, `(music)`, `♪♪`) — это не речь, удаляется;
//! - три и больше одинаковых сегмента подряд схлопываются в один (зацикливание).
//!
//! Всё удалённое возвращается в отчёте и пишется в `job.log`.

use super::words::RawSegment;

/// Сегмент целиком равен одной из фраз.
const EXACT: &[&str] = &[
    // RU
    "продолжение следует",
    "спасибо за просмотр",
    "благодарю за просмотр",
    "подписывайтесь на канал",
    "подписывайтесь на наш канал",
    "ставьте лайки и подписывайтесь на канал",
    "не забудьте подписаться на канал",
    "до новых встреч",
    "субтитры сделал dimatorzok",
    "субтитры создавал dimatorzok",
    "субтитры делал dimatorzok",
    "субтитры подготовлены сообществом amaraorg",
    // EN
    "thank you for watching",
    "thanks for watching",
    "thank you so much for watching",
    "please subscribe",
    "please like and subscribe",
    "dont forget to like and subscribe",
    "subtitles by the amaraorg community",
    "transcription by castingwords",
    "transcribed by esocom",
];

/// Сегмент начинается с одной из фраз (дальше — имена редакторов и т. п.).
const PREFIX: &[&str] = &[
    "редактор субтитров",
    "корректор субтитров",
    "субтитры сделал",
    "субтитры создавал",
    "субтитры подогнал",
    "субтитры подготовил",
    "автор субтитров",
    "subtitles by",
    "captions by",
    "translated by",
];

/// Удалённые фрагменты.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilterReport {
    /// `(причина, текст сегмента, начало, конец)` — время в секундах.
    pub removed: Vec<(String, String, f64, f64)>,
}

impl FilterReport {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty()
    }

    /// Строки для `job.log`.
    pub fn log_lines(&self) -> Vec<String> {
        self.removed
            .iter()
            .map(|(why, text, s, e)| format!("удалено ({why}) {s:.2}–{e:.2} с: «{}»", text.trim()))
            .collect()
    }
}

/// Нормализация для сравнения: нижний регистр, только буквы и цифры, `ё` → `е`.
pub fn normalize(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(if c == 'ё' { 'е' } else { c });
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_owned()
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Чёрный список: причина, если сегмент целиком — известная фраза.
pub fn blacklisted(text: &str) -> Option<&'static str> {
    let n = normalize(text);
    let flat = squash(&n);
    if flat.is_empty() {
        return None;
    }
    if EXACT.iter().any(|p| squash(p) == flat) {
        return Some("известная фраза");
    }
    if PREFIX.iter().any(|p| n.starts_with(p)) {
        return Some("известная фраза");
    }
    None
}

/// Сегмент только из пометок в скобках и нот: `[Музыка]`, `(music)`, `♪ ♪`.
pub fn annotation_only(text: &str) -> bool {
    let mut rest = String::new();
    let mut depth = 0i32;
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ if depth > 0 => {}
            _ => rest.push(c),
        }
    }
    let had_marks = text.contains(['[', '(', '♪', '♫']);
    had_marks && rest.chars().all(|c| !c.is_alphanumeric())
}

/// Отфильтровать сегменты. Возвращает оставшиеся и отчёт.
pub fn filter_segments(segments: &[RawSegment]) -> (Vec<RawSegment>, FilterReport) {
    let mut report = FilterReport::default();
    let secs = |s: &RawSegment| (s.offsets.from as f64 / 1000.0, s.offsets.to as f64 / 1000.0);
    let mut kept: Vec<RawSegment> = Vec::new();
    for seg in segments {
        let (s, e) = secs(seg);
        if normalize(&seg.text).is_empty() && !annotation_only(&seg.text) {
            kept.push(seg.clone());
            continue;
        }
        if let Some(why) = blacklisted(&seg.text) {
            report.removed.push((why.into(), seg.text.clone(), s, e));
        } else if annotation_only(&seg.text) {
            report
                .removed
                .push(("пометка, не речь".into(), seg.text.clone(), s, e));
        } else {
            kept.push(seg.clone());
        }
    }

    // Три и больше одинаковых подряд → один.
    let mut out: Vec<RawSegment> = Vec::with_capacity(kept.len());
    let mut i = 0;
    while i < kept.len() {
        let key = normalize(&kept[i].text);
        let mut j = i + 1;
        while j < kept.len() && !key.is_empty() && normalize(&kept[j].text) == key {
            j += 1;
        }
        out.push(kept[i].clone());
        if j - i >= 3 {
            for seg in &kept[i + 1..j] {
                let (s, e) = secs(seg);
                report
                    .removed
                    .push(("повтор".into(), seg.text.clone(), s, e));
            }
        } else {
            out.extend(kept[i + 1..j].iter().cloned());
        }
        i = j;
    }
    (out, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::transcribe::words::RawOffsets;

    fn seg(text: &str, from: i64) -> RawSegment {
        RawSegment {
            offsets: RawOffsets {
                from,
                to: from + 1000,
            },
            text: text.into(),
            tokens: vec![],
        }
    }

    #[test]
    fn blacklist_matches_whole_segments_only() {
        assert!(blacklisted(" Субтитры сделал DimaTorzok").is_some());
        assert!(blacklisted("Продолжение следует...").is_some());
        assert!(blacklisted(" Редактор субтитров А.Семкин Корректор А.Егорова").is_some());
        assert!(blacklisted(" Thank you for watching!").is_some());
        assert!(blacklisted("Thanks for watching.").is_some());
        // Внутри обычной речи — не трогаем.
        assert!(blacklisted("Продолжение следует в следующей части, а сейчас о главном").is_none());
        assert!(blacklisted("I want to say thank you for watching my talk today").is_none());
        assert!(blacklisted("Спасибо за внимание!").is_none());
        assert!(blacklisted("").is_none());
    }

    #[test]
    fn annotations() {
        assert!(annotation_only(" [Музыка]"));
        assert!(annotation_only("(music)"));
        assert!(annotation_only(" ♪ ♪ ♪"));
        assert!(annotation_only("[MUSIC PLAYING] [APPLAUSE]"));
        assert!(!annotation_only(" Hello (laughs) world"));
        assert!(!annotation_only(" Просто текст"));
    }

    #[test]
    fn repeats_collapse_from_three() {
        let segs = vec![
            seg(" Да.", 0),
            seg(" Да.", 1000),
            seg(" Нет.", 2000),
            seg(" Я не знаю.", 3000),
            seg(" я не знаю", 4000),
            seg(" Я не знаю!", 5000),
            seg(" Я не знаю.", 6000),
            seg(" Субтитры сделал DimaTorzok", 7000),
            seg(" [Музыка]", 8000),
        ];
        let (kept, report) = filter_segments(&segs);
        let texts: Vec<&str> = kept.iter().map(|s| s.text.trim()).collect();
        assert_eq!(texts, ["Да.", "Да.", "Нет.", "Я не знаю."]);
        assert_eq!(report.removed.len(), 5);
        let lines = report.log_lines();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("повтор") && l.contains("4.00–5.00"))
        );
        assert!(lines.iter().any(|l| l.contains("DimaTorzok")));
        assert!(lines.iter().any(|l| l.contains("Музыка")));
    }

    #[test]
    fn normalization() {
        assert_eq!(normalize("  Ещё, раз!.. "), "еще раз");
        assert_eq!(normalize("Amara.org"), "amara org");
    }
}
