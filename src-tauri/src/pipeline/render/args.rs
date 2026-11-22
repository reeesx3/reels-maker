//! Аргументы ffmpeg: проход замера громкости и основной проход клипа.
//!
//! `-ss`/`-t` — опции **входа**: быстрый seek, при перекодировании точный до кадра, шкала
//! выхода начинается с 0 (время в ASS уже от начала клипа). Выходной `-t` дополнительно
//! режет звук: без него AAC-дорожка выходила на ~70 мс длиннее клипа (выравнивание по
//! кадрам AAC + `apad`). `-loglevel info` — чтобы JSON `loudnorm` попал в stderr.

use std::ffi::OsString;
use std::path::Path;

use super::params::RenderParams;

fn os(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

fn input(src: &Path, start: f64, len: f64) -> Vec<OsString> {
    let mut a = os(&["-ss"]);
    a.push(format!("{start:.3}").into());
    a.push("-t".into());
    a.push(format!("{len:.3}").into());
    a.push("-i".into());
    a.push(crate::sidecar::strip_verbatim(src).into_os_string());
    a
}

/// Проход 1: только звук клипа через `loudnorm` в `null` (с `-progress` — для общего
/// прогресса и сторожа).
pub fn measure_args(
    src: &Path,
    start: f64,
    len: f64,
    stream: u32,
    p: &RenderParams,
) -> Vec<OsString> {
    let mut a = os(&[
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "info",
        "-progress",
        "pipe:1",
        "-stats_period",
        "0.5",
    ]);
    a.extend(input(src, start, len));
    a.extend(os(&["-vn", "-sn", "-dn", "-map"]));
    a.push(format!("0:a:{stream}").into());
    a.push("-af".into());
    a.push(super::loudness::measure_filter(&p.loudness).into());
    a.extend(os(&["-f", "null", "-"]));
    a
}

/// Основной проход: граф видео и звука, энкодер, метки BT.709, AAC, faststart.
#[allow(clippy::too_many_arguments)]
pub fn render_args(
    src: &Path,
    start: f64,
    len: f64,
    video_graph: &str,
    audio_graph: &str,
    video_encoder: &[String],
    p: &RenderParams,
    out: &Path,
) -> Vec<OsString> {
    let mut a = os(&[
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "info",
        "-progress",
        "pipe:1",
        "-stats_period",
        "0.5",
    ]);
    a.extend(input(src, start, len));
    a.push("-filter_complex".into());
    a.push(format!("{video_graph};{audio_graph}").into());
    a.extend(os(&[
        "-map",
        "[v]",
        "-map",
        "[a]",
        "-sn",
        "-dn",
        "-map_chapters",
        "-1",
        "-map_metadata",
        "-1",
    ]));
    a.extend(video_encoder.iter().map(OsString::from));
    a.extend(os(&[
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
    ]));
    a.push(format!("{}k", p.audio_kbps).into());
    a.push("-ar".into());
    a.push(p.audio_rate.to_string().into());
    a.extend(os(&["-ac", "2", "-t"]));
    a.push(format!("{len:.3}").into());
    a.extend(os(&["-movflags", "+faststart", "-f", "mp4", "-y"]));
    a.push(crate::sidecar::strip_verbatim(out).into_os_string());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strs(a: &[OsString]) -> Vec<String> {
        a.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn measure_seek_before_input() {
        let a = strs(&measure_args(
            Path::new(r"C:\Видео\мой ролик.mp4"),
            413.7,
            28.23,
            2,
            &RenderParams::default(),
        ));
        let i = a.iter().position(|x| x == "-i").unwrap();
        let ss = a.iter().position(|x| x == "-ss").unwrap();
        let t = a.iter().position(|x| x == "-t").unwrap();
        assert!(ss < i && t < i);
        assert_eq!(
            (a[ss + 1].as_str(), a[t + 1].as_str()),
            ("413.700", "28.230")
        );
        assert_eq!(a[i + 1], r"C:\Видео\мой ролик.mp4");
        let m = a.iter().position(|x| x == "-map").unwrap();
        assert_eq!(a[m + 1], "0:a:2");
        assert!(a.contains(&"-vn".to_owned()));
        assert!(a[a.len() - 3..] == ["-f", "null", "-"]);
    }

    #[test]
    fn render_layout() {
        let enc: Vec<String> = ["-c:v", "libx264", "-crf", "20"]
            .iter()
            .map(|s| (*s).into())
            .collect();
        let a = strs(&render_args(
            Path::new(r"\\?\C:\in.mp4"),
            10.0,
            20.5,
            "[0:v]null[v]",
            "[0:a:0]anull[a]",
            &enc,
            &RenderParams::default(),
            Path::new(r"C:\job\out\c01.mp4.part"),
        ));
        let i = a.iter().position(|x| x == "-i").unwrap();
        assert!(a.iter().position(|x| x == "-ss").unwrap() < i);
        // -t дважды: на входе и на выходе.
        let ts: Vec<usize> = a
            .iter()
            .enumerate()
            .filter(|(_, x)| *x == "-t")
            .map(|(k, _)| k)
            .collect();
        assert_eq!(ts.len(), 2);
        assert!(ts[0] < i && ts[1] > i);
        assert_eq!(a[ts[1] + 1], "20.500");
        assert_eq!(a[i + 1], r"C:\in.mp4", "без префикса \\\\?\\");
        let fc = a.iter().position(|x| x == "-filter_complex").unwrap();
        assert_eq!(a[fc + 1], "[0:v]null[v];[0:a:0]anull[a]");
        for flag in ["-sn", "-dn", "+faststart", "-map_chapters", "-map_metadata"] {
            assert!(a.contains(&flag.to_owned()), "{flag}");
        }
        let s = a.join(" ");
        assert!(s.contains("-map [v] -map [a]"));
        assert!(s.contains("-c:v libx264 -crf 20 -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv"));
        assert!(s.contains("-c:a aac -b:a 128k -ar 48000 -ac 2"));
        assert!(s.contains("-progress pipe:1"));
        assert!(s.ends_with("-f mp4 -y C:\\job\\out\\c01.mp4.part"));
    }
}
