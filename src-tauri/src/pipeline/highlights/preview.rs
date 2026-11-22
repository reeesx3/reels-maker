//! Только debug: быстрый перекод фрагмента клипа, чтобы на слух проверить начало и
//! конец (`-ss` до входа, 360p, `libx264 ultrafast`, без кропа и субтитров) →
//! `preview/<clipId>.mp4` в папке задачи. Это не рендер этапа 6 и не выход этапа.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::select::{CLIPS_FILE, ClipsFile};
use crate::jobs::fsio::rename_with_retry;
use crate::sidecar::{RunOptions, Sidecar, Sidecars};

pub const PREVIEW_DIR: &str = "preview";

/// Аргументы ffmpeg для превью.
pub fn preview_args(src: &Path, start: f64, len: f64, out: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-ss",
        &format!("{start:.3}"),
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    a.push(src.as_os_str().to_owned());
    a.extend(
        [
            "-t",
            &format!("{len:.3}"),
            "-map",
            "0:v:0?",
            "-map",
            "0:a:0?",
            "-vf",
            "scale=-2:360",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "28",
            "-c:a",
            "aac",
            "-b:a",
            "96k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "-y",
        ]
        .iter()
        .map(OsString::from),
    );
    a.push(out.as_os_str().to_owned());
    a
}

/// Сделать превью клипа; возвращает путь к файлу.
pub async fn export_preview(
    sidecars: &Sidecars,
    job_dir: &Path,
    source: &Path,
    clip_id: &str,
) -> Result<PathBuf, String> {
    if !clip_id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("неверный id клипа: {clip_id}"));
    }
    let text = std::fs::read_to_string(job_dir.join(CLIPS_FILE))
        .map_err(|e| format!("нет {CLIPS_FILE}: {e}"))?;
    let file: ClipsFile = serde_json::from_str(&text).map_err(|e| format!("{CLIPS_FILE}: {e}"))?;
    let clip = file
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| format!("нет клипа {clip_id}"))?;
    let dir = job_dir.join(PREVIEW_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Превью клипов, которых уже нет в clips.json (после пересчёта моментов), удаляются.
    // Имя файла начинается с id клипа: `c01.mp4`, `c01.916.mp4`, `c01.classic.ass` (этап 5).
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let id = name.split('.').next().unwrap_or(&name);
            if !file.clips.iter().any(|c| c.id == id) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let out = dir.join(format!("{clip_id}.mp4"));
    let part = dir.join(format!("{clip_id}.part.mp4"));
    let args = preview_args(source, clip.start, clip.end - clip.start, &part);
    let res = sidecars
        .run(
            Sidecar::Ffmpeg,
            &args,
            &RunOptions {
                timeout: Duration::from_secs(120),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    if !res.success() {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "ffmpeg: код {:?}: {}",
            res.status.code(),
            crate::jobs::log::tail_lines(&res.stderr_text(), 5)
        ));
    }
    rename_with_retry(&part, &out).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_seek_before_input() {
        let a = preview_args(Path::new("in.mp4"), 12.3456, 20.0, Path::new("o.mp4"));
        let s: Vec<String> = a.iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let ss = s.iter().position(|x| x == "-ss").unwrap();
        let i = s.iter().position(|x| x == "-i").unwrap();
        assert!(ss < i);
        assert_eq!(s[ss + 1], "12.346");
        assert!(s.contains(&"ultrafast".to_owned()));
        assert!(s.contains(&"scale=-2:360".to_owned()));
        assert_eq!(s.last().unwrap(), "o.mp4");
    }
}
