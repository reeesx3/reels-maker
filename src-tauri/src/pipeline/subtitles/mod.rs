//! Этап `subtitles`: `clips.json` + `transcript.json` → `subs/<clipId>.ass` для каждого клипа.
//!
//! Сам генератор — чистая функция [`ass::generate`] (слова уже в отсчёте клипа, пресет,
//! метрики шрифтов, параметры → текст ASS). Этап только готовит слова и пишет файлы.
//! Холст 1080×1920, время от начала клипа, текст в безопасной зоне x 192–888, y 288–1248.
//! Шрифты в ASS не встраиваются: их подключает `fontsdir` фильтра `subtitles` (рендер) и
//! `--sub-fonts-dir` у mpv.

pub mod ass;
pub mod filter_path;
pub mod fonts;
pub mod layout;
pub mod metrics;
pub mod params;
#[cfg(debug_assertions)]
pub mod preview;
pub mod styles;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::time::Instant;

use ass::{AssDoc, generate};
use fonts::{FONTS_MISSING, missing_fonts};
use metrics::FontSet;
use params::SubtitleParams;
use styles::{SubtitleStyleId, preset};
use text::InputWord;

use crate::jobs::fsio::write_output;
use crate::jobs::model::Stage;
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::pipeline::highlights::select::{CLIPS_FILE, Clip, ClipsFile};
use crate::pipeline::transcribe::{TRANSCRIPT_FILE, Transcript};

pub const SUBS_DIR: &str = "subs";

/// Зависимости этапа.
pub struct SubtitleDeps {
    /// `<resource_dir>/fonts`.
    pub fonts_dir: PathBuf,
    pub params: SubtitleParams,
}

pub struct SubtitleStage {
    deps: SubtitleDeps,
}

impl SubtitleStage {
    pub fn new(deps: SubtitleDeps) -> Self {
        Self { deps }
    }
}

/// Слова клипа (`startWord..=endWord`) в отсчёте от начала клипа.
pub fn clip_words(transcript: &Transcript, clip: &Clip) -> Result<Vec<InputWord>, String> {
    let words = transcript
        .words
        .get(clip.start_word..=clip.end_word)
        .filter(|_| clip.start_word <= clip.end_word)
        .ok_or_else(|| {
            format!(
                "клип {}: слова {}..={} вне транскрипта ({} слов)",
                clip.id,
                clip.start_word,
                clip.end_word,
                transcript.words.len()
            )
        })?;
    Ok(words
        .iter()
        .map(|w| InputWord {
            text: w.w.clone(),
            start: w.start - clip.start,
            end: w.end - clip.start,
        })
        .collect())
}

/// ASS одного клипа (этап 9: смена стиля или текста одного клипа).
pub fn clip_ass(
    transcript: &Transcript,
    clip: &Clip,
    style: SubtitleStyleId,
    fonts: &FontSet,
    params: &SubtitleParams,
) -> Result<AssDoc, String> {
    let words = clip_words(transcript, clip)?;
    Ok(generate(
        &words,
        clip.end - clip.start,
        &preset(style),
        fonts,
        params,
    ))
}

/// Загрузить шрифты; ошибка — текст для пользователя + подробности.
pub fn load_fonts(dir: &std::path::Path) -> Result<FontSet, StageError> {
    let missing = missing_fonts(dir);
    if !missing.is_empty() {
        return Err(StageError::with_detail(
            FONTS_MISSING,
            format!("нет в {}: {}", dir.display(), missing.join(", ")),
        ));
    }
    FontSet::load(dir).map_err(|e| StageError::with_detail(FONTS_MISSING, e))
}

/// Прочитать `clips.json` и `transcript.json` папки задачи.
pub fn read_inputs(dir: &std::path::Path) -> Result<(ClipsFile, Transcript), StageError> {
    let clips_text = std::fs::read_to_string(dir.join(CLIPS_FILE)).map_err(|e| {
        StageError::with_detail(
            "Нет списка клипов — сначала нужно выбрать моменты",
            format!("{CLIPS_FILE}: {e}"),
        )
    })?;
    let clips: ClipsFile = serde_json::from_str(&clips_text).map_err(|e| {
        StageError::with_detail(
            "Список клипов повреждён — перезапустите выбор моментов",
            format!("{CLIPS_FILE}: {e}"),
        )
    })?;
    if clips.clips.is_empty() {
        return Err(StageError::failed(
            "Список клипов пуст — субтитры делать не для чего",
        ));
    }
    let tr_text = std::fs::read_to_string(dir.join(TRANSCRIPT_FILE)).map_err(|e| {
        StageError::with_detail(
            "Нет транскрипта — перезапустите распознавание речи",
            format!("{TRANSCRIPT_FILE}: {e}"),
        )
    })?;
    let transcript: Transcript = serde_json::from_str(&tr_text).map_err(|e| {
        StageError::with_detail(
            "Транскрипт повреждён — перезапустите распознавание речи",
            format!("{TRANSCRIPT_FILE}: {e}"),
        )
    })?;
    Ok((clips, transcript))
}

/// Запись отчёта по клипу для `job.log`.
pub fn report_line(clip_id: &str, doc: &AssDoc, words: usize) -> String {
    let r = &doc.report;
    let mut s = format!(
        "{clip_id}: слов {words}, строк {}, событий {}",
        r.lines, r.events
    );
    if !r.squeezed.is_empty() {
        s.push_str(&format!("; ужаты по ширине: {}", r.squeezed.join(", ")));
    }
    if !r.missing_glyphs.is_empty() {
        let list: String = r.missing_glyphs.iter().collect();
        s.push_str(&format!(
            "; нет в шрифте {} (libass подставит системный шрифт): {list}",
            preset(r.style).font_file
        ));
    }
    s
}

impl StageRunner for SubtitleStage {
    fn stage(&self) -> Stage {
        Stage::Subtitles
    }

    fn outputs(&self) -> Vec<String> {
        vec![SUBS_DIR.into()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            let t0 = Instant::now();
            let log = |msg: &str| ctx.log.write(Some(Stage::Subtitles), msg);
            // «Без субтитров» у задачи: строки только у клипов со своим стилем.
            let no_subs = ctx.job.options.subtitle_style == "none";
            let (style, warn) = if no_subs {
                (SubtitleStyleId::DEFAULT, None)
            } else {
                SubtitleStyleId::resolve(&ctx.job.options.subtitle_style)
            };
            if let Some(w) = warn {
                log(&w);
            }
            log(&format!(
                "стиль: {} («{}»), шрифты: {}",
                style,
                preset(style).name,
                self.deps.fonts_dir.display()
            ));
            let fonts = load_fonts(&self.deps.fonts_dir)?;
            let st = preset(style);
            log(&format!(
                "шрифт {} ({}), кегль {} (em {:.0} px)",
                st.font_name,
                st.font_file,
                st.size,
                st.size * fonts.get(st.font_file).em_per_size()
            ));
            let (clips, transcript) = read_inputs(&ctx.dir)?;
            let out_dir = ctx.dir.join(SUBS_DIR);
            std::fs::create_dir_all(&out_dir).map_err(|e| {
                StageError::with_detail("Не удалось создать папку субтитров", e.to_string())
            })?;

            let n = clips.clips.len();
            ctx.progress.report(0.0, None);
            for (i, clip) in clips.clips.iter().enumerate() {
                if ctx.cancel.is_cancelled() {
                    return Err(StageError::Cancelled);
                }
                if clip.id.is_empty() || !clip.id.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return Err(StageError::with_detail(
                        "Список клипов повреждён — перезапустите выбор моментов",
                        format!("неверный id клипа {:?}", clip.id),
                    ));
                }
                let path = out_dir.join(format!("{}.ass", clip.id));
                // Этап 9: стиль клипа вместо стиля задачи, «Без субтитров» — без файла;
                // правленый текст вместо слов транскрипта.
                let clip_style = match clip.subtitle_style.as_deref() {
                    None => Some(style),
                    Some(s) => crate::clips::normalize::parse_style(s)
                        .unwrap_or(Some(SubtitleStyleId::DEFAULT)),
                };
                let Some(clip_style) =
                    clip_style.filter(|_| !no_subs || clip.subtitle_style.is_some())
                else {
                    log(&format!("{}: без субтитров", clip.id));
                    ctx.progress.report((i + 1) as f64 * 100.0 / n as f64, None);
                    continue;
                };
                let doc = match &clip.words {
                    Some(w) => Ok(generate(
                        &crate::clips::layout::input_words(w, clip.start),
                        clip.end - clip.start,
                        &preset(clip_style),
                        &fonts,
                        &self.deps.params,
                    )),
                    None => clip_ass(&transcript, clip, clip_style, &fonts, &self.deps.params),
                }
                .map_err(|e| {
                    StageError::with_detail(
                        "Клипы не совпадают с транскриптом — перезапустите выбор моментов",
                        e,
                    )
                })?;
                write_output(&path, doc.text.as_bytes()).map_err(|e| {
                    StageError::with_detail(
                        "Не удалось записать субтитры",
                        format!("{}: {e}", path.display()),
                    )
                })?;
                log(&report_line(
                    &clip.id,
                    &doc,
                    clip.end_word - clip.start_word + 1,
                ));
                ctx.progress.report((i + 1) as f64 * 100.0 / n as f64, None);
            }
            log(&format!(
                "готово: {n} файлов за {} мс",
                t0.elapsed().as_millis()
            ));
            Ok(())
        })
    }
}
