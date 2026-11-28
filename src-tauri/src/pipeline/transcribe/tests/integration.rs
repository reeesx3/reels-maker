//! Интеграционные тесты `audio` + `transcribe` с настоящими ffmpeg и whisper-cli.
//!
//! Нужны бинарники (`scripts/fetch-ffmpeg.ps1`, `scripts/build-whisper.ps1`) и модель
//! в папке моделей приложения (`%LOCALAPPDATA%\com.reeesx3.reelsmaker\models`); если её
//! нет, тест скачает её. Модель для тестов — `REELS_TEST_MODEL` (по умолчанию `base`).
//! Тесты таймкодов берут эталон из `scripts/make-tts-fixture.ps1`.
//!
//! Запуск: `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --nocapture
//! --test-threads=1 transcribe::tests::integration`.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::backend::{GPU_STATE_FILE, GpuMode, GpuStateStore};
use super::super::filter::blacklisted;
use super::super::*;
use crate::hw::{HwInfo, HwProvider};
use crate::jobs::log::LOG_FILE;
use crate::jobs::model::JobOptions;
use crate::models::{DEFAULT_BASE_URLS, ModelManager};
use crate::pipeline::audio::AudioStage;
use crate::sidecar::{RunOptions, Sidecar};
use crate::test_util::{TempDir, run_probe, sidecars, stage_ctx, wait_process_gone};

struct FixedHw(HwInfo);

impl HwProvider for FixedHw {
    fn hw(&self) -> std::pin::Pin<Box<dyn Future<Output = (HwInfo, String)> + Send + '_>> {
        Box::pin(async move { (self.0.clone(), "integration-test".to_owned()) })
    }
}

fn test_model() -> String {
    std::env::var("REELS_TEST_MODEL").unwrap_or_else(|_| "base".into())
}

fn app_models_dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA"))
        .join("com.reeesx3.reelsmaker")
        .join("models")
}

async fn hw_info() -> HwInfo {
    let mut info = crate::hw::detect(&sidecars(), None, "test", false).await;
    info.recommended_model = test_model();
    info
}

pub(super) struct Setup {
    hw: HwInfo,
    models_dir: PathBuf,
    base_urls: Vec<String>,
    force_gpu: bool,
    break_gpu: bool,
    gpu_state: PathBuf,
    pub(super) turbo: Option<crate::pipeline::transcribe::groq::TurboDeps>,
}

impl Setup {
    pub(super) async fn new(tmp: &TempDir) -> Self {
        Self {
            hw: hw_info().await,
            models_dir: app_models_dir(),
            base_urls: DEFAULT_BASE_URLS.iter().map(|s| (*s).to_owned()).collect(),
            force_gpu: false,
            break_gpu: false,
            gpu_state: tmp.path().join(GPU_STATE_FILE),
            turbo: None,
        }
    }

    pub(super) fn stage(&self) -> TranscribeStage {
        TranscribeStage::new(TranscribeDeps {
            hw: Arc::new(FixedHw(self.hw.clone())),
            models: Arc::new(ModelManager::new(
                self.models_dir.clone(),
                self.base_urls.clone(),
                "test",
            )),
            gpu_state: GpuStateStore::new(Some(self.gpu_state.clone())),
            watchdog: WATCHDOG,
            use_vad: true,
            force_gpu: self.force_gpu,
            break_gpu: self.break_gpu,
            turbo: self.turbo.clone(),
        })
    }
}

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

async fn ffmpeg(args: &[OsString]) {
    let out = sidecars()
        .run(
            Sidecar::Ffmpeg,
            args,
            &RunOptions::with_timeout(Duration::from_secs(120)),
        )
        .await
        .unwrap();
    assert!(out.success(), "{}", out.stderr_text());
}

/// mp4 из wav и цветного фона; звук сдвинут на `offset` с.
pub(super) async fn mp4_from_wav(wav: &Path, out: &Path, offset: f64) {
    let secs = std::fs::metadata(wav).unwrap().len() as f64 / 32_000.0 + offset + 0.5;
    let color = format!("color=c=0x203040:s=640x360:r=25:d={secs:.2}");
    let off = format!("{offset}");
    let mut args = os(&[
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        &color,
        "-itsoffset",
        &off,
        "-i",
    ]);
    args.push(wav.as_os_str().to_owned());
    args.extend(os(&[
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "128k",
    ]));
    args.push(out.as_os_str().to_owned());
    ffmpeg(&args).await;
}

/// probe → audio → transcribe в папке задачи с кириллицей и пробелами.
async fn run_pipeline(
    setup: &Setup,
    src: &Path,
    dir: &Path,
    language: &str,
) -> Result<Transcript, StageError> {
    run_probe(dir, src).await;
    let opts = JobOptions {
        language: language.into(),
        min_sec: 1.0,
        ..JobOptions::default()
    };
    let (ctx, _) = stage_ctx(dir, Stage::Audio, src, opts.clone());
    AudioStage.run(&ctx).await?;
    let (ctx, _) = stage_ctx(dir, Stage::Transcribe, src, opts);
    let started = Instant::now();
    setup.stage().run(&ctx).await?;
    println!("transcribe: {:.1} с", started.elapsed().as_secs_f64());
    let text = std::fs::read_to_string(dir.join(TRANSCRIPT_FILE)).unwrap();
    Ok(serde_json::from_str(&text).unwrap())
}

pub(super) fn read_log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(LOG_FILE)).unwrap_or_default()
}

/// Для сравнения: без регистра и знаков; числительные эталона → цифры (whisper пишет
/// «1, 2, 3»).
pub(super) fn norm(s: &str) -> String {
    let w: String = s
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ё' { 'е' } else { c })
        .collect();
    const NUMS: [(&str, &str); 20] = [
        ("one", "1"),
        ("two", "2"),
        ("three", "3"),
        ("four", "4"),
        ("five", "5"),
        ("six", "6"),
        ("seven", "7"),
        ("eight", "8"),
        ("nine", "9"),
        ("ten", "10"),
        ("один", "1"),
        ("два", "2"),
        ("три", "3"),
        ("четыре", "4"),
        ("пять", "5"),
        ("шесть", "6"),
        ("семь", "7"),
        ("восемь", "8"),
        ("девять", "9"),
        ("десять", "10"),
    ];
    NUMS.iter()
        .find(|(word, _)| *word == w)
        .map_or(w, |(_, digit)| (*digit).to_owned())
}

#[derive(serde::Deserialize)]
struct TruthFile {
    words: Vec<TruthWord>,
}

#[derive(serde::Deserialize)]
struct TruthWord {
    w: String,
    t: f64,
}

pub(crate) fn fixture(lang: &str) -> Option<(PathBuf, Vec<(String, f64)>)> {
    let dir = std::env::var_os("REELS_TTS_FIXTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tts-fixture"))
        .join(lang);
    let wav = dir.join("fixture.wav");
    let truth = std::fs::read_to_string(dir.join("truth.json")).ok()?;
    let truth: TruthFile = serde_json::from_str(truth.trim_start_matches('\u{feff}')).ok()?;
    wav.is_file().then(|| {
        (
            wav,
            truth.words.into_iter().map(|w| (norm(&w.w), w.t)).collect(),
        )
    })
}

/// Сопоставить слова по порядку: (Δ start для совпавших, сколько совпало).
pub(super) fn deltas(words: &[Word], truth: &[(String, f64)]) -> Vec<f64> {
    let mut j = 0;
    let mut d = Vec::new();
    for w in words {
        let key = norm(&w.w);
        if let Some(k) = (j..truth.len().min(j + 4)).find(|&k| truth[k].0 == key) {
            d.push(w.start - truth[k].1);
            j = k + 1;
        }
    }
    d
}

pub(super) fn percentile(sorted: &[f64], q: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

fn check_words(t: &Transcript) {
    for (k, w) in t.words.iter().enumerate() {
        assert_eq!(w.i, k);
        assert!(
            w.start < w.end && w.start >= 0.0 && w.end <= t.duration,
            "{w:?}"
        );
        if k > 0 {
            assert!(w.start >= t.words[k - 1].start);
        }
    }
}

async fn tts_timing(force_gpu: bool) {
    let mut ran = 0;
    for lang in ["en", "ru"] {
        let Some((wav, truth)) = fixture(lang) else {
            println!("{lang}: нет эталона — запустите scripts/make-tts-fixture.ps1 (пропуск)");
            continue;
        };
        let tmp = TempDir::new(&format!("tts-{lang}"));
        let mut setup = Setup::new(&tmp).await;
        setup.force_gpu = force_gpu;
        if force_gpu && !setup.hw.vulkan_devices.iter().any(|d| d.kind.is_gpu()) {
            println!("нет GPU Vulkan — пропуск");
            return;
        }
        let src = tmp.path().join("Видео с пробелом").join("эталон речи.mp4");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        mp4_from_wav(&wav, &src, 0.0).await;
        let dir = tmp.path().join("Задача 1");
        let t = run_pipeline(&setup, &src, &dir, "auto").await.unwrap();
        println!(
            "{}",
            read_log(&dir)
                .lines()
                .filter(|l| l.contains("итог")
                    || l.contains("бэкенд")
                    || l.contains("откат")
                    || l.contains("удалено")
                    || l.contains("GPU")
                    || l.contains("записано"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let text: Vec<&str> = t.words.iter().map(|w| w.w.as_str()).collect();
        println!("{lang}: {}", text.join(" "));
        assert_eq!(t.language, lang);
        check_words(&t);
        if force_gpu {
            assert_eq!(t.backend, BackendKind::Vulkan);
        }
        let signed = deltas(&t.words, &truth);
        let mut sorted_signed = signed.clone();
        sorted_signed.sort_by(f64::total_cmp);
        println!(
            "{lang}: знаковый Δ: медиана {:+.3}, p10 {:+.3}, p90 {:+.3}",
            percentile(&sorted_signed, 0.5),
            percentile(&sorted_signed, 0.1),
            percentile(&sorted_signed, 0.9)
        );
        let mut d: Vec<f64> = signed.iter().map(|x| x.abs()).collect();
        d.sort_by(f64::total_cmp);
        let (med, p90) = (percentile(&d, 0.5), percentile(&d, 0.9));
        println!(
            "{lang} ({:?}, {}): совпало {} из {} слов, медиана |Δ| {med:.3} с, p90 {p90:.3} с",
            t.backend,
            t.model,
            d.len(),
            truth.len()
        );
        assert!(d.len() * 10 >= truth.len() * 8, "совпало мало слов");
        assert!(med <= 0.10, "медиана {med:.3}");
        assert!(p90 <= 0.20, "p90 {p90:.3}");
        ran += 1;
    }
    assert!(ran > 0, "нет ни одного эталона");
}

#[tokio::test]
#[ignore = "нужны бинарники, модель и эталон make-tts-fixture.ps1"]
async fn tts_timing_cpu() {
    tts_timing(false).await;
}

/// На машине со встроенной графикой — через `force_gpu` (`REELS_WHISPER_GPU=1`).
#[tokio::test]
#[ignore = "нужны бинарники, модель, эталон и GPU с Vulkan"]
async fn tts_timing_gpu() {
    tts_timing(true).await;
}

/// Звук на 0,5 с позже видео → слова на +0,5 с (±0,05) относительно версии без сдвига.
#[tokio::test]
#[ignore = "нужны бинарники, модель и эталон make-tts-fixture.ps1"]
async fn audio_offset_shifts_words() {
    let (wav, _) = fixture("en").expect("нет эталона en");
    let tmp = TempDir::new("tts-offset");
    let setup = Setup::new(&tmp).await;
    let mut results = Vec::new();
    for (k, offset) in [0.0, 0.5].into_iter().enumerate() {
        let src = tmp.path().join(format!("ролик {k}.mp4"));
        mp4_from_wav(&wav, &src, offset).await;
        let dir = tmp.path().join(format!("Задача {k}"));
        results.push(run_pipeline(&setup, &src, &dir, "en").await.unwrap());
    }
    let base: Vec<(String, f64)> = results[0]
        .words
        .iter()
        .map(|w| (norm(&w.w), w.start))
        .collect();
    let mut d = deltas(&results[1].words, &base);
    d.sort_by(f64::total_cmp);
    let med = percentile(&d, 0.5);
    println!("совпало {} слов, медиана сдвига {med:.3} с", d.len());
    assert!((med - 0.5).abs() <= 0.05, "сдвиг {med:.3}");
}

/// Отмена во время распознавания: whisper-cli исчезает < 1 с; повторный запуск не
/// скачивает модель заново.
// Многопоточный рантайм: проверка «процесс исчез» блокирует поток, а этап должен в это
// время успеть убить процесс в своей задаче.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "нужны бинарники, модель и эталон make-tts-fixture.ps1"]
async fn cancel_during_recognition() {
    let (wav, _) = fixture("ru")
        .or_else(|| fixture("en"))
        .expect("нет эталона");
    let tmp = TempDir::new("tts-cancel");
    let setup = Setup::new(&tmp).await;
    let src = tmp.path().join("ролик.mp4");
    mp4_from_wav(&wav, &src, 0.0).await;
    let dir = tmp.path().join("Задача");
    run_probe(&dir, &src).await;
    let opts = JobOptions {
        min_sec: 1.0,
        ..JobOptions::default()
    };
    let (ctx, _) = stage_ctx(&dir, Stage::Audio, &src, opts.clone());
    AudioStage.run(&ctx).await.unwrap();

    let (ctx, _) = stage_ctx(&dir, Stage::Transcribe, &src, opts.clone());
    let token = ctx.cancel.clone();
    let stage = setup.stage();
    let handle = tokio::spawn(async move { stage.run(&ctx).await });
    let started = Instant::now();
    let pid = loop {
        let log = read_log(&dir);
        if let Some(pid) = log
            .lines()
            .skip_while(|l| !l.contains("whisper-cli.exe"))
            .find_map(|l| l.split("pid ").nth(1))
            .and_then(|p| p.trim().parse::<u32>().ok())
        {
            break pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "whisper-cli не запустился"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let cancelled_at = Instant::now();
    token.cancel();
    assert!(
        wait_process_gone(pid, Duration::from_secs(1)),
        "whisper-cli жив"
    );
    println!("процесс исчез за {:?}", cancelled_at.elapsed());
    assert!(matches!(handle.await.unwrap(), Err(StageError::Cancelled)));
    assert!(!dir.join(WHISPER_TMP_FILE).exists());

    // «Продолжить»: модель на месте, загрузки нет.
    let (ctx, _) = stage_ctx(&dir, Stage::Transcribe, &src, opts);
    setup.stage().run(&ctx).await.unwrap();
    let log = read_log(&dir);
    let second = log.rsplit("model ").next().unwrap_or_default();
    assert!(log.matches("is in place").count() >= 1, "{log}");
    assert!(!second.contains("downloading model"), "{log}");
}

/// `REELS_WHISPER_BREAK_GPU=1`: задача доходит до конца на CPU, `whisper-gpu.json` записан.
#[tokio::test]
#[ignore = "нужны бинарники, модель, эталон и GPU с Vulkan"]
async fn broken_gpu_falls_back_to_cpu() {
    let (wav, _) = fixture("en").expect("нет эталона en");
    let tmp = TempDir::new("tts-break");
    let mut setup = Setup::new(&tmp).await;
    setup.force_gpu = true;
    setup.break_gpu = true;
    let src = tmp.path().join("ролик.mp4");
    mp4_from_wav(&wav, &src, 0.0).await;
    let dir = tmp.path().join("Задача");
    let t = run_pipeline(&setup, &src, &dir, "auto").await.unwrap();
    assert_eq!(t.backend, BackendKind::Cpu);
    let log = read_log(&dir);
    assert!(log.contains("fallback to CPU"), "{log}");
    let record = GpuStateStore::new(Some(setup.gpu_state.clone()))
        .raw()
        .expect("whisper-gpu.json");
    assert_eq!(record.mode, GpuMode::Cpu);
    println!("whisper-gpu.json: {record:?}");

    // Следующая задача сразу идёт на CPU, без попытки GPU.
    setup.break_gpu = false;
    let dir2 = tmp.path().join("Задача 2");
    let t2 = run_pipeline(&setup, &src, &dir2, "auto").await.unwrap();
    assert_eq!(t2.backend, BackendKind::Cpu);
    assert!(read_log(&dir2).contains("the GPU crashed before"));
}

/// Обрезанный файл модели обнаруживается и перекачивается (с локального сервера,
/// который отдаёт настоящую модель из папки приложения).
#[tokio::test]
#[ignore = "нужны бинарники, модель и эталон make-tts-fixture.ps1"]
async fn truncated_model_is_redownloaded() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (wav, _) = fixture("en").expect("нет эталона en");
    let tmp = TempDir::new("tts-trunc");
    let mut setup = Setup::new(&tmp).await;
    let spec = crate::models::choose_model(&setup.hw.recommended_model, "auto");
    let real = std::fs::read(app_models_dir().join(spec.file))
        .expect("модель должна быть в папке приложения");
    assert_eq!(real.len() as u64, spec.size);
    let real = Arc::new(real);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let body = real.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_lowercase();
                let from = head
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.trim().trim_end_matches('-').parse::<usize>().ok())
                    .unwrap_or(0);
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let hdr = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len() - from
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body[from..]).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    setup.models_dir = tmp.path().join("Модели");
    setup.base_urls = vec![base];
    std::fs::create_dir_all(&setup.models_dir).unwrap();
    std::fs::File::create(setup.models_dir.join(spec.file))
        .unwrap()
        .write_all(&real[..real.len() / 3])
        .unwrap();

    let src = tmp.path().join("ролик.mp4");
    mp4_from_wav(&wav, &src, 0.0).await;
    let dir = tmp.path().join("Задача");
    run_pipeline(&setup, &src, &dir, "en").await.unwrap();
    assert_eq!(
        std::fs::metadata(setup.models_dir.join(spec.file))
            .unwrap()
            .len(),
        spec.size
    );
    assert!(read_log(&dir).contains("downloading model"));
}

/// 60 с тишины и 60 с «музыки» — никаких фраз из чёрного списка: либо «Речь не
/// распознана», либо слова без выдуманных титров.
#[tokio::test]
#[ignore = "нужны бинарники и модель"]
async fn silence_and_music_have_no_hallucinations() {
    let tmp = TempDir::new("tts-silence");
    let setup = Setup::new(&tmp).await;
    let sources = [
        ("тишина", "anullsrc=r=44100:cl=stereo:d=60".to_owned()),
        (
            "музыка",
            "aevalsrc='0.25*sin(2*PI*220*t)*(0.6+0.4*sin(2*PI*2*t))+0.2*sin(2*PI*277*t)+0.2*sin(2*PI*330*t+3*sin(2*PI*0.5*t))+0.1*sin(2*PI*55*t)*lt(mod(t,0.5),0.1)':s=44100:d=60"
                .to_owned(),
        ),
    ];
    for (name, audio) in sources {
        let src = tmp.path().join(format!("{name}.mp4"));
        let mut args = os(&[
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x240:r=25:d=60",
            "-f",
            "lavfi",
            "-i",
            &audio,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ]);
        args.push(src.as_os_str().to_owned());
        ffmpeg(&args).await;
        let dir = tmp.path().join(format!("Задача {name}"));
        match run_pipeline(&setup, &src, &dir, "auto").await {
            Err(StageError::Failed { message, .. }) => {
                println!("{name}: {message}");
                assert_eq!(
                    message,
                    crate::i18n::transcribe::no_speech(crate::i18n::Lang::Ru)
                );
            }
            Err(e) => panic!("{name}: {e:?}"),
            Ok(t) => {
                let text: Vec<&str> = t.words.iter().map(|w| w.w.as_str()).collect();
                let text = text.join(" ");
                println!("{name}: {} слов: {text}", t.words.len());
                assert!(blacklisted(&text).is_none(), "{name}: {text}");
            }
        }
    }
}
