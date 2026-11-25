//! Правка клипа: проверка и нормализация в Rust (UI присылает намерение, Rust решает).
//!
//! [`apply`] — изменить клип по `patch`: границы (по словам; отступы и пределы ±10 с /
//! 15–60 с), заголовок, текст субтитров, стиль, кадр, ручные сдвиги. При первой правке
//! клипа снимается `original`; `rev` растёт при любой правке, кроме заголовка (заголовок
//! не меняет ролик — только имя копии). [`reset`] — «Вернуть как предложил AI».
//! [`new_user_clip`] — свой клип.

use serde::Deserialize;

use super::bounds::{self, Limits};
use super::crop::normalize_overrides;
use super::text;
use crate::jobs::model::CropMode;
use crate::pipeline::highlights::boundaries::pad;
use crate::pipeline::highlights::params::HighlightParams;
use crate::pipeline::highlights::schema::{first_words, truncate_chars};
use crate::pipeline::highlights::select::{
    Clip, ClipOrigin, ClipOriginal, ClipProvider, ClipStatus, CropOverride, EditedWord,
};
use crate::pipeline::subtitles::styles::SubtitleStyleId;
use crate::pipeline::transcribe::words::Word;

/// Заголовок — не длиннее, символов.
pub const TITLE_MAX: usize = 80;
/// Слов в заголовке своего клипа по умолчанию.
const TITLE_WORDS: usize = 6;

/// `null` в JSON → `Some(None)` («очистить»), нет поля → `None` («не менять»).
fn double<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

/// Что меняет правка (нет поля — не менять).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClipPatch {
    pub start_word: Option<usize>,
    pub end_word: Option<usize>,
    pub title: Option<String>,
    /// Текст субтитров (шкала видео). Совпал с транскриптом — правка текста снимается.
    pub words: Option<Vec<EditedWord>>,
    /// `"classic" | "box" | "minimal" | "none"`; совпал со стилем задачи — без
    /// переопределения.
    pub subtitle_style: Option<String>,
    pub crop: Option<CropMode>,
    pub crop_overrides: Option<Vec<CropOverride>>,
    #[serde(default, deserialize_with = "double")]
    pub crop_x: Option<Option<f64>>,
}

impl ClipPatch {
    fn only_title(&self) -> bool {
        self.title.is_some()
            && self.start_word.is_none()
            && self.end_word.is_none()
            && self.words.is_none()
            && self.subtitle_style.is_none()
            && self.crop.is_none()
            && self.crop_overrides.is_none()
            && self.crop_x.is_none()
    }
}

/// Всё, что нужно для проверки правки.
pub struct EditCtx<'a> {
    pub words: &'a [Word],
    pub duration: f64,
    /// Стиль и кадр задачи (`JobOptions`).
    pub job_style: &'a str,
    pub job_crop: CropMode,
    /// Наибольший `x` кропа, px кадра рендера (`srcW − cropW`).
    pub max_x: f64,
    pub params: &'a HighlightParams,
}

/// Стиль субтитров: пресет или «без субтитров».
pub fn parse_style(s: &str) -> Result<Option<SubtitleStyleId>, String> {
    match s {
        "none" => Ok(None),
        other => SubtitleStyleId::parse(other)
            .map(Some)
            .ok_or_else(|| format!("Неизвестный стиль субтитров «{other}»")),
    }
}

/// Стиль, которым делаются субтитры клипа (`None` — без субтитров).
pub fn effective_style(clip: &Clip, job_style: &str) -> Option<SubtitleStyleId> {
    match clip.subtitle_style.as_deref() {
        Some(s) => parse_style(s).unwrap_or(Some(SubtitleStyleId::DEFAULT)),
        None if job_style == "none" => None,
        None => Some(SubtitleStyleId::resolve(job_style).0),
    }
}

/// Режим кадра клипа.
pub fn effective_crop(clip: &Clip, job_crop: CropMode) -> CropMode {
    clip.crop.unwrap_or(job_crop)
}

fn clean_title(t: &str) -> String {
    truncate_chars(
        &t.split_whitespace().collect::<Vec<_>>().join(" "),
        TITLE_MAX,
    )
}

/// Пределы ручек клипа.
pub fn limits_of(clip: &Clip, duration: f64) -> Limits {
    bounds::limits(&clip.base(), duration)
}

/// Применить правку. Ошибка — по-русски, для UI; клип не меняется.
pub fn apply(clip: &Clip, patch: &ClipPatch, ctx: &EditCtx<'_>) -> Result<Clip, String> {
    let mut c = clip.clone();
    let n = ctx.words.len();

    // Границы.
    if patch.start_word.is_some() || patch.end_word.is_some() {
        let s = patch.start_word.unwrap_or(c.start_word);
        let e = patch.end_word.unwrap_or(c.end_word);
        if s > e || e >= n {
            return Err("Неверные границы клипа".into());
        }
        let (start, end) = pad(ctx.words, s, e, ctx.duration, ctx.params);
        if let Some(why) = bounds::check(start, end, &limits_of(clip, ctx.duration)) {
            return Err(why);
        }
        if (s, e) != (c.start_word, c.end_word) {
            if let Some(w) = &c.words {
                c.words = Some(text::merge_words(
                    w,
                    ctx.words,
                    (c.start_word, c.end_word),
                    (s, e),
                    (start, end),
                ));
            }
            c.start_word = s;
            c.end_word = e;
            c.start = start;
            c.end = end;
        }
    }

    if let Some(t) = &patch.title {
        c.title = clean_title(t);
    }

    if let Some(w) = &patch.words {
        c.words = Some(w.clone());
    }
    if let Some(w) = &c.words {
        let w: Vec<EditedWord> = w
            .iter()
            .map(|x| EditedWord {
                w: x.w.trim().to_owned(),
                ..x.clone()
            })
            .filter(|x| !x.w.is_empty())
            .collect();
        // Сначала проверка (с допуском в 1 мс), потом прижать к границам.
        text::validate(&w, c.start, c.end)?;
        let w: Vec<EditedWord> = w
            .into_iter()
            .map(|x| EditedWord {
                start: x.start.max(c.start),
                end: x.end.min(c.end),
                ..x
            })
            .collect();
        c.words = if text::same_as_transcript(&w, ctx.words, c.start_word, c.end_word) {
            None
        } else {
            Some(w)
        };
    }

    if let Some(s) = &patch.subtitle_style {
        parse_style(s)?;
        c.subtitle_style = (s != ctx.job_style).then(|| s.clone());
    }
    if let Some(m) = patch.crop {
        c.crop = (m != ctx.job_crop).then_some(m);
    }
    if let Some(list) = &patch.crop_overrides {
        c.crop_overrides = normalize_overrides(list, ctx.max_x);
    }
    if let Some(x) = patch.crop_x {
        c.crop_x = x
            .filter(|v| v.is_finite())
            .map(|v| (v.clamp(0.0, ctx.max_x.max(0.0)) * 10.0).round() / 10.0);
    }

    if c == *clip {
        return Ok(c);
    }
    if c.original.is_none() {
        c.original = Some(clip.base());
    }
    if !patch.only_title() {
        c.rev = clip.rev + 1;
    }
    Ok(c)
}

/// «Вернуть как предложил AI»: границы и заголовок исходные, без правки текста, кадр — авто,
/// без ручных сдвигов. Стиль клипа остаётся (его сбрасывает «Стиль для всех»).
pub fn reset(clip: &Clip) -> Clip {
    let b = clip.base();
    let mut c = clip.clone();
    c.start = b.start;
    c.end = b.end;
    c.start_word = b.start_word;
    c.end_word = b.end_word;
    c.title = b.title;
    c.words = None;
    c.crop = None;
    c.crop_overrides.clear();
    c.crop_x = None;
    if c != *clip {
        c.rev = clip.rev + 1;
    }
    c
}

/// Следующий id своего клипа: `u01`, `u02`… (номера не переиспользуются).
pub fn next_user_id(clips: &[Clip]) -> String {
    let max = clips
        .iter()
        .filter_map(|c| c.id.strip_prefix('u').and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);
    format!("u{:02}", max + 1)
}

/// Свой клип по словам `s..=e`. Заголовок по умолчанию — первые слова.
pub fn new_user_clip(
    clips: &[Clip],
    s: usize,
    e: usize,
    title: Option<&str>,
    ctx: &EditCtx<'_>,
) -> Result<Clip, String> {
    let n = ctx.words.len();
    if s > e || e >= n {
        return Err("Выберите начало и конец клипа в тексте".into());
    }
    let (start, end) = pad(ctx.words, s, e, ctx.duration, ctx.params);
    let len = end - start;
    if len < bounds::MIN_LEN - 1e-3 {
        return Err(format!(
            "Клип короче {} с — выберите кусок подлиннее",
            bounds::MIN_LEN as u32
        ));
    }
    if len > bounds::MAX_LEN + 1e-3 {
        return Err(format!(
            "Клип длиннее {} с — выберите кусок покороче",
            bounds::MAX_LEN as u32
        ));
    }
    let title = title
        .map(clean_title)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| clean_title(&first_words(ctx.words, s, e, TITLE_WORDS)));
    Ok(Clip {
        id: next_user_id(clips),
        start_word: s,
        end_word: e,
        start,
        end,
        title: title.clone(),
        hook: String::new(),
        score: None,
        reason: String::new(),
        provider: ClipProvider::User,
        status: ClipStatus::Candidate,
        origin: ClipOrigin::User,
        hidden: false,
        original: Some(ClipOriginal {
            start,
            end,
            start_word: s,
            end_word: e,
            title,
        }),
        subtitle_style: None,
        crop: None,
        crop_overrides: Vec::new(),
        crop_x: None,
        words: None,
        rev: 0,
    })
}

/// Инварианты `clips.json` после правок (для тестов и проверки при записи): клипы AI в
/// исходном виде по score ↓ и не пересекаются; свои — в конце; длины правленых и своих —
/// 15–60 с; `words` внутри клипа и по возрастанию. Ошибки — списком.
pub fn check_invariants(clips: &[Clip]) -> Vec<String> {
    let mut errs = Vec::new();
    let ai: Vec<&Clip> = clips
        .iter()
        .filter(|c| c.origin == ClipOrigin::Ai)
        .collect();
    let first_user = clips.iter().position(|c| c.origin == ClipOrigin::User);
    if let Some(u) = first_user
        && clips[u..].iter().any(|c| c.origin == ClipOrigin::Ai)
    {
        errs.push("свои клипы не в конце".into());
    }
    for w in ai.windows(2) {
        if w[0].score < w[1].score {
            errs.push(format!("{} и {}: не по score", w[0].id, w[1].id));
        }
    }
    for (i, a) in ai.iter().enumerate() {
        for b in &ai[i + 1..] {
            let (x, y) = (a.base(), b.base());
            if x.end.min(y.end) - x.start.max(y.start) > 1e-3 {
                errs.push(format!("{} и {}: исходные клипы пересекаются", a.id, b.id));
            }
        }
    }
    for c in clips {
        let edited = c.origin == ClipOrigin::User || c.original.is_some();
        let len = c.end - c.start;
        if edited && !(bounds::MIN_LEN - 1e-3..=bounds::MAX_LEN + 1e-3).contains(&len) {
            errs.push(format!("{}: длина {len:.1} с вне 15–60", c.id));
        }
        if let Some(w) = &c.words
            && let Err(e) = text::validate(w, c.start, c.end)
        {
            errs.push(format!("{}: {e}", c.id));
        }
    }
    errs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(n: usize) -> Vec<Word> {
        let mut t = 1.0;
        (0..n)
            .map(|i| {
                let w = Word {
                    i,
                    w: format!("w{i}"),
                    start: t,
                    end: t + 0.4,
                    p: 0.9,
                };
                t += 0.5;
                w
            })
            .collect()
    }

    fn ctx(ws: &[Word]) -> EditCtx<'_> {
        static P: std::sync::OnceLock<HighlightParams> = std::sync::OnceLock::new();
        EditCtx {
            words: ws,
            duration: 1000.0,
            job_style: "classic",
            job_crop: CropMode::Auto,
            max_x: 876.0,
            params: P.get_or_init(HighlightParams::default),
        }
    }

    fn clip(ws: &[Word], s: usize, e: usize) -> Clip {
        let (start, end) = pad(ws, s, e, 1000.0, &HighlightParams::default());
        Clip::proposed(
            "c01".into(),
            s,
            e,
            start,
            end,
            "Заголовок".into(),
            "hook".into(),
            80,
            "r".into(),
            ClipProvider::Gemini,
        )
    }

    #[test]
    fn bounds_edit_snapshots_original_and_bumps_rev() {
        let ws = words(400);
        let c = clip(&ws, 100, 150); // ~25 с
        let p = ClipPatch {
            start_word: Some(96),
            end_word: Some(160),
            ..Default::default()
        };
        let d = apply(&c, &p, &ctx(&ws)).unwrap();
        assert_eq!((d.start_word, d.end_word), (96, 160));
        assert_eq!(d.original.as_ref().unwrap().start_word, 100);
        assert_eq!(d.rev, 1);
        assert!(d.edited());
        // Вторая правка — original прежний, rev 2.
        let d2 = apply(
            &d,
            &ClipPatch {
                end_word: Some(150),
                ..Default::default()
            },
            &ctx(&ws),
        )
        .unwrap();
        assert_eq!(d2.original, d.original);
        assert_eq!(d2.rev, 2);
        // Вернуть: исходные границы, rev 3, правок нет.
        let r = reset(&d2);
        assert_eq!((r.start_word, r.end_word, r.rev), (100, 150, 3));
        assert!(!r.edited());
    }

    #[test]
    fn invalid_edits_are_refused() {
        let ws = words(400);
        let c = clip(&ws, 100, 150);
        let cx = ctx(&ws);
        let bad = |p: ClipPatch| apply(&c, &p, &cx).unwrap_err();
        assert!(
            bad(ClipPatch {
                start_word: Some(140),
                ..Default::default()
            })
            .contains("короче 15")
        );
        assert!(
            bad(ClipPatch {
                start_word: Some(60),
                ..Default::default()
            })
            .contains("10 с")
        );
        assert!(
            bad(ClipPatch {
                end_word: Some(9999),
                ..Default::default()
            })
            .contains("Неверные")
        );
        assert!(
            bad(ClipPatch {
                subtitle_style: Some("neon".into()),
                ..Default::default()
            })
            .contains("стиль")
        );
        let out = ClipPatch {
            words: Some(vec![EditedWord {
                w: "x".into(),
                start: 0.0,
                end: 0.5,
            }]),
            ..Default::default()
        };
        assert!(bad(out).contains("вне клипа"));
        // Отказ не меняет клип: c как был.
        assert_eq!(c.rev, 0);
    }

    #[test]
    fn title_only_keeps_rev_and_words_equal_to_transcript_are_dropped() {
        let ws = words(400);
        let c = clip(&ws, 100, 150);
        let d = apply(
            &c,
            &ClipPatch {
                title: Some("  Новый   заголовок ".into()),
                ..Default::default()
            },
            &ctx(&ws),
        )
        .unwrap();
        assert_eq!(d.title, "Новый заголовок");
        assert_eq!(d.rev, 0);
        assert_eq!(d.original.as_ref().unwrap().title, "Заголовок");
        let same = text::from_transcript(&ws, 100, 150);
        let d = apply(
            &c,
            &ClipPatch {
                words: Some(same),
                ..Default::default()
            },
            &ctx(&ws),
        )
        .unwrap();
        assert_eq!(d, c, "правка без изменений — клип тот же");
        let mut w = text::from_transcript(&ws, 100, 150);
        w[3].w = "ИСПРАВЛЕНО".into();
        let d = apply(
            &c,
            &ClipPatch {
                words: Some(w),
                ..Default::default()
            },
            &ctx(&ws),
        )
        .unwrap();
        assert_eq!(d.words.as_ref().unwrap()[3].w, "ИСПРАВЛЕНО");
        assert_eq!(d.rev, 1);
    }

    #[test]
    fn style_and_crop_overrides_relative_to_job() {
        let ws = words(400);
        let c = clip(&ws, 100, 150);
        let cx = ctx(&ws);
        let d = apply(
            &c,
            &ClipPatch {
                subtitle_style: Some("classic".into()),
                crop: Some(CropMode::Auto),
                ..Default::default()
            },
            &cx,
        )
        .unwrap();
        assert_eq!(d, c, "стиль и кадр как у задачи — без переопределения");
        let d = apply(
            &c,
            &ClipPatch {
                subtitle_style: Some("none".into()),
                crop: Some(CropMode::Blur),
                crop_overrides: Some(vec![CropOverride {
                    from: 60.0,
                    to: 62.0,
                    x: 9999.0,
                }]),
                crop_x: Some(Some(5000.0)),
                ..Default::default()
            },
            &cx,
        )
        .unwrap();
        assert_eq!(d.subtitle_style.as_deref(), Some("none"));
        assert_eq!(effective_style(&d, "classic"), None);
        assert_eq!(d.crop, Some(CropMode::Blur));
        assert_eq!(d.crop_overrides[0].x, 876.0);
        assert_eq!(d.crop_x, Some(876.0));
        // null — снять «для всего клипа».
        let p: ClipPatch = serde_json::from_str(r#"{"cropX":null,"cropOverrides":[]}"#).unwrap();
        let e = apply(&d, &p, &cx).unwrap();
        assert_eq!((e.crop_x, e.crop_overrides.len()), (None, 0));
        assert!(serde_json::from_str::<ClipPatch>(r#"{"bogus":1}"#).is_err());
    }

    #[test]
    fn edited_words_follow_bounds() {
        let ws = words(400);
        let c = clip(&ws, 100, 150);
        let mut w = text::from_transcript(&ws, 100, 150);
        w[0].w = "ПЕРВОЕ".into();
        w[50].w = "ПОСЛЕДНЕЕ".into();
        let cx = ctx(&ws);
        let d = apply(
            &c,
            &ClipPatch {
                words: Some(w),
                ..Default::default()
            },
            &cx,
        )
        .unwrap();
        // Расширили: правка остаётся, новые слова — из транскрипта.
        let e = apply(
            &d,
            &ClipPatch {
                start_word: Some(95),
                end_word: Some(155),
                ..Default::default()
            },
            &cx,
        )
        .unwrap();
        let ew = e.words.as_ref().unwrap();
        assert_eq!(ew.len(), 61);
        assert_eq!(ew[0].w, "w95");
        assert_eq!(ew[5].w, "ПЕРВОЕ");
        assert_eq!(ew[55].w, "ПОСЛЕДНЕЕ");
        // Сузили: «ПЕРВОЕ» ушло, «ПОСЛЕДНЕЕ» осталось.
        let f = apply(
            &e,
            &ClipPatch {
                start_word: Some(110),
                ..Default::default()
            },
            &cx,
        )
        .unwrap();
        let fw = f.words.as_ref().unwrap();
        assert!(fw.iter().all(|x| x.w != "ПЕРВОЕ"));
        assert!(fw.iter().any(|x| x.w == "ПОСЛЕДНЕЕ"));
        assert!(check_invariants(&[f]).is_empty());
    }

    #[test]
    fn user_clips() {
        let ws = words(400);
        let a = clip(&ws, 100, 150);
        let cx = ctx(&ws);
        let u = new_user_clip(std::slice::from_ref(&a), 200, 240, None, &cx).unwrap();
        assert_eq!(u.id, "u01");
        assert_eq!(u.title, "w200 w201 w202 w203 w204 w205");
        assert_eq!(
            (u.provider, u.origin, u.score),
            (ClipProvider::User, ClipOrigin::User, None)
        );
        let u2 = new_user_clip(&[a.clone(), u.clone()], 260, 300, Some(" Мой "), &cx).unwrap();
        assert_eq!((u2.id.as_str(), u2.title.as_str()), ("u02", "Мой"));
        assert!(
            new_user_clip(&[], 200, 205, None, &cx)
                .unwrap_err()
                .contains("короче")
        );
        assert!(
            new_user_clip(&[], 0, 200, None, &cx)
                .unwrap_err()
                .contains("длиннее")
        );
        // Свой клип пересекается с клипом AI — можно.
        let o = new_user_clip(std::slice::from_ref(&a), 110, 150, None, &cx).unwrap();
        assert!(check_invariants(&[a.clone(), u.clone(), o]).is_empty());
        // Свой клип не в конце — нарушение.
        assert!(!check_invariants(&[u, a]).is_empty());
        // JSON своего клипа: без score, provider/origin user.
        let j = serde_json::to_value(&u2).unwrap();
        assert!(j.get("score").is_none());
        assert_eq!(j["provider"], "user");
        assert_eq!(j["origin"], "user");
    }

    #[test]
    fn old_clips_json_reads_as_is() {
        let old = r#"{"id":"c01","startWord":1,"endWord":9,"start":1.0,"end":20.0,"title":"t","hook":"h","score":70,"reason":"r","provider":"groq","status":"candidate"}"#;
        let c: Clip = serde_json::from_str(old).unwrap();
        assert_eq!(
            (c.origin, c.hidden, c.rev, c.score),
            (ClipOrigin::Ai, false, 0, Some(70))
        );
        assert!(c.original.is_none() && c.words.is_none() && !c.edited());
        // Без правок пишется как раньше — ни одного нового поля.
        assert_eq!(serde_json::to_string(&c).unwrap(), old);
    }
}
