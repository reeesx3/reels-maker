//! Тесты этапа `render`. Без ffmpeg — ошибки входов; с настоящим ffmpeg (`#[ignore]`) —
//! форматы исходников, точность seek и синхронность, субтитры и цвета, громкость, HDR,
//! параллельность и отмена, откат и частичный успех, путь с кириллицей.

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::encoder::Encoder;
use super::loudness::LoudnessMode;
use super::params::RenderParams;
use super::report::{ClipStatus, OUT_DIR, RenderReport};
use super::{RenderDebug, RenderDeps, RenderStage, read_report};
use crate::hw::{HwInfo, HwProvider};
use crate::jobs::events::MemEvents;
use crate::jobs::model::{JobOptions, Stage};
use crate::jobs::stages::{StageError, StageRunner};
use crate::pipeline::subtitles::SUBS_DIR;
use crate::pipeline::subtitles::fonts::repo_fonts_dir;
use crate::sidecar::{RunOptions, Sidecar};
use crate::test_util::{TempDir, run_probe, sidecars, stage_ctx};

struct FixedHw(HwInfo);

impl HwProvider for FixedHw {
    fn hw(&self) -> Pin<Box<dyn Future<Output = (HwInfo, String)> + Send + '_>> {
        Box::pin(async move { (self.0.clone(), "test".into()) })
    }
}

pub(crate) fn deps(debug: RenderDebug) -> RenderDeps {
    RenderDeps {
        hw: Arc::new(FixedHw(crate::test_util::hw_info())),
        fonts_dir: repo_fonts_dir(),
        params: RenderParams::default(),
        debug,
    }
}

pub(crate) fn x264() -> RenderDebug {
    RenderDebug {
        encoder: Some(Encoder::X264),
        ..RenderDebug::default()
    }
}

pub(crate) fn options() -> JobOptions {
    JobOptions {
        min_sec: 1.0,
        max_sec: 30.0,
        ..JobOptions::default()
    }
}

/// ASS 1080×1920 без событий.
pub(crate) const ASS_HEAD: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 1080\nPlayResY: 1920\n\
WrapStyle: 2\nScaledBorderAndShadow: yes\nYCbCr Matrix: TV.709\n\n[V4+ Styles]\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, \
Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, \
Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: P,Montserrat ExtraBold,80,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";

/// Событие в 0,00 с: квадраты 300×300 цвета акцента «Классики» (#FFD400) в (100, 300) и
/// белый в (600, 300), плюс текст.
fn ass_boxes() -> String {
    format!(
        "{ASS_HEAD}Dialogue: 0,0:00:00.00,0:00:30.00,P,,0,0,0,,{{\\an7\\pos(100,300)\\1c&H00D4FF&\\p1}}m 0 0 l 300 0 300 300 0 300{{\\p0}}\n\
         Dialogue: 0,0:00:00.00,0:00:30.00,P,,0,0,0,,{{\\an7\\pos(600,300)\\1c&HFFFFFF&\\p1}}m 0 0 l 300 0 300 300 0 300{{\\p0}}\n\
         Dialogue: 0,0:00:00.00,0:00:30.00,P,,0,0,0,,{{\\an5\\pos(540,1150)}}Привет, мир\n"
    )
}

pub(crate) async fn ffmpeg(args: &[&str]) {
    let a: Vec<OsString> = args.iter().map(OsString::from).collect();
    let out = sidecars()
        .run(
            Sidecar::Ffmpeg,
            &a,
            &RunOptions::with_timeout(Duration::from_secs(180)),
        )
        .await
        .unwrap();
    assert!(out.success(), "ffmpeg {:?}\n{}", args, out.stderr_text());
}

/// Исходник: видео `lavfi_v` + звук `lavfi_a` (или без звука), H.264/AAC в mp4.
pub(crate) async fn make_source(path: &Path, lavfi_v: &str, lavfi_a: &str, extra_out: &[&str]) {
    let p = path.to_string_lossy().into_owned();
    let mut a = vec![
        "-v", "error", "-y", "-f", "lavfi", "-i", lavfi_v, "-f", "lavfi", "-i", lavfi_a,
    ];
    a.extend([
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
    ]);
    a.extend(extra_out);
    a.push(&p);
    ffmpeg(&a).await;
}

pub(crate) fn clips_json(clips: &[(&str, f64, f64)]) -> String {
    let items: Vec<String> = clips
        .iter()
        .map(|(id, s, e)| {
            format!(
                r#"{{"id":"{id}","startWord":0,"endWord":0,"start":{s},"end":{e},"title":"t","hook":"h","score":50,"reason":"r","provider":"heuristic","status":"candidate"}}"#
            )
        })
        .collect();
    format!(
        r#"{{"schemaVersion":1,"meta":{{"providers":["heuristic"],"models":[],"promptVersion":"t","chunks":1,"createdAt":0}},"clips":[{}]}}"#,
        items.join(",")
    )
}

/// Папка задачи: source.json (настоящий probe), clips.json, subs/<id>.ass.
pub(crate) async fn make_job(dir: &Path, source: &Path, clips: &[(&str, f64, f64)], ass: &str) {
    std::fs::create_dir_all(dir.join(SUBS_DIR)).unwrap();
    run_probe(dir, source).await;
    std::fs::write(dir.join("clips.json"), clips_json(clips)).unwrap();
    for (id, _, _) in clips {
        std::fs::write(dir.join(SUBS_DIR).join(format!("{id}.ass")), ass).unwrap();
    }
}

pub(crate) async fn render(
    dir: &Path,
    source: &Path,
    d: RenderDeps,
) -> (Result<(), StageError>, Arc<MemEvents>) {
    let (ctx, events) = stage_ctx(dir, Stage::Render, source, options());
    let res = RenderStage::new(d).run(&ctx).await;
    (res, events)
}

pub(crate) fn log_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("job.log")).unwrap_or_default()
}

/// Кадры выхода: серые `w×h` (байт на пиксель) или RGB.
pub(crate) async fn frames(file: &Path, vf: &str, pix: &str, count: Option<u32>) -> Vec<u8> {
    let raw = file.with_extension("raw");
    let f = file.to_string_lossy().into_owned();
    let r = raw.to_string_lossy().into_owned();
    let n = count.map(|c| c.to_string());
    let mut a = vec!["-v", "error", "-y", "-i", &f, "-vf", vf, "-pix_fmt", pix];
    if let Some(n) = &n {
        a.extend(["-frames:v", n.as_str()]);
    }
    a.extend(["-f", "rawvideo", &r]);
    ffmpeg(&a).await;
    std::fs::read(raw).unwrap()
}

/// Звук выхода: моно f32 48 кГц.
async fn samples(file: &Path) -> Vec<f32> {
    let raw = file.with_extension("pcm");
    let f = file.to_string_lossy().into_owned();
    let r = raw.to_string_lossy().into_owned();
    ffmpeg(&[
        "-v", "error", "-y", "-i", &f, "-map", "0:a", "-ac", "1", "-ar", "48000", "-f", "f32le", &r,
    ])
    .await;
    std::fs::read(raw)
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// Интегральная громкость и true peak (`ebur128=peak=true`).
async fn ebur128(file: &Path) -> (f64, f64) {
    let f = file.to_string_lossy().into_owned();
    let a: Vec<OsString> = [
        "-hide_banner",
        "-nostats",
        "-i",
        &f,
        "-map",
        "0:a",
        "-af",
        "ebur128=peak=true",
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    let out = sidecars()
        .run(
            Sidecar::Ffmpeg,
            &a,
            &RunOptions::with_timeout(Duration::from_secs(60)),
        )
        .await
        .unwrap();
    let s = out.stderr_text();
    let sum = &s[s.rfind("Summary:").expect("summary")..];
    let num = |key: &str, unit: &str| -> f64 {
        let i = sum.find(key).unwrap() + key.len();
        let rest = &sum[i..];
        rest[..rest.find(unit).unwrap()].trim().parse().unwrap()
    };
    (num("I:", "LUFS"), num("Peak:", "dBFS"))
}

// --- Без ffmpeg ---

#[tokio::test]
async fn errors_for_missing_inputs() {
    let tmp = TempDir::new("render-inputs");
    let dir = tmp.path().join("job");
    std::fs::create_dir_all(&dir).unwrap();
    let src = tmp.path().join("нет.mp4");
    let msg = |r: Result<(), StageError>| match r {
        Err(StageError::Failed { message, .. }) => message,
        other => panic!("{other:?}"),
    };
    let (r, _) = render(&dir, &src, deps(x264())).await;
    assert_eq!(msg(r), "Нет списка клипов — сначала нужно выбрать моменты");

    std::fs::write(
        dir.join("clips.json"),
        clips_json(&[("c01", 1.0, 3.0), ("c02", 4.0, 6.0)]),
    )
    .unwrap();
    let source_json = r#"{"durationSec":10.0,"width":1920,"height":1080,"fps":25.0,"rotation":0,
        "displayWidth":1920,"displayHeight":1080,"videoCodec":"h264","pixFmt":"yuv420p",
        "bitrate":null,"sizeBytes":1,"hasAudio":true,
        "audio":{"codec":"aac","sampleRate":48000,"channels":2,"streamIndex":0,"startTime":0.0},
        "startTime":0.0,"color":{"space":null,"primaries":null,"transfer":null,"range":null,"hdr":null},
        "frameRate":"25/1","avgFrameRate":"25/1"}"#;
    std::fs::write(dir.join("source.json"), source_json).unwrap();
    std::fs::create_dir_all(dir.join(SUBS_DIR)).unwrap();
    std::fs::write(dir.join(SUBS_DIR).join("c01.ass"), ASS_HEAD).unwrap();
    let (r, _) = render(&dir, &src, deps(x264())).await;
    assert_eq!(
        msg(r),
        "Нет субтитров для клипа c02 — перезапустите обработку с этапа субтитров"
    );

    std::fs::write(dir.join(SUBS_DIR).join("c02.ass"), ASS_HEAD).unwrap();
    let mut d = deps(x264());
    d.fonts_dir = tmp.path().join("нет шрифтов");
    let (r, _) = render(&dir, &src, d).await;
    assert_eq!(
        msg(r),
        crate::i18n::render::fonts_missing(crate::i18n::Lang::Ru)
    );

    let no_audio = source_json.replace(
        r#""audio":{"codec":"aac","sampleRate":48000,"channels":2,"streamIndex":0,"startTime":0.0}"#,
        r#""audio":null"#,
    );
    std::fs::write(dir.join("source.json"), no_audio).unwrap();
    let (r, _) = render(&dir, &src, deps(x264())).await;
    assert_eq!(
        msg(r),
        "В видео нет звуковой дорожки — ролики со звуком сделать нельзя"
    );
}

// --- С настоящим ffmpeg ---

/// Один клип каждого вида исходника → проходит verify (иначе клип был бы `error`).
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn source_formats_pass_verify() {
    let tmp = TempDir::new("render-formats");
    // Путь задачи с кириллицей, пробелами и апострофом (экранирование пути ASS в графе).
    let root = tmp.path().join("Иван Петров").join("John's jobs");
    std::fs::create_dir_all(&root).unwrap();
    let a = "sine=frequency=440:duration=4";
    let cases: Vec<(&str, String, Vec<&str>, &str)> = vec![
        (
            "16x9",
            "testsrc2=s=1920x1080:r=25:d=4".into(),
            vec![],
            "25/1",
        ),
        (
            "4x3",
            "testsrc2=s=1440x1080:r=30:d=4".into(),
            vec![],
            "30/1",
        ),
        (
            "vertical",
            "testsrc2=s=1080x1920:r=30000/1001:d=4".into(),
            vec![],
            "30000/1001",
        ),
        (
            "720p",
            "testsrc2=s=1280x720:r=24000/1001:d=4".into(),
            vec![],
            "24000/1001",
        ),
        (
            "5994",
            "testsrc2=s=1280x720:r=60000/1001:d=4".into(),
            vec![],
            "60000/1001",
        ),
        (
            "120fps",
            "testsrc2=s=1280x720:r=120:d=4".into(),
            vec![],
            "60/1",
        ),
        // Переменная частота: кадры через 1/30 и 1/20 с попеременно.
        (
            "vfr",
            "testsrc2=s=1280x720:r=30:d=4,setpts='(N+floor(N/2)*0.5)/30/TB'".into(),
            vec!["-fps_mode", "vfr"],
            "",
        ),
        // Неквадратный пиксель.
        (
            "sar",
            "testsrc2=s=720x576:r=25:d=4,setsar=64/45".into(),
            vec![],
            "25/1",
        ),
    ];
    for (name, v, extra, want_fps) in cases {
        let src = root.join(format!("{name} исходник.mp4"));
        make_source(&src, &v, a, &extra).await;
        let dir = root.join(format!("job {name}"));
        make_job(&dir, &src, &[("c01", 0.5, 3.5)], &ass_boxes()).await;
        let (res, _) = render(&dir, &src, deps(x264())).await;
        assert!(res.is_ok(), "{name}: {res:?}\n{}", log_text(&dir));
        let rep = read_report(&dir).unwrap();
        let c = &rep.clips[0];
        assert_eq!(
            c.status,
            ClipStatus::Done,
            "{name}: {:?}\n{}",
            c.error,
            log_text(&dir)
        );
        assert_eq!((c.width, c.height), (Some(1080), Some(1920)));
        if !want_fps.is_empty() {
            assert_eq!(c.fps.as_deref(), Some(want_fps), "{name}");
        }
        assert!(dir.join(OUT_DIR).join("c01.mp4").is_file());
        if name == "720p" {
            assert!(
                rep.warnings.iter().any(|w| w.contains("растянуты")),
                "{:?}",
                rep.warnings
            );
        }
        if name == "vfr" {
            assert!(log_text(&dir).contains("переменная"), "VFR в логе");
        }
    }

    // Поворот 90° (телефон): поток 1920×1080 с матрицей поворота.
    let flat = root.join("flat.mp4");
    make_source(&flat, "testsrc2=s=1920x1080:r=30:d=4", a, &[]).await;
    let rotated = root.join("повёрнутый.mp4");
    let (f, r) = (
        flat.to_string_lossy().into_owned(),
        rotated.to_string_lossy().into_owned(),
    );
    ffmpeg(&[
        "-v",
        "error",
        "-y",
        "-display_rotation",
        "90",
        "-i",
        &f,
        "-c",
        "copy",
        &r,
    ])
    .await;
    let dir = root.join("job rotated");
    make_job(&dir, &rotated, &[("c01", 0.5, 3.5)], &ass_boxes()).await;
    let src_info: crate::pipeline::probe::SourceInfo =
        serde_json::from_str(&std::fs::read_to_string(dir.join("source.json")).unwrap()).unwrap();
    assert_eq!(src_info.rotation % 180, 90, "исходник повёрнут");
    let (res, _) = render(&dir, &rotated, deps(x264())).await;
    assert!(res.is_ok(), "{res:?}");
    assert!(
        log_text(&dir).contains("кроп 1080×1920"),
        "{}",
        log_text(&dir)
    );
    assert_eq!(read_report(&dir).unwrap().clips[0].status, ClipStatus::Done);
}

/// Первая вспышка и бип клипа — на ожидаемом времени и вместе, в том числе при звуковой
/// дорожке, которая начинается позже видео.
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn seek_accuracy_and_av_sync() {
    let tmp = TempDir::new("render-sync");
    let fps = 30.0;
    for offset in [0.0, 0.5] {
        // Вспышки в кадре на 2,0 и 5,0 с (по шкале контейнера), бипы 1 кГц там же.
        let src = tmp.path().join(format!("sync {offset}.mp4"));
        let v = "color=black:s=1280x720:r=30:d=10,drawbox=c=white:t=fill:enable='between(t,2,2.03)+between(t,5,5.03)'";
        let a = format!(
            "aevalsrc='if(between(t,{b1},{b1}+0.05)+between(t,{b2},{b2}+0.05),0.8*sin(2*PI*1000*t),0)':s=48000:d={d}",
            b1 = 2.0 - offset,
            b2 = 5.0 - offset,
            d = 10.0 - offset
        );
        let p = src.to_string_lossy().into_owned();
        let off = offset.to_string();
        ffmpeg(&[
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            v,
            "-itsoffset",
            &off,
            "-f",
            "lavfi",
            "-i",
            &a,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            &p,
        ])
        .await;
        let dir = tmp.path().join(format!("job {offset}"));
        // Клип с 1,5 с: вспышка и бип ожидаются на 0,5 и 3,5 с выхода.
        make_job(&dir, &src, &[("c01", 1.5, 6.5)], ASS_HEAD).await;
        let (res, _) = render(&dir, &src, deps(x264())).await;
        assert!(res.is_ok(), "{res:?}\n{}", log_text(&dir));
        let out = dir.join(OUT_DIR).join("c01.mp4");
        let luma = frames(&out, "scale=8:8", "gray", None).await;
        let flashes: Vec<f64> = luma
            .as_chunks::<64>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, f)| f.iter().map(|&b| u32::from(b)).sum::<u32>() / 64 > 128)
            .map(|(i, _)| i as f64 / fps)
            .collect();
        let pcm = samples(&out).await;
        let peak = pcm.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.05, "в выходе есть бип (пик {peak})");
        let beep = pcm.iter().position(|s| s.abs() > peak * 0.3).unwrap() as f64 / 48_000.0;
        let flash = flashes.first().copied().expect("вспышка в выходе");
        let frame = 1.0 / fps;
        assert!(
            (flash - 0.5).abs() <= frame + 1e-6,
            "offset {offset}: вспышка {flash}"
        );
        assert!((beep - 0.5).abs() <= frame, "offset {offset}: бип {beep}");
        assert!(
            (beep - flash).abs() <= frame,
            "offset {offset}: вспышка {flash}, бип {beep}"
        );
        // Вторая пара — на 3,5 с.
        let second = flashes.iter().copied().find(|t| *t > 2.0).unwrap();
        assert!(
            (second - 3.5).abs() <= frame + 1e-6,
            "вторая вспышка {second}"
        );
    }
}

fn region_mean(rgb: &[u8], w: usize, x0: usize, y0: usize, size: usize) -> [f64; 3] {
    let mut sum = [0f64; 3];
    for y in y0..y0 + size {
        for x in x0..x0 + size {
            let i = (y * w + x) * 3;
            for c in 0..3 {
                sum[c] += f64::from(rgb[i + c]);
            }
        }
    }
    sum.map(|s| s / (size * size) as f64)
}

/// Событие ASS в 0,00 с видно на первом кадре; акцент «Классики» и белый после энкодера
/// расходятся не больше чем на 3 уровня (как `accent_colors_survive_encoding`).
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn subtitles_first_frame_and_accent_colors() {
    let tmp = TempDir::new("render-colors");
    let src = tmp.path().join("gray.mp4");
    make_source(&src, "color=gray:s=1920x1080:r=25:d=3", "sine=d=3", &[]).await;
    let mut encoders = vec![Encoder::X264];
    let amf = crate::hw::encoders::probe(&sidecars(), "h264_amf").await;
    if amf.ok {
        encoders.push(Encoder::Amf);
    } else {
        eprintln!("h264_amf недоступен на этой машине — проверка цветов только для libx264");
    }
    for enc in encoders {
        let dir = tmp.path().join(format!("job {enc}"));
        make_job(&dir, &src, &[("c01", 0.0, 2.0)], &ass_boxes()).await;
        let d = deps(RenderDebug {
            encoder: Some(enc),
            ..RenderDebug::default()
        });
        let (res, _) = render(&dir, &src, d).await;
        assert!(res.is_ok(), "{enc}: {res:?}\n{}", log_text(&dir));
        let rep = read_report(&dir).unwrap();
        assert_eq!(rep.clips[0].encoder, Some(enc), "{enc}: {}", log_text(&dir));
        let out = dir.join(OUT_DIR).join("c01.mp4");
        let rgb = frames(
            &out,
            "scale=in_color_matrix=bt709:in_range=tv",
            "rgb24",
            Some(1),
        )
        .await;
        assert_eq!(rgb.len(), 1080 * 1920 * 3);
        let accent = region_mean(&rgb, 1080, 175, 375, 150);
        let white = region_mean(&rgb, 1080, 675, 375, 150);
        let want_accent = [255.0, 212.0, 0.0];
        for c in 0..3 {
            assert!(
                (accent[c] - want_accent[c]).abs() <= 3.0,
                "{enc}: акцент {accent:?}"
            );
            assert!((white[c] - 255.0).abs() <= 3.0, "{enc}: белый {white:?}");
        }
        let bg = region_mean(&rgb, 1080, 100, 1500, 100);
        assert!((bg[0] - 128.0).abs() < 8.0, "{enc}: фон {bg:?}");
    }
}

/// Тихий и громкий звук → −14 ± 1 LUFS, true peak ≤ −1 dBTP; тишина не «вытягивается».
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn loudness_normalized_and_silence_skipped() {
    let tmp = TempDir::new("render-loud");
    let v = "testsrc2=s=1280x720:r=25:d=12";
    for (name, a) in [
        ("тихий", "anoisesrc=color=pink:amplitude=0.04:d=12:r=48000"),
        (
            "громкий",
            "anoisesrc=color=pink:amplitude=0.9:d=12:r=48000,volume=6dB,alimiter=limit=0.98",
        ),
        ("тишина", "anullsrc=r=48000:cl=stereo:d=12"),
    ] {
        let src = tmp.path().join(format!("{name}.mp4"));
        make_source(&src, v, a, &[]).await;
        let dir = tmp.path().join(format!("job {name}"));
        make_job(&dir, &src, &[("c01", 1.0, 11.0)], ASS_HEAD).await;
        let (res, _) = render(&dir, &src, deps(x264())).await;
        assert!(res.is_ok(), "{name}: {res:?}\n{}", log_text(&dir));
        let rep = read_report(&dir).unwrap();
        let l = rep.clips[0].loudness.clone().unwrap();
        let out = dir.join(OUT_DIR).join("c01.mp4");
        if name == "тишина" {
            assert_eq!(l.mode, LoudnessMode::Skipped);
            let pcm = samples(&out).await;
            assert!(
                pcm.iter().all(|s| s.abs() < 1e-3),
                "тишина осталась тишиной"
            );
            continue;
        }
        let (i, tp) = ebur128(&out).await;
        eprintln!(
            "{name}: вход {:?} LUFS, выход {i} LUFS, пик {tp} dBTP, режим {:?}",
            l.input_i, l.mode
        );
        assert!((i + 14.0).abs() <= 1.0, "{name}: {i} LUFS");
        assert!(tp <= -1.0, "{name}: пик {tp} dBTP");
    }
}

/// Неудачный аппаратный энкодер → файлы на libx264, реальный энкодер в render.json;
/// один «сломанный» клип → частичный успех; все сломаны → ошибка этапа.
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn fallback_and_partial_success() {
    let tmp = TempDir::new("render-fallback");
    let src = tmp.path().join("src.mp4");
    make_source(&src, "testsrc2=s=1280x720:r=25:d=10", "sine=d=10", &[]).await;
    let clips = [("c01", 0.0, 2.0), ("c02", 3.0, 5.0), ("c03", 6.0, 8.0)];

    let dir = tmp.path().join("job break");
    make_job(&dir, &src, &clips, ASS_HEAD).await;
    let (res, _) = render(
        &dir,
        &src,
        deps(RenderDebug {
            encoder: Some(Encoder::Amf),
            break_hw: true,
            parallel: Some(1),
            ..RenderDebug::default()
        }),
    )
    .await;
    assert!(res.is_ok(), "{res:?}");
    let rep = read_report(&dir).unwrap();
    assert_eq!(rep.encoder, Encoder::Amf);
    assert!(
        rep.clips.iter().all(|c| c.encoder == Some(Encoder::X264)),
        "{rep:?}"
    );
    assert!(
        rep.warnings
            .iter()
            .any(|w| w.contains("3 из 3 роликов сделаны на libx264")),
        "{:?}",
        rep.warnings
    );
    let log = log_text(&dir);
    assert!(log.contains("остальные клипы пойдут на libx264"), "{log}");
    assert!(
        log.contains("c03: h264_amf отключён после 2 сбоев"),
        "{log}"
    );

    let dir = tmp.path().join("job partial");
    make_job(&dir, &src, &clips, ASS_HEAD).await;
    let mut d = deps(x264());
    d.debug.fail_clip = Some("c02".into());
    let (res, events) = render(&dir, &src, d).await;
    assert!(res.is_ok(), "{res:?}");
    let rep = read_report(&dir).unwrap();
    let st: Vec<ClipStatus> = rep.clips.iter().map(|c| c.status).collect();
    assert_eq!(st, [ClipStatus::Done, ClipStatus::Error, ClipStatus::Done]);
    assert!(
        rep.clips[1]
            .error
            .as_deref()
            .unwrap()
            .starts_with("Не удалось закодировать ролик")
    );
    assert!(!dir.join(OUT_DIR).join("c02.mp4").exists());
    assert!(
        rep.warnings
            .iter()
            .any(|w| w.contains("Не удалось сделать 1 из 3"))
    );
    let last = events.progress.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        last.message.as_deref(),
        Some("Готово 2 из 3 — 1 не удалось")
    );

    let dir = tmp.path().join("job none");
    make_job(&dir, &src, &clips[..1], ASS_HEAD).await;
    let mut d = deps(x264());
    d.debug.fail_clip = Some("c01".into());
    let (res, _) = render(&dir, &src, d).await;
    match res {
        Err(StageError::Failed { message, .. }) => assert_eq!(
            message,
            crate::i18n::render::no_clips_done(crate::i18n::Lang::Ru)
        ),
        other => panic!("{other:?}"),
    }
}

fn pids_in_log(dir: &Path) -> Vec<u32> {
    log_text(dir)
        .lines()
        .filter_map(|l| {
            l.rsplit_once(" pid ")
                .and_then(|(_, p)| p.trim().parse().ok())
        })
        .collect()
}

/// 5 клипов пулом 3: отмена посередине убивает все ffmpeg ≤ 1 с и не оставляет `*.part`;
/// повторный запуск даёт полный набор.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn parallel_cancel_and_rerun() {
    let tmp = TempDir::new("render-cancel");
    let src = tmp.path().join("src.mp4");
    make_source(&src, "testsrc2=s=1920x1080:r=30:d=40", "sine=d=40", &[]).await;
    let clips: Vec<(String, f64, f64)> = (0..5)
        .map(|i| {
            (
                format!("c0{}", i + 1),
                f64::from(i) * 7.0,
                f64::from(i) * 7.0 + 6.0,
            )
        })
        .collect();
    let clips_ref: Vec<(&str, f64, f64)> =
        clips.iter().map(|(a, b, c)| (a.as_str(), *b, *c)).collect();
    let dir = tmp.path().join("job");
    make_job(&dir, &src, &clips_ref, &ass_boxes()).await;

    let d = deps(RenderDebug {
        encoder: Some(Encoder::X264),
        parallel: Some(3),
        ..RenderDebug::default()
    });
    let (ctx, events) = stage_ctx(&dir, Stage::Render, &src, options());
    let ctx = Arc::new(ctx);
    let stage = Arc::new(RenderStage::new(d));
    let run = {
        let (ctx, stage) = (ctx.clone(), stage.clone());
        tokio::spawn(async move { stage.run(&ctx).await })
    };
    // Ждём, пока идут три основных прохода (pid в логе), и отменяем.
    let t0 = Instant::now();
    loop {
        let encoding = log_text(&dir).matches(": кодирование: libx264").count();
        if encoding >= 3 || t0.elapsed() > Duration::from_secs(60) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let pids = pids_in_log(&dir);
    assert!(pids.len() >= 3, "{pids:?}");
    let cancelled_at = Instant::now();
    ctx.cancel.cancel();
    // Процессы умирают сразу (TerminateProcess по токену), не дожидаясь возврата этапа.
    for pid in &pids {
        let left = Duration::from_secs(1).saturating_sub(cancelled_at.elapsed());
        assert!(
            crate::test_util::wait_process_gone(*pid, left),
            "ffmpeg {pid} жив через {:?} после отмены",
            cancelled_at.elapsed()
        );
    }
    let res = run.await.unwrap();
    assert!(matches!(res, Err(StageError::Cancelled)), "{res:?}");
    // Возврат этапа — с большим запасом: при `cargo test -- --ignored` рядом идут whisper и
    // десятки ffmpeg, и на перегруженном CPU возврат занимал больше 5 с (отдельно — < 1 с).
    // Требование этапа — процессы убиты ≤ 1 с — проверено выше.
    assert!(
        cancelled_at.elapsed() <= Duration::from_secs(15),
        "{:?}",
        cancelled_at.elapsed()
    );
    let parts: Vec<PathBuf> = std::fs::read_dir(dir.join(OUT_DIR))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.to_string_lossy().ends_with(".part"))
                .collect()
        })
        .unwrap_or_default();
    assert!(parts.is_empty(), "{parts:?}");
    assert!(!events.progress.lock().unwrap().is_empty());

    // Повторный запуск (раннер перед стартом удаляет out/).
    let _ = std::fs::remove_dir_all(dir.join(OUT_DIR));
    let (ctx2, _) = stage_ctx(&dir, Stage::Render, &src, options());
    let res = stage.run(&ctx2).await;
    assert!(res.is_ok(), "{res:?}");
    let rep: RenderReport = read_report(&dir).unwrap();
    assert_eq!(rep.parallel, 3);
    assert!(rep.clips.iter().all(|c| c.status == ClipStatus::Done));
    for (id, _, _) in &clips {
        assert!(dir.join(OUT_DIR).join(format!("{id}.mp4")).is_file());
    }
}

/// Средняя яркость и насыщенность верхней половины кадра 1080×1920 (yuv444p).
async fn frame_stats(file: &Path) -> (f64, f64) {
    let yuv = frames(
        file,
        "scale=in_color_matrix=bt709,format=yuv444p",
        "yuv444p",
        Some(1),
    )
    .await;
    let n = 1080 * 1920;
    let (y, u, v) = (&yuv[..n], &yuv[n..2 * n], &yuv[2 * n..3 * n]);
    let (mut ys, mut sat, mut k) = (0f64, 0f64, 0f64);
    for row in (100..900).step_by(4) {
        for col in (0..1080).step_by(4) {
            let i = row * 1080 + col;
            ys += f64::from(y[i]);
            let (du, dv) = (f64::from(u[i]) - 128.0, f64::from(v[i]) - 128.0);
            sat += (du * du + dv * dv).sqrt();
            k += 1.0;
        }
    }
    (ys / k, sat / k)
}

/// Синтетические HLG и PQ (10 бит, с метками; SDR-шкала с белым 203 нит по BT.2408) →
/// выход SDR BT.709 с яркостью и насыщенностью как у SDR-эталона той же шкалы.
/// Критерий: средняя яркость ±10 %, насыщенность не ниже 85 % и не выше 110 %
/// (без тонмаппинга HDR «бледнеет»: насыщенность ~50 %, яркость ~60 %).
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn hdr_to_sdr_keeps_brightness_and_saturation() {
    let tmp = TempDir::new("render-hdr");
    let bars = "smptebars=s=1920x1080:r=25:d=3";
    let tags709 = "setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv";
    let mut results = Vec::new();
    for (name, trc) in [("sdr", ""), ("pq", "smpte2084"), ("hlg", "arib-std-b67")] {
        let src = tmp.path().join(format!("{name}.mp4"));
        let p = src.to_string_lossy().into_owned();
        let (vf, codec): (String, &[&str]) = if trc.is_empty() {
            (
                format!("{tags709},format=yuv420p"),
                &["-c:v", "libx264", "-crf", "8"],
            )
        } else {
            (
                format!(
                    "{tags709},zscale=t={trc}:p=bt2020:m=bt2020nc:r=tv:npl=203,format=yuv420p10le,\
                     setparams=colorspace=bt2020nc:color_primaries=bt2020:color_trc={trc}:range=tv"
                ),
                &["-c:v", "libx265", "-x265-params", "log-level=error:crf=8"],
            )
        };
        let mut a = vec![
            "-v", "error", "-y", "-f", "lavfi", "-i", bars, "-f", "lavfi", "-i", "sine=d=3", "-vf",
            &vf,
        ];
        a.extend(codec);
        a.extend(["-c:a", "aac", &p]);
        ffmpeg(&a).await;
        let dir = tmp.path().join(format!("job {name}"));
        make_job(&dir, &src, &[("c01", 0.0, 2.0)], ASS_HEAD).await;
        let (res, _) = render(&dir, &src, deps(x264())).await;
        assert!(res.is_ok(), "{name}: {res:?}\n{}", log_text(&dir));
        let rep = read_report(&dir).unwrap();
        let c = &rep.clips[0];
        assert_eq!(c.status, ClipStatus::Done, "{name}: {:?}", c.error);
        assert_eq!(c.tonemapped, Some(!trc.is_empty()), "{name}");
        let s = frame_stats(&dir.join(OUT_DIR).join("c01.mp4")).await;
        eprintln!(
            "{name}: яркость {:.1}, насыщенность {:.1}, hdr {:?}",
            s.0, s.1, c.hdr
        );
        results.push((name, s));
    }
    let (_, (y0, s0)) = results[0];
    for (name, (y, s)) in &results[1..] {
        assert!(
            (y / y0 - 1.0).abs() <= 0.10,
            "{name}: яркость {y:.1} против {y0:.1}"
        );
        assert!(
            (0.85..=1.10).contains(&(s / s0)),
            "{name}: насыщенность {s:.1} против {s0:.1}"
        );
    }
}
