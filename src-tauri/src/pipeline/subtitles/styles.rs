//! Пресеты стиля субтитров: «Классика» (по умолчанию), «Плашка», «Минимал».
//!
//! Размеры — на холсте 1080×1920 (кегль ASS = высота ячейки шрифта, см. `metrics`).
//! Подобраны так, чтобы медианная тройка русских слов эталонных видео помещалась в 696 px
//! (доля троек, которые помещаются: RU ≈ 62–70 %, EN ≈ 93–96 %; остальные идут по 2 слова).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleStyleId {
    Classic,
    Box,
    Minimal,
}

impl SubtitleStyleId {
    pub const ALL: [SubtitleStyleId; 3] = [Self::Classic, Self::Box, Self::Minimal];
    pub const DEFAULT: SubtitleStyleId = Self::Classic;

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Box => "box",
            Self::Minimal => "minimal",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == s)
    }

    /// Значение `JobOptions.subtitleStyle` → пресет. `"default"` (старые `state.json`) и
    /// неизвестные id — «Классика»; второй элемент — запись для `job.log`, если была подмена.
    pub fn resolve(s: &str) -> (Self, Option<String>) {
        match Self::parse(s.trim()) {
            Some(id) => (id, None),
            None => (
                Self::DEFAULT,
                Some(format!(
                    "subtitle style {s:?} is unknown — using {}",
                    preset(Self::DEFAULT).name
                )),
            ),
        }
    }
}

impl std::fmt::Display for SubtitleStyleId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Цвет RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `&HAABBGGRR` для полей стиля; `alpha` в смысле ASS: 0 — непрозрачный, 255 — невидимый.
    pub fn ass_style(self, alpha: u8) -> String {
        format!("&H{alpha:02X}{:02X}{:02X}{:02X}", self.2, self.1, self.0)
    }

    /// `&HBBGGRR&` для тегов `\1c`.
    pub fn ass_tag(self) -> String {
        format!("&H{:02X}{:02X}{:02X}&", self.2, self.1, self.0)
    }

    /// `#RRGGBB`.
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

/// Общая подложка строки (скруглённый прямоугольник, рисование `\p1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plate {
    pub color: Rgb,
    /// Прозрачность ASS (0 — непрозрачная).
    pub alpha: u8,
    pub pad_x: f64,
    pub pad_y: f64,
    pub radius: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleStyle {
    pub id: SubtitleStyleId,
    /// По-русски, для UI.
    pub name: &'static str,
    /// Файл из `fonts::FONT_FILES`.
    pub font_file: &'static str,
    /// Имя в стиле ASS, по которому libass находит именно этот файл (проверено по логу
    /// `fontselect`), и флаг Bold стиля.
    pub font_name: &'static str,
    pub bold: bool,
    /// Кегль ASS.
    pub size: f64,
    /// Цвет неактивных слов.
    pub text: Rgb,
    /// Цвет активного слова.
    pub accent: Rgb,
    pub outline: f64,
    pub outline_color: Rgb,
    pub outline_alpha: u8,
    pub shadow: f64,
    pub shadow_color: Rgb,
    pub shadow_alpha: u8,
    /// `\blur` (размывает обводку и тень; заливка при обводке > 0 остаётся чёткой).
    pub blur: f64,
    /// «Прыжок» активного слова (параметры — в `SubtitleParams`).
    pub bounce: bool,
    pub plate: Option<Plate>,
    /// Текст капсом (у всех пресетов пока `false`).
    pub uppercase: bool,
}

impl SubtitleStyle {
    /// На сколько чернила выходят за advance-рамку слова по горизонтали с каждой стороны
    /// (обводка, тень, размытие). Плашку считает раскладка отдельно.
    pub fn ink_extra(&self) -> f64 {
        self.outline + self.shadow + 1.5 * self.blur
    }

    pub fn info(&self) -> SubtitleStyleInfo {
        SubtitleStyleInfo {
            id: self.id,
            name: self.name.into(),
            is_default: self.id == SubtitleStyleId::DEFAULT,
            font: self.font_file.trim_end_matches(".ttf").replace('-', " "),
            accent: self.accent.hex(),
        }
    }
}

/// Пресет для UI (`list_subtitle_styles`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleStyleInfo {
    pub id: SubtitleStyleId,
    pub name: String,
    pub is_default: bool,
    pub font: String,
    pub accent: String,
}

const WHITE: Rgb = Rgb(0xFF, 0xFF, 0xFF);
const BLACK: Rgb = Rgb(0, 0, 0);

pub fn preset(id: SubtitleStyleId) -> SubtitleStyle {
    match id {
        SubtitleStyleId::Classic => SubtitleStyle {
            id,
            name: "Classic",
            font_file: "Montserrat-ExtraBold.ttf",
            font_name: "Montserrat ExtraBold",
            bold: false,
            size: 84.0,
            text: WHITE,
            accent: Rgb(0xFF, 0xD4, 0x00),
            outline: 6.0,
            outline_color: BLACK,
            outline_alpha: 0,
            shadow: 3.0,
            shadow_color: BLACK,
            shadow_alpha: 0x60,
            blur: 0.0,
            bounce: true,
            plate: None,
            uppercase: false,
        },
        SubtitleStyleId::Box => SubtitleStyle {
            id,
            name: "Box",
            font_file: "Montserrat-Bold.ttf",
            font_name: "Montserrat",
            bold: true,
            size: 80.0,
            text: WHITE,
            accent: Rgb(0x00, 0xE5, 0xFF),
            outline: 0.0,
            outline_color: BLACK,
            outline_alpha: 0,
            shadow: 0.0,
            shadow_color: BLACK,
            shadow_alpha: 0,
            blur: 0.0,
            bounce: false,
            plate: Some(Plate {
                color: Rgb(0x10, 0x10, 0x10),
                alpha: 0x50,
                pad_x: 26.0,
                pad_y: 10.0,
                radius: 22.0,
            }),
            uppercase: false,
        },
        SubtitleStyleId::Minimal => SubtitleStyle {
            id,
            name: "Minimal",
            font_file: "Inter-SemiBold.ttf",
            font_name: "Inter SemiBold",
            bold: false,
            size: 72.0,
            // Неактивные — светло-серые, а не полупрозрачные: прозрачный текст на светлом
            // фоне (белая рубашка в кадре) почти не читался.
            text: Rgb(0xBE, 0xBE, 0xBE),
            accent: WHITE,
            outline: 3.0,
            outline_color: BLACK,
            outline_alpha: 0x40,
            shadow: 2.0,
            shadow_color: BLACK,
            shadow_alpha: 0x90,
            blur: 6.0,
            bounce: false,
            plate: None,
            uppercase: false,
        },
    }
}

/// Все пресеты для UI; названия — на языке `l`.
pub fn list(l: crate::i18n::Lang) -> Vec<SubtitleStyleInfo> {
    SubtitleStyleId::ALL
        .into_iter()
        .map(|id| SubtitleStyleInfo {
            name: crate::i18n::subtitles::style_name(l, id),
            ..preset(id).info()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::subtitles::fonts::FONT_FILES;

    #[test]
    fn default_and_unknown_resolve_to_classic() {
        assert_eq!(
            SubtitleStyleId::resolve("box"),
            (SubtitleStyleId::Box, None)
        );
        let (id, warn) = SubtitleStyleId::resolve("default");
        assert_eq!(id, SubtitleStyleId::Classic);
        assert!(warn.unwrap().contains("Classic"));
        let (id, warn) = SubtitleStyleId::resolve("neon");
        assert_eq!(id, SubtitleStyleId::Classic);
        assert!(warn.unwrap().contains("\"neon\""));
    }

    #[test]
    fn list_has_three_presets_one_default() {
        let l = list(crate::i18n::Lang::Ru);
        let ids: Vec<&str> = l.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["classic", "box", "minimal"]);
        assert_eq!(l.iter().filter(|s| s.is_default).count(), 1);
        assert!(l[0].is_default);
        assert_eq!(l[0].name, "Классика");
        assert_eq!(l[0].accent, "#FFD400");
        assert_eq!(l[2].font, "Inter SemiBold");
        let json = serde_json::to_string(&l[1]).unwrap();
        assert!(json.contains("\"id\":\"box\"") && json.contains("\"isDefault\":false"));
    }

    #[test]
    fn presets_use_bundled_fonts_and_no_uppercase() {
        for id in SubtitleStyleId::ALL {
            let s = preset(id);
            assert!(FONT_FILES.contains(&s.font_file));
            assert!(!s.uppercase);
            // «Прыжок» — только у «Классики»: плашка не должна «дышать».
            assert_eq!(s.bounce, id == SubtitleStyleId::Classic);
        }
    }

    #[test]
    fn colors() {
        assert_eq!(Rgb(0xFF, 0xD4, 0x00).ass_style(0x60), "&H6000D4FF");
        assert_eq!(Rgb(0xFF, 0xD4, 0x00).ass_tag(), "&H00D4FF&");
    }
}
