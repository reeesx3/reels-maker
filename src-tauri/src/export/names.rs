//! Имена файлов и папок экспорта — чистые функции.
//!
//! Правила Windows: запрещены `<>:"/\|?*` и управляющие символы, имя не кончается точкой
//! или пробелом, зарезервированы `CON`, `PRN`, `AUX`, `NUL`, `COM0–9`, `LPT0–9` (и с
//! любым расширением: `CON.mp4`). Длина пути считается в UTF-16, как её считает Windows
//! (эмодзи — две единицы). Кириллица и эмодзи остаются как есть.

/// Наибольшая длина имени файла или папки, символов (вместе с номером и `.mp4`).
pub const MAX_NAME_CHARS: usize = 80;
/// Наибольшая длина полного пути, единиц UTF-16 (запас до `MAX_PATH` = 260).
pub const MAX_PATH_UTF16: usize = 240;
/// Запас на суффикс ` (12)` при конфликте имён.
pub const SUFFIX_RESERVE: usize = 5;
/// Разделитель номера и заголовка: `01 — Заголовок.mp4`.
pub const SEPARATOR: &str = " — ";
pub const EXT: &str = ".mp4";
/// Имя папки, если от имени исходника ничего не осталось.
pub const FALLBACK_FOLDER: &str = "Video";

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// Длина в единицах UTF-16.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Очистить текст под имя файла: запрещённые символы → пробел, управляющие — удалить,
/// пробелы схлопнуть, без точек и пробелов по краям в конце.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            // Перевод строки и табуляция разделяют слова — пробел, остальное убираем.
            if matches!(c, '\n' | '\r' | '\t') {
                out.push(' ');
            }
            continue;
        }
        if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    trim_end_name(&collapsed).trim_start().to_owned()
}

/// Убрать в конце точки, пробелы и «висящие» соединители эмодзи (ZWJ, VS16) — после
/// обрезки они остаются от разрезанной последовательности.
fn trim_end_name(s: &str) -> &str {
    s.trim_end_matches(|c: char| {
        c == '.' || c.is_whitespace() || c == '\u{200D}' || c == '\u{FE0F}' || c == '—'
    })
}

/// Зарезервированное имя устройства (без учёта регистра и расширения).
pub fn is_reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end();
    let upper = base.to_uppercase();
    if RESERVED.contains(&upper.as_str()) {
        return true;
    }
    let mut chars = upper.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let rest: String = chars.collect();
    (prefix == "COM" || prefix == "LPT")
        && rest.chars().count() == 1
        && rest
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
}

/// Обрезать по символам так, чтобы в `max_chars` символов и `max_utf16` единиц.
fn truncate(s: &str, max_chars: usize, max_utf16: usize) -> String {
    let mut out = String::new();
    let mut units = 0;
    for (n, c) in s.chars().enumerate() {
        if n >= max_chars || units + c.len_utf16() > max_utf16 {
            break;
        }
        units += c.len_utf16();
        out.push(c);
    }
    trim_end_name(&out).to_owned()
}

/// Имя папки роликов из имени исходника без расширения.
pub fn folder_name(stem: &str) -> String {
    let name = truncate(&sanitize(stem), MAX_NAME_CHARS - SUFFIX_RESERVE, usize::MAX);
    if name.is_empty() {
        FALLBACK_FOLDER.to_owned()
    } else if is_reserved(&name) {
        format!("_{name}")
    } else {
        name
    }
}

/// Имя файла клипа: `01 — <заголовок>.mp4`; пустой заголовок → `01.mp4`. `max_utf16` —
/// сколько единиц UTF-16 можно занять в пути (уже за вычетом папки и запаса на суффикс).
/// `None` — не помещается даже `01.mp4`.
pub fn clip_file_name(index: usize, title: &str, max_utf16: usize) -> Option<String> {
    let number = format!("{index:02}");
    let bare = format!("{number}{EXT}");
    if utf16_len(&bare) > max_utf16 {
        return None;
    }
    let fixed = format!("{number}{SEPARATOR}");
    let fixed_chars = fixed.chars().count() + EXT.len();
    let fixed_units = utf16_len(&fixed) + EXT.len();
    let title = sanitize(title);
    if title.is_empty() || fixed_units >= max_utf16 {
        return Some(bare);
    }
    let title = truncate(
        &title,
        (MAX_NAME_CHARS - SUFFIX_RESERVE).saturating_sub(fixed_chars),
        max_utf16 - fixed_units,
    );
    if title.is_empty() {
        Some(bare)
    } else {
        Some(format!("{fixed}{title}{EXT}"))
    }
}

/// `a.mp4` → `a (2).mp4`; папка `a` → `a (2)`.
pub fn with_number(name: &str, n: u32, is_file: bool) -> String {
    match name.rsplit_once('.').filter(|_| is_file) {
        Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
        None => format!("{name} ({n})"),
    }
}

/// Свободное имя: само `name` или с суффиксом ` (2)`, ` (3)`… `taken` сравнивает без
/// учёта регистра (как NTFS) — это забота вызывающего.
pub fn free_name(name: &str, is_file: bool, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    (2..)
        .map(|n| with_number(name, n, is_file))
        .find(|candidate| !taken(candidate))
        .expect("infinite name series")
}

/// Ключ для сравнения имён на NTFS (без учёта регистра).
pub fn name_key(name: &str) -> String {
    name.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: usize = 200;

    #[test]
    fn cyrillic_and_emoji_stay() {
        assert_eq!(
            clip_file_name(1, "Как говорить, чтобы слушали 🔥", ROOM).unwrap(),
            "01 — Как говорить, чтобы слушали 🔥.mp4"
        );
        assert_eq!(utf16_len("🔥"), 2);
    }

    #[test]
    fn forbidden_and_control_chars() {
        assert_eq!(sanitize("a?b:c"), "a b c");
        assert_eq!(sanitize("x<>|*\"/\\y"), "x y");
        assert_eq!(sanitize("строка\nвторая\u{7}"), "строка вторая");
        assert_eq!(
            clip_file_name(2, "Why? Because: \"yes\"", ROOM).unwrap(),
            "02 — Why Because yes.mp4"
        );
    }

    #[test]
    fn no_trailing_dot_or_space() {
        assert_eq!(sanitize("a."), "a");
        assert_eq!(sanitize("  a . . "), "a");
        assert_eq!(clip_file_name(3, "a.", ROOM).unwrap(), "03 — a.mp4");
        assert_eq!(clip_file_name(3, "...", ROOM).unwrap(), "03.mp4");
    }

    #[test]
    fn empty_title() {
        assert_eq!(clip_file_name(1, "", ROOM).unwrap(), "01.mp4");
        assert_eq!(clip_file_name(1, "  ?? ", ROOM).unwrap(), "01.mp4");
        assert_eq!(clip_file_name(12, "", ROOM).unwrap(), "12.mp4");
    }

    #[test]
    fn reserved_names() {
        for n in [
            "CON", "con", "Nul", "COM1", "lpt9", "COM¹", "AUX.mp4", "CON ",
        ] {
            assert!(is_reserved(n), "{n}");
        }
        for n in ["CONSOLE", "COM10", "LPT", "01 — CON.mp4", "Видео"] {
            assert!(!is_reserved(n), "{n}");
        }
        assert_eq!(folder_name("CON"), "_CON");
        assert_eq!(folder_name("com3"), "_com3");
        // В имени клипа есть номер — заголовок «CON» безопасен.
        assert_eq!(clip_file_name(1, "CON", ROOM).unwrap(), "01 — CON.mp4");
    }

    #[test]
    fn long_titles_are_cut() {
        let title = "Очень длинный заголовок ".repeat(10); // ~240 символов
        let name = clip_file_name(1, &title, ROOM).unwrap();
        assert!(
            name.chars().count() <= MAX_NAME_CHARS - SUFFIX_RESERVE,
            "{name}"
        );
        assert!(name.ends_with(".mp4") && !name.ends_with(" .mp4"), "{name}");
        let folder = folder_name(&"a".repeat(200));
        assert_eq!(folder.chars().count(), MAX_NAME_CHARS - SUFFIX_RESERVE);
        // Тесный путь: заголовок режется по единицам UTF-16, эмодзи не разрезается.
        let name = clip_file_name(1, "ab🔥🔥🔥", 13).unwrap();
        assert!(utf16_len(&name) <= 13, "{name}");
        assert!(!name.contains('\u{FFFD}'));
        // Совсем тесно — без заголовка; не помещается и номер — None.
        assert_eq!(clip_file_name(1, "title", 9).unwrap(), "01.mp4");
        assert_eq!(clip_file_name(1, "title", 5), None);
    }

    #[test]
    fn duplicates_get_numbers() {
        let taken = ["01 — a.mp4", "01 — a (2).mp4", "Видео"].map(name_key);
        let is_taken = |n: &str| taken.contains(&name_key(n));
        assert_eq!(free_name("01 — A.mp4", true, is_taken), "01 — A (3).mp4");
        assert_eq!(free_name("02 — b.mp4", true, is_taken), "02 — b.mp4");
        assert_eq!(free_name("видео", false, is_taken), "видео (2)");
        assert_eq!(with_number("TED.talk", 2, false), "TED.talk (2)");
    }

    #[test]
    fn folder_names() {
        assert_eq!(
            folder_name("How to Speak So That People Want to Listen _ Julian Treasure _ TED"),
            "How to Speak So That People Want to Listen _ Julian Treasure _ TED"
        );
        assert_eq!(folder_name("Мой ролик: часть 1?"), "Мой ролик часть 1");
        assert_eq!(folder_name("..."), FALLBACK_FOLDER);
    }
}
