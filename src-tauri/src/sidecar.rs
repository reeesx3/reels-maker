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
//! - у каждого запуска есть таймаут и/или токен отмены; по ним процесс убивается,
//!   а `kill_on_drop` страхует, если [`SidecarProcess`] просто уронили;
//! - каждый процесс сразу после запуска попадает в Job Object приложения
//!   (см. [`kill_on_exit`]): если приложение упало или его сняли через Диспетчер задач,
//!   Windows убивает и все дочерние процессы;
//! - stdin закрыт; stdout либо читается построчно ([`SidecarProcess::stdout_lines`]),
//!   либо собирается целиком в [`SidecarProcess::wait`]; от stderr хранится только хвост
//!   ([`STDERR_TAIL_BYTES`]) — у ffmpeg и whisper он бывает большим. Строки stderr можно
//!   читать по мере появления ([`SidecarProcess::stderr_lines`]): whisper-cli пишет туда
//!   прогресс (`-pp`) и сведения об устройстве;
//! - окружение наследуется от приложения, кроме переменных ggml (`GGML_*`) и
//!   `WHISPER_ARG_DEVICE`: они меняют выбор устройства и поведение whisper-cli, поэтому
//!   убираются всегда, а нужные задаются явно через [`SpawnOptions::env`].
//!
//! Один [`CancellationToken`] можно отдать нескольким процессам сразу (на этапе 6 рендер
//! клипов пойдёт параллельно): `cancel()` убивает их все.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStdout};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
pub use tokio_util::sync::CancellationToken;

/// Открыть файл в программе по умолчанию (`ShellExecuteW`, глагол `open`). Это не наш
/// дочерний процесс: он не привязывается к Job Object и переживает приложение.
/// Только debug: превью клипов в dev-панели (экран результатов — этап 7).
#[cfg(all(windows, debug_assertions))]
pub fn open_in_shell(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    // SAFETY: строки оканчиваются нулём и живут до конца вызова.
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // По документации успех — значение больше 32.
    if h.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "не удалось открыть {} (код {})",
            path.display(),
            h.0 as usize
        ))
    }
}

/// Сколько байт хвоста stderr хранить.
pub const STDERR_TAIL_BYTES: usize = 64 * 1024;

/// Сколько строк stderr копить до вызова [`SidecarProcess::stderr_lines`]: строки,
/// пришедшие раньше подписки, не теряются; без подписки старые вытесняются.
const STDERR_PENDING_LINES: usize = 1000;

/// Унаследованная переменная окружения, которую всегда убираем у дочернего процесса.
pub fn is_scrubbed_env(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    name.starts_with("GGML_") || name == "WHISPER_ARG_DEVICE"
}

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
    /// Сработал токен отмены, процесс убит.
    Cancelled { program: String },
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
            Self::Cancelled { program } => write!(f, "{program} остановлен: отмена"),
            Self::Io { program, source } => write!(f, "ошибка при ожидании {program}: {source}"),
        }
    }
}

impl std::error::Error for SidecarError {}

/// Параметры [`Sidecars::run`]: запуск с ожиданием, без отмены.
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

/// Параметры [`Sidecars::spawn`].
#[derive(Debug, Clone, Default)]
pub struct SpawnOptions {
    /// `None` — без ограничения (длинные этапы полагаются на отмену).
    pub timeout: Option<Duration>,
    /// Отмена: процесс убивается, `wait()` возвращает [`SidecarError::Cancelled`].
    pub cancel: Option<CancellationToken>,
    /// Дополнительные переменные окружения (поверх унаследованных без `GGML_*`).
    pub env: Vec<(OsString, OsString)>,
}

/// Результат завершившегося процесса. Ненулевой код возврата — не ошибка запуска:
/// решает вызывающий код (например, проверке энкодеров нужен stderr упавшего ffmpeg).
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    /// Пусто, если stdout читали через [`SidecarProcess::stdout_lines`].
    pub stdout: Vec<u8>,
    /// Хвост stderr, не больше [`STDERR_TAIL_BYTES`].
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

    /// Запустить программу, не дожидаясь завершения.
    pub fn spawn<I, S>(
        &self,
        sidecar: Sidecar,
        args: I,
        opts: SpawnOptions,
    ) -> Result<SidecarProcess, SidecarError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let exe = self.path(sidecar)?;
        spawn_program(&exe, args, opts)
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

/// Запустить произвольный exe по правилам модуля и дождаться завершения. Отдельно от
/// [`Sidecars`], чтобы раннер можно было проверить тестами на системных программах.
pub async fn run_program<I, S>(
    exe: &Path,
    args: I,
    opts: &RunOptions,
) -> Result<Output, SidecarError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let opts = SpawnOptions {
        timeout: Some(opts.timeout),
        ..Default::default()
    };
    spawn_program(exe, args, opts)?.wait().await
}

/// Запустить произвольный exe по правилам модуля.
pub fn spawn_program<I, S>(
    exe: &Path,
    args: I,
    opts: SpawnOptions,
) -> Result<SidecarProcess, SidecarError>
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
    for (key, _) in std::env::vars_os() {
        if is_scrubbed_env(&key) {
            cmd.env_remove(&key);
        }
    }
    cmd.envs(opts.env.iter().map(|(k, v)| (k, v)));
    #[cfg(windows)]
    cmd.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);

    let started = Instant::now();
    let mut child = cmd.spawn().map_err(|source| SidecarError::Spawn {
        program: program.clone(),
        source,
    })?;
    kill_on_exit::assign(&child);

    let pid = child.id().unwrap_or(0);
    let stdout = child.stdout.take();
    let stderr_sink = Arc::new(Mutex::new(LineSink::default()));
    let stderr_task = child
        .stderr
        .take()
        .map(|err| tokio::spawn(read_stderr(err, STDERR_TAIL_BYTES, stderr_sink.clone())));

    Ok(SidecarProcess {
        program,
        child,
        pid,
        started,
        deadline: opts.timeout.map(|t| started + t),
        timeout: opts.timeout,
        cancel: opts.cancel,
        stdout,
        stdout_taken: false,
        stderr_task,
        stderr_sink,
    })
}

/// Запущенный процесс. При drop процесс убивается (`kill_on_drop`).
#[derive(Debug)]
pub struct SidecarProcess {
    program: String,
    child: Child,
    pid: u32,
    started: Instant,
    deadline: Option<Instant>,
    timeout: Option<Duration>,
    cancel: Option<CancellationToken>,
    stdout: Option<ChildStdout>,
    stdout_taken: bool,
    stderr_task: Option<JoinHandle<Vec<u8>>>,
    stderr_sink: Arc<Mutex<LineSink>>,
}

impl SidecarProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Построчное чтение stdout (один раз; потом stdout в [`Output`] будет пустым).
    /// Поток заканчивается, когда процесс закрыл stdout, сработала отмена или вышел
    /// таймаут; причину и код возврата сообщит [`wait`](Self::wait).
    pub fn stdout_lines(&mut self) -> Option<StdoutLines> {
        let out = self.stdout.take()?;
        self.stdout_taken = true;
        Some(StdoutLines {
            reader: BufReader::new(out),
            buf: Vec::new(),
            deadline: self.deadline,
            cancel: self.cancel.clone(),
        })
    }

    /// Строки stderr по мере появления (разделители — `\n` и `\r`, пустые строки
    /// пропускаются). Хвост stderr в [`Output`] пополняется как обычно. Строки, пришедшие
    /// до вызова, тоже отдаются (до [`STDERR_PENDING_LINES`] последних). Повторный вызов
    /// забирает поток у предыдущего читателя.
    pub fn stderr_lines(&mut self) -> StderrLines {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut sink) = self.stderr_sink.lock() {
            for line in sink.pending.drain(..) {
                let _ = tx.send(line);
            }
            if !sink.finished {
                sink.sender = Some(tx);
            }
        }
        StderrLines {
            rx,
            deadline: self.deadline,
            cancel: self.cancel.clone(),
        }
    }

    /// Убить процесс и дождаться, пока он исчезнет. Повторный вызов безопасен.
    pub async fn kill(&mut self) -> std::io::Result<()> {
        self.child.kill().await
    }

    /// Дождаться завершения. По таймауту или отмене процесс убивается.
    pub async fn wait(mut self) -> Result<Output, SidecarError> {
        // stdout читаем параллельно с ожиданием, иначе процесс встанет на полном пайпе.
        let stdout_task = self.stdout.take().map(|out| tokio::spawn(read_all(out)));

        let stopped = tokio::select! {
            res = self.child.wait() => Ok(res),
            _ = until(self.deadline) => Err(SidecarError::Timeout {
                program: self.program.clone(),
                after: self.timeout.unwrap_or_default(),
            }),
            _ = cancelled(self.cancel.as_ref()) => Err(SidecarError::Cancelled {
                program: self.program.clone(),
            }),
        };

        let status = match stopped {
            Ok(Ok(status)) => status,
            Ok(Err(source)) => {
                self.abort_readers(stdout_task);
                return Err(SidecarError::Io {
                    program: self.program,
                    source,
                });
            }
            Err(err) => {
                // Ошибку kill игнорируем: процесс мог успеть завершиться сам.
                let _ = self.child.kill().await;
                self.abort_readers(stdout_task);
                return Err(err);
            }
        };

        let stdout = match stdout_task {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        let stderr = match self.stderr_task.take() {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        debug_assert!(!self.stdout_taken || stdout.is_empty());
        Ok(Output {
            status,
            stdout,
            stderr,
            elapsed: self.started.elapsed(),
        })
    }

    fn abort_readers(&mut self, stdout_task: Option<JoinHandle<Vec<u8>>>) {
        if let Some(task) = stdout_task {
            task.abort();
        }
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

/// Строки stderr запущенного процесса, см. [`SidecarProcess::stderr_lines`].
#[derive(Debug)]
pub struct StderrLines {
    rx: mpsc::UnboundedReceiver<String>,
    deadline: Option<Instant>,
    cancel: Option<CancellationToken>,
}

impl StderrLines {
    /// Следующая строка; `None` — конец (процесс закрыл stderr, отмена или таймаут).
    pub async fn next_line(&mut self) -> Option<String> {
        tokio::select! {
            line = self.rx.recv() => line,
            _ = until(self.deadline) => None,
            _ = cancelled(self.cancel.as_ref()) => None,
        }
    }
}

/// Куда читатель stderr отдаёт строки: подписчику или в буфер до подписки.
#[derive(Debug, Default)]
struct LineSink {
    sender: Option<mpsc::UnboundedSender<String>>,
    pending: VecDeque<String>,
    finished: bool,
}

impl LineSink {
    fn push(&mut self, line: String) {
        if let Some(tx) = &self.sender {
            // Читатель ушёл — строки больше никому не нужны; хвост пишется и так.
            if tx.send(line).is_err() {
                self.sender = None;
            }
            return;
        }
        if self.pending.len() >= STDERR_PENDING_LINES {
            self.pending.pop_front();
        }
        self.pending.push_back(line);
    }
}

/// Делит поток байт на строки по `\n` и `\r` (прогресс часто перерисовывают через `\r`).
#[derive(Debug, Default)]
struct LineSplitter {
    partial: Vec<u8>,
}

impl LineSplitter {
    fn feed(&mut self, data: &[u8], emit: &mut impl FnMut(String)) {
        for &b in data {
            if b == b'\n' || b == b'\r' {
                self.flush(emit);
            } else {
                self.partial.push(b);
            }
        }
    }

    fn flush(&mut self, emit: &mut impl FnMut(String)) {
        if self.partial.is_empty() {
            return;
        }
        let line = String::from_utf8_lossy(&self.partial).trim_end().to_owned();
        self.partial.clear();
        if !line.is_empty() {
            emit(line);
        }
    }
}

/// Читать stderr до конца: хвост для [`Output`] и строки для [`StderrLines`].
async fn read_stderr(
    mut r: impl AsyncRead + Unpin,
    cap: usize,
    sink: Arc<Mutex<LineSink>>,
) -> Vec<u8> {
    let mut tail = TailBuffer::new(cap);
    let mut splitter = LineSplitter::default();
    let mut emit = |line: String| {
        if let Ok(mut s) = sink.lock() {
            s.push(line);
        }
    };
    let mut chunk = [0u8; 8192];
    loop {
        match r.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                tail.push(&chunk[..n]);
                splitter.feed(&chunk[..n], &mut emit);
            }
        }
    }
    splitter.flush(&mut emit);
    if let Ok(mut s) = sink.lock() {
        s.finished = true;
        s.sender = None;
    }
    tail.into_vec()
}

/// Строки stdout запущенного процесса, см. [`SidecarProcess::stdout_lines`].
#[derive(Debug)]
pub struct StdoutLines {
    reader: BufReader<ChildStdout>,
    buf: Vec<u8>,
    deadline: Option<Instant>,
    cancel: Option<CancellationToken>,
}

impl StdoutLines {
    /// Следующая строка без `\r\n`; `None` — конец (EOF, отмена или таймаут).
    /// Невалидный UTF-8 заменяется на `�`, а не роняет чтение.
    pub async fn next_line(&mut self) -> Option<String> {
        self.buf.clear();
        let read = tokio::select! {
            r = self.reader.read_until(b'\n', &mut self.buf) => r,
            _ = until(self.deadline) => return None,
            _ = cancelled(self.cancel.as_ref()) => return None,
        };
        match read {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                while matches!(self.buf.last(), Some(b'\n' | b'\r')) {
                    self.buf.pop();
                }
                Some(String::from_utf8_lossy(&self.buf).into_owned())
            }
        }
    }
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d.into()).await,
        None => std::future::pending().await,
    }
}

async fn cancelled(token: Option<&CancellationToken>) {
    match token {
        Some(t) => t.cancelled().await,
        None => std::future::pending().await,
    }
}

async fn read_all(mut r: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = r.read_to_end(&mut buf).await;
    buf
}

/// Кольцевой буфер: хранит последние `cap` байт.
#[derive(Debug)]
struct TailBuffer {
    buf: VecDeque<u8>,
    cap: usize,
}

impl TailBuffer {
    fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap.min(8192)),
            cap,
        }
    }

    fn push(&mut self, data: &[u8]) {
        let data = &data[data.len().saturating_sub(self.cap)..];
        let overflow = (self.buf.len() + data.len()).saturating_sub(self.cap);
        self.buf.drain(..overflow);
        self.buf.extend(data);
    }

    fn into_vec(self) -> Vec<u8> {
        self.buf.into()
    }
}

/// Привязка дочерних процессов к Job Object приложения.
///
/// Job Object создаётся один раз (лениво или явно через [`init`](kill_on_exit::init) при
/// старте) с флагом `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Его хендл не закрывается до
/// выхода из процесса; когда приложение завершается любым способом — в том числе падает
/// или снимается через Диспетчер задач, — ОС закрывает хендл и убивает все процессы в
/// задании. Поэтому ffmpeg и whisper-cli не остаются висеть и не дописывают файлы.
///
/// Процесс назначается в задание сразу после `spawn`. Между запуском и назначением есть
/// короткое окно, в которое процесс ещё не в задании. Это допустимо: ffmpeg, ffprobe и
/// whisper-cli не порождают своих дочерних процессов, а если приложение упадёт ровно в
/// это окно, процесс останется сиротой только до своего завершения. Закрыть окно можно
/// было бы запуском с `CREATE_SUSPENDED` и `ResumeThread`, но std/tokio не отдают хендл
/// главного потока.
///
/// Если создать задание или назначить процесс не удалось (например, политика окружения),
/// это не ошибка запуска: пишем в stderr и работаем дальше без страховки.
pub mod kill_on_exit {
    #[cfg(windows)]
    mod imp {
        use std::sync::OnceLock;

        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        use windows::core::PCWSTR;

        struct Job(HANDLE);
        // SAFETY: хендл задания — объект ядра; функции Win32 с ним потокобезопасны.
        unsafe impl Send for Job {}
        unsafe impl Sync for Job {}

        static JOB: OnceLock<Option<Job>> = OnceLock::new();

        fn job() -> Option<&'static Job> {
            JOB.get_or_init(|| match create() {
                Ok(job) => Some(job),
                Err(e) => {
                    eprintln!("[sidecar] Job Object не создан: {e}");
                    None
                }
            })
            .as_ref()
        }

        fn create() -> windows::core::Result<Job> {
            // SAFETY: обычные вызовы Win32; структура живёт до конца вызова.
            unsafe {
                let handle = CreateJobObjectW(None, PCWSTR::null())?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )?;
                Ok(Job(handle))
            }
        }

        pub fn init() -> bool {
            job().is_some()
        }

        pub fn assign(child: &tokio::process::Child) {
            let (Some(job), Some(raw)) = (job(), child.raw_handle()) else {
                return;
            };
            // SAFETY: хендл процесса валиден, пока жив `child`.
            if let Err(e) = unsafe { AssignProcessToJobObject(job.0, HANDLE(raw)) } {
                eprintln!("[sidecar] процесс не привязан к Job Object: {e}");
            }
        }
    }

    #[cfg(not(windows))]
    mod imp {
        pub fn init() -> bool {
            false
        }
        pub fn assign(_child: &tokio::process::Child) {}
    }

    /// Создать задание заранее (при старте приложения). `false` — страховки нет.
    pub fn init() -> bool {
        imp::init()
    }

    pub(super) fn assign(child: &tokio::process::Child) {
        imp::assign(child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TempDir, process_alive};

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

    #[test]
    fn tail_buffer_keeps_last_bytes() {
        let mut t = TailBuffer::new(5);
        t.push(b"abc");
        assert_eq!(t.buf.iter().copied().collect::<Vec<_>>(), b"abc");
        t.push(b"defg");
        assert_eq!(t.buf.iter().copied().collect::<Vec<_>>(), b"cdefg");
        t.push(b"0123456789");
        assert_eq!(t.into_vec(), b"56789");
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

    #[tokio::test]
    async fn stdout_lines_stream() {
        let mut proc = spawn_program(
            &system32("PING.EXE"),
            ["-n", "2", "127.0.0.1"],
            SpawnOptions::default(),
        )
        .unwrap();
        assert!(proc.pid() > 0);
        let mut lines = proc.stdout_lines().unwrap();
        let mut count = 0;
        while let Some(line) = lines.next_line().await {
            assert!(!line.ends_with('\r'));
            count += 1;
        }
        let out = proc.wait().await.unwrap();
        assert!(out.success());
        assert!(out.stdout.is_empty());
        assert!(count >= 3, "строк: {count}");
    }

    /// Один токен убивает несколько процессов; процессы исчезают быстро.
    #[tokio::test]
    async fn one_token_cancels_many() {
        let token = CancellationToken::new();
        let spawn = || {
            spawn_program(
                &system32("PING.EXE"),
                ["-n", "30", "127.0.0.1"],
                SpawnOptions {
                    timeout: None,
                    cancel: Some(token.child_token()),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let (a, mut b) = (spawn(), spawn());
        let pids = [a.pid(), b.pid()];
        let mut lines = b.stdout_lines().unwrap();

        let canceller = {
            let token = token.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                token.cancel();
            })
        };
        // Чтение строк прекращается по отмене, даже если процесс ещё пишет.
        while lines.next_line().await.is_some() {}
        let started = Instant::now();
        let (ra, rb) = tokio::join!(a.wait(), b.wait());
        canceller.await.unwrap();
        assert!(matches!(ra, Err(SidecarError::Cancelled { .. })), "{ra:?}");
        assert!(matches!(rb, Err(SidecarError::Cancelled { .. })), "{rb:?}");
        assert!(started.elapsed() < Duration::from_secs(1));
        for pid in pids {
            assert!(!process_alive(pid), "процесс {pid} жив");
        }
    }

    #[tokio::test]
    async fn kill_is_idempotent() {
        let mut proc = spawn_program(
            &system32("PING.EXE"),
            ["-n", "30", "127.0.0.1"],
            SpawnOptions::default(),
        )
        .unwrap();
        let pid = proc.pid();
        proc.kill().await.unwrap();
        let _ = proc.kill().await;
        assert!(!process_alive(pid));
    }

    #[test]
    fn line_splitter_handles_cr_and_partial_chunks() {
        let mut lines = Vec::new();
        let mut emit = |l: String| lines.push(l);
        let mut s = LineSplitter::default();
        s.feed(b"progress =  5%\rprogress = 1", &mut emit);
        s.feed(b"0%\r\nlast line  \n\n", &mut emit);
        s.feed("кириллица без перевода".as_bytes(), &mut emit);
        s.flush(&mut emit);
        assert_eq!(
            lines,
            [
                "progress =  5%",
                "progress = 10%",
                "last line",
                "кириллица без перевода"
            ]
        );
    }

    #[test]
    fn scrubbed_env_names() {
        assert!(is_scrubbed_env(OsStr::new("GGML_VK_VISIBLE_DEVICES")));
        assert!(is_scrubbed_env(OsStr::new("ggml_vk_disable_coopmat")));
        assert!(is_scrubbed_env(OsStr::new("WHISPER_ARG_DEVICE")));
        assert!(!is_scrubbed_env(OsStr::new("PATH")));
        assert!(!is_scrubbed_env(OsStr::new("MY_GGML_X")));
    }

    /// Унаследованные `GGML_*` убираются, явно заданные переменные доходят.
    #[tokio::test]
    async fn env_is_scrubbed_and_extended() {
        // SAFETY: имя уникально для этого теста; на Windows переменные окружения
        // процесса потокобезопасны, остальные тесты это имя не читают.
        unsafe { std::env::set_var("GGML_REELS_SCRUB_TEST", "leak") };
        let proc = spawn_program(
            &system32("cmd.exe"),
            [
                "/d",
                "/c",
                "echo [%GGML_REELS_SCRUB_TEST%][%REELS_EXPLICIT%][%GGML_VK_VISIBLE_DEVICES%]",
            ],
            SpawnOptions {
                timeout: Some(Duration::from_secs(10)),
                env: vec![
                    ("REELS_EXPLICIT".into(), "ok".into()),
                    ("GGML_VK_VISIBLE_DEVICES".into(), "3".into()),
                ],
                ..Default::default()
            },
        )
        .unwrap();
        let out = proc.wait().await.unwrap();
        assert_eq!(out.stdout_text().trim(), "[%GGML_REELS_SCRUB_TEST%][ok][3]");
    }

    /// Строки stderr приходят по мере появления и попадают в хвост; одновременное
    /// чтение большого stdout построчно не блокирует процесс.
    #[tokio::test]
    async fn stderr_lines_with_big_stdout() {
        let mut proc = spawn_program(
            &system32("cmd.exe"),
            [
                "/d",
                "/c",
                "(for /L %i in (1,1,20000) do @echo stdout line %i) & echo first 1>&2 & echo second 1>&2",
            ],
            SpawnOptions {
                timeout: Some(Duration::from_secs(30)),
                ..Default::default()
            },
        )
        .unwrap();
        let mut out_lines = proc.stdout_lines().unwrap();
        let mut lines = proc.stderr_lines();
        let (mut got, mut last_out, mut out_count) = (Vec::new(), String::new(), 0);
        let (mut out_done, mut err_done) = (false, false);
        while !(out_done && err_done) {
            tokio::select! {
                l = out_lines.next_line(), if !out_done => match l {
                    Some(l) => { last_out = l; out_count += 1; }
                    None => out_done = true,
                },
                l = lines.next_line(), if !err_done => match l {
                    Some(l) => got.push(l),
                    None => err_done = true,
                },
            }
        }
        assert_eq!(got, ["first", "second"]);
        assert_eq!(out_count, 20_000);
        assert_eq!(last_out, "stdout line 20000");
        let out = proc.wait().await.unwrap();
        assert!(out.success());
        let stderr = out.stderr_text();
        assert!(
            stderr.contains("first") && stderr.contains("second"),
            "{stderr}"
        );
        assert!(out.stdout.is_empty());
    }

    /// Подписка после завершения процесса всё равно отдаёт накопленные строки.
    #[tokio::test]
    async fn late_stderr_subscription_gets_pending_lines() {
        let mut proc = spawn_program(
            &system32("cmd.exe"),
            ["/d", "/c", "echo early 1>&2"],
            SpawnOptions::default(),
        )
        .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut lines = proc.stderr_lines();
        assert_eq!(lines.next_line().await.as_deref(), Some("early"));
        assert_eq!(lines.next_line().await, None);
        assert!(proc.wait().await.unwrap().success());
    }

    #[test]
    fn job_object_is_created() {
        assert!(kill_on_exit::init());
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
