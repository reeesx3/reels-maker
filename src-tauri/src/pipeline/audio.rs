//! Этап `audio`: аудиодорожка исходника → `audio.wav` (16 кГц, моно, PCM s16le) для
//! whisper-cli.
//!
//! Таймкоды транскрипции должны лежать на шкале видео: те же секунды пойдут в `-ss`
//! рендера. ffmpeg по умолчанию отсчитывает время всех дорожек от начала контейнера,
//! поэтому дорожка, которая начинается позже видео, приходит с pts > 0. Фильтр
//! `aresample=async=1:first_pts=0` начинает вывод с pts 0 и заполняет разрыв тишиной —
//! так первая секунда wav = первая секунда видео (проверяется интеграционным тестом
//! с `-itsoffset`). Без фильтра ffmpeg просто отбросил бы задержку, и все слова съехали
//! бы раньше звука.
//!
//! Результат проверяется: заголовок WAV (PCM, 1 канал, 16 кГц, 16 бит) и длина данных
//! ≈ длительность × 32 000 байт. Если wav заметно короче видео — звук извлечён не весь.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;

use crate::jobs::fsio::{PART_SUFFIX, rename_with_retry, with_suffix};
use crate::jobs::model::Stage;
use crate::jobs::stages::{StageCtx, StageError, StageFuture, StageRunner};
use crate::pipeline::probe::{SOURCE_FILE, SourceInfo};

pub const AUDIO_FILE: &str = "audio.wav";

/// Формат, который ждёт whisper.cpp.
pub const SAMPLE_RATE: u32 = 16_000;
/// Байт в секунду: 16 000 отсчётов × 2 байта × 1 канал.
#[cfg(test)]
pub const BYTES_PER_SEC: u64 = SAMPLE_RATE as u64 * 2;

/// Насколько wav может быть короче видео: не меньше 2 с и не меньше 5 % длительности
/// (дорожка нередко кончается чуть раньше картинки).
fn allowed_shortfall(duration_sec: f64) -> f64 {
    (duration_sec * 0.05).max(2.0)
}

pub const AUDIO_INCOMPLETE: &str = "Не удалось извлечь звук целиком";

/// Аргументы ffmpeg. `-f wav` обязателен: по расширению `.part` ffmpeg формат не угадает.
pub fn audio_args(src: &Path, out_part: &Path, stream_index: u32) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-hide_banner", "-nostdin", "-y", "-i"]
        .into_iter()
        .map(OsString::from)
        .collect();
    args.push(src.as_os_str().to_owned());
    for a in [
        "-map".to_owned(),
        format!("0:a:{stream_index}"),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-af".into(),
        "aresample=async=1:first_pts=0".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        SAMPLE_RATE.to_string(),
        "-c:a".into(),
        "pcm_s16le".into(),
        "-f".into(),
        "wav".into(),
    ] {
        args.push(a.into());
    }
    args.push(out_part.as_os_str().to_owned());
    for a in ["-progress", "pipe:1", "-nostats"] {
        args.push(a.into());
    }
    args
}

/// Сведения из заголовка WAV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    /// Размер блока `data` в байтах.
    pub data_bytes: u64,
}

impl WavInfo {
    pub fn duration_sec(&self) -> f64 {
        let bps = u64::from(self.sample_rate)
            * u64::from(self.channels)
            * u64::from(self.bits_per_sample / 8);
        if bps == 0 {
            0.0
        } else {
            self.data_bytes as f64 / bps as f64
        }
    }

    /// Тот формат, который ждёт whisper.cpp.
    pub fn is_whisper_format(&self) -> bool {
        self.format_tag == 1
            && self.channels == 1
            && self.sample_rate == SAMPLE_RATE
            && self.bits_per_sample == 16
    }
}

/// Разобрать заголовок WAV. `head` — начало файла (достаточно первых килобайт),
/// `file_len` — размер файла: если размер `data` не записан (0 или `0xFFFFFFFF`, так
/// бывает при записи в поток), берём остаток файла.
pub fn parse_wav_header(head: &[u8], file_len: u64) -> Result<WavInfo, String> {
    if head.len() < 12 || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("нет заголовка RIFF/WAVE".into());
    }
    let u16_at = |i: usize| u16::from_le_bytes([head[i], head[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let mut fmt = None;
    let mut pos = 12;
    while pos + 8 <= head.len() {
        let id = &head[pos..pos + 4];
        let size = u32_at(pos + 4) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            if body + 16 > head.len() {
                return Err("обрезанный блок fmt".into());
            }
            fmt = Some((
                u16_at(body),
                u16_at(body + 2),
                u32_at(body + 4),
                u16_at(body + 14),
            ));
        } else if id == b"data" {
            let (format_tag, channels, sample_rate, bits_per_sample) =
                fmt.ok_or("блок data раньше fmt")?;
            let rest = file_len.saturating_sub(body as u64);
            let data_bytes = match size as u64 {
                0 | 0xFFFF_FFFF => rest,
                n => n.min(rest),
            };
            return Ok(WavInfo {
                format_tag,
                channels,
                sample_rate,
                bits_per_sample,
                data_bytes,
            });
        }
        // Блоки выровнены по 2 байта.
        pos = body + size + (size & 1);
    }
    Err("нет блока data".into())
}

/// Прочитать заголовок WAV с диска.
pub fn read_wav_info(path: &Path) -> Result<WavInfo, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut head = vec![0u8; 4096.min(len as usize)];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    parse_wav_header(&head, len)
}

/// Проверить готовый wav против длительности видео.
pub fn check_wav(info: &WavInfo, video_sec: f64) -> Result<(), StageError> {
    if !info.is_whisper_format() {
        return Err(StageError::with_detail(
            AUDIO_INCOMPLETE,
            format!("неожиданный формат wav: {info:?}"),
        ));
    }
    let got = info.duration_sec();
    if got + allowed_shortfall(video_sec) < video_sec {
        return Err(StageError::with_detail(
            AUDIO_INCOMPLETE,
            format!("wav {got:.2} с при длительности видео {video_sec:.2} с"),
        ));
    }
    Ok(())
}

/// Прочитать `source.json` задачи.
pub fn read_source(dir: &Path) -> Result<SourceInfo, StageError> {
    let text = std::fs::read_to_string(dir.join(SOURCE_FILE)).map_err(|e| {
        StageError::with_detail(
            "Нет сведений о видео — перезапустите обработку",
            e.to_string(),
        )
    })?;
    serde_json::from_str(&text).map_err(|e| {
        StageError::with_detail(
            "Нет сведений о видео — перезапустите обработку",
            e.to_string(),
        )
    })
}

/// Размер `audio.wav`: 16 кГц × 16 бит моно + заголовок, с запасом 10 % и 64 МБ на
/// следующие этапы (транскрипт, субтитры).
pub fn wav_space_needed(duration_sec: f64) -> u64 {
    let wav = (duration_sec.max(0.0) * 16_000.0 * 2.0) as u64 + 44;
    wav + wav / 10 + 64 * 1024 * 1024
}

/// Хватит ли места под звук: иначе ошибка `disk_full` с цифрами.
fn check_space(dir: &Path, duration_sec: f64) -> Result<(), StageError> {
    let need = wav_space_needed(duration_sec);
    match crate::models::disk::free_bytes(dir) {
        Some(free) if free < need => Err(StageError::with_detail(
            format!(
                "Не хватает места на диске {} — нужно {}, свободно {}",
                dir.components()
                    .next()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .unwrap_or_default(),
                crate::models::human_mb(need),
                crate::models::human_mb(free)
            ),
            format!("нужно {need} байт, свободно {free}"),
        )
        .with_code(crate::jobs::model::FailureCode::DiskFull)),
        _ => Ok(()),
    }
}

pub struct AudioStage;

impl StageRunner for AudioStage {
    fn stage(&self) -> Stage {
        Stage::Audio
    }

    fn outputs(&self) -> Vec<String> {
        vec![AUDIO_FILE.into()]
    }

    fn run<'a>(&'a self, ctx: &'a StageCtx) -> StageFuture<'a> {
        Box::pin(async move {
            let source = read_source(&ctx.dir)?;
            let audio = source
                .audio
                .as_ref()
                .ok_or_else(|| StageError::failed("В видео нет звука — нечего распознавать"))?;
            check_space(&ctx.dir, source.duration_sec)?;
            let delay = audio.start_time.unwrap_or(0.0) - source.start_time.unwrap_or(0.0);
            if delay.abs() > 0.001 {
                ctx.log.write(
                    Some(Stage::Audio),
                    &format!("звук сдвинут относительно видео на {delay:+.3} с"),
                );
            }

            let out = ctx.dir.join(AUDIO_FILE);
            let part = with_suffix(&out, PART_SUFFIX);
            let args = audio_args(Path::new(&ctx.job.source_path), &part, audio.stream_index);
            ctx.run_ffmpeg(&args, source.duration_sec, |_| Ok(()))
                .await?;

            let info =
                read_wav_info(&part).map_err(|e| StageError::with_detail(AUDIO_INCOMPLETE, e))?;
            ctx.log.write(
                Some(Stage::Audio),
                &format!(
                    "audio.wav: {:.2} с, {:.1} МБ",
                    info.duration_sec(),
                    info.data_bytes as f64 / 1e6
                ),
            );
            check_wav(&info, source.duration_sec)?;
            rename_with_retry(&part, &out)
                .map_err(|e| StageError::with_detail("Не удалось сохранить звук", e.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(channels: u16, rate: u32, bits: u16, data: u32, list: bool) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        if list {
            // ffmpeg пишет LIST/INFO с именем энкодера; нечётный размер — проверка выравнивания.
            h.extend_from_slice(b"LIST");
            h.extend_from_slice(&5u32.to_le_bytes());
            h.extend_from_slice(b"INFOx\0");
        }
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&channels.to_le_bytes());
        h.extend_from_slice(&rate.to_le_bytes());
        let block = channels * bits / 8;
        h.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
        h.extend_from_slice(&block.to_le_bytes());
        h.extend_from_slice(&bits.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&data.to_le_bytes());
        h
    }

    #[test]
    fn parses_ffmpeg_style_header() {
        let h = header(1, 16_000, 16, 320_000, true);
        let len = h.len() as u64 + 320_000;
        let info = parse_wav_header(&h, len).unwrap();
        assert!(info.is_whisper_format());
        assert_eq!(info.data_bytes, 320_000);
        assert!((info.duration_sec() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn unknown_data_size_uses_file_length() {
        let h = header(1, 16_000, 16, 0xFFFF_FFFF, false);
        let info = parse_wav_header(&h, h.len() as u64 + 64_000).unwrap();
        assert_eq!(info.data_bytes, 64_000);
    }

    #[test]
    fn rejects_garbage_and_wrong_format() {
        assert!(parse_wav_header(b"not a wav file at all", 100).is_err());
        let stereo = parse_wav_header(&header(2, 44_100, 16, 100, false), 1000).unwrap();
        assert!(!stereo.is_whisper_format());
        assert!(check_wav(&stereo, 0.0).is_err());
    }

    #[test]
    fn shortfall_rules() {
        let wav = |sec: f64| WavInfo {
            format_tag: 1,
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            data_bytes: (sec * BYTES_PER_SEC as f64) as u64,
        };
        assert!(check_wav(&wav(600.0), 600.0).is_ok());
        // Дорожка короче на 20 с из 600 (меньше 5 %) — допустимо.
        assert!(check_wav(&wav(580.0), 600.0).is_ok());
        assert!(check_wav(&wav(500.0), 600.0).is_err());
        // Короткое видео: допуск не меньше 2 с.
        assert!(check_wav(&wav(9.0), 10.0).is_ok());
        assert!(check_wav(&wav(7.0), 10.0).is_err());
    }

    /// Первый отсчёт громче порога, с.
    fn first_sound_sec(path: &Path) -> f64 {
        let bytes = std::fs::read(path).unwrap();
        let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let first = bytes[data..]
            .as_chunks::<2>()
            .0
            .iter()
            .position(|c| i16::from_le_bytes(*c).unsigned_abs() > 500)
            .unwrap();
        first as f64 / f64::from(SAMPLE_RATE)
    }

    async fn make_video(path: &Path, audio_offset: f64) {
        use crate::sidecar::{RunOptions, Sidecar};
        let args = [
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=320x240:r=30:d=6",
            "-itsoffset",
            &audio_offset.to_string(),
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=5",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ]
        .into_iter()
        .map(OsString::from)
        .chain([path.as_os_str().to_owned()])
        .collect::<Vec<_>>();
        let out = crate::test_util::sidecars()
            .run(Sidecar::Ffmpeg, &args, &RunOptions::default())
            .await
            .unwrap();
        assert!(out.success(), "{}", out.stderr_text());
    }

    async fn extract(tag: &str, offset: f64) -> (crate::test_util::TempDir, WavInfo, f64) {
        let tmp = crate::test_util::TempDir::new(tag);
        let src = tmp.path().join("Мои видео").join("ролик со сдвигом.mp4");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        make_video(&src, offset).await;
        let dir = tmp.path().join("Задача с пробелом");
        crate::test_util::run_probe(&dir, &src).await;
        let (ctx, _) = crate::test_util::stage_ctx(&dir, Stage::Audio, &src, Default::default());
        AudioStage.run(&ctx).await.unwrap();
        let wav = dir.join(AUDIO_FILE);
        assert!(!with_suffix(&wav, PART_SUFFIX).exists());
        let info = read_wav_info(&wav).unwrap();
        let first = first_sound_sec(&wav);
        (tmp, info, first)
    }

    /// Звук, начинающийся позже видео, в wav начинается с тишины той же длины:
    /// сдвиг 0,5 с даёт первый звук на +0,5 с (±0,05) относительно файла без сдвига.
    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn delayed_audio_is_padded_to_video_timeline() {
        let (_a, base_info, base) = extract("audio-base", 0.0).await;
        let (_b, info, shifted) = extract("audio-shift", 0.5).await;
        assert!(base_info.is_whisper_format() && info.is_whisper_format());
        let delta = shifted - base;
        assert!((delta - 0.5).abs() <= 0.05, "сдвиг {delta:.3} с");
        assert!((info.duration_sec() - 5.5).abs() < 0.1, "{info:?}");
    }

    #[test]
    fn args_keep_cyrillic_paths_and_stream() {
        let src = Path::new(r"C:\Пользователи\Иван Петров\Видео\мой ролик.mp4");
        let out = Path::new(r"C:\Задачи\a b\audio.wav.part");
        let args = audio_args(src, out, 2);
        let s: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let pos = |x: &str| s.iter().position(|a| a == x).unwrap();
        assert_eq!(s[pos("-i") + 1], src.to_string_lossy());
        assert_eq!(s[pos("-map") + 1], "0:a:2");
        assert_eq!(s[pos("-af") + 1], "aresample=async=1:first_pts=0");
        assert_eq!(s[pos("-ar") + 1], "16000");
        assert_eq!(s[pos("-ac") + 1], "1");
        assert_eq!(s[pos("-c:a") + 1], "pcm_s16le");
        // -f wav стоит прямо перед выходным файлом.
        assert_eq!(s[pos("-f") + 1], "wav");
        assert_eq!(s[pos("-f") + 2], out.to_string_lossy());
        assert_eq!(&s[s.len() - 3..], ["-progress", "pipe:1", "-nostats"]);
        for flag in ["-vn", "-sn", "-dn", "-nostdin", "-y", "-hide_banner"] {
            assert!(s.contains(&flag.to_owned()), "нет {flag}");
        }
    }
}

#[cfg(test)]
mod space_tests {
    #[test]
    fn wav_space_for_ten_minutes() {
        // 598 с → 19,1 МБ wav (как на TED EN) + 10 % + 64 МБ.
        let need = super::wav_space_needed(598.0);
        assert!((85_000_000..90_000_000).contains(&need), "{need}");
    }
}
