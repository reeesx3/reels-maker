//! Прокси клипа для превью в редакторе (этап 9): уменьшенная копия окна исходника
//! `[start − 10; end + 10]` в геометрии рендера (автоповорот ffmpeg + квадратный пиксель
//! `plan_frame`), H.264 + AAC, faststart, частые ключевые кадры для плавной перемотки.
//!
//! Кэш, а не выход этапа: `proxy/<clipId>.mp4` + `proxy/<clipId>.json`. Не совпали окно,
//! отпечаток исходника или параметры — создаётся заново.

use crate::i18n::{edit as m, ui_lang};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::jobs::ffmpeg_run::{FfmpegError, FfmpegRun};
use crate::jobs::fsio::{PART_SUFFIX, remove_any, rename_with_retry, with_suffix, write_output};
use crate::jobs::log::{JobLog, LogScope, tail_lines};
use crate::jobs::model::SourceFingerprint;
use crate::pipeline::probe::SourceInfo;
use crate::pipeline::render::graph::plan_frame;
use crate::sidecar::{CancellationToken, Sidecars};

/// Папка прокси в папке задачи.
pub const PROXY_DIR: &str = "proxy";
pub const SCHEMA_VERSION: u32 = 1;
pub const LOG_TAG: LogScope = LogScope::Tag("proxy");

/// Параметры прокси (замер — `Claude outputs/stage-09-ui/plan.md`, раздел 4).
#[derive(Debug, Clone, PartialEq)]
pub struct ProxyParams {
    /// Высота кадра прокси (меньше — если исходник ниже).
    pub height: u32,
    pub crf: u32,
    /// Ключевой кадр каждые … с (перемотка ручками без долгого декодирования от ключевого).
    pub gop_sec: f64,
    pub audio_kbps: u32,
    /// Запас окна по обе стороны от исходных границ клипа (ход ручек обрезки), с.
    pub margin_sec: f64,
    /// Процесс не продвигается дольше — убит.
    pub stall: Duration,
}

impl Default for ProxyParams {
    fn default() -> Self {
        Self {
            height: 480,
            crf: 26,
            gop_sec: 0.5,
            audio_kbps: 96,
            margin_sec: 10.0,
            stall: Duration::from_secs(60),
        }
    }
}

impl ProxyParams {
    /// Отпечаток параметров в `proxy/<id>.json`: изменились — прокси пересоздаётся.
    pub fn key(&self) -> String {
        format!(
            "v1 h{} crf{} gop{} a{}",
            self.height, self.crf, self.gop_sec, self.audio_kbps
        )
    }
}

/// Окно на шкале видео, с.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub start: f64,
    pub end: f64,
}

impl Window {
    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    /// Окно покрывает `[start; end]`.
    pub fn covers(&self, start: f64, end: f64) -> bool {
        self.start <= start + 1e-3 && end <= self.end + 1e-3
    }
}

/// `proxy/<clipId>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyMeta {
    pub schema_version: u32,
    pub clip_id: String,
    pub window: Window,
    /// Размер кадра прокси.
    pub width: u32,
    pub height: u32,
    /// Кадр рендера (те же координаты, что у трека).
    pub src_w: u32,
    pub src_h: u32,
    pub source: SourceFingerprint,
    pub params: String,
    pub ms: u64,
}

/// Прокси для фронтенда.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyInfo {
    /// Абсолютный путь `proxy/<id>.mp4` (asset protocol).
    pub file: String,
    pub window: Window,
    pub width: u32,
    pub height: u32,
    pub src_w: u32,
    pub src_h: u32,
}

impl ProxyInfo {
    fn from_meta(meta: &ProxyMeta, file: &Path) -> Self {
        Self {
            file: crate::sidecar::strip_verbatim(file).display().to_string(),
            window: meta.window,
            width: meta.width,
            height: meta.height,
            src_w: meta.src_w,
            src_h: meta.src_h,
        }
    }
}

/// Окно прокси для исходных границ клипа `[start; end]` в видео длиной `duration`.
pub fn window_for(start: f64, end: f64, duration: f64, margin: f64) -> Window {
    let dur = if duration > 0.0 {
        duration
    } else {
        end + margin
    };
    Window {
        start: round3((start - margin).max(0.0)),
        end: round3((end + margin).min(dur).max(start)),
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn even(x: f64) -> u32 {
    ((x / 2.0).round().max(1.0) as u32) * 2
}

/// Размер кадра прокси: высота `height` (не больше кадра рендера), ширина по пропорции.
pub fn proxy_size(src_w: u32, src_h: u32, height: u32) -> (u32, u32) {
    let h = even(f64::from(height.min(src_h.max(2))));
    let w = even(f64::from(h) * f64::from(src_w) / f64::from(src_h.max(1)));
    (w, h)
}

/// Частота исходника для GOP.
fn source_fps(src: &SourceInfo) -> f64 {
    src.avg_frame_rate
        .as_deref()
        .and_then(crate::pipeline::probe::parse_rate)
        .filter(|f| *f > 0.0)
        .unwrap_or(if src.fps > 0.0 { src.fps } else { 25.0 })
}

/// Граф видео: квадратный пиксель (как у рендера) → уменьшение.
pub fn proxy_graph(square: Option<(u32, u32)>, size: (u32, u32)) -> String {
    let sq = square
        .map(|(w, h)| format!("scale={w}:{h}:flags=bilinear,setsar=1,"))
        .unwrap_or_default();
    format!(
        "{sq}scale={}:{}:flags=bilinear,setsar=1,format=yuv420p",
        size.0, size.1
    )
}

/// Аргументы ffmpeg создания прокси.
#[allow(clippy::too_many_arguments)]
pub fn proxy_args(
    src_path: &Path,
    window: Window,
    square: Option<(u32, u32)>,
    size: (u32, u32),
    fps: f64,
    audio_stream: Option<u32>,
    p: &ProxyParams,
    out: &Path,
) -> Vec<OsString> {
    let gop = ((fps * p.gop_sec).round() as u32).max(1).to_string();
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    push(&[
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
        "-stats_period",
        "0.5",
        "-y",
        "-ss",
        &format!("{:.3}", window.start),
        "-t",
        &format!("{:.3}", window.len()),
        "-i",
    ]);
    a.push(crate::sidecar::strip_verbatim(src_path).into_os_string());
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    push(&["-map", "0:v:0"]);
    match audio_stream {
        Some(n) => push(&["-map", &format!("0:a:{n}")]),
        None => push(&["-an"]),
    }
    push(&[
        "-sn",
        "-dn",
        "-vf",
        &proxy_graph(square, size),
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-tune",
        "fastdecode",
        "-crf",
        &p.crf.to_string(),
        "-g",
        &gop,
        "-keyint_min",
        &gop,
        "-sc_threshold",
        "0",
    ]);
    if audio_stream.is_some() {
        push(&[
            "-c:a",
            "aac",
            "-b:a",
            &format!("{}k", p.audio_kbps),
            "-ac",
            "2",
            "-ar",
            "48000",
        ]);
    }
    push(&["-movflags", "+faststart", "-f", "mp4"]);
    a.push(crate::sidecar::strip_verbatim(out).into_os_string());
    a
}

pub fn proxy_file(job_dir: &Path, clip_id: &str) -> PathBuf {
    job_dir.join(PROXY_DIR).join(format!("{clip_id}.mp4"))
}

fn meta_file(job_dir: &Path, clip_id: &str) -> PathBuf {
    job_dir.join(PROXY_DIR).join(format!("{clip_id}.json"))
}

/// Прочитать `proxy/<id>.json`, если файл прокси на месте.
pub fn read_meta(job_dir: &Path, clip_id: &str) -> Option<ProxyMeta> {
    if !proxy_file(job_dir, clip_id).is_file() {
        return None;
    }
    let text = std::fs::read_to_string(meta_file(job_dir, clip_id)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Что должно быть у годного прокси.
#[derive(Debug, Clone, PartialEq)]
pub struct Expected {
    pub window: Window,
    pub src_w: u32,
    pub src_h: u32,
    pub source: SourceFingerprint,
    pub params: String,
}

/// Готовый прокси подходит: то же окно (или шире), кадр, исходник и параметры.
pub fn is_fresh(meta: &ProxyMeta, want: &Expected) -> bool {
    meta.schema_version == SCHEMA_VERSION
        && meta.window.covers(want.window.start, want.window.end)
        && meta.src_w == want.src_w
        && meta.src_h == want.src_h
        && meta.source == want.source
        && meta.params == want.params
}

/// Годный прокси клипа или `None`.
pub fn ready(job_dir: &Path, clip_id: &str, want: &Expected) -> Option<ProxyInfo> {
    let meta = read_meta(job_dir, clip_id)?;
    is_fresh(&meta, want).then(|| ProxyInfo::from_meta(&meta, &proxy_file(job_dir, clip_id)))
}

/// Всё, что нужно для создания прокси одного клипа.
pub struct ProxyJob<'a> {
    pub sidecars: &'a Sidecars,
    pub log: &'a JobLog,
    pub job_dir: &'a Path,
    pub source_path: &'a Path,
    pub source: &'a SourceInfo,
    pub fingerprint: SourceFingerprint,
    pub clip_id: &'a str,
    /// Исходные границы клипа (шкала видео).
    pub base: (f64, f64),
    pub params: &'a ProxyParams,
    pub cancel: CancellationToken,
    /// Фоновое создание после обработки — пониженный приоритет процесса.
    pub low_priority: bool,
}

impl ProxyJob<'_> {
    pub fn expected(&self) -> Expected {
        let frame = plan_frame(self.source);
        Expected {
            window: window_for(
                self.base.0,
                self.base.1,
                self.source.duration_sec,
                self.params.margin_sec,
            ),
            src_w: frame.src_w,
            src_h: frame.src_h,
            source: self.fingerprint,
            params: self.params.key(),
        }
    }
}

/// Ошибка создания прокси (по-русски, для UI) или отмена.
#[derive(Debug, Clone, PartialEq)]
pub enum ProxyError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str(&m::preview_cancelled(ui_lang())),
            Self::Failed(m) => f.write_str(m),
        }
    }
}

/// Создать прокси (старый удаляется). Пишет `.part` и переименовывает; метаданные — после.
pub async fn create(job: &ProxyJob<'_>) -> Result<ProxyInfo, ProxyError> {
    let started = Instant::now();
    let want = job.expected();
    let frame = plan_frame(job.source);
    let size = proxy_size(frame.src_w, frame.src_h, job.params.height);
    let dir = job.job_dir.join(PROXY_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|e| ProxyError::Failed(m::preview_dir_failed(ui_lang(), &e.to_string())))?;
    let out = proxy_file(job.job_dir, job.clip_id);
    let meta_path = meta_file(job.job_dir, job.clip_id);
    let _ = remove_any(&meta_path);
    let part = with_suffix(&out, PART_SUFFIX);
    let _ = remove_any(&part);

    let args = proxy_args(
        job.source_path,
        want.window,
        frame.square,
        size,
        source_fps(job.source),
        job.source.audio.as_ref().map(|a| a.stream_index),
        job.params,
        &part,
    );
    let tag = format!("{} preview", job.clip_id);
    let run = FfmpegRun {
        sidecars: job.sidecars,
        log: job.log,
        stage: LOG_TAG,
        tag: Some(&tag),
        cancel: job.cancel.clone(),
        stall: Some(job.params.stall),
        low_priority: job.low_priority,
    };
    let res = run.run(&args, want.window.len(), |_| Ok(())).await;
    if let Err(e) = res {
        let _ = remove_any(&part);
        return Err(match e {
            FfmpegError::Cancelled => ProxyError::Cancelled,
            other => ProxyError::Failed(m::preview_failed(
                ui_lang(),
                tail_lines(&other.stderr(), 2)
                    .lines()
                    .last()
                    .unwrap_or("ffmpeg failed"),
            )),
        });
    }
    rename_with_retry(&part, &out)
        .map_err(|e| ProxyError::Failed(m::preview_save_failed(ui_lang(), &e.to_string())))?;
    let meta = ProxyMeta {
        schema_version: SCHEMA_VERSION,
        clip_id: job.clip_id.to_owned(),
        window: want.window,
        width: size.0,
        height: size.1,
        src_w: want.src_w,
        src_h: want.src_h,
        source: want.source,
        params: want.params,
        ms: started.elapsed().as_millis() as u64,
    };
    let json = serde_json::to_vec_pretty(&meta)
        .map_err(|e| ProxyError::Failed(m::preview_save_failed(ui_lang(), &e.to_string())))?;
    write_output(&meta_path, &json)
        .map_err(|e| ProxyError::Failed(m::preview_save_failed(ui_lang(), &e.to_string())))?;
    job.log.write_scope(
        LOG_TAG,
        &format!(
            "{}: window {:.2}–{:.2} s, {}×{}, {:.2} s",
            job.clip_id,
            meta.window.start,
            meta.window.end,
            meta.width,
            meta.height,
            meta.ms as f64 / 1000.0
        ),
    );
    Ok(ProxyInfo::from_meta(&meta, &out))
}

/// Замки «один прокси клипа создаётся одним вызовом»: второй вызов ждёт первый и находит
/// готовый файл (так фоновое создание подхватывается открытием редактора).
#[derive(Default)]
pub struct ProxyLocks {
    map: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl ProxyLocks {
    pub fn get(&self, job_id: &str, clip_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(format!("{job_id}/{clip_id}"))
            .or_default()
            .clone()
    }
}

/// Годный прокси или создать. Параллельные вызовы для одного клипа не создают два файла.
pub async fn ensure(
    locks: &ProxyLocks,
    job_id: &str,
    job: &ProxyJob<'_>,
) -> Result<ProxyInfo, ProxyError> {
    let lock = locks.get(job_id, job.clip_id);
    let _guard = lock.lock().await;
    if let Some(info) = ready(job.job_dir, job.clip_id, &job.expected()) {
        return Ok(info);
    }
    create(job).await
}

/// Фоновые прокси всех видимых клипов готовой задачи (низкий приоритет процесса), чтобы
/// редактор открывался сразу. Останавливается, как только начинается обработка или
/// перерендер (`is_running`): прокси недоделанных клипов создадутся при открытии редактора.
pub async fn prefetch(
    jobs: &crate::jobs::JobManager,
    sidecars: &Sidecars,
    locks: &ProxyLocks,
    job_id: &str,
) {
    let (Ok(job), Ok(dir)) = (jobs.get_job(job_id), jobs.job_dir(job_id)) else {
        return;
    };
    let Ok(clips) = crate::pipeline::render::read_clips(&dir, crate::i18n::Lang::En) else {
        return;
    };
    let Ok(source) = crate::pipeline::render::read_source(&dir, crate::i18n::Lang::En) else {
        return;
    };
    let log = JobLog::open(&dir);
    let params = ProxyParams::default();
    let source_path = PathBuf::from(&job.source_path);
    let started = Instant::now();
    let mut made = 0;
    for clip in clips.clips.iter().filter(|c| !c.hidden) {
        if jobs.is_running() {
            log.write_scope(LOG_TAG, "background previews stopped: processing started");
            return;
        }
        let pj = ProxyJob {
            sidecars,
            log: &log,
            job_dir: &dir,
            source_path: &source_path,
            source: &source,
            fingerprint: job.source,
            clip_id: &clip.id,
            base: crate::clips::editor::base_bounds(clip),
            params: &params,
            cancel: CancellationToken::new(),
            low_priority: true,
        };
        if ready(&dir, &clip.id, &pj.expected()).is_some() {
            continue;
        }
        if ensure(locks, job_id, &pj).await.is_ok() {
            made += 1;
        }
    }
    if made > 0 {
        log.write_scope(
            LOG_TAG,
            &format!(
                "background previews: {made} in {:.1} s",
                started.elapsed().as_secs_f64()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_is_clamped_to_video() {
        let w = window_for(5.0, 35.0, 600.0, 10.0);
        assert_eq!((w.start, w.end), (0.0, 45.0));
        let w = window_for(570.0, 595.0, 598.006, 10.0);
        assert_eq!((w.start, w.end), (560.0, 598.006));
        let w = window_for(100.0, 130.0, 600.0, 10.0);
        assert_eq!((w.start, w.end), (90.0, 140.0));
        assert!(w.covers(95.0, 135.0) && !w.covers(89.0, 130.0));
    }

    #[test]
    fn size_keeps_aspect_and_never_upscales() {
        assert_eq!(proxy_size(1920, 1080, 480), (854, 480));
        assert_eq!(proxy_size(1280, 720, 480), (854, 480));
        assert_eq!(proxy_size(640, 360, 480), (640, 360));
        // Поворот 90°: кадр рендера уже вертикальный.
        assert_eq!(proxy_size(1080, 1920, 480), (270, 480));
        // Нечётные размеры → чётные.
        assert_eq!(proxy_size(1440, 1081, 480), (640, 480));
    }

    #[test]
    fn args_seek_before_input_and_set_gop() {
        let p = ProxyParams::default();
        let a: Vec<String> = proxy_args(
            Path::new(r"C:\видео\a b.mp4"),
            Window {
                start: 90.0,
                end: 140.0,
            },
            Some((1440, 1080)),
            (640, 480),
            29.97,
            Some(1),
            &p,
            Path::new(r"C:\jobs\x\proxy\c01.mp4.part"),
        )
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
        let at = |k: &str| a.iter().position(|x| x == k).unwrap();
        assert!(at("-ss") < at("-i"));
        assert_eq!(a[at("-ss") + 1], "90.000");
        assert_eq!(a[at("-t") + 1], "50.000");
        assert_eq!(a[at("-g") + 1], "15");
        assert_eq!(a[at("-keyint_min") + 1], "15");
        assert_eq!(
            a[at("-vf") + 1],
            "scale=1440:1080:flags=bilinear,setsar=1,scale=640:480:flags=bilinear,setsar=1,format=yuv420p"
        );
        assert!(a.contains(&"0:a:1".to_owned()));
        assert!(a.contains(&"+faststart".to_owned()));
        assert_eq!(a.last().unwrap(), r"C:\jobs\x\proxy\c01.mp4.part");
        // Без звука.
        let a = proxy_args(
            Path::new("a.mp4"),
            Window {
                start: 0.0,
                end: 10.0,
            },
            None,
            (854, 480),
            25.0,
            None,
            &p,
            Path::new("o.mp4"),
        );
        assert!(a.iter().any(|x| x == "-an") && !a.iter().any(|x| x == "-c:a"));
    }

    #[test]
    fn freshness_checks_window_source_and_params() {
        let fp = SourceFingerprint {
            size_bytes: 10,
            mtime_ms: 20,
        };
        let meta = ProxyMeta {
            schema_version: SCHEMA_VERSION,
            clip_id: "c01".into(),
            window: Window {
                start: 90.0,
                end: 140.0,
            },
            width: 854,
            height: 480,
            src_w: 1920,
            src_h: 1080,
            source: fp,
            params: ProxyParams::default().key(),
            ms: 1,
        };
        let want = Expected {
            window: Window {
                start: 92.0,
                end: 140.0,
            },
            src_w: 1920,
            src_h: 1080,
            source: fp,
            params: ProxyParams::default().key(),
        };
        assert!(is_fresh(&meta, &want));
        assert!(!is_fresh(
            &meta,
            &Expected {
                window: Window {
                    start: 85.0,
                    end: 140.0
                },
                ..want.clone()
            }
        ));
        assert!(!is_fresh(
            &meta,
            &Expected {
                source: SourceFingerprint {
                    size_bytes: 11,
                    mtime_ms: 20
                },
                ..want.clone()
            }
        ));
        assert!(!is_fresh(
            &meta,
            &Expected {
                params: "v0".into(),
                ..want
            }
        ));
    }
}
