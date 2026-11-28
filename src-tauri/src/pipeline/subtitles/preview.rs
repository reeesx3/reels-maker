//! Только debug: проверочное превью субтитров (не рендер этапа 6). ASS выбранным стилем
//! пишется в `preview/` (не в `subs/`), ffmpeg одним проходом делает кроп по центру 9:16
//! 540×960 (`-ss` до входа, `libx264 ultrafast`) без субтитров и с вшитыми субтитрами.
//! `REELS_SUBS_SAFEZONE=1` — поверх кадра с субтитрами рисуется рамка безопасной зоны.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::filter_path::{BT709_TAGS, subtitles_filter};
use super::params::SubtitleParams;
use super::styles::SubtitleStyleId;
use super::{clip_ass, load_fonts, read_inputs};
use crate::jobs::fsio::{rename_with_retry, write_output};
use crate::jobs::stages::StageError;
use crate::pipeline::highlights::preview::PREVIEW_DIR;
use crate::sidecar::{RunOptions, Sidecar, Sidecars, strip_verbatim};

/// Размер превью.
pub const PREVIEW_W: u32 = 540;
pub const PREVIEW_H: u32 = 960;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitlePreview {
    /// Кроп 9:16 без субтитров (для проверки в mpv с `--sub-file`).
    pub video: String,
    /// То же с вшитыми субтитрами.
    pub video_with_subs: String,
    pub ass: String,
}

/// Рамка безопасной зоны на кадре превью (`REELS_SUBS_SAFEZONE=1`).
pub fn safezone_from_env() -> bool {
    std::env::var("REELS_SUBS_SAFEZONE").is_ok_and(|v| v.trim() == "1")
}

/// Граф фильтров: кроп 9:16 → 540×960 (BT.709) → [plain] и [subs] (с субтитрами и, если
/// нужно, рамкой безопасной зоны).
pub fn filter_graph(ass: &Path, fonts_dir: &Path, safezone: bool, p: &SubtitleParams) -> String {
    let mut g = format!(
        "[0:v]crop=w=trunc(min(iw\\,ih*9/16)/2)*2:h=trunc(min(ih\\,iw*16/9)/2)*2,\
         scale={PREVIEW_W}:{PREVIEW_H}:out_color_matrix=bt709:out_range=tv,setsar=1,\
         format=yuv420p,{BT709_TAGS},split[plain][s0];[s0]{}",
        subtitles_filter(ass, fonts_dir)
    );
    if safezone {
        let k = f64::from(PREVIEW_W) / f64::from(p.play_res.0);
        let r = p.safe;
        g.push_str(&format!(
            ",drawbox=x={}:y={}:w={}:h={}:color=red@0.8:t=2",
            (r.x0 * k).round(),
            (r.y0 * k).round(),
            (r.width() * k).round(),
            ((r.y1 - r.y0) * k).round()
        ));
    }
    g.push_str("[subs]");
    g
}

fn encode_args() -> Vec<OsString> {
    [
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-crf",
        "26",
        "-pix_fmt",
        "yuv420p",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-color_range",
        "tv",
        "-c:a",
        "aac",
        "-b:a",
        "96k",
        "-movflags",
        "+faststart",
        "-f",
        "mp4",
        "-y",
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

/// Аргументы ffmpeg: один вход, два выхода. `-ss` и `-t` — опции входа: выходная `-t`
/// действовала бы только на первый выход, и второй кодировался бы до конца исходника.
pub fn preview_args(
    src: &Path,
    start: f64,
    len: f64,
    graph: &str,
    plain: &Path,
    subs: &Path,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["-hide_banner", "-nostdin", "-loglevel", "error", "-ss"]
        .iter()
        .map(OsString::from)
        .collect();
    a.push(format!("{start:.3}").into());
    a.extend(["-t".into(), format!("{len:.3}").into()]);
    a.push("-i".into());
    a.push(src.as_os_str().to_owned());
    a.extend(["-filter_complex".into(), graph.into()]);
    for (label, out) in [("[plain]", plain), ("[subs]", subs)] {
        a.extend(["-map".into(), label.into(), "-map".into(), "0:a:0?".into()]);
        a.extend(encode_args());
        a.push(out.as_os_str().to_owned());
    }
    a
}

fn err_text(e: StageError) -> String {
    match e {
        StageError::Cancelled => "cancelled".into(),
        StageError::Failed {
            message, detail, ..
        } => match detail {
            Some(d) => format!("{message} ({d})"),
            None => message,
        },
    }
}

/// Сделать превью субтитров клипа. `style` — `None`: стиль из опций задачи.
pub async fn export_subtitle_preview(
    sidecars: &Sidecars,
    job_dir: &Path,
    source: &Path,
    fonts_dir: &Path,
    job_style: &str,
    clip_id: &str,
    style: Option<&str>,
) -> Result<SubtitlePreview, String> {
    if clip_id.is_empty() || !clip_id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("invalid clip id: {clip_id}"));
    }
    let style = match style {
        Some(s) => SubtitleStyleId::parse(s).ok_or_else(|| format!("unknown style: {s}"))?,
        None => SubtitleStyleId::resolve(job_style).0,
    };
    let params = SubtitleParams::default();
    let fonts = load_fonts(fonts_dir, crate::i18n::Lang::En).map_err(err_text)?;
    let (clips, transcript) = read_inputs(job_dir, crate::i18n::Lang::En).map_err(err_text)?;
    let clip = clips
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| format!("no clip {clip_id}"))?;
    let doc = clip_ass(&transcript, clip, style, &fonts, &params)?;

    let dir = job_dir.join(PREVIEW_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let ass = dir.join(format!("{clip_id}.{style}.ass"));
    write_output(&ass, doc.text.as_bytes()).map_err(|e| format!("{}: {e}", ass.display()))?;

    let plain = dir.join(format!("{clip_id}.916.mp4"));
    let subs = dir.join(format!("{clip_id}.{style}.mp4"));
    let plain_part = dir.join(format!("{clip_id}.916.part.mp4"));
    let subs_part = dir.join(format!("{clip_id}.{style}.part.mp4"));
    let graph = filter_graph(&ass, fonts_dir, safezone_from_env(), &params);
    let args = preview_args(
        source,
        clip.start,
        clip.end - clip.start,
        &graph,
        &plain_part,
        &subs_part,
    );
    let res = sidecars
        .run(
            Sidecar::Ffmpeg,
            &args,
            &RunOptions {
                timeout: Duration::from_secs(180),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    if !res.success() {
        let _ = std::fs::remove_file(&plain_part);
        let _ = std::fs::remove_file(&subs_part);
        return Err(format!(
            "ffmpeg: code {:?}: {}",
            res.status.code(),
            crate::jobs::log::tail_lines(&res.stderr_text(), 5)
        ));
    }
    rename_with_retry(&plain_part, &plain).map_err(|e| e.to_string())?;
    rename_with_retry(&subs_part, &subs).map_err(|e| e.to_string())?;
    let show = |p: &PathBuf| strip_verbatim(p).display().to_string();
    Ok(SubtitlePreview {
        video: show(&plain),
        video_with_subs: show(&subs),
        ass: show(&ass),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_has_crop_scale_subs_and_optional_safezone() {
        let p = SubtitleParams::default();
        let g = filter_graph(
            Path::new(r"C:\j\preview\c01.classic.ass"),
            Path::new(r"C:\app\fonts"),
            false,
            &p,
        );
        assert!(g.starts_with("[0:v]crop=w=trunc(min(iw\\,ih*9/16)/2)*2:"));
        assert!(g.contains("scale=540:960:out_color_matrix=bt709:out_range=tv,setsar=1,format=yuv420p,setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv,split[plain][s0];[s0]subtitles=filename=C\\\\:/j/preview/c01.classic.ass:fontsdir=C\\\\:/app/fonts[subs]"));
        assert!(!g.contains("drawbox"));
        let g = filter_graph(Path::new("a.ass"), Path::new("f"), true, &p);
        assert!(
            g.ends_with(",drawbox=x=96:y=144:w=348:h=480:color=red@0.8:t=2[subs]"),
            "{g}"
        );
    }

    #[test]
    fn args_seek_before_input_two_outputs() {
        let a = preview_args(
            Path::new("in.mp4"),
            12.3456,
            20.0,
            "G",
            Path::new("p.mp4"),
            Path::new("s.mp4"),
        );
        let s: Vec<String> = a.iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let ss = s.iter().position(|x| x == "-ss").unwrap();
        let i = s.iter().position(|x| x == "-i").unwrap();
        assert!(ss < i);
        // Длительность — опция входа (иначе второй выход шёл бы до конца исходника).
        let t = s.iter().position(|x| x == "-t").unwrap();
        assert!(t < i && s[t + 1] == "20.000");
        assert_eq!(s.iter().filter(|x| *x == "-t").count(), 1);
        assert_eq!(s[ss + 1], "12.346");
        assert_eq!(s.iter().filter(|x| *x == "ultrafast").count(), 2);
        let p = s.iter().position(|x| x == "p.mp4").unwrap();
        assert_eq!(s[p - encode_args().len() - 1], "0:a:0?");
        assert_eq!(s.last().unwrap(), "s.mp4");
        assert!(s.contains(&"[plain]".to_owned()) && s.contains(&"[subs]".to_owned()));
    }
}
