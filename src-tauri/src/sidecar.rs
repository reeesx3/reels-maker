//! Запуск внешних программ: ffmpeg, ffprobe, whisper-cli.
//!
//! Раскладка (см. `bundle.resources` в `tauri.conf.json`):
//! ```text
//! <resource_dir>/bin/ffmpeg/ffmpeg.exe, ffprobe.exe, *.dll
//! <resource_dir>/bin/whisper/whisper-cli.exe, whisper.dll, ggml*.dll
//! ```
//! Каждая программа лежит в своей папке вместе со своими DLL: Windows ищет DLL сначала
//! в папке exe, поэтому наборы DLL не мешают друг другу. В `tauri dev` ресурсы копируются
//! в `target/debug/bin/...`, так что схема одна и та же.
//!
//! Правила запуска:
//! - аргументы передаются только массивом, без склейки в строку и без shell;
//! - `CREATE_NO_WINDOW`: в release-сборке (GUI-подсистема) иначе мелькали бы консоли;
//! - у каждого запуска есть таймаут; по таймауту процесс убивается (`kill_on_drop`);
//! - stdin закрыт, stdout/stderr захватываются целиком.
//!
//! TODO(этап 2): отмена и потоковый вывод. План API:
//! `Sidecars::spawn(sidecar, args, opts) -> SidecarProcess` с методами
//! `kill()`, `stdout_lines()` / `stderr_lines()` (поток строк для прогресса ffmpeg/whisper)
//! и `wait() -> Output`. Тогда `run()` станет обёрткой над `spawn().wait()`, а
//! `RunOptions` получит токен отмены.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Внешняя программа, которую запускает приложение.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sidecar {
    Ffmpeg,
    Ffprobe,
    WhisperCli,
}

impl Sidecar {
    pub fn exe_name(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg.exe",
            Self::Ffprobe => "ffprobe.exe",
            Self::WhisperCli => "whisper-cli.exe",
        }
    }

    /// Подпапка внутри `bin/`.
    pub fn subdir(self) -> &'static str {
        match self {
            Self::Ffmpeg | Self::Ffprobe => "ffmpeg",
            Self::WhisperCli => "whisper",
        }
    }

    /// Человекочитаемое имя для сообщений.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
            Self::WhisperCli => "whisper-cli",
        }
    }

    /// Скрипт, который кладёт бинарник на место.
    pub fn setup_hint(self) -> &'static str {
        match self {
            Self::Ffmpeg | Self::Ffprobe => "scripts/fetch-ffmpeg.ps1",
            Self::WhisperCli => "scripts/build-whisper.ps1",
        }
    }
}

#[derive(Debug)]
pub enum SidecarError {
    /// Бинарника нет на диске.
    NotFound { sidecar: Sidecar, path: PathBuf },
    /// Не удалось запустить процесс.
    Spawn {
        program: String,
        source: std::io::Error,
    },
    /// Процесс не уложился в таймаут и был убит.
    Timeout { program: String, after: Duration },
    /// Ошибка ввода-вывода при ожидании процесса.
    Io {
        program: String,
        source: std::io::Error,
    },
}

impl fmt::Display for SidecarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { sidecar, path } => write!(
                f,
                "не найден {} ({}) — запустите {}",
                sidecar.label(),
                path.display(),
                sidecar.setup_hint()
            ),
            Self::Spawn { program, source } => {
                write!(f, "не удалось запустить {program}: {source}")
            }
            Self::Timeout { program, after } => write!(
                f,
                "{program} не завершился за {:.1} с и был остановлен",
                after.as_secs_f64()
            ),
            Self::Io { program, source } => write!(f, "ошибка при ожидании {program}: {source}"),
        }
    }
}

impl std::error::Error for SidecarError {}

/// Параметры запуска.
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub timeout: Duration,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
        }
    }
}

impl RunOptions {
    pub fn with_timeout(timeout: Duration) -> Self {
        Self { timeout }
    }
}

/// Результат завершившегося процесса. Ненулевой код возврата — не ошибка запуска:
/// решает вызывающий код (например, проверке энкодеров нужен stderr упавшего ffmpeg).
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub elapsed: Duration,
}

impl Output {
    pub fn success(&self) -> bool {
        self.status.success()
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Пути к бинарникам. Создаётся один раз и хранится в состоянии Tauri.
#[derive(Debug, Clone)]
pub struct Sidecars {
    bin_dir: PathBuf,
}

impl Sidecars {
    /// `bin_dir` — папка, в которой лежат `ffmpeg/` и `whisper/`.
    pub fn new(bin_dir: impl Into<PathBuf>) -> Self {
        Self {
            bin_dir: bin_dir.into(),
        }
    }

    /// `<resource_dir>/bin`.
    pub fn from_resource_dir(resource_dir: &Path) -> Self {
        Self::new(strip_verbatim(resource_dir).join("bin"))
    }

    /// Папка программы (`bin/ffmpeg`, `bin/whisper`).
    pub fn dir(&self, sidecar: Sidecar) -> PathBuf {
        self.bin_dir.join(sidecar.subdir())
    }

    /// Путь к exe; ошибка, если файла нет.
    pub fn path(&self, sidecar: Sidecar) -> Result<PathBuf, SidecarError> {
        let path = self.dir(sidecar).join(sidecar.exe_name());
        if path.is_file() {
            Ok(path)
        } else {
            Err(SidecarError::NotFound { sidecar, path })
        }
    }

    /// Запустить программу и дождаться завершения.
    pub async fn run<I, S>(
        &self,
        sidecar: Sidecar,
        args: I,
        opts: &RunOptions,
    ) -> Result<Output, SidecarError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let exe = self.path(sidecar)?;
        run_program(&exe, args, opts).await
    }
}

/// `\\?\C:\...` → `C:\...`. Tauri отдаёт resource_dir в «verbatim»-форме; она работает,
/// но в сообщениях пользователю выглядит странно. UNC-пути (`\\?\UNC\...`) не трогаем.
pub fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.as_os_str().to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Запустить произвольный exe по правилам модуля. Отдельно от [`Sidecars`], чтобы
/// раннер можно было проверить тестами на системных программах.
pub async fn run_program<I, S>(
    exe: &Path,
    args: I,
    opts: &RunOptions,
) -> Result<Output, SidecarError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let program = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| exe.display().to_string());

    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);

    let started = Instant::now();
    let child = cmd.spawn().map_err(|source| SidecarError::Spawn {
        program: program.clone(),
        source,
    })?;

    // При таймауте future с `child` уничтожается, и kill_on_drop убивает процесс.
    match tokio::time::timeout(opts.timeout, child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(Output {
            status: out.status,
            stdout: out.stdout,
            stderr: out.stderr,
            elapsed: started.elapsed(),
        }),
        Ok(Err(source)) => Err(SidecarError::Io { program, source }),
        Err(_) => Err(SidecarError::Timeout {
            program,
            after: opts.timeout,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn system32(exe: &str) -> PathBuf {
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        PathBuf::from(windir).join("System32").join(exe)
    }

    #[test]
    fn missing_binary_gives_hint() {
        let tmp = TempDir::new("sidecar-missing");
        let sidecars = Sidecars::new(tmp.path());
        let err = sidecars.path(Sidecar::Ffprobe).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("не найден ffprobe"), "{msg}");
        assert!(msg.contains("scripts/fetch-ffmpeg.ps1"), "{msg}");
        let err = sidecars.path(Sidecar::WhisperCli).unwrap_err();
        assert!(err.to_string().contains("scripts/build-whisper.ps1"));
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\Program Files\Reels Maker")),
            Path::new(r"C:\Program Files\Reels Maker")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\server\share")),
            Path::new(r"\\?\UNC\server\share")
        );
        assert_eq!(strip_verbatim(Path::new(r"C:\app")), Path::new(r"C:\app"));
    }

    #[test]
    fn layout_matches_resources() {
        let s = Sidecars::from_resource_dir(Path::new("C:\\app"));
        assert_eq!(s.dir(Sidecar::Ffprobe), Path::new("C:\\app\\bin\\ffmpeg"));
        assert_eq!(
            s.dir(Sidecar::WhisperCli),
            Path::new("C:\\app\\bin\\whisper")
        );
    }

    /// Путь с кириллицей и пробелами доходит до дочернего процесса без искажений.
    /// certutil — Unicode-программа из состава Windows; SHA256 от "abc" известен.
    #[tokio::test]
    async fn cyrillic_path_with_spaces_reaches_child() {
        let tmp = TempDir::new("sidecar-args");
        let dir = tmp.path().join("Иван").join("Видео");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("мой ролик.txt");
        std::fs::write(&file, b"abc").unwrap();

        let out = run_program(
            &system32("certutil.exe"),
            [
                OsStr::new("-hashfile"),
                file.as_os_str(),
                OsStr::new("SHA256"),
            ],
            &RunOptions::default(),
        )
        .await
        .unwrap();
        let text = out.stdout_text().to_lowercase().replace(' ', "");
        assert!(out.success(), "certutil: {text}");
        assert!(
            text.contains("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn timeout_kills_process() {
        let opts = RunOptions::with_timeout(Duration::from_millis(300));
        let started = Instant::now();
        let err = run_program(&system32("PING.EXE"), ["-n", "30", "127.0.0.1"], &opts)
            .await
            .unwrap_err();
        assert!(matches!(err, SidecarError::Timeout { .. }), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn spawn_error_is_reported() {
        let err = run_program(
            Path::new("C:\\definitely\\missing.exe"),
            ["x"],
            &RunOptions::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, SidecarError::Spawn { .. }), "{err}");
    }

    /// Настоящий ffprobe из src-tauri/binaries: запускается без ошибок про DLL.
    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn real_ffprobe_runs() {
        let out = crate::test_util::sidecars()
            .run(Sidecar::Ffprobe, ["-version"], &RunOptions::default())
            .await
            .unwrap();
        assert!(out.success());
        assert!(out.stdout_text().starts_with("ffprobe version"));
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/build-whisper.ps1"]
    async fn real_whisper_cli_runs() {
        let out = crate::test_util::sidecars()
            .run(Sidecar::WhisperCli, ["--help"], &RunOptions::default())
            .await
            .unwrap();
        assert!(out.success(), "{}", out.stderr_text());
    }
}
