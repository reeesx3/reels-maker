//! `job.log` — минимальный лог задачи: время, этап, команды с аргументами, код возврата,
//! длительность и при ошибке хвост stderr. Полноценное логирование — этапы 7 и 12.
//!
//! Ошибки записи лога игнорируются: лог не должен ронять обработку.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use super::clock::{Utc, now_ms};
use super::model::Stage;

pub const LOG_FILE: &str = "job.log";
/// Сколько последних строк stderr писать при ошибке.
pub const STDERR_TAIL_LINES: usize = 50;

/// Метка записи `job.log`: этап конвейера или работа вне конвейера (`proxy`, `edit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogScope {
    Stage(Stage),
    Tag(&'static str),
}

impl LogScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stage(s) => s.as_str(),
            Self::Tag(t) => t,
        }
    }
}

impl From<Stage> for LogScope {
    fn from(s: Stage) -> Self {
        Self::Stage(s)
    }
}

#[derive(Debug)]
pub struct JobLog {
    file: Mutex<Option<File>>,
}

impl JobLog {
    /// Открыть `<dir>/job.log` на дописывание. Если не вышло — лог молча выключен.
    pub fn open(dir: &Path) -> Self {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(LOG_FILE))
            .ok();
        Self {
            file: Mutex::new(file),
        }
    }

    /// Одна запись: `2026-11-21 15:30:12.345Z [audio] текст`.
    pub fn write(&self, stage: Option<Stage>, text: &str) {
        self.write_tag(stage.map_or("job", Stage::as_str), text);
    }

    /// Запись с меткой этапа или работы вне конвейера.
    pub fn write_scope(&self, scope: impl Into<LogScope>, text: &str) {
        self.write_tag(scope.into().as_str(), text);
    }

    /// Запись с произвольной меткой (`[export] …`).
    pub fn write_tag(&self, tag: &str, text: &str) {
        let stamp = Utc::from_ms(now_ms()).log_stamp();
        let mut entry = String::new();
        for (i, line) in text.lines().enumerate() {
            if i == 0 {
                entry.push_str(&format!("{stamp} [{tag}] {line}\n"));
            } else {
                entry.push_str(&format!("    {line}\n"));
            }
        }
        if entry.is_empty() {
            entry = format!("{stamp} [{tag}]\n");
        }
        if let Ok(mut guard) = self.file.lock()
            && let Some(f) = guard.as_mut()
        {
            let _ = f.write_all(entry.as_bytes());
        }
    }

    /// Запуск внешней программы.
    pub fn command<S: AsRef<OsStr>>(&self, stage: Stage, program: &str, args: &[S]) {
        self.command_tagged(stage, None, program, args);
    }

    /// Запуск с меткой (`c01: $ ffmpeg …`) — несколько процессов этапа идут параллельно.
    pub fn command_tagged<S: AsRef<OsStr>>(
        &self,
        stage: impl Into<LogScope>,
        tag: Option<&str>,
        program: &str,
        args: &[S],
    ) {
        self.write_scope(
            stage,
            &format!("{}$ {program} {}", prefix(tag), format_args(args)),
        );
    }

    /// Завершение внешней программы; при ошибке — хвост stderr.
    pub fn exit(&self, stage: Stage, code: Option<i32>, elapsed: Duration, stderr: &str) {
        self.exit_tagged(stage, None, code, elapsed, stderr);
    }

    pub fn exit_tagged(
        &self,
        stage: impl Into<LogScope>,
        tag: Option<&str>,
        code: Option<i32>,
        elapsed: Duration,
        stderr: &str,
    ) {
        let code = code.map_or_else(|| "нет".to_owned(), |c| c.to_string());
        let mut text = format!(
            "{}код возврата {code}, {:.2} с",
            prefix(tag),
            elapsed.as_secs_f64()
        );
        if code != "0" {
            let tail = tail_lines(stderr, STDERR_TAIL_LINES);
            if !tail.is_empty() {
                text.push_str("\nstderr (хвост):\n");
                text.push_str(&tail);
            }
        }
        self.write_scope(stage, &text);
    }
}

fn prefix(tag: Option<&str>) -> String {
    tag.map(|t| format!("{t}: ")).unwrap_or_default()
}

/// Аргументы для лога: с пробелами и кавычками — в кавычках.
pub fn format_args<S: AsRef<OsStr>>(args: &[S]) -> String {
    args.iter()
        .map(|a| {
            let a = a.as_ref().to_string_lossy();
            if a.is_empty() || a.contains([' ', '"', '\t']) {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Последние `n` непустых строк.
pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn writes_entries_with_stage_and_tail() {
        let tmp = TempDir::new("joblog");
        let log = JobLog::open(tmp.path());
        log.write(None, "старт");
        log.command(
            Stage::Audio,
            "ffmpeg.exe",
            &["-i", "C:\\Мои видео\\a b.mp4"],
        );
        let stderr: String = (1..=60).map(|i| format!("line {i}\n")).collect();
        log.exit(Stage::Audio, Some(1), Duration::from_millis(1500), &stderr);
        drop(log);

        let text = std::fs::read_to_string(tmp.path().join(LOG_FILE)).unwrap();
        assert!(text.contains("[job] старт"), "{text}");
        assert!(
            text.contains("[audio] $ ffmpeg.exe -i \"C:\\Мои видео\\a b.mp4\""),
            "{text}"
        );
        assert!(text.contains("код возврата 1, 1.50 с"), "{text}");
        assert!(text.contains("    line 60"));
        assert!(text.contains("    line 11"));
        assert!(!text.contains("line 10\n"));
    }

    #[test]
    fn success_has_no_stderr() {
        let tmp = TempDir::new("joblog-ok");
        let log = JobLog::open(tmp.path());
        log.exit(Stage::Probe, Some(0), Duration::from_secs(1), "noise");
        drop(log);
        let text = std::fs::read_to_string(tmp.path().join(LOG_FILE)).unwrap();
        assert!(!text.contains("noise"));
    }
}
