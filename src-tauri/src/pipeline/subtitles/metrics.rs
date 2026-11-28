//! Ширина текста по метрикам самих TTF — так же, как её получает libass.
//!
//! - Кегль ASS — это высота «ячейки» шрифта, а не em: libass запрашивает у FreeType размер
//!   `FT_SIZE_REQUEST_TYPE_REAL_DIM`, где высота = `usWinAscent + usWinDescent` (если они
//!   нулевые — typo-, затем hhea-метрики). Отсюда px = единицы × кегль / ячейка.
//! - Ширина = сумма advance глифов. Кернинг не учитываем: libass нашей сборки ffmpeg его не
//!   применяет ни с `Kerning: yes`, ни без (проверено рендером: «AVAV…» шириной ровно в сумму
//!   advance). Расхождение с рендером на проверочных словах < 1 %, запас — в параметрах.
//! - Глифа нет в шрифте → берём среднюю ширину букв; libass в этом случае подставит
//!   системный шрифт (предупреждение в `job.log`).

use std::collections::HashMap;
use std::path::Path;

use super::fonts::FONT_FILES;

/// Метрики одного шрифта.
#[derive(Debug, Clone)]
pub struct FontMetrics {
    pub file: String,
    units_per_em: u16,
    /// Высота ячейки в единицах шрифта (см. описание модуля).
    cell: u32,
    advances: HashMap<char, u16>,
    /// Средний advance букв a–z и а–я — для отсутствующих глифов.
    avg: u16,
}

/// Результат измерения строки.
#[derive(Debug, Clone, PartialEq)]
pub struct Measure {
    pub width: f64,
    /// Символы, которых нет в шрифте (по порядку, без повторов).
    pub missing: Vec<char>,
}

impl FontMetrics {
    pub fn parse(file: &str, data: &[u8]) -> Result<Self, String> {
        let face = ttf_parser::Face::parse(data, 0).map_err(|e| format!("{file}: {e}"))?;
        let units_per_em = face.units_per_em();
        let os2 = face.tables().os2;
        let win = os2
            .map(|t| i32::from(t.windows_ascender()) - i32::from(t.windows_descender()))
            .unwrap_or(0);
        let typo = os2
            .map(|t| i32::from(t.typographic_ascender()) - i32::from(t.typographic_descender()))
            .unwrap_or(0);
        let hhea = i32::from(face.ascender()) - i32::from(face.descender());
        let cell = [win, typo, hhea]
            .into_iter()
            .find(|v| *v > 0)
            .ok_or_else(|| format!("{file}: no vertical metrics"))?;

        let mut advances = HashMap::new();
        if let Some(cmap) = face.tables().cmap {
            for sub in cmap.subtables {
                if !sub.is_unicode() {
                    continue;
                }
                sub.codepoints(|cp| {
                    let Some(c) = char::from_u32(cp) else { return };
                    if let Some(adv) = face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)) {
                        advances.insert(c, adv);
                    }
                });
            }
        }
        let letters: Vec<u16> = ('a'..='z')
            .chain('\u{0430}'..='\u{044F}') // а..я
            .filter_map(|c| advances.get(&c).copied())
            .collect();
        if letters.is_empty() || !advances.contains_key(&' ') {
            return Err(format!("{file}: no Latin, Cyrillic or space glyphs"));
        }
        let avg =
            (letters.iter().map(|&a| u32::from(a)).sum::<u32>() / letters.len() as u32) as u16;
        Ok(Self {
            file: file.to_owned(),
            units_per_em,
            cell: cell as u32,
            advances,
            avg,
        })
    }

    fn px(&self, units: u32, size: f64) -> f64 {
        f64::from(units) * size / f64::from(self.cell)
    }

    /// Ширина строки при кегле ASS `size` (без запаса).
    pub fn measure(&self, text: &str, size: f64) -> Measure {
        let mut units = 0u32;
        let mut missing = Vec::new();
        for c in text.chars() {
            match self.advances.get(&c) {
                Some(&a) => units += u32::from(a),
                None => {
                    units += u32::from(self.avg);
                    if !missing.contains(&c) {
                        missing.push(c);
                    }
                }
            }
        }
        Measure {
            width: self.px(units, size),
            missing,
        }
    }

    /// Ширина пробела при кегле `size`.
    pub fn space(&self, size: f64) -> f64 {
        self.px(u32::from(self.advances[&' ']), size)
    }

    /// em в пикселях на единицу кегля ASS (для отчётов: em = кегль × это).
    pub fn em_per_size(&self) -> f64 {
        f64::from(self.units_per_em) / f64::from(self.cell)
    }

    #[cfg(test)]
    pub fn has(&self, c: char) -> bool {
        self.advances.contains_key(&c)
    }
}

/// Метрики всех шрифтов пресетов.
#[derive(Debug, Clone)]
pub struct FontSet {
    fonts: Vec<FontMetrics>,
}

impl FontSet {
    /// Прочитать [`FONT_FILES`] из папки шрифтов.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut fonts = Vec::with_capacity(FONT_FILES.len());
        for file in FONT_FILES {
            let data = std::fs::read(dir.join(file))
                .map_err(|e| format!("{}: {e}", dir.join(file).display()))?;
            fonts.push(FontMetrics::parse(file, &data)?);
        }
        Ok(Self { fonts })
    }

    /// Метрики файла из [`FONT_FILES`].
    pub fn get(&self, file: &str) -> &FontMetrics {
        self.fonts
            .iter()
            .find(|f| f.file == file)
            .unwrap_or_else(|| panic!("font {file} isn't in FONT_FILES"))
    }

    /// Шрифты из репозитория, прочитанные один раз на весь прогон тестов.
    #[cfg(test)]
    pub fn repo() -> &'static FontSet {
        static SET: std::sync::OnceLock<FontSet> = std::sync::OnceLock::new();
        SET.get_or_init(|| {
            FontSet::load(&super::fonts::repo_fonts_dir()).expect("fonts in the repository")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_from_win_metrics() {
        let set = FontSet::repo();
        // Montserrat 9.000: upem 1000, win 1109 + 453; Inter 4.1: upem 2048, win 1984 + 494.
        let m = set.get("Montserrat-ExtraBold.ttf");
        assert!((m.em_per_size() - 1000.0 / 1562.0).abs() < 1e-9);
        let i = set.get("Inter-SemiBold.ttf");
        assert!((i.em_per_size() - 2048.0 / 2478.0).abs() < 1e-9);
    }

    /// Ширины сверены с рендером libass (фильтр `bbox`, кегль 84, без обводки):
    /// «твиттере?» — 300 px чернил, «аккаунт» — 239 px, «AVAV…» (18 букв) — 752 px.
    #[test]
    fn widths_match_libass_render() {
        let m = FontSet::repo().get("Montserrat-ExtraBold.ttf");
        let w = |s: &str| m.measure(s, 84.0).width;
        assert!((w("твиттере?") - 301.8).abs() < 0.2, "{}", w("твиттере?"));
        assert!((w("аккаунт") - 239.7).abs() < 0.2);
        assert!((w("AVAVAVAVAVAVAVAVAV") - 751.2).abs() < 0.2);
    }

    #[test]
    fn cyrillic_and_punctuation_covered() {
        let set = FontSet::repo();
        for file in FONT_FILES {
            let f = set.get(file);
            for c in "ёЁйЙ«»—–№…„“”’?!%-\"'0123456789"
                .chars()
                .chain('а'..='я')
                .chain('А'..='Я')
            {
                assert!(f.has(c), "{file}: нет {c:?}");
            }
        }
    }

    #[test]
    fn missing_glyph_measured_as_average_and_reported() {
        let m = FontSet::repo().get("Montserrat-Bold.ttf");
        let r = m.measure("a漢b漢", 80.0);
        assert_eq!(r.missing, vec!['漢']);
        let base = m.measure("ab", 80.0).width;
        assert!(r.width > base);
    }

    #[test]
    fn broken_file_is_an_error() {
        assert!(FontMetrics::parse("x.ttf", b"not a font").is_err());
    }
}
