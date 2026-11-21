//! Метаданные исходника через ffprobe.
//!
//! `ffprobe -v error -print_format json -show_format -show_streams <path>` → [`SourceInfo`].
//! На этапе 2 из этого получится `source.json` задачи.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::sidecar::{RunOptions, Sidecar, SidecarError, Sidecars};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// `source.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub duration_sec: f64,
    /// Размер кадра как он закодирован (до поворота).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Поворот при показе по часовой стрелке: 0, 90, 180 или 270.
    /// Вертикальное видео с телефона обычно записано 1920×1080 с поворотом 90.
    pub rotation: u32,
    /// Размер кадра на экране, с учётом поворота.
    pub display_width: u32,
    pub display_height: u32,
    pub video_codec: String,
    pub pix_fmt: Option<String>,
    /// Общий битрейт файла, бит/с.
    pub bitrate: Option<u64>,
    pub size_bytes: u64,
    pub has_audio: bool,
    pub audio: Option<AudioInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioInfo {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
}

#[derive(Debug)]
pub enum ProbeError {
    FileNotFound(String),
    NotAVideo(String),
    NoVideoStream,
    Sidecar(SidecarError),
    BadOutput(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FileNotFound(p) => write!(f, "файл не найден: {p}"),
            Self::NotAVideo(detail) => write!(f, "это не видеофайл или он повреждён ({detail})"),
            Self::NoVideoStream => write!(f, "в файле нет видеопотока (только звук?)"),
            Self::Sidecar(e) => e.fmt(f),
            Self::BadOutput(e) => write!(f, "не удалось разобрать ответ ffprobe: {e}"),
        }
    }
}

impl std::error::Error for ProbeError {}

impl From<SidecarError> for ProbeError {
    fn from(e: SidecarError) -> Self {
        Self::Sidecar(e)
    }
}

// --- Сырой JSON ffprobe (только нужные поля; числа ffprobe часто отдаёт строками) ---

#[derive(Debug, Deserialize)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
}

#[derive(Debug, Deserialize)]
struct RawFormat {
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    #[serde(default)]
    disposition: RawDisposition,
    #[serde(default)]
    tags: RawTags,
    #[serde(default)]
    side_data_list: Vec<RawSideData>,
}

#[derive(Debug, Default, Deserialize)]
struct RawDisposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Debug, Default, Deserialize)]
struct RawTags {
    /// Старый способ записи поворота (по часовой).
    rotate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawSideData {
    side_data_type: Option<String>,
    /// Из displaymatrix: против часовой стрелки (ffprobe пишет -90 для «повернуть на 90 по часовой»).
    rotation: Option<f64>,
}

/// `"30000/1001"` → 29.97; `"0/0"`, мусор → `None`.
pub fn parse_rate(s: &str) -> Option<f64> {
    let (num, den) = match s.split_once('/') {
        Some((n, d)) => (n.trim().parse::<f64>().ok()?, d.trim().parse::<f64>().ok()?),
        None => (s.trim().parse::<f64>().ok()?, 1.0),
    };
    let v = num / den;
    (v.is_finite() && v > 0.0).then_some(v)
}

/// Привести угол к 0/90/180/270.
fn normalize_rotation(deg: f64) -> u32 {
    let quarter = (deg / 90.0).round() as i64;
    (quarter.rem_euclid(4) * 90) as u32
}

fn stream_rotation(s: &RawStream) -> u32 {
    let from_matrix = s
        .side_data_list
        .iter()
        .find(|d| d.side_data_type.as_deref() == Some("Display Matrix"))
        .and_then(|d| d.rotation);
    if let Some(ccw) = from_matrix {
        return normalize_rotation(-ccw);
    }
    s.tags
        .rotate
        .as_deref()
        .and_then(|r| r.trim().parse::<f64>().ok())
        .map(normalize_rotation)
        .unwrap_or(0)
}

/// Разобрать JSON ffprobe. `file_size` — запасной размер, если ffprobe его не отдал.
pub fn parse_ffprobe_json(json: &str, file_size: u64) -> Result<SourceInfo, ProbeError> {
    let raw: RawProbe =
        serde_json::from_str(json).map_err(|e| ProbeError::BadOutput(e.to_string()))?;

    // Обложка mp3/m4a — тоже «видеопоток», но с attached_pic: это не видео.
    let video = raw
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && s.disposition.attached_pic == 0)
        .ok_or(ProbeError::NoVideoStream)?;
    let audio = raw
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"));

    let width = video.width.unwrap_or(0);
    let height = video.height.unwrap_or(0);
    if width == 0 || height == 0 {
        return Err(ProbeError::NotAVideo(
            "не удалось определить размер кадра".into(),
        ));
    }

    let fps = video
        .avg_frame_rate
        .as_deref()
        .and_then(parse_rate)
        .or_else(|| video.r_frame_rate.as_deref().and_then(parse_rate))
        .unwrap_or(0.0);

    let format = raw.format.as_ref();
    let duration_sec = format
        .and_then(|f| f.duration.as_deref())
        .or(video.duration.as_deref())
        .and_then(|d| d.trim().parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| ProbeError::NotAVideo("не удалось определить длительность".into()))?;

    let rotation = stream_rotation(video);
    let (display_width, display_height) = if rotation % 180 == 90 {
        (height, width)
    } else {
        (width, height)
    };

    let audio = audio.map(|a| AudioInfo {
        codec: a.codec_name.clone().unwrap_or_default(),
        sample_rate: a
            .sample_rate
            .as_deref()
            .and_then(|r| r.parse().ok())
            .unwrap_or(0),
        channels: a.channels.unwrap_or(0),
    });

    Ok(SourceInfo {
        duration_sec,
        width,
        height,
        fps,
        rotation,
        display_width,
        display_height,
        video_codec: video.codec_name.clone().unwrap_or_default(),
        pix_fmt: video.pix_fmt.clone(),
        bitrate: format
            .and_then(|f| f.bit_rate.as_deref())
            .and_then(|b| b.parse().ok()),
        size_bytes: format
            .and_then(|f| f.size.as_deref())
            .and_then(|s| s.parse().ok())
            .unwrap_or(file_size),
        has_audio: audio.is_some(),
        audio,
    })
}

/// Сообщение ffprobe без префикса с путём: `C:\...\file.txt: Invalid data found...`.
fn ffprobe_error_detail(stderr: &str, path: &Path) -> String {
    let path_str = path.to_string_lossy();
    let line = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("ffprobe завершился с ошибкой");
    line.strip_prefix(path_str.as_ref())
        .map(|rest| rest.trim_start_matches(':').trim())
        .unwrap_or(line)
        .to_owned()
}

pub async fn probe(sidecars: &Sidecars, path: &Path) -> Result<SourceInfo, ProbeError> {
    let meta = std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .ok_or_else(|| ProbeError::FileNotFound(path.display().to_string()))?;

    let mut args: Vec<std::ffi::OsString> = [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ]
    .iter()
    .map(Into::into)
    .collect();
    args.push(path.as_os_str().to_owned());

    let out = sidecars
        .run(
            Sidecar::Ffprobe,
            &args,
            &RunOptions::with_timeout(PROBE_TIMEOUT),
        )
        .await?;
    if !out.success() {
        return Err(ProbeError::NotAVideo(ffprobe_error_detail(
            &out.stderr_text(),
            path,
        )));
    }
    parse_ffprobe_json(&out.stdout_text(), meta.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: &str = include_str!("fixtures/normal.json");
    const NTSC: &str = include_str!("fixtures/ntsc.json");
    const ROTATED: &str = include_str!("fixtures/rotated.json");
    const NO_AUDIO: &str = include_str!("fixtures/noaudio.json");

    #[test]
    fn rates() {
        assert_eq!(parse_rate("30/1"), Some(30.0));
        assert!((parse_rate("30000/1001").unwrap() - 29.97003).abs() < 1e-4);
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("25"), Some(25.0));
        assert_eq!(parse_rate("x/y"), None);
    }

    #[test]
    fn rotations() {
        assert_eq!(normalize_rotation(90.0), 90);
        assert_eq!(normalize_rotation(-90.0), 270);
        assert_eq!(normalize_rotation(-270.0), 90);
        assert_eq!(normalize_rotation(180.0), 180);
        assert_eq!(normalize_rotation(-180.0), 180);
        assert_eq!(normalize_rotation(360.0), 0);
        assert_eq!(normalize_rotation(89.9), 90);
    }

    #[test]
    fn normal_video() {
        let s = parse_ffprobe_json(NORMAL, 0).unwrap();
        assert_eq!(s.duration_sec, 3.0);
        assert_eq!((s.width, s.height), (1920, 1080));
        assert_eq!((s.display_width, s.display_height), (1920, 1080));
        assert_eq!(s.fps, 30.0);
        assert_eq!(s.rotation, 0);
        assert_eq!(s.video_codec, "h264");
        assert_eq!(s.pix_fmt.as_deref(), Some("yuv420p"));
        assert_eq!(s.bitrate, Some(6_524_309));
        assert_eq!(s.size_bytes, 2_446_616);
        assert!(s.has_audio);
        assert_eq!(
            s.audio,
            Some(AudioInfo {
                codec: "aac".into(),
                sample_rate: 48_000,
                channels: 2
            })
        );
    }

    #[test]
    fn ntsc_29_97() {
        let s = parse_ffprobe_json(NTSC, 0).unwrap();
        assert!((s.fps - 29.97).abs() < 0.001, "{}", s.fps);
        assert_eq!(s.duration_sec, 2.0);
        assert_eq!(s.audio.unwrap().channels, 1);
    }

    #[test]
    fn phone_rotated_90() {
        // ffprobe: displaymatrix rotation = -90 → показывать повернув на 90° по часовой.
        let s = parse_ffprobe_json(ROTATED, 0).unwrap();
        assert_eq!(s.rotation, 90);
        assert_eq!((s.width, s.height), (1920, 1080));
        assert_eq!((s.display_width, s.display_height), (1080, 1920));
    }

    #[test]
    fn no_audio_mkv() {
        let s = parse_ffprobe_json(NO_AUDIO, 0).unwrap();
        assert!(!s.has_audio);
        assert_eq!(s.audio, None);
        assert_eq!(s.fps, 25.0);
        // У потоков mkv нет duration, берётся из format.
        assert_eq!(s.duration_sec, 2.0);
    }

    #[test]
    fn legacy_rotate_tag() {
        let json = r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":1280,"height":720,
            "avg_frame_rate":"30/1","tags":{"rotate":"270"}}],"format":{"duration":"1.5"}}"#;
        let s = parse_ffprobe_json(json, 777).unwrap();
        assert_eq!(s.rotation, 270);
        assert_eq!((s.display_width, s.display_height), (720, 1280));
        assert_eq!(s.size_bytes, 777, "без format.size берётся размер файла");
        assert_eq!(s.bitrate, None);
    }

    #[test]
    fn audio_with_cover_art_is_not_video() {
        let json = r#"{"streams":[
            {"codec_type":"audio","codec_name":"mp3","sample_rate":"44100","channels":2},
            {"codec_type":"video","codec_name":"mjpeg","width":600,"height":600,
             "avg_frame_rate":"0/0","disposition":{"attached_pic":1}}],
            "format":{"duration":"180.0"}}"#;
        assert!(matches!(
            parse_ffprobe_json(json, 0),
            Err(ProbeError::NoVideoStream)
        ));
        let json = r#"{"streams":[{"codec_type":"audio","codec_name":"aac"}],"format":{}}"#;
        assert!(matches!(
            parse_ffprobe_json(json, 0),
            Err(ProbeError::NoVideoStream)
        ));
    }

    #[test]
    fn garbage_output() {
        assert!(matches!(
            parse_ffprobe_json("not json", 0),
            Err(ProbeError::BadOutput(_))
        ));
    }

    #[test]
    fn error_detail_strips_path() {
        let p = Path::new(r"C:\Users\Иван\Видео\notes.txt");
        let stderr =
            "C:\\Users\\Иван\\Видео\\notes.txt: Invalid data found when processing input\r\n";
        assert_eq!(
            ffprobe_error_detail(stderr, p),
            "Invalid data found when processing input"
        );
    }

    #[tokio::test]
    async fn missing_file() {
        let err = probe(
            &crate::test_util::sidecars(),
            Path::new(r"C:\нет\такого файла.mp4"),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProbeError::FileNotFound(_)), "{err}");
    }

    // --- С настоящими ffmpeg/ffprobe ---

    async fn make_video(
        dir: &Path,
        name: &str,
        extra_input: &[&str],
        lavfi: &str,
    ) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut args: Vec<std::ffi::OsString> =
            ["-v", "error", "-y"].iter().map(Into::into).collect();
        args.extend(extra_input.iter().map(Into::into));
        for a in [
            "-f", "lavfi", "-i", lavfi, "-c:v", "libx264", "-pix_fmt", "yuv420p",
        ] {
            args.push(a.into());
        }
        args.push(path.as_os_str().to_owned());
        let out = crate::test_util::sidecars()
            .run(Sidecar::Ffmpeg, &args, &RunOptions::default())
            .await
            .unwrap();
        assert!(out.success(), "{}", out.stderr_text());
        path
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn real_probe_cyrillic_path() {
        let tmp = crate::test_util::TempDir::new("probe");
        let dir = tmp.path().join("Иван").join("Видео");
        std::fs::create_dir_all(&dir).unwrap();
        let path = make_video(
            &dir,
            "мой ролик.mp4",
            &[],
            "testsrc2=s=640x360:r=30000/1001:d=2",
        )
        .await;

        let s = probe(&crate::test_util::sidecars(), &path).await.unwrap();
        assert!((s.fps - 29.97).abs() < 0.001);
        assert!((s.duration_sec - 2.0).abs() < 0.1, "{}", s.duration_sec);
        assert_eq!((s.display_width, s.display_height), (640, 360));
        assert!(!s.has_audio);
        assert_eq!(s.size_bytes, std::fs::metadata(&path).unwrap().len());
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn real_probe_not_a_video() {
        let tmp = crate::test_util::TempDir::new("probe-bad");
        let path = tmp.path().join("заметки.mp4");
        std::fs::write(&path, "это не видео").unwrap();
        let err = probe(&crate::test_util::sidecars(), &path)
            .await
            .unwrap_err();
        assert!(matches!(err, ProbeError::NotAVideo(_)), "{err}");
    }
}
