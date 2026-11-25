//! Кадры для детекции лиц и склейки — один проход ffmpeg на клип.
//!
//! `-ss`/`-t` до входа — та же шкала, что у рендера и ASS (`t` от начала клипа). Геометрия та
//! же, что у рендера: автоповорот ffmpeg и `scale` до квадратного пикселя
//! ([`FramePlan::square`](crate::pipeline::render::graph::FramePlan)), поэтому доли кадра
//! детекции совпадают с долями кадра кропа. Граф делится (`split`):
//! - кадры: `fps` → `scale=<width>:-2` → JPEG `frames/<clipId>/00000.jpg, …`;
//! - склейки: на **полной** частоте уменьшенная копия → `scdet` → `metadata=print` только
//!   кадров с меткой склейки (`lavfi.scd.time`) в файл: время склейки — точная метка кадра.
//!   Все кадры идут дальше в `null`: с `sc_pass=1` у клипа без склеек выход `null` не получал
//!   ни одного кадра, и ffmpeg завершался ошибкой.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::params::ExtractParams;
use crate::pipeline::subtitles::filter_path::escape_filter_path;

/// Файл со склейками рядом с кадрами клипа (не JPEG — в область asset protocol не входит).
pub const CUTS_FILE: &str = "cuts.txt";

/// Кадр для детекции.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameRef {
    /// Время от начала клипа, с.
    pub t: f64,
    /// Абсолютный путь к JPEG.
    pub file: String,
}

/// Итог извлечения клипа.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extracted {
    pub clip_id: String,
    /// Размер кадра детекции.
    pub frame_w: u32,
    pub frame_h: u32,
    pub frames: Vec<FrameRef>,
    /// Склейки, с от начала клипа, по возрастанию.
    pub cuts: Vec<f64>,
    /// Время ffmpeg, мс.
    pub ms: u64,
}

fn os(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

/// Шаблон имён кадров для `image2`: `%` в пути удваивается.
fn frame_pattern(dir: &Path) -> OsString {
    let d = crate::sidecar::strip_verbatim(dir)
        .to_string_lossy()
        .replace('%', "%%");
    format!("{d}\\%05d.jpg").into()
}

/// Граф: кадры `[f]` и склейки `[s]`.
pub fn extract_graph(square: Option<(u32, u32)>, p: &ExtractParams, cuts_file: &Path) -> String {
    let sq = square
        .map(|(w, h)| format!("scale={w}:{h}:flags=bicubic,setsar=1,"))
        .unwrap_or_default();
    format!(
        "[0:v]{sq}split=2[f0][s0];\
         [f0]fps={fps},scale={w}:-2:flags=bicubic[f];\
         [s0]scale={sw}:-2:flags=fast_bilinear,scdet=threshold={t},\
         metadata=mode=print:key=lavfi.scd.time:file={cuts}[s]",
        fps = p.fps,
        w = p.width,
        sw = p.scene_width,
        t = p.scene_threshold,
        cuts = escape_filter_path(cuts_file),
    )
}

/// Аргументы ffmpeg извлечения кадров и склеек клипа.
pub fn extract_args(
    src: &Path,
    start: f64,
    len: f64,
    square: Option<(u32, u32)>,
    p: &ExtractParams,
    frames_dir: &Path,
) -> Vec<OsString> {
    let mut a = os(&[
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
        "-stats_period",
        "0.5",
        "-ss",
    ]);
    a.push(format!("{start:.3}").into());
    a.push("-t".into());
    a.push(format!("{len:.3}").into());
    a.push("-i".into());
    a.push(crate::sidecar::strip_verbatim(src).into_os_string());
    a.extend(os(&["-an", "-sn", "-dn", "-filter_complex"]));
    a.push(extract_graph(square, p, &frames_dir.join(CUTS_FILE)).into());
    a.extend(os(&[
        "-map",
        "[f]",
        "-fps_mode",
        "passthrough",
        "-c:v",
        "mjpeg",
        "-q:v",
    ]));
    a.push(p.jpeg_q.to_string().into());
    a.extend(os(&["-f", "image2", "-start_number", "0"]));
    a.push(frame_pattern(frames_dir));
    a.extend(os(&["-map", "[s]", "-f", "null", "-"]));
    a
}

/// Разбор вывода `metadata=print` после `scdet`: `(время, оценка)` склеек.
pub fn parse_cuts(text: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut score = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("lavfi.scd.score=") {
            score = v.trim().parse::<f64>().ok();
        } else if let Some(v) = line.strip_prefix("lavfi.scd.time=")
            && let Ok(t) = v.trim().parse::<f64>()
        {
            out.push((t, score.take().unwrap_or(0.0)));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// Склейки ближе `min_gap` к предыдущей оставленной отбрасываются (вспышки, монтаж через
/// кадр); время `0` (первый кадр) склейкой не считается.
pub fn merge_cuts(cuts: &[(f64, f64)], min_gap: f64) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for &(t, _) in cuts {
        if t <= 1e-6 {
            continue;
        }
        if out.last().is_none_or(|last| t - last >= min_gap) {
            out.push(t);
        }
    }
    out
}

/// Размер JPEG по маркеру SOF.
pub fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            i += 2;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]));
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            let h = u16::from_be_bytes([*bytes.get(i + 5)?, *bytes.get(i + 6)?]);
            let w = u16::from_be_bytes([*bytes.get(i + 7)?, *bytes.get(i + 8)?]);
            return Some((u32::from(w), u32::from(h)));
        }
        i += 2 + len;
    }
    None
}

/// Кадры в папке по порядку номеров: `t = номер / fps`.
pub fn list_frames(dir: &Path, fps: f64) -> std::io::Result<Vec<FrameRef>> {
    let mut items: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            let n = p
                .file_name()?
                .to_str()?
                .strip_suffix(".jpg")?
                .parse::<u32>()
                .ok()?;
            Some((n, p))
        })
        .collect();
    items.sort_by_key(|(n, _)| *n);
    Ok(items
        .into_iter()
        .map(|(n, p)| FrameRef {
            t: (f64::from(n) / fps * 1000.0).round() / 1000.0,
            file: crate::sidecar::strip_verbatim(&p).display().to_string(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_with_square_and_escaped_cuts_path() {
        let g = extract_graph(
            Some((1440, 1080)),
            &ExtractParams::default(),
            Path::new(r"C:\Users\Иван\jobs\x\frames\c01\cuts.txt"),
        );
        assert_eq!(
            g,
            "[0:v]scale=1440:1080:flags=bicubic,setsar=1,split=2[f0][s0];\
             [f0]fps=4,scale=320:-2:flags=bicubic[f];\
             [s0]scale=160:-2:flags=fast_bilinear,scdet=threshold=10,\
             metadata=mode=print:key=lavfi.scd.time:file=C\\\\:/Users/Иван/jobs/x/frames/c01/cuts.txt[s]"
        );
        let g = extract_graph(None, &ExtractParams::default(), Path::new("c.txt"));
        assert!(g.starts_with("[0:v]split=2"));
    }

    #[test]
    fn args_seek_before_input_and_percent_in_path() {
        let a = extract_args(
            Path::new(r"C:\v\in.mp4"),
            12.3456,
            20.0,
            None,
            &ExtractParams::default(),
            Path::new(r"C:\100%\frames\c01"),
        );
        let s: Vec<String> = a.iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let ss = s.iter().position(|x| x == "-ss").unwrap();
        let i = s.iter().position(|x| x == "-i").unwrap();
        assert!(ss < i);
        assert_eq!(s[ss + 1], "12.346");
        assert!(s.contains(&r"C:\100%%\frames\c01\%05d.jpg".to_owned()));
    }

    #[test]
    fn cuts_parsed_and_merged() {
        let text = "frame:0    pts:13      pts_time:0.52\n\
                    lavfi.scd.mafd=40.1\nlavfi.scd.score=35.2\nlavfi.scd.time=0.52\n\
                    frame:1    pts:200     pts_time:8\n\
                    lavfi.scd.mafd=20\nlavfi.scd.score=12.5\nlavfi.scd.time=8\n\
                    frame:2    pts:205     pts_time:8.2\n\
                    lavfi.scd.score=11\nlavfi.scd.time=8.2\n";
        let c = parse_cuts(text);
        assert_eq!(c, vec![(0.52, 35.2), (8.0, 12.5), (8.2, 11.0)]);
        assert_eq!(merge_cuts(&c, 0.5), vec![0.52, 8.0]);
        assert_eq!(merge_cuts(&[(0.0, 50.0), (3.0, 20.0)], 0.5), vec![3.0]);
    }

    #[test]
    fn jpeg_size_from_sof() {
        // SOI, APP0 (длина 4), SOF0: длина 17, точность 8, высота 180, ширина 320.
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        b.extend([0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0xB4, 0x01, 0x40, 0x03]);
        assert_eq!(jpeg_size(&b), Some((320, 180)));
        assert_eq!(jpeg_size(b"not a jpeg"), None);
    }
}
