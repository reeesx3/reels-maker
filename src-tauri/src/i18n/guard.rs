//! Тест-сторож: кириллица в строковых литералах Rust и в коде TS/TSX — только в каталогах
//! сообщений (`src-tauri/src/i18n/`, `src/lib/strings/ru.ts`), тестах и явно перечисленных
//! данных (словари фильтра «галлюцинаций», хуков эвристики, связок и паразитов границ).
//! Комментарии не проверяются.

use std::path::{Path, PathBuf};

/// Данные на естественном языке (не тексты интерфейса): файл → имена `const` / `static`.
const RUST_DATA: &[(&str, &[&str])] = &[
    (
        "pipeline/transcribe/filter.rs",
        &["EXACT", "PREFIX", "normalize"],
    ),
    (
        "pipeline/highlights/heuristic.rs",
        &["HOOK_WORDS", "CONNECTORS", "CONNECTORS2"],
    ),
    (
        "pipeline/highlights/boundaries.rs",
        &["FILLERS", "WEAK_FILLERS", "LEADING_PAIRS"],
    ),
];

/// Файлы и папки фронтенда, где кириллица допустима.
const TS_ALLOWED: &[&str] = &["lib/strings/ru.ts", "dev/"];

fn is_cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Str(String),
    Ident(String),
    Punct(char),
}

/// Лексер Rust: строки (обычные, сырые, байтовые), символы, идентификаторы, пунктуация;
/// комментарии (в том числе вложенные блочные) выбрасываются. Возвращает (токен, строка).
fn lex_rust(src: &str) -> Vec<(Tok, usize)> {
    let c: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0usize, 1usize);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch.is_whitespace() {
            i += 1;
        } else if ch == '/' && at(i + 1) == '/' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            loop {
                if i >= c.len() {
                    break;
                }
                if c[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if c[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if (ch == 'r' || (ch == 'b' && at(i + 1) == 'r')) && {
            let mut j = i + if ch == 'b' { 2 } else { 1 };
            while at(j) == '#' {
                j += 1;
            }
            at(j) == '"'
        } {
            let start_line = line;
            let mut j = i + if ch == 'b' { 2 } else { 1 };
            let mut hashes = 0;
            while at(j) == '#' {
                hashes += 1;
                j += 1;
            }
            j += 1;
            let mut s = String::new();
            loop {
                if j >= c.len() {
                    break;
                }
                if c[j] == '"' && (1..=hashes).all(|k| at(j + k) == '#') {
                    j += 1 + hashes;
                    break;
                }
                if c[j] == '\n' {
                    line += 1;
                }
                s.push(c[j]);
                j += 1;
            }
            out.push((Tok::Str(s), start_line));
            i = j;
        } else if ch == '"' || (ch == 'b' && at(i + 1) == '"') {
            let start_line = line;
            let mut j = i + if ch == 'b' { 2 } else { 1 };
            let mut s = String::new();
            while j < c.len() && c[j] != '"' {
                if c[j] == '\\' {
                    s.push(c[j]);
                    j += 1;
                }
                if j < c.len() {
                    if c[j] == '\n' {
                        line += 1;
                    }
                    s.push(c[j]);
                }
                j += 1;
            }
            out.push((Tok::Str(s), start_line));
            i = j + 1;
        } else if ch == '\'' {
            // Символ ('a', '\n', '\u{..}') или время жизни ('a).
            if at(i + 1) == '\\' {
                let mut j = i + 2;
                while j < c.len() && c[j] != '\'' {
                    j += 1;
                }
                out.push((Tok::Str(c[i + 1..j].iter().collect()), line));
                i = j + 1;
            } else if at(i + 2) == '\'' {
                out.push((Tok::Str(at(i + 1).to_string()), line));
                i += 3;
            } else {
                i += 1;
            }
        } else if ch.is_alphanumeric() || ch == '_' {
            let mut j = i;
            while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_') {
                j += 1;
            }
            out.push((Tok::Ident(c[i..j].iter().collect()), line));
            i = j;
        } else {
            out.push((Tok::Punct(ch), line));
            i += 1;
        }
    }
    out
}

/// Индекс за концом элемента, начинающегося с `i`: до `;` на нулевой глубине или до
/// закрывающей `}` первого блока.
fn skip_item(t: &[(Tok, usize)], mut i: usize) -> usize {
    // Атрибуты перед элементом.
    while matches!(t.get(i), Some((Tok::Punct('#'), _))) {
        i += 1;
        let mut depth = 0;
        while i < t.len() {
            match t[i].0 {
                Tok::Punct('[') => depth += 1,
                Tok::Punct(']') => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    let mut depth = 0i32;
    while i < t.len() {
        match t[i].0 {
            Tok::Punct('(' | '[') => depth += 1,
            Tok::Punct(')' | ']') => depth -= 1,
            Tok::Punct(';') if depth == 0 => return i + 1,
            Tok::Punct('{') if depth == 0 => {
                let mut b = 0;
                while i < t.len() {
                    match t[i].0 {
                        Tok::Punct('{') => b += 1,
                        Tok::Punct('}') => {
                            b -= 1;
                            if b == 0 {
                                return i + 1;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                return i;
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn is_cfg_test(t: &[(Tok, usize)], i: usize) -> bool {
    let want = [
        Tok::Punct('#'),
        Tok::Punct('['),
        Tok::Ident("cfg".into()),
        Tok::Punct('('),
        Tok::Ident("test".into()),
        Tok::Punct(')'),
        Tok::Punct(']'),
    ];
    want.iter()
        .enumerate()
        .all(|(k, w)| t.get(i + k).map(|x| &x.0) == Some(w))
}

/// Нарушения в одном файле Rust: (строка, литерал).
fn rust_violations(src: &str, data_items: &[&str]) -> Vec<(usize, String)> {
    let t = lex_rust(src);
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        if is_cfg_test(&t, i) {
            i = skip_item(&t, i + 7);
            continue;
        }
        if let (Tok::Ident(kw), Some((Tok::Ident(name), _))) = (&t[i].0, t.get(i + 1))
            && (kw == "const" || kw == "static" || kw == "fn")
            && data_items.contains(&name.as_str())
        {
            i = skip_item(&t, i);
            continue;
        }
        if let (Tok::Str(s), line) = &t[i]
            && s.chars().any(is_cyrillic)
        {
            out.push((*line, s.chars().take(80).collect()));
        }
        i += 1;
    }
    out
}

/// TS/TSX: кириллица вне комментариев (литералы и текст JSX).
fn ts_violations(src: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for (n, raw) in src.lines().enumerate() {
        let mut line = String::new();
        let ch: Vec<char> = raw.chars().collect();
        let mut i = 0;
        while i < ch.len() {
            if in_block {
                if ch[i] == '*' && ch.get(i + 1) == Some(&'/') {
                    in_block = false;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if ch[i] == '/' && ch.get(i + 1) == Some(&'*') {
                in_block = true;
                i += 2;
                continue;
            }
            // `//` — комментарий, если не часть URL (`https://`).
            if ch[i] == '/' && ch.get(i + 1) == Some(&'/') && (i == 0 || ch[i - 1] != ':') {
                break;
            }
            line.push(ch[i]);
            i += 1;
        }
        if line.chars().any(is_cyrillic) {
            out.push((n + 1, line.trim().chars().take(100).collect()));
        }
    }
    out
}

fn walk(dir: &Path, ext: &[&str], out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out);
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| ext.contains(&x))
        {
            out.push(p);
        }
    }
}

fn rel(p: &Path, root: &Path) -> String {
    p.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn rust_file_exempt(r: &str) -> bool {
    r.starts_with("i18n/")
        || r == "test_util.rs"
        || r.ends_with("tests.rs")
        || r.contains("/tests/")
}

fn report(lines: Vec<String>) {
    assert!(
        lines.is_empty(),
        "кириллица вне каталогов сообщений ({}):
{}",
        lines.len(),
        lines.join(
            "
"
        )
    );
}

#[test]
fn no_cyrillic_in_rust_outside_catalog() {
    let rs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    let mut files = Vec::new();
    walk(&rs_root, &["rs"], &mut files);
    for f in &files {
        let r = rel(f, &rs_root);
        if rust_file_exempt(&r) {
            continue;
        }
        let data = RUST_DATA
            .iter()
            .find(|(file, _)| *file == r)
            .map_or(&[][..], |(_, items)| *items);
        let src = std::fs::read_to_string(f).unwrap();
        for (line, s) in rust_violations(&src, data) {
            out.push(format!("src-tauri/src/{r}:{line}: \"{s}\""));
        }
    }
    report(out);
}

#[test]
#[ignore = "включается, когда интерфейс переведён (этап 10, шаг «фронтенд»)"]
fn no_cyrillic_in_ts_outside_catalog() {
    let ts_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src");
    let mut out = Vec::new();
    let mut files = Vec::new();
    walk(&ts_root, &["ts", "tsx"], &mut files);
    for f in &files {
        let r = rel(f, &ts_root);
        if TS_ALLOWED
            .iter()
            .any(|a| r == *a || (a.ends_with('/') && r.starts_with(a)))
        {
            continue;
        }
        let src = std::fs::read_to_string(f).unwrap();
        for (line, s) in ts_violations(&src) {
            out.push(format!("src/{r}:{line}: {s}"));
        }
    }
    report(out);
}

/// Английские переводы каталога без кириллицы: второй аргумент `tr(l, ru, en)`, второй
/// элемент пары `("ru", "en")` и строки в ветках `Lang::En =>`.
fn catalog_en_violations(src: &str) -> Vec<(usize, String)> {
    let t = lex_rust(src);
    let is = |i: usize, tok: Tok| t.get(i).map(|x| &x.0) == Some(&tok);
    let mut out = Vec::new();
    let mut check = |line: usize, s: &str| {
        if s.chars().any(is_cyrillic) {
            out.push((line, s.chars().take(80).collect()));
        }
    };
    let mut mode_en = false;
    let mut pending: Option<bool> = None;
    let mut i = 0;
    while i < t.len() {
        match &t[i].0 {
            Tok::Ident(k) if k == "fn" || k == "const" || k == "static" => {
                mode_en = false;
                pending = None;
            }
            Tok::Ident(k)
                if k == "Lang" && is(i + 1, Tok::Punct(':')) && is(i + 2, Tok::Punct(':')) =>
            {
                if let Some((Tok::Ident(v), _)) = t.get(i + 3) {
                    pending = Some(v == "En");
                }
            }
            Tok::Punct('=') if is(i + 1, Tok::Punct('>')) => {
                if let Some(p) = pending.take() {
                    mode_en = p;
                }
            }
            Tok::Ident(k) if k == "tr" && is(i + 1, Tok::Punct('(')) => {
                // tr(l, "ru", "en")
                if let (Some((Tok::Str(_), _)), Some((Tok::Str(en), line))) =
                    (t.get(i + 4), t.get(i + 6))
                {
                    check(*line, en);
                }
            }
            Tok::Punct('(') => {
                if let (Some((Tok::Str(_), _)), true, Some((Tok::Str(en), line)), true) = (
                    t.get(i + 1),
                    is(i + 2, Tok::Punct(',')),
                    t.get(i + 3),
                    is(i + 4, Tok::Punct(')')),
                ) {
                    check(*line, en);
                }
            }
            Tok::Str(s) if mode_en => check(t[i].1, s),
            _ => {}
        }
        i += 1;
    }
    out
}

#[test]
fn catalog_english_has_no_cyrillic() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/i18n");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "guard.rs" || !name.ends_with(".rs") {
            continue;
        }
        let src = std::fs::read_to_string(e.path()).unwrap();
        for (line, s) in catalog_en_violations(&src) {
            out.push(format!("i18n/{name}:{line}: \"{s}\""));
        }
    }
    assert!(
        out.is_empty(),
        "кириллица в английских текстах каталога:
{}",
        out.join(
            "
"
        )
    );
}

#[test]
fn catalog_check_catches_cyrillic_in_english() {
    let src = r#"
fn a(l: Lang) -> String { tr(l, "да", "yes") }
fn b(l: Lang) -> String { tr(l, "да", "да") }
fn c(l: Lang) -> String { match l { Lang::Ru => format!("раз {x}"), Lang::En => format!("два {x}") } }
fn d(l: Lang, s: Stage) -> &'static str { match (l, s) { (Lang::Ru, Stage::A) => "а", (Lang::En, Stage::A) => "b" } }
fn e(l: Lang) -> String { let (ru, en) = ("р", "е"); tr(l, ru, en) }
"#;
    let v: Vec<String> = catalog_en_violations(src)
        .into_iter()
        .map(|x| x.1)
        .collect();
    assert_eq!(v, ["да", "два {x}", "е"], "{v:?}");
}

#[test]
fn lexer_handles_comments_raw_strings_chars_and_cfg_test() {
    let src = r####"
// комментарий "не строка"
/* блок /* вложенный "тоже" */ ещё */
fn f<'a>(x: &'a str) -> char { let _ = r#"сырая "строка""#; '«' }
const EXACT: &[&str] = &["данные", "ещё"];
#[cfg(test)]
mod tests { fn g() { let _ = "тест"; } }
#[cfg(test)]
const T: [&str; 1] = ["тоже тест"];
fn h() { let _ = "пользователю"; let _ = b"bytes"; let _ = '\u{0401}'; }
"####;
    let v = rust_violations(src, &["EXACT"]);
    let texts: Vec<&str> = v.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(texts, ["сырая \"строка\"", "пользователю"], "{v:?}");
    assert_eq!(v[1].0, 10);

    let ts = "const a = 'ok'; // комментарий\n/* блок\nещё */ const b = \"текст\";\n<p>Привет</p>\nconst u = \"https://x\"; // тут\n";
    let tv = ts_violations(ts);
    assert_eq!(tv.iter().map(|x| x.0).collect::<Vec<_>>(), [3, 4], "{tv:?}");
}
