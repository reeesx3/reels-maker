//! Интеграционные тесты правки клипов с настоящим ffmpeg (`#[ignore]`).

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use super::proxy::{ProxyJob, ProxyLocks, ProxyParams, ensure, proxy_file, read_meta};
use crate::jobs::log::JobLog;
use crate::jobs::model::SourceFingerprint;
use crate::pipeline::probe::{SourceInfo, probe};
use crate::pipeline::render::tests::{ffmpeg, make_source};
use crate::sidecar::{CancellationToken, RunOptions, Sidecar};
use crate::test_util::{TempDir, sidecars};

/// Что внутри файла: размер кадра, SAR, длительность, звук, наибольший интервал ключевых
/// кадров (в кадрах).
#[derive(Debug)]
struct Probed {
    w: u32,
    h: u32,
    sar: String,
    dur: f64,
    audio: bool,
    max_gop: usize,
}

async fn inspect(path: &Path) -> Probed {
    let run = |args: Vec<&str>| {
        let mut a: Vec<OsString> = args.iter().map(OsString::from).collect();
        a.push(path.as_os_str().to_owned());
        async move {
            sidecars()
                .run(
                    Sidecar::Ffprobe,
                    &a,
                    &RunOptions::with_timeout(Duration::from_secs(60)),
                )
                .await
                .unwrap()
                .stdout_text()
        }
    };
    let v = run(vec![
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,sample_aspect_ratio:format=duration",
        "-of",
        "default=nw=1",
    ])
    .await;
    let get = |k: &str| {
        v.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or("")
            .to_owned()
    };
    let a = run(vec![
        "-v",
        "error",
        "-select_streams",
        "a",
        "-show_entries",
        "stream=index",
        "-of",
        "csv=p=0",
    ])
    .await;
    let flags = run(vec![
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "packet=flags",
        "-of",
        "csv=p=0",
    ])
    .await;
    let mut max_gop = 0;
    let mut run_len = 0;
    for l in flags.lines() {
        if l.starts_with('K') {
            max_gop = max_gop.max(run_len);
            run_len = 1;
        } else {
            run_len += 1;
        }
    }
    Probed {
        w: get("width").parse().unwrap(),
        h: get("height").parse().unwrap(),
        sar: get("sample_aspect_ratio"),
        dur: get("duration").parse().unwrap(),
        audio: !a.trim().is_empty(),
        max_gop,
    }
}

fn fp(path: &Path) -> SourceFingerprint {
    let m = std::fs::metadata(path).unwrap();
    SourceFingerprint {
        size_bytes: m.len(),
        mtime_ms: m.modified().map(crate::jobs::clock::to_ms).unwrap_or(0),
    }
}

async fn make_proxy(
    job_dir: &Path,
    src: &Path,
    info: &SourceInfo,
    clip: &str,
    base: (f64, f64),
) -> super::proxy::ProxyInfo {
    std::fs::create_dir_all(job_dir).unwrap();
    let log = JobLog::open(job_dir);
    let params = ProxyParams::default();
    let sc = sidecars();
    let job = ProxyJob {
        sidecars: &sc,
        log: &log,
        job_dir,
        source_path: src,
        source: info,
        fingerprint: fp(src),
        clip_id: clip,
        base,
        params: &params,
        cancel: CancellationToken::new(),
        low_priority: true,
    };
    ensure(&ProxyLocks::default(), "job", &job).await.unwrap()
}

/// Окно ±10 с у начала и конца видео, размер и GOP, повторный вызов не пересоздаёт файл,
/// другое окно — пересоздаёт.
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn proxy_window_size_gop_and_cache() {
    let tmp = TempDir::new("proxy-window");
    let src = tmp.path().join("исходник 720p.mp4");
    make_source(
        &src,
        "testsrc2=s=1280x720:r=25:d=30",
        "sine=frequency=440:duration=30",
        &[],
    )
    .await;
    let info = probe(&sidecars(), &src).await.unwrap();
    let job = tmp.path().join("job");

    // Начало видео: окно [0; 23].
    let p = make_proxy(&job, &src, &info, "c01", (3.0, 13.0)).await;
    assert_eq!((p.window.start, p.window.end), (0.0, 23.0));
    assert_eq!((p.width, p.height, p.src_w, p.src_h), (854, 480, 1280, 720));
    let got = inspect(Path::new(&p.file)).await;
    assert_eq!((got.w, got.h), (854, 480));
    assert!((got.dur - 23.0).abs() < 0.15, "{got:?}");
    assert!(got.audio);
    // GOP ½ с при 25 к/с — ключевой кадр каждые ≤ 13 кадров.
    assert!(got.max_gop <= 13, "{got:?}");
    let meta = read_meta(&job, "c01").unwrap();
    assert!(meta.ms > 0);

    // Повторный вызов — тот же файл.
    let mtime = std::fs::metadata(proxy_file(&job, "c01"))
        .unwrap()
        .modified()
        .unwrap();
    make_proxy(&job, &src, &info, "c01", (3.0, 13.0)).await;
    let again = std::fs::metadata(proxy_file(&job, "c01"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(mtime, again, "готовый прокси не пересоздаётся");

    // Конец видео: окно [12; 30]; другое окно у того же клипа — новый файл.
    let p = make_proxy(&job, &src, &info, "c01", (22.0, 29.0)).await;
    assert_eq!(p.window.start, 12.0);
    assert!((p.window.end - info.duration_sec).abs() < 1e-3);
    let got = inspect(Path::new(&p.file)).await;
    assert!(
        (got.dur - (info.duration_sec - 12.0)).abs() < 0.15,
        "{got:?}"
    );
    assert!(job.join("job.log").is_file());
    assert!(
        std::fs::read_to_string(job.join("job.log"))
            .unwrap()
            .contains("[proxy] c01: window")
    );
}

/// Геометрия рендера: квадратный пиксель и автоповорот — те же координаты, что у трека.
#[tokio::test]
#[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
async fn proxy_geometry_sar_and_rotation() {
    let tmp = TempDir::new("proxy-geometry");
    let a = "sine=frequency=440:duration=6";

    // SAR 64:45 (PAL 16:9): кадр рендера 1024×576 → прокси 854×480, пиксель квадратный.
    let sar = tmp.path().join("sar.mp4");
    make_source(&sar, "testsrc2=s=720x576:r=25:d=6,setsar=64/45", a, &[]).await;
    let info = probe(&sidecars(), &sar).await.unwrap();
    let p = make_proxy(&tmp.path().join("job sar"), &sar, &info, "c01", (1.0, 5.0)).await;
    assert_eq!((p.src_w, p.src_h), (1024, 576));
    let got = inspect(Path::new(&p.file)).await;
    assert_eq!((got.w, got.h), (854, 480), "{got:?}");
    assert_eq!(got.sar, "1:1");

    // Поворот 90°: поток 1920×1080 с матрицей → кадр рендера 1080×1920, прокси 270×480.
    let flat = tmp.path().join("flat.mp4");
    make_source(&flat, "testsrc2=s=1920x1080:r=30:d=6", a, &[]).await;
    let rotated = tmp.path().join("повёрнутый.mp4");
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
    let info = probe(&sidecars(), &rotated).await.unwrap();
    assert_eq!(info.rotation % 180, 90);
    let p = make_proxy(
        &tmp.path().join("job rot"),
        &rotated,
        &info,
        "c01",
        (1.0, 5.0),
    )
    .await;
    assert_eq!((p.src_w, p.src_h), (1080, 1920));
    let got = inspect(Path::new(&p.file)).await;
    assert_eq!((got.w, got.h), (270, 480), "{got:?}");

    // Без звука — прокси без звука.
    let mute = tmp.path().join("mute.mp4");
    let m = mute.to_string_lossy().into_owned();
    ffmpeg(&["-v", "error", "-y", "-i", &f, "-an", "-c", "copy", &m]).await;
    let info = probe(&sidecars(), &mute).await.unwrap();
    let p = make_proxy(
        &tmp.path().join("job mute"),
        &mute,
        &info,
        "c01",
        (1.0, 5.0),
    )
    .await;
    assert!(!inspect(Path::new(&p.file)).await.audio);
}
