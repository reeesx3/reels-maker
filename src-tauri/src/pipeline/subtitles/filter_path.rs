//! Пути в фильтре ffmpeg `subtitles=filename=…:fontsdir=…` на Windows.
//!
//! Значение проходит два разбора: сначала описание графа фильтров (спецсимволы
//! `\ ' [ ] , ;`), затем строка опций фильтра (`key=value:key=value`, спецсимволы `\ ' :`).
//! Поэтому: обратные слеши → прямые (ffmpeg и libass понимают оба), затем экранирование
//! для опций (`:` диска, апострофы), затем для графа. Пробелы и кириллица — как есть
//! (ffmpeg на Windows принимает аргументы в UTF-8, проверено тестом с настоящим ffmpeg).
//!
//! До рендера (этап 6) модуль используют только debug-превью и тесты.
#![cfg_attr(not(debug_assertions), allow(dead_code))]

use std::path::Path;

/// Метки BT.709 на кадре перед фильтром `subtitles`. libass переводит цвета ASS в YUV по
/// матрице кадра; на кадре без метки (по умолчанию BT.601) акцент на выходе сдвигается при
/// показе как BT.709 (проверено: `#00E5FF` → `#10F8F7`, `#FFD400` → `#F5DB07`). С меткой и
/// выходом, закодированным с `-colorspace bt709 …`, расхождение — 1–3 уровня.
pub const BT709_TAGS: &str =
    "setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv";

fn escape_level(s: &str, special: &[char]) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if special.contains(&c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Путь как значение опции фильтра внутри `-vf` / `-filter_complex`.
pub fn escape_filter_path(path: &Path) -> String {
    let p = crate::sidecar::strip_verbatim(path)
        .to_string_lossy()
        .replace('\\', "/");
    let option = escape_level(&p, &['\\', '\'', ':']);
    escape_level(&option, &['\\', '\'', '[', ']', ',', ';'])
}

/// `subtitles=filename=<ass>:fontsdir=<fonts>`.
pub fn subtitles_filter(ass: &Path, fonts_dir: &Path) -> String {
    format!(
        "subtitles=filename={}:fontsdir={}",
        escape_filter_path(ass),
        escape_filter_path(fonts_dir)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_colon_apostrophe_and_brackets() {
        assert_eq!(
            escape_filter_path(Path::new(r"C:\Users\Иван Петров\John's [1], a;b.ass")),
            r"C\\:/Users/Иван Петров/John\\\'s \[1\]\, a\;b.ass"
        );
        assert_eq!(
            escape_filter_path(Path::new(r"\\?\C:\app\fonts")),
            r"C\\:/app/fonts"
        );
    }

    #[test]
    fn filter_string() {
        assert_eq!(
            subtitles_filter(
                Path::new(r"D:\jobs\x\subs\c01.ass"),
                Path::new(r"C:\app\fonts")
            ),
            r"subtitles=filename=D\\:/jobs/x/subs/c01.ass:fontsdir=C\\:/app/fonts"
        );
    }
}
