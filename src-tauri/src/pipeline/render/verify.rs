//! Проверка готового ролика (решение 9): ffprobe + верхние атомы MP4.
//!
//! Требования — пересечение официальных рекомендаций YouTube, Instagram Reels и TikTok:
//! MP4 с `moov` перед `mdat` (faststart), H.264 High уровня ≤ 4.2, `yuv420p`, 1080×1920,
//! SAR 1:1, постоянная частота ≤ 60, метки BT.709, без матрицы поворота; AAC-LC 48 кГц
//! стерео; длительность = длина клипа ± 1 кадр; средний битрейт не выше потолка.
//! Edit list (ffmpeg пишет его для B-кадров и задержки AAC) только записывается: его
//! понимают все плееры, а платформы при загрузке перекодируют ролик.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use super::graph::Rate;
use crate::pipeline::probe::parse_rate;
use crate::sidecar::{CancellationToken, Sidecar, SidecarError, Sidecars, SpawnOptions};

/// Что должно получиться.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifySpec {
    pub width: u32,
    pub height: u32,
    pub rate: Rate,
    /// Длина клипа, с.
    pub len: f64,
    /// Допустимые длины роликов из опций задачи.
    pub min_sec: f64,
    pub max_sec: f64,
    /// Потолок среднего битрейта файла (видео + звук), бит/с.
    pub max_bitrate: u64,
    pub audio_rate: u32,
}

/// Сведения о годном ролике.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifyReport {
    pub width: u32,
    pub height: u32,
    /// Частота дробью (`"30000/1001"`).
    pub fps: String,
    pub duration_sec: f64,
    pub size_bytes: u64,
    /// Средний битрейт файла, бит/с.
    pub bitrate: u64,
    pub edit_lists: bool,
}

/// Ролик не прошёл проверку: причина по-русски (в `render.json`) и подробности (в лог).
#[derive(Debug, Clone, PartialEq)]
pub struct VerifyError {
    pub reason: String,
    pub detail: String,
}

impl VerifyError {
    fn new(reason: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            detail: detail.into(),
        }
    }
}

/// Верхние атомы MP4 и наличие edit list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AtomInfo {
    /// Типы верхних атомов по порядку (`ftyp`, `moov`, `mdat`…).
    pub top: Vec<String>,
    pub edit_lists: bool,
}

impl AtomInfo {
    pub fn moov_before_mdat(&self) -> bool {
        let pos = |t: &str| self.top.iter().position(|x| x == t);
        matches!((pos("moov"), pos("mdat")), (Some(m), Some(d)) if m < d)
    }
}

fn box_header<R: Read>(r: &mut R, remaining: u64) -> std::io::Result<Option<(String, u64, u64)>> {
    if remaining < 8 {
        return Ok(None);
    }
    let mut h = [0u8; 8];
    if r.read_exact(&mut h).is_err() {
        return Ok(None);
    }
    let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
    let kind = String::from_utf8_lossy(&h[4..8]).into_owned();
    let (size, header) = match size32 {
        1 => {
            let mut ext = [0u8; 8];
            r.read_exact(&mut ext)?;
            (u64::from_be_bytes(ext), 16)
        }
        0 => (remaining, 8),
        n => (u64::from(n), 8),
    };
    if size < header || size > remaining {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("атом {kind}: размер {size} вне файла"),
        ));
    }
    Ok(Some((kind, size, header)))
}

/// Найти `elst` внутри `moov` (контейнеры `trak` → `edts`).
fn has_elst(data: &[u8]) -> bool {
    let mut cur = std::io::Cursor::new(data);
    let len = data.len() as u64;
    loop {
        let remaining = len - cur.position();
        let Ok(Some((kind, size, header))) = box_header(&mut cur, remaining) else {
            break;
        };
        let start = cur.position() - header;
        let body = &data[(start + header) as usize..(start + size) as usize];
        match kind.as_str() {
            "elst" => return true,
            "trak" | "edts" if has_elst(body) => return true,
            _ => {}
        }
        cur.set_position(start + size);
    }
    false
}

/// Прочитать верхние атомы файла (и `moov` целиком — он маленький).
pub fn read_atoms(path: &Path) -> std::io::Result<AtomInfo> {
    let mut f = std::fs::File::open(path)?;
    let total = f.metadata()?.len();
    let mut info = AtomInfo::default();
    let mut pos = 0u64;
    while let Some((kind, size, header)) = box_header(&mut f, total - pos)? {
        if kind == "moov" && size < 64 * 1024 * 1024 {
            let mut body = vec![0u8; (size - header) as usize];
            f.read_exact(&mut body)?;
            info.edit_lists = has_elst(&body);
        }
        info.top.push(kind);
        pos += size;
        f.seek(SeekFrom::Start(pos))?;
    }
    Ok(info)
}

// --- ffprobe ---

#[derive(Debug, Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Debug, Deserialize)]
struct Format {
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    profile: Option<String>,
    level: Option<i64>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    sample_aspect_ratio: Option<String>,
    r_frame_rate: Option<String>,
    avg_frame_rate: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    color_range: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    duration: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Debug, Deserialize)]
struct SideData {
    side_data_type: Option<String>,
}

fn secs(s: &Option<String>) -> Option<f64> {
    s.as_deref()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn fmt_sec(v: f64) -> String {
    format!("{v:.2}").replace('.', ",")
}

/// Проверить ролик по выводу ffprobe и атомам. Чистая функция.
pub fn check(json: &str, atoms: &AtomInfo, spec: &VerifySpec) -> Result<VerifyReport, VerifyError> {
    let p: Probe = serde_json::from_str(json)
        .map_err(|e| VerifyError::new("Не удалось прочитать готовый ролик", e.to_string()))?;
    let v = p
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
        .ok_or_else(|| VerifyError::new("В ролике нет видео", "нет видеопотока"))?;
    let a = p
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .ok_or_else(|| VerifyError::new("Ролик получился без звука", "нет аудиопотока"))?;

    if !atoms.moov_before_mdat() {
        return Err(VerifyError::new(
            "Файл записан не полностью или без быстрого старта (moov после mdat)",
            format!("верхние атомы: {}", atoms.top.join(" ")),
        ));
    }
    let codec = v.codec_name.as_deref().unwrap_or("?");
    if codec != "h264" {
        return Err(VerifyError::new(
            format!("Неверный кодек видео: {codec}"),
            codec,
        ));
    }
    let profile = v.profile.as_deref().unwrap_or("?");
    if profile != "High" {
        return Err(VerifyError::new(
            format!("Профиль H.264 не High: {profile}"),
            profile,
        ));
    }
    let level = v.level.unwrap_or(0);
    if level > 42 || level <= 0 {
        return Err(VerifyError::new(
            format!("Уровень H.264 {:.1} вместо ≤ 4.2", level as f64 / 10.0),
            format!("level={level}"),
        ));
    }
    let (w, h) = (v.width.unwrap_or(0), v.height.unwrap_or(0));
    if (w, h) != (spec.width, spec.height) {
        return Err(VerifyError::new(
            format!("Неверный размер кадра {w}×{h}"),
            format!("ожидалось {}×{}", spec.width, spec.height),
        ));
    }
    let pix = v.pix_fmt.as_deref().unwrap_or("?");
    if pix != "yuv420p" {
        return Err(VerifyError::new(
            format!("Неверный формат пикселей: {pix}"),
            pix,
        ));
    }
    let sar = v.sample_aspect_ratio.as_deref().unwrap_or("1:1");
    if sar != "1:1" {
        return Err(VerifyError::new(
            format!("Пиксели не квадратные (SAR {sar})"),
            sar,
        ));
    }
    let r = v.r_frame_rate.as_deref().and_then(parse_rate);
    let avg = v.avg_frame_rate.as_deref().and_then(parse_rate);
    let want = spec.rate.as_f64();
    let close = |x: Option<f64>| x.is_some_and(|x| (x / want - 1.0).abs() < 0.002);
    if !close(r) || !close(avg) || want > 60.0 + 1e-6 {
        return Err(VerifyError::new(
            format!(
                "Частота кадров {} вместо {}",
                v.avg_frame_rate.as_deref().unwrap_or("?"),
                spec.rate
            ),
            format!(
                "r_frame_rate={:?} avg_frame_rate={:?}",
                v.r_frame_rate, v.avg_frame_rate
            ),
        ));
    }
    let tags = [
        v.color_space.as_deref(),
        v.color_transfer.as_deref(),
        v.color_primaries.as_deref(),
    ];
    if tags != [Some("bt709"); 3] || v.color_range.as_deref() != Some("tv") {
        return Err(VerifyError::new(
            "Нет меток цвета BT.709",
            format!("{tags:?} range={:?}", v.color_range),
        ));
    }
    if v.side_data_list
        .iter()
        .any(|d| d.side_data_type.as_deref() == Some("Display Matrix"))
    {
        return Err(VerifyError::new(
            "В ролике осталась матрица поворота",
            "side data Display Matrix",
        ));
    }
    let a_ok = a.codec_name.as_deref() == Some("aac")
        && a.profile.as_deref() == Some("LC")
        && a.sample_rate.as_deref() == Some(&spec.audio_rate.to_string())
        && a.channels == Some(2);
    if !a_ok {
        return Err(VerifyError::new(
            "Звук не AAC-LC 48 кГц стерео",
            format!(
                "{:?} {:?} {:?} Гц, каналов {:?}",
                a.codec_name, a.profile, a.sample_rate, a.channels
            ),
        ));
    }

    let frame = spec.rate.frame_sec();
    let vdur = secs(&v.duration)
        .or_else(|| p.format.as_ref().and_then(|f| secs(&f.duration)))
        .unwrap_or(0.0);
    if (vdur - spec.len).abs() > frame + 1e-3 {
        return Err(VerifyError::new(
            format!(
                "Длительность {} с вместо {} с",
                fmt_sec(vdur),
                fmt_sec(spec.len)
            ),
            format!(
                "видео {vdur:.3} с, клип {:.3} с, кадр {frame:.4} с",
                spec.len
            ),
        ));
    }
    // AAC выравнивается по кадрам в 1024 отсчёта.
    let adur = secs(&a.duration).unwrap_or(vdur);
    let aac_frame = 1024.0 / f64::from(spec.audio_rate.max(1));
    if (adur - spec.len).abs() > frame + aac_frame + 1e-3 {
        return Err(VerifyError::new(
            format!(
                "Длина звука {} с вместо {} с",
                fmt_sec(adur),
                fmt_sec(spec.len)
            ),
            format!("звук {adur:.3} с, клип {:.3} с", spec.len),
        ));
    }
    if vdur < spec.min_sec - frame || vdur > spec.max_sec + frame {
        return Err(VerifyError::new(
            format!(
                "Длительность {} с вне {}–{} с",
                fmt_sec(vdur),
                spec.min_sec,
                spec.max_sec
            ),
            format!("{vdur:.3}"),
        ));
    }
    let fmt = p.format.as_ref();
    let size = fmt
        .and_then(|f| f.size.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let bitrate = fmt
        .and_then(|f| f.bit_rate.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or_else(|| {
            if vdur > 0.0 {
                (size as f64 * 8.0 / vdur) as u64
            } else {
                0
            }
        });
    if bitrate > spec.max_bitrate {
        return Err(VerifyError::new(
            format!(
                "Битрейт {:.1} Мбит/с выше потолка {:.1}",
                bitrate as f64 / 1e6,
                spec.max_bitrate as f64 / 1e6
            ),
            format!("{bitrate} > {}", spec.max_bitrate),
        ));
    }
    Ok(VerifyReport {
        width: w,
        height: h,
        fps: spec.rate.to_string(),
        duration_sec: (vdur * 1000.0).round() / 1000.0,
        size_bytes: size,
        bitrate,
        edit_lists: atoms.edit_lists,
    })
}

/// Проверить файл: ffprobe (с отменой) + атомы.
pub async fn verify_file(
    sidecars: &Sidecars,
    path: &Path,
    spec: &VerifySpec,
    cancel: Option<CancellationToken>,
) -> Result<VerifyReport, VerifyError> {
    let unreadable = |d: String| VerifyError::new("Не удалось прочитать готовый ролик", d);
    let atoms = read_atoms(path).map_err(|e| unreadable(e.to_string()))?;
    let args: Vec<std::ffi::OsString> = vec![
        "-v".into(),
        "error".into(),
        "-print_format".into(),
        "json".into(),
        "-show_format".into(),
        "-show_streams".into(),
        crate::sidecar::strip_verbatim(path).into_os_string(),
    ];
    let out = sidecars
        .spawn(
            Sidecar::Ffprobe,
            &args,
            SpawnOptions {
                timeout: Some(Duration::from_secs(30)),
                cancel,
                ..Default::default()
            },
        )
        .map_err(|e: SidecarError| unreadable(e.to_string()))?
        .wait()
        .await
        .map_err(|e| unreadable(e.to_string()))?;
    if !out.success() {
        return Err(unreadable(out.stderr_text()));
    }
    check(&out.stdout_text(), &atoms, spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> VerifySpec {
        VerifySpec {
            width: 1080,
            height: 1920,
            rate: Rate::new(25, 1),
            len: 28.23,
            min_sec: 15.0,
            max_sec: 30.0,
            max_bitrate: 12_128_000,
            audio_rate: 48_000,
        }
    }

    fn atoms() -> AtomInfo {
        AtomInfo {
            top: vec!["ftyp".into(), "moov".into(), "free".into(), "mdat".into()],
            edit_lists: true,
        }
    }

    /// Настоящий вывод ffprobe по ролику чернового рендера (libx264, TEDx c01).
    const GOOD: &str = r#"{"streams":[
      {"codec_type":"video","codec_name":"h264","profile":"High","level":42,"width":1080,
       "height":1920,"pix_fmt":"yuv420p","sample_aspect_ratio":"1:1","r_frame_rate":"25/1",
       "avg_frame_rate":"25/1","color_range":"tv","color_space":"bt709","color_transfer":"bt709",
       "color_primaries":"bt709","duration":"28.240000"},
      {"codec_type":"audio","codec_name":"aac","profile":"LC","sample_rate":"48000","channels":2,
       "duration":"28.245333"}],
     "format":{"duration":"28.245333","size":"10200000","bit_rate":"2888000"}}"#;

    fn with(from: &str, to: &str) -> String {
        assert!(GOOD.contains(from), "{from}");
        GOOD.replace(from, to)
    }

    fn reason(json: &str) -> String {
        check(json, &atoms(), &spec()).unwrap_err().reason
    }

    #[test]
    fn good_file_passes() {
        let r = check(GOOD, &atoms(), &spec()).unwrap();
        assert_eq!((r.width, r.height, r.fps.as_str()), (1080, 1920, "25/1"));
        assert_eq!(r.duration_sec, 28.24);
        assert_eq!((r.size_bytes, r.bitrate), (10_200_000, 2_888_000));
        assert!(r.edit_lists);
    }

    #[test]
    fn readable_reasons() {
        assert_eq!(
            reason(&with("\"height\":1920", "\"height\":1918")),
            "Неверный размер кадра 1080×1918"
        );
        assert_eq!(
            reason(&with("\"profile\":\"High\"", "\"profile\":\"Main\"")),
            "Профиль H.264 не High: Main"
        );
        assert_eq!(
            reason(&with("\"level\":42", "\"level\":51")),
            "Уровень H.264 5.1 вместо ≤ 4.2"
        );
        assert_eq!(
            reason(&with(
                "\"pix_fmt\":\"yuv420p\"",
                "\"pix_fmt\":\"yuv420p10le\""
            )),
            "Неверный формат пикселей: yuv420p10le"
        );
        assert_eq!(
            reason(&with(
                "\"avg_frame_rate\":\"25/1\"",
                "\"avg_frame_rate\":\"2487/100\""
            )),
            "Частота кадров 2487/100 вместо 25/1"
        );
        assert_eq!(
            reason(&with(
                "\"color_transfer\":\"bt709\"",
                "\"color_transfer\":\"smpte2084\""
            )),
            "Нет меток цвета BT.709"
        );
        assert_eq!(
            reason(&with(
                "\"sample_aspect_ratio\":\"1:1\"",
                "\"sample_aspect_ratio\":\"4:3\""
            )),
            "Пиксели не квадратные (SAR 4:3)"
        );
        assert_eq!(
            reason(&with("\"channels\":2", "\"channels\":1")),
            "Звук не AAC-LC 48 кГц стерео"
        );
        assert_eq!(
            reason(&with(
                "\"duration\":\"28.240000\"",
                "\"duration\":\"27.100000\""
            )),
            "Длительность 27,10 с вместо 28,23 с"
        );
        assert_eq!(
            reason(&with(
                "\"bit_rate\":\"2888000\"",
                "\"bit_rate\":\"20000000\""
            )),
            "Битрейт 20.0 Мбит/с выше потолка 12.1"
        );
        assert_eq!(
            reason(&with(
                "\"color_primaries\":\"bt709\",",
                "\"color_primaries\":\"bt709\",\"side_data_list\":[{\"side_data_type\":\"Display Matrix\",\"rotation\":-90}],"
            )),
            "В ролике осталась матрица поворота"
        );
        let no_audio = r#"{"streams":[{"codec_type":"video","codec_name":"h264"}],"format":{}}"#;
        assert_eq!(reason(no_audio), "Ролик получился без звука");
        assert_eq!(reason("garbage"), "Не удалось прочитать готовый ролик");
        // moov после mdat.
        let late = AtomInfo {
            top: vec!["ftyp".into(), "mdat".into(), "moov".into()],
            edit_lists: false,
        };
        assert!(
            check(GOOD, &late, &spec())
                .unwrap_err()
                .reason
                .contains("moov после mdat")
        );
        // Длительность вне minSec…maxSec.
        let mut s = spec();
        s.max_sec = 25.0;
        assert!(
            check(GOOD, &atoms(), &s)
                .unwrap_err()
                .reason
                .contains("вне 15–25 с")
        );
        // Точность ±1 кадр: 28,27 при длине 28,23 и кадре 0,04 — годен.
        assert!(
            check(
                &with("\"duration\":\"28.240000\"", "\"duration\":\"28.270000\""),
                &atoms(),
                &spec()
            )
            .is_ok()
        );
    }

    fn mp4_box(kind: &str, body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(kind.as_bytes());
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn atoms_order_and_edit_lists() {
        let tmp = crate::test_util::TempDir::new("atoms");
        let elst = mp4_box("elst", &[0; 16]);
        let trak = mp4_box(
            "trak",
            &[mp4_box("tkhd", &[0; 8]), mp4_box("edts", &elst)].concat(),
        );
        let moov = mp4_box("moov", &[mp4_box("mvhd", &[0; 12]), trak].concat());
        let file = [
            mp4_box("ftyp", b"isom0000"),
            moov.clone(),
            mp4_box("mdat", &[1; 100]),
        ]
        .concat();
        let p = tmp.path().join("a.mp4");
        std::fs::write(&p, &file).unwrap();
        let a = read_atoms(&p).unwrap();
        assert_eq!(a.top, vec!["ftyp", "moov", "mdat"]);
        assert!(a.moov_before_mdat() && a.edit_lists);

        // mdat до moov, без edts; 64-битный размер у mdat.
        let mut big = 1u32.to_be_bytes().to_vec();
        big.extend_from_slice(b"mdat");
        big.extend_from_slice(&(16u64 + 4).to_be_bytes());
        big.extend_from_slice(&[0; 4]);
        let moov2 = mp4_box("moov", &mp4_box("trak", &mp4_box("tkhd", &[0; 8])));
        let file = [mp4_box("ftyp", b"isom0000"), big, moov2].concat();
        std::fs::write(&p, &file).unwrap();
        let a = read_atoms(&p).unwrap();
        assert_eq!(a.top, vec!["ftyp", "mdat", "moov"]);
        assert!(!a.moov_before_mdat() && !a.edit_lists);

        // Обрезанный файл — ошибка, а не паника.
        std::fs::write(&p, &file[..file.len() - 5]).unwrap();
        assert!(read_atoms(&p).is_err());
    }
}
