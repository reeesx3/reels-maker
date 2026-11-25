//! Текст субтитров: очистка пунктуации, признаки границ строки, экранирование для ASS.
//!
//! - Убираем запятые, точки (в том числе `...`), `;`, `:` и многоточие `…`; знак остаётся,
//!   только если стоит между буквами/цифрами («т.е», «1,5», «10:30»).
//! - Остаются `?`, `!`, кавычки, дефисы внутри слов, `%`, цифры. Регистр — как в транскрипте.
//! - Отдельно стоящие знаки (в слове нет ни буквы, ни цифры: «—», «-», «…») не показываем,
//!   но их пунктуация переносится на предыдущее слово (граница предложения/фразы).
//! - Признаки границ берутся из исходного `w` до очистки.

/// Слово на входе генератора: текст как в транскрипте (с пунктуацией), время от начала клипа.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InputWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// Слово, готовое к разбивке.
#[derive(Debug, Clone, PartialEq)]
pub struct SubWord {
    /// Показываемый текст (очищенный, без экранирования).
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// После слова кончается предложение (`. ! ? …`).
    pub sentence_end: bool,
    /// После слова запятая, `;`, `:` или тире.
    pub clause_end: bool,
    /// Номер входного слова (превью и правка строки знают, какие слова в строке).
    pub src: usize,
}

/// Закрывающие кавычки и скобки, которые не мешают увидеть знак конца слова: `важно».`
const CLOSERS: &[char] = &['»', '"', '”', '’', '\'', ')', ']', '“'];

fn core_end(raw: &str) -> Option<char> {
    raw.trim().trim_end_matches(CLOSERS).chars().last()
}

/// Слово заканчивает предложение.
pub fn ends_sentence(raw: &str) -> bool {
    let t = raw.trim();
    t.ends_with("...") || matches!(core_end(t), Some('.' | '!' | '?' | '…'))
}

/// После слова — запятая, точка с запятой, двоеточие или тире.
pub fn ends_clause(raw: &str) -> bool {
    matches!(core_end(raw), Some(',' | ';' | ':' | '—' | '–'))
}

/// Очищенный текст слова; `None` — слово из одних знаков, не показываем.
pub fn clean_word(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw.trim().chars().collect();
    let mut out = String::with_capacity(raw.len());
    for (i, &c) in chars.iter().enumerate() {
        let drop = match c {
            '…' => true,
            ',' | '.' | ';' | ':' => {
                let prev = i.checked_sub(1).map(|j| chars[j]);
                let next = chars.get(i + 1).copied();
                !(prev.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric))
            }
            _ => c.is_whitespace() || c.is_control(),
        };
        if !drop {
            out.push(c);
        }
    }
    out.chars().any(char::is_alphanumeric).then_some(out)
}

/// Слова клипа → слова для разбивки (скрытые знаки переносят границы на предыдущее слово).
pub fn prepare(words: &[InputWord], uppercase: bool) -> Vec<SubWord> {
    let mut out: Vec<SubWord> = Vec::with_capacity(words.len());
    for (src, w) in words.iter().enumerate() {
        let sentence_end = ends_sentence(&w.text);
        let clause_end = ends_clause(&w.text) || is_dash(&w.text);
        match clean_word(&w.text) {
            Some(text) => out.push(SubWord {
                text: if uppercase { text.to_uppercase() } else { text },
                start: w.start,
                end: w.end,
                sentence_end,
                clause_end,
                src,
            }),
            None => {
                if let Some(prev) = out.last_mut() {
                    prev.sentence_end |= sentence_end;
                    prev.clause_end |= clause_end;
                }
            }
        }
    }
    out
}

fn is_dash(raw: &str) -> bool {
    matches!(raw.trim(), "—" | "–" | "-" | "--")
}

/// Экранирование для текста события ASS. Проверено на libass 0.17 (сборка ffmpeg n8.1):
/// `\{` и `\}` показываются как `{` и `}`; обратный слеш показывается сам по себе, но
/// `\N`, `\n`, `\h` и `\{` — это команды, поэтому после него ставится U+200B (пробел нулевой
/// ширины, есть во всех трёх шрифтах).
pub fn escape_ass(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\u{200B}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: f64) -> InputWord {
        InputWord {
            text: text.into(),
            start,
            end: start + 0.3,
        }
    }

    #[test]
    fn commas_and_dots_removed_question_kept() {
        let cases = [
            ("Привет,", Some("Привет")),
            ("мир.", Some("мир")),
            ("Что?!", Some("Что?!")),
            ("Да!", Some("Да!")),
            ("правда?", Some("правда?")),
            ("так...", Some("так")),
            ("так…", Some("так")),
            ("...и", Some("и")),
            ("итак:", Some("итак")),
            ("впрочем;", Some("впрочем")),
            ("«важно».", Some("«важно»")),
            ("\"мнение,\"", Some("\"мнение\"")),
            ("из-за", Some("из-за")),
            ("по-моему,", Some("по-моему")),
            ("1,5", Some("1,5")),
            ("3.14.", Some("3.14")),
            ("10:30", Some("10:30")),
            ("т.е.", Some("т.е")),
            ("50%,", Some("50%")),
            ("Ай-джен,", Some("Ай-джен")),
            ("Hello,", Some("Hello")),
            ("don't.", Some("don't")),
            ("ёжик,", Some("ёжик")),
        ];
        for (raw, want) in cases {
            assert_eq!(clean_word(raw).as_deref(), want, "{raw}");
        }
    }

    #[test]
    fn standalone_marks_hidden() {
        for raw in ["—", "-", "…", "...", ",", "«", "?", " — "] {
            assert_eq!(clean_word(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn sentence_and_clause_detection() {
        assert!(ends_sentence("конец."));
        assert!(ends_sentence("правда?"));
        assert!(ends_sentence("Что?!"));
        assert!(ends_sentence("так…"));
        assert!(ends_sentence("так..."));
        assert!(ends_sentence("«важно»."));
        assert!(ends_sentence("сказал: «да!»"));
        assert!(!ends_sentence("Привет,"));
        assert!(!ends_sentence("1.5"));
        assert!(ends_clause("Привет,"));
        assert!(ends_clause("итак:"));
        assert!(ends_clause("\"мнение,\""));
        assert!(!ends_clause("мир."));
    }

    #[test]
    fn hidden_marks_move_boundaries_to_previous_word() {
        let words = [
            w("Он", 0.0),
            w("ушёл", 0.4),
            w("—", 0.8),
            w("и", 1.0),
            w("всё", 1.3),
            w("…", 1.6),
            w("Потом", 2.0),
        ];
        let out = prepare(&words, false);
        let texts: Vec<&str> = out.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Он", "ушёл", "и", "всё", "Потом"]);
        assert!(out[1].clause_end && !out[1].sentence_end);
        assert!(out[3].sentence_end);
        // Время скрытых знаков не прибавляется к соседям.
        assert_eq!((out[1].start, out[1].end), (0.4, 0.7));
    }

    #[test]
    fn leading_hidden_mark_ignored_and_uppercase_flag() {
        let out = prepare(&[w("—", 0.0), w("hello,", 0.5), w("мир", 1.0)], true);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "HELLO");
        assert_eq!(out[1].text, "МИР");
        assert!(out[0].clause_end);
    }

    #[test]
    fn ass_escaping() {
        assert_eq!(escape_ass("a{b}c"), "a\\{b\\}c");
        assert_eq!(escape_ass("a\\Nb"), "a\\\u{200B}Nb");
        assert_eq!(escape_ass("{\\i1}"), "\\{\\\u{200B}i1\\}");
        assert_eq!(escape_ass("строка\nвторая"), "строка вторая");
        assert_eq!(escape_ass("«ёж» 50%?!"), "«ёж» 50%?!");
    }
}
