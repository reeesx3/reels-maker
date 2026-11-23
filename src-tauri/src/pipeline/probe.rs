//! Метаданные исходника через ffprobe.
//!
//! `ffprobe -v error -print_format json -show_format -show_streams <path>` → [`SourceInfo`].
//! Первый этап задачи ([`ProbeStage`]) пишет результат в `source.json`.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::jobs::fsio::write_output;
use crate::jobs::model::{JobOptions, Stage};
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::jobs::store::{SOURCE_CHANGED, check_source};
use crate::sidecar::{CancellationToken, Sidecar, SidecarError, Sidecars, SpawnOptions};

/// Файл с [`SourceInfo`] в папке задачи.
pub const SOURCE_FILE: &str = "source.json";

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
    /// Начало контейнера, с (`format.start_time`). Это ноль шкалы видео: от него ffmpeg
    /// считает `-ss`, и от него же идут таймкоды транскрипции.
    #[serde(default)]
    pub start_time: Option<f64>,
    /// Цвет первого видеопотока (этап 6: HDR → SDR). У задач до этапа 6 поля нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorInfo>,
    /// Форма пикселя `"1:1"`, `"16:15"` (`sample_aspect_ratio`); `None` — не указана.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sar: Option<String>,
    /// Частоты дробью, как их отдаёт ffprobe: `r_frame_rate` и `avg_frame_rate`
    /// (`"30000/1001"`). У переменной частоты они расходятся.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_frame_rate: Option<String>,
}

impl SourceInfo {
    /// Нет сведений, нужных рендеру (`source.json` задачи до этапа 6).
    pub fn lacks_render_fields(&self) -> bool {
        self.color.is_none() || self.frame_rate.is_none() && self.avg_frame_rate.is_none()
    }

    /// Взять у свежего ffprobe поля, которых нет в старом `source.json`.
    pub fn merge_render_fields(&mut self, fresh: &SourceInfo) {
        if self.color.is_none() {
            self.color = fresh.color.clone();
        }
        if self.sar.is_none() {
            self.sar = fresh.sar.clone();
        }
        if self.frame_rate.is_none() {
            self.frame_rate = fresh.frame_rate.clone();
        }
        if self.avg_frame_rate.is_none() {
            self.avg_frame_rate = fresh.avg_frame_rate.clone();
        }
    }

    /// Форма пикселя числом (`16:15` → 1.0667); нет или `0:1` → 1.
    pub fn sar_value(&self) -> f64 {
        self.sar
            .as_deref()
            .and_then(|s| parse_rate(&s.replace(':', "/")))
            .unwrap_or(1.0)
    }
}

/// Диапазон яркости.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorRange {
    Tv,
    Pc,
}

/// Вид HDR по передаточной функции.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hdr {
    /// PQ (SMPTE ST 2084): HDR10, HDR10+, Dolby Vision профиль 8.1.
    Pq,
    /// HLG (ARIB STD-B67): телефоны, вещание.
    Hlg,
}

/// `source.json.color`: метки первого видеопотока как их называет ffprobe
/// (`bt709`, `bt2020nc`, `smpte2084`…); `null` — не указано.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorInfo {
    pub space: Option<String>,
    pub primaries: Option<String>,
    pub transfer: Option<String>,
    pub range: Option<ColorRange>,
    pub hdr: Option<Hdr>,
}

impl ColorInfo {
    fn from_stream(s: &RawStream) -> Self {
        let tag = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty() && !matches!(*t, "unknown" | "unspecified" | "reserved"))
                .map(str::to_owned)
        };
        let transfer = tag(&s.color_transfer);
        let hdr = match transfer.as_deref() {
            Some("smpte2084") => Some(Hdr::Pq),
            Some("arib-std-b67") => Some(Hdr::Hlg),
            _ => None,
        };
        let range = match s.color_range.as_deref() {
            Some("tv" | "mpeg" | "limited") => Some(ColorRange::Tv),
            Some("pc" | "jpeg" | "full") => Some(ColorRange::Pc),
            _ => None,
        };
        Self {
            space: tag(&s.color_space),
            primaries: tag(&s.color_primaries),
            transfer,
            range,
            hdr,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioInfo {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    /// Номер дорожки среди аудиодорожек файла (`-map 0:a:<N>`). Берём первую.
    #[serde(default)]
    pub stream_index: u32,
    /// Начало аудиодорожки, с. Позже начала контейнера — в начале wav нужна тишина.
    #[serde(default)]
    pub start_time: Option<f64>,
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
    start_time: Option<String>,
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
    start_time: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    sample_aspect_ratio: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    color_range: Option<String>,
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

/// `"0.023220"` → 0.02322; пусто или мусор → `None`.
fn parse_secs(s: Option<&str>) -> Option<f64> {
    s.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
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
        stream_index: 0,
        start_time: parse_secs(a.start_time.as_deref()),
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
        start_time: parse_secs(format.and_then(|f| f.start_time.as_deref())),
        color: Some(ColorInfo::from_stream(video)),
        sar: video
            .sample_aspect_ratio
            .clone()
            .filter(|s| s.split_once(':').is_some_and(|(n, d)| n != "0" && d != "0")),
        frame_rate: valid_rate(video.r_frame_rate.as_deref()),
        avg_frame_rate: valid_rate(video.avg_frame_rate.as_deref()),
    })
}

/// Частота дробью, если она осмысленна (`"0/0"` → `None`).
fn valid_rate(s: Option<&str>) -> Option<String> {
    s.filter(|r| parse_rate(r).is_some()).map(str::to_owned)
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

fn probe_args(path: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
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
    args
}

pub async fn probe(sidecars: &Sidecars, path: &Path) -> Result<SourceInfo, ProbeError> {
    probe_with_cancel(sidecars, path, None).await
}

/// [`probe`] с отменой: по токену ffprobe убивается, ошибка —
/// `ProbeError::Sidecar(SidecarError::Cancelled)`.
pub async fn probe_with_cancel(
    sidecars: &Sidecars,
    path: &Path,
    cancel: Option<CancellationToken>,
) -> Result<SourceInfo, ProbeError> {
    let meta = std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .ok_or_else(|| ProbeError::FileNotFound(path.display().to_string()))?;

    let opts = SpawnOptions {
        timeout: Some(PROBE_TIMEOUT),
        cancel,
        ..Default::default()
    };
    let out = sidecars
        .spawn(Sidecar::Ffprobe, probe_args(path), opts)?
        .wait()
        .await?;
    if !out.success() {
        return Err(ProbeError::NotAVideo(ffprobe_error_detail(
            &out.stderr_text(),
            path,
        )));
    }
    parse_ffprobe_json(&out.stdout_text(), meta.len())
}

/// Этап `probe`: сверить отпечаток исходника, прочитать метаданные, проверить, что из
/// видео можно делать ролики, и атомарно записать `source.json`.
pub struct ProbeStage;

impl StageRunner for ProbeStage {
    fn stage(&self) -> Stage {
        Stage::Probe
    }

    fn outputs(&self) -> Vec<String> {
        vec![SOURCE_FILE.into()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            check_source(&ctx.job).map_err(StageError::failed)?;
            let path = Path::new(&ctx.job.source_path);
            ctx.log
                .command(Stage::Probe, Sidecar::Ffprobe.exe_name(), &probe_args(path));
            ctx.progress.report(10.0, Some("Чтение метаданных"));

            let info = probe_with_cancel(&ctx.sidecars, path, Some(ctx.cancel.clone()))
                .await
                .map_err(|e| probe_stage_error(ctx, e))?;
            ctx.log.write(Some(Stage::Probe), &describe(&info));
            check_usable(&info, &ctx.job.options)?;

            let json = serde_json::to_vec_pretty(&info).map_err(|e| {
                StageError::with_detail("Не удалось сохранить сведения о видео", e.to_string())
            })?;
            write_output(&ctx.dir.join(SOURCE_FILE), &json).map_err(|e| {
                StageError::with_detail("Не удалось сохранить сведения о видео", e.to_string())
            })
        })
    }
}

/// Ошибка ffprobe → понятный текст; подробности — в `job.log`.
fn probe_stage_error(ctx: &StageCtx, e: ProbeError) -> StageError {
    match e {
        ProbeError::FileNotFound(_) => StageError::failed(SOURCE_CHANGED),
        ProbeError::NotAVideo(detail) => {
            StageError::with_detail("Файл не похож на видео или повреждён", detail)
        }
        ProbeError::NoVideoStream => StageError::failed("В файле нет видеодорожки — это не видео"),
        ProbeError::BadOutput(detail) => {
            StageError::with_detail("Не удалось прочитать сведения о видео", detail)
        }
        ProbeError::Sidecar(e) => ctx.sidecar_error(e),
    }
}

/// Можно ли делать ролики из этого видео.
pub fn check_usable(info: &SourceInfo, options: &JobOptions) -> Result<(), StageError> {
    if !info.has_audio {
        return Err(StageError::failed(
            "В видео нет звука — нечего распознавать",
        ));
    }
    if info.duration_sec < options.min_sec {
        return Err(StageError::with_detail(
            format!(
                "Видео короче {} с — из него не сделать ролик",
                options.min_sec
            ),
            format!("длительность {:.2} с", info.duration_sec),
        ));
    }
    Ok(())
}

/// Сводка для `job.log`.
fn describe(info: &SourceInfo) -> String {
    let audio = info.audio.as_ref().map_or_else(
        || "нет".to_owned(),
        |a| {
            format!(
                "{} {} Гц, каналов: {}, начало {:.3} с",
                a.codec,
                a.sample_rate,
                a.channels,
                a.start_time.unwrap_or(0.0)
            )
        },
    );
    let color = info.color.as_ref().map_or_else(
        || "нет сведений".to_owned(),
        |c| {
            let t = |v: &Option<String>| v.clone().unwrap_or_else(|| "?".into());
            let hdr = match c.hdr {
                Some(Hdr::Pq) => ", HDR PQ",
                Some(Hdr::Hlg) => ", HDR HLG",
                None => "",
            };
            format!(
                "{}/{}/{}{hdr}",
                t(&c.space),
                t(&c.primaries),
                t(&c.transfer)
            )
        },
    );
    format!(
        "{:.2} с, {}×{} (поворот {}°, SAR {}), {:.3} fps (r {}, avg {}), {}, цвет {color}, \
         начало {:.3} с, звук: {audio}",
        info.duration_sec,
        info.width,
        info.height,
        info.rotation,
        info.sar.as_deref().unwrap_or("?"),
        info.fps,
        info.frame_rate.as_deref().unwrap_or("?"),
        info.avg_frame_rate.as_deref().unwrap_or("?"),
        info.video_codec,
        info.start_time.unwrap_or(0.0)
    )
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
                channels: 2,
                stream_index: 0,
                start_time: Some(0.0),
            })
        );
        assert_eq!(s.start_time, Some(0.0));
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

    fn stage_message(r: Result<(), StageError>) -> String {
        match r {
            Err(StageError::Failed { message, .. }) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn usable_checks() {
        let opts = JobOptions::default();
        let ok = parse_ffprobe_json(NORMAL, 0).unwrap();
        let mut long = ok.clone();
        long.duration_sec = 60.0;
        assert!(check_usable(&long, &opts).is_ok());

        // Нет звука.
        let mut silent = parse_ffprobe_json(NO_AUDIO, 0).unwrap();
        silent.duration_sec = 60.0;
        assert_eq!(
            stage_message(check_usable(&silent, &opts)),
            "В видео нет звука — нечего распознавать"
        );

        // Короче minSec (фикстура — 3 с).
        assert_eq!(
            stage_message(check_usable(&ok, &opts)),
            "Видео короче 15 с — из него не сделать ролик"
        );
        let short_opts = JobOptions {
            min_sec: 2.5,
            ..JobOptions::default()
        };
        assert!(check_usable(&ok, &short_opts).is_ok());
    }

    #[test]
    fn color_sdr_bt709() {
        let s = parse_ffprobe_json(include_str!("fixtures/color_sdr.json"), 0).unwrap();
        assert_eq!(
            s.color,
            Some(ColorInfo {
                space: Some("bt709".into()),
                primaries: Some("bt709".into()),
                transfer: Some("bt709".into()),
                range: Some(ColorRange::Tv),
                hdr: None,
            })
        );
        assert_eq!(s.frame_rate.as_deref(), Some("30000/1001"));
        assert_eq!(s.avg_frame_rate.as_deref(), Some("30000/1001"));
        assert_eq!(s.sar.as_deref(), Some("1:1"));
        assert_eq!(s.sar_value(), 1.0);
    }

    #[test]
    fn color_hlg_and_pq() {
        let hlg = parse_ffprobe_json(include_str!("fixtures/color_hlg.json"), 0).unwrap();
        let c = hlg.color.unwrap();
        assert_eq!(c.hdr, Some(Hdr::Hlg));
        assert_eq!(c.transfer.as_deref(), Some("arib-std-b67"));
        assert_eq!(c.primaries.as_deref(), Some("bt2020"));
        assert_eq!(c.space.as_deref(), Some("bt2020nc"));
        assert_eq!(hlg.pix_fmt.as_deref(), Some("yuv420p10le"));
        assert_eq!(hlg.frame_rate.as_deref(), Some("50/1"));

        let pq = parse_ffprobe_json(include_str!("fixtures/color_pq.json"), 0).unwrap();
        assert_eq!(pq.color.as_ref().unwrap().hdr, Some(Hdr::Pq));
        assert_eq!((pq.width, pq.height), (3840, 2160));
        assert_eq!(pq.frame_rate.as_deref(), Some("60000/1001"));
    }

    #[test]
    fn color_without_tags_and_anamorphic() {
        // Нет меток цвета: поле есть, значения null.
        let s = parse_ffprobe_json(NORMAL, 0).unwrap();
        assert_eq!(
            s.color,
            Some(ColorInfo {
                space: None,
                primaries: None,
                transfer: None,
                range: None,
                hdr: None
            })
        );
        let a = parse_ffprobe_json(include_str!("fixtures/color_anam.json"), 0).unwrap();
        assert_eq!(a.sar.as_deref(), Some("16:15"));
        assert!((a.sar_value() - 16.0 / 15.0).abs() < 1e-9);
        // «unknown» и «0:1» считаются отсутствующими.
        let json = r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":640,
            "height":360,"avg_frame_rate":"0/0","r_frame_rate":"25/1","sample_aspect_ratio":"0:1",
            "color_transfer":"unknown","color_range":"pc"}],"format":{"duration":"1"}}"#;
        let s = parse_ffprobe_json(json, 0).unwrap();
        assert_eq!(s.sar, None);
        assert_eq!(s.sar_value(), 1.0);
        assert_eq!(s.avg_frame_rate, None);
        assert_eq!(s.frame_rate.as_deref(), Some("25/1"));
        let c = s.color.unwrap();
        assert_eq!((c.transfer, c.range), (None, Some(ColorRange::Pc)));
    }

    #[test]
    fn old_source_json_is_valid_and_merged() {
        // source.json задачи до этапа 6 — без color, sar и частот дробью.
        let old = r#"{"durationSec":10.0,"width":1920,"height":1080,"fps":25.0,"rotation":0,
            "displayWidth":1920,"displayHeight":1080,"videoCodec":"h264","pixFmt":"yuv420p",
            "bitrate":null,"sizeBytes":1,"hasAudio":true,"audio":null,"startTime":0.0}"#;
        let mut s: SourceInfo = serde_json::from_str(old).unwrap();
        assert!(s.lacks_render_fields());
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("color") && !json.contains("sar"), "{json}");
        let fresh = parse_ffprobe_json(include_str!("fixtures/color_hlg.json"), 0).unwrap();
        s.merge_render_fields(&fresh);
        assert!(!s.lacks_render_fields());
        assert_eq!(s.color.unwrap().hdr, Some(Hdr::Hlg));
        assert_eq!(s.frame_rate.as_deref(), Some("50/1"));
        // Новая запись — с полями.
        let new = serde_json::to_string(&fresh).unwrap();
        assert!(new.contains(r#""color":{"space":"bt2020nc""#), "{new}");
        assert!(new.contains(r#""hdr":"hlg""#) && new.contains(r#""frameRate":"50/1""#));
    }

    #[test]
    fn describe_is_readable() {
        let s = describe(&parse_ffprobe_json(NORMAL, 0).unwrap());
        assert!(s.contains("1920×1080"), "{s}");
        assert!(s.contains("aac 48000 Гц"), "{s}");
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

    pub(crate) async fn make_video(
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
            .run(
                Sidecar::Ffmpeg,
                &args,
                &crate::sidecar::RunOptions::default(),
            )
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
