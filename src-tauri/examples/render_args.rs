//! Аргументы ffmpeg рендера — те же, что строит приложение, — для проверки энкодеров на
//! машине без среды разработки (`scripts/render-check.ps1`).
//!
//! ```text
//! cargo run --example render_args -- [папка, по умолчанию ../scripts/render-check]
//! ```
//!
//! Пишет `render-args.json` (команда синтетического исходника, по энкодеру — аргументы
//! основного прохода с подстановками `{SRC}`, `{OUT}`, `{SS}`; требования к выходу) и
//! `test.ass` (событие в 0 с: квадраты цвета акцента «Классики» и белый + текст).
//! Пути в графе относительные (`test.ass`, `fonts`): скрипт запускает ffmpeg из своей
//! рабочей папки, куда копирует ASS и шрифты установленной программы, — так не нужно
//! экранировать пути пользователя в описании фильтров.
//!
//! Отличие от приложения: громкость — однопроходный `loudnorm` (без замера), всё
//! остальное (кроп, масштаб, метки BT.709, субтитры, параметры энкодера) — как в рендере.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use reels_maker_lib::render_api::{
    ColorInfo, ColorRange, CropPlan, Encoder, LoudnessPlan, RenderParams, SourceInfo, ToneMapper,
    VideoGraphIn, audio_graph, plan_frame, render_args, target_rate, video_args, video_graph,
};

const SRC_W: u32 = 1920;
const SRC_H: u32 = 1080;
const FPS: u32 = 30;
const SRC_SEC: f64 = 40.0;
const CLIP_SEC: f64 = 6.0;
const CLIPS: usize = 5;

const ASS: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 1080\nPlayResY: 1920\n\
WrapStyle: 2\nScaledBorderAndShadow: yes\nYCbCr Matrix: TV.709\n\n[V4+ Styles]\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, \
Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, \
Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: P,Montserrat ExtraBold,84,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,6,0,7,0,0,0,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:00.00,0:00:30.00,P,,0,0,0,,{\\an7\\pos(100,300)\\1c&H00D4FF&\\bord0\\p1}m 0 0 l 300 0 300 300 0 300{\\p0}\n\
Dialogue: 0,0:00:00.00,0:00:30.00,P,,0,0,0,,{\\an7\\pos(600,300)\\1c&HFFFFFF&\\bord0\\p1}m 0 0 l 300 0 300 300 0 300{\\p0}\n\
Dialogue: 0,0:00:00.00,0:00:30.00,P,,0,0,0,,{\\an5\\pos(540,1150)}Проверка {\\1c&H00D4FF&}рендера\n";

fn json_str(s: &str) -> String {
    serde_json::to_string(s).expect("строка")
}

fn json_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| json_str(s)).collect();
    format!("[{}]", parts.join(", "))
}

fn source() -> SourceInfo {
    SourceInfo {
        duration_sec: SRC_SEC,
        width: SRC_W,
        height: SRC_H,
        fps: f64::from(FPS),
        rotation: 0,
        display_width: SRC_W,
        display_height: SRC_H,
        video_codec: "h264".into(),
        pix_fmt: Some("yuv420p".into()),
        bitrate: None,
        size_bytes: 0,
        has_audio: true,
        audio: None,
        start_time: Some(0.0),
        color: Some(ColorInfo {
            space: Some("bt709".into()),
            primaries: Some("bt709".into()),
            transfer: Some("bt709".into()),
            range: Some(ColorRange::Tv),
            hdr: None,
        }),
        sar: Some("1:1".into()),
        frame_rate: Some(format!("{FPS}/1")),
        avg_frame_rate: Some(format!("{FPS}/1")),
    }
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("scripts")
                .join("render-check")
        });
    std::fs::create_dir_all(&out_dir).expect("папка вывода");

    let p = RenderParams::default();
    let src = source();
    let rate = target_rate(&src, &p).rate;
    let frame = plan_frame(&src);
    let (vgraph, _) = video_graph(
        &VideoGraphIn {
            src: &src,
            frame,
            crop: &CropPlan::Center,
            rate,
            mapper: ToneMapper::Zscale,
            ass: Some(Path::new("test.ass")),
            fonts_dir: Path::new("fonts"),
        },
        &p,
    );
    let loud = LoudnessPlan::SinglePass.filter(&p.loudness);
    let agraph = audio_graph(0, CLIP_SEC, loud.as_deref(), &p);

    let source_args: Vec<String> = [
        "-hide_banner",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=s={SRC_W}x{SRC_H}:r={FPS}:d={SRC_SEC}"),
        "-f",
        "lavfi",
        "-i",
        &format!("sine=frequency=440:duration={SRC_SEC}"),
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "{SRC}",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();

    let mut encoders = String::new();
    for (i, enc) in Encoder::ALL.into_iter().enumerate() {
        let venc = video_args(enc, rate, &p, None, false);
        let args: Vec<String> = render_args(
            Path::new("{SRC}"),
            0.0,
            CLIP_SEC,
            &vgraph,
            &agraph,
            &venc,
            &p,
            Path::new("{OUT}"),
        )
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        // Начало клипа — подстановка: у каждого процесса пула свой отрезок.
        .map(|a| if a == "0.000" { "{SS}".to_owned() } else { a })
        .collect();
        let _ = write!(
            encoders,
            "{}    {}: {}",
            if i == 0 { "" } else { ",\n" },
            json_str(enc.name()),
            json_list(&args)
        );
    }

    let kbps = p.maxrate_for(rate.as_f64()) + p.audio_kbps;
    let starts: Vec<String> = (0..CLIPS)
        .map(|i| format!("{:.3}", i as f64 * (CLIP_SEC + 1.0)))
        .collect();
    let json = format!(
        "{{\n  \"generatedBy\": \"cargo run --example render_args\",\n  \
         \"source\": {},\n  \"clipStarts\": {},\n  \"clipSec\": {CLIP_SEC},\n  \
         \"spec\": {{ \"width\": {}, \"height\": {}, \"fps\": \"{rate}\", \"maxLevel\": 42, \
         \"maxBitrate\": {}, \"audioRate\": {} }},\n  \
         \"accent\": {{ \"x\": 175, \"y\": 375, \"size\": 150, \"rgb\": [255, 212, 0] }},\n  \
         \"white\": {{ \"x\": 675, \"y\": 375, \"size\": 150, \"rgb\": [255, 255, 255] }},\n  \
         \"encoders\": {{\n{encoders}\n  }}\n}}\n",
        json_list(&source_args),
        json_list(&starts),
        p.width,
        p.height,
        (f64::from(kbps) * 1000.0 * 1.05) as u64,
        p.audio_rate,
    );
    let args_path = out_dir.join("render-args.json");
    std::fs::write(&args_path, json).expect("render-args.json");
    std::fs::write(out_dir.join("test.ass"), ASS).expect("test.ass");
    println!("записано: {} и test.ass", args_path.display());
}
