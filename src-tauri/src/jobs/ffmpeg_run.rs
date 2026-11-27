//! Один процесс ffmpeg с `-progress pipe:1`: общая часть [`StageCtx::run_ffmpeg`] и
//! параллельного рендера (этап 6), где у каждого клипа свой токен — дочерний от
//! `ctx.cancel`, — метка в `job.log` и сторож зависания.
//!
//! [`StageCtx::run_ffmpeg`]: super::stages::StageCtx::run_ffmpeg

use std::ffi::OsString;
use std::time::{Duration, Instant};

use super::log::{JobLog, LogScope, tail_lines};
use super::stages::StageError;
use crate::pipeline::progress::ProgressParser;
use crate::sidecar::{CancellationToken, Output, Sidecar, SidecarError, Sidecars, SpawnOptions};

/// Почему запуск ffmpeg не дал результата.
#[derive(Debug)]
pub enum FfmpegError {
    /// Сработал токен отмены (процесс убит).
    Cancelled,
    /// `on_progress` вернул ошибку (процесс убит).
    Aborted(StageError),
    /// Время выхода не росло дольше `after` (процесс убит). `stderr` — хвост.
    Stalled { stderr: String, after: Duration },
    /// Ненулевой код возврата.
    Exit(Output),
    /// Не удалось запустить или дождаться процесса.
    Sidecar(SidecarError),
}

impl FfmpegError {
    /// stderr для разбора причины (пусто, если процесс не запускался).
    pub fn stderr(&self) -> String {
        match self {
            Self::Stalled { stderr, .. } => stderr.clone(),
            Self::Exit(out) => out.stderr_text(),
            Self::Sidecar(e) => e.to_string(),
            Self::Cancelled | Self::Aborted(_) => String::new(),
        }
    }
}

pub struct FfmpegRun<'a> {
    pub sidecars: &'a Sidecars,
    pub log: &'a JobLog,
    /// Метка в `job.log`: этап или работа вне конвейера (`proxy`, `edit`).
    pub stage: LogScope,
    /// Метка в `job.log` (`c01`).
    pub tag: Option<&'a str>,
    pub cancel: CancellationToken,
    /// Время выхода не растёт дольше этого — процесс убивается. ffmpeg продолжает писать
    /// блоки `-progress` и при зависшем энкодере (замечено у AMF), поэтому смотрим на
    /// `out_time`, а не на сам факт вывода.
    pub stall: Option<Duration>,
    /// Пониженный приоритет процесса (фоновые прокси).
    pub low_priority: bool,
}

impl FfmpegRun<'_> {
    fn prefix(&self) -> String {
        self.tag.map(|t| format!("{t}: ")).unwrap_or_default()
    }

    /// `expected_sec` — длительность выхода для процента; `on_progress` получает
    /// процент 0–100 на каждом блоке, `Err` останавливает процесс.
    pub async fn run(
        &self,
        args: &[OsString],
        expected_sec: f64,
        mut on_progress: impl FnMut(f64) -> Result<(), StageError> + Send,
    ) -> Result<Output, FfmpegError> {
        self.log
            .command_tagged(self.stage, self.tag, Sidecar::Ffmpeg.exe_name(), args);
        let mut proc = self
            .sidecars
            .spawn(
                Sidecar::Ffmpeg,
                args,
                SpawnOptions {
                    timeout: None,
                    cancel: Some(self.cancel.clone()),
                    low_priority: self.low_priority,
                    ..Default::default()
                },
            )
            .map_err(FfmpegError::Sidecar)?;
        let tag = self.prefix();
        self.log
            .write_scope(self.stage, &format!("{tag}pid {}", proc.pid()));

        let mut aborted = None;
        let mut stalled = None;
        if let Some(mut lines) = proc.stdout_lines() {
            let mut parser = ProgressParser::new();
            let mut last_time = -1.0_f64;
            let mut last_advance = Instant::now();
            loop {
                let next = match self.stall {
                    Some(limit) => {
                        let left = limit.saturating_sub(last_advance.elapsed());
                        match tokio::time::timeout(left, lines.next_line()).await {
                            Ok(line) => line,
                            Err(_) => {
                                stalled = Some(limit);
                                break;
                            }
                        }
                    }
                    None => lines.next_line().await,
                };
                let Some(line) = next else { break };
                let Some(block) = parser.feed(&line) else {
                    continue;
                };
                let t = block.out_time_sec.unwrap_or(-1.0);
                if t > last_time + 1e-6 || block.end {
                    last_time = t.max(last_time);
                    last_advance = Instant::now();
                } else if let Some(limit) = self.stall
                    && last_advance.elapsed() >= limit
                {
                    stalled = Some(limit);
                    break;
                }
                let Some(pct) = block.percent(expected_sec) else {
                    continue;
                };
                if let Err(e) = on_progress(pct) {
                    aborted = Some(e);
                    break;
                }
            }
        }

        if aborted.is_some() || stalled.is_some() {
            let _ = proc.kill().await;
            let stderr = proc
                .wait()
                .await
                .map(|o| o.stderr_text())
                .unwrap_or_default();
            if let Some(e) = aborted {
                self.log
                    .write_scope(self.stage, &format!("{tag}process stopped by the stage"));
                return Err(FfmpegError::Aborted(e));
            }
            let after = stalled.unwrap_or_default();
            self.log.write_scope(
                self.stage,
                &format!(
                    "{tag}process stalled: {:.0} s without progress, killed\nstderr (tail):\n{}",
                    after.as_secs_f64(),
                    tail_lines(&stderr, 20)
                ),
            );
            return Err(FfmpegError::Stalled { stderr, after });
        }

        match proc.wait().await {
            Ok(out) => {
                self.log.exit_tagged(
                    self.stage,
                    self.tag,
                    out.status.code(),
                    out.elapsed,
                    &out.stderr_text(),
                );
                if out.success() {
                    Ok(out)
                } else {
                    Err(FfmpegError::Exit(out))
                }
            }
            Err(SidecarError::Cancelled { .. }) => {
                self.log
                    .write_scope(self.stage, &format!("{tag}process killed: cancelled"));
                Err(FfmpegError::Cancelled)
            }
            Err(e) => Err(FfmpegError::Sidecar(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::model::Stage;
    use crate::test_util::{TempDir, sidecars};

    fn args(extra: &[&str]) -> Vec<OsString> {
        let mut a: Vec<OsString> = [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-stats_period",
            "0.2",
            "-nostats",
        ]
        .iter()
        .map(Into::into)
        .collect();
        a.extend(extra.iter().map(Into::into));
        a
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn tagged_run_and_stall_watchdog() {
        let tmp = TempDir::new("ffmpeg-run");
        let log = JobLog::open(tmp.path());
        let sc = sidecars();
        let run = FfmpegRun {
            sidecars: &sc,
            log: &log,
            stage: Stage::Render.into(),
            tag: Some("c07"),
            cancel: CancellationToken::new(),
            stall: Some(Duration::from_secs(5)),
            low_priority: false,
        };
        // Обычный запуск: прогресс доходит до 100.
        let mut last = 0.0;
        let a = args(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=320x240:r=25:d=2",
            "-f",
            "null",
            "-",
        ]);
        run.run(&a, 2.0, |p| {
            last = p;
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(last, 100.0);

        // «Зависание»: realtime в 100 раз медленнее — после кадра 0 следующий через 100 с,
        // а ffmpeg тем временем печатает блоки -progress без роста времени.
        let stuck = FfmpegRun {
            stall: Some(Duration::from_millis(1500)),
            ..run
        };
        let a = args(&[
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=16x16:r=1:d=100,realtime=speed=0.01:limit=10000",
            "-f",
            "null",
            "-",
        ]);
        let t0 = Instant::now();
        let err = stuck.run(&a, 100.0, |_| Ok(())).await.unwrap_err();
        assert!(matches!(err, FfmpegError::Stalled { .. }), "{err:?}");
        assert!(t0.elapsed() < Duration::from_secs(10));

        let text = std::fs::read_to_string(tmp.path().join(super::super::log::LOG_FILE)).unwrap();
        assert!(text.contains("[render] c07: $ ffmpeg.exe"), "{text}");
        assert!(text.contains("c07: код возврата 0"), "{text}");
        assert!(text.contains("c07: процесс завис"), "{text}");
    }
}
