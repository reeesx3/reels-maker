//! Папки задач на диске: `<jobs_root>/<jobId>/state.json`, `source.json`, `job.log`, …
//!
//! Только чтение/запись файлов; когда писать, решает [`JobManager`](super::JobManager).

use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::clock::{Utc, now_ms, to_ms};
use super::fsio::write_atomic;
use super::model::{FailureCode, JobOptions, JobState, SourceFingerprint};

pub const STATE_FILE: &str = "state.json";
const STATE_TMP_SUFFIX: &str = ".tmp";

/// Сообщение пользователю, если исходник пропал или изменился.
pub const SOURCE_CHANGED: &str =
    "Исходный файл изменился после создания задачи — обработайте его заново";
pub const JOB_NOT_FOUND: &str = "Задача не найдена";

#[derive(Debug, Clone)]
pub struct JobStore {
    root: PathBuf,
}

impl JobStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Папка задачи. `jobId` приходит из фронтенда, поэтому проверяем его формат:
    /// иначе `..\..\` позволил бы выйти за пределы папки задач.
    /// Папка всех задач.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn job_dir(&self, job_id: &str) -> Result<PathBuf, String> {
        if is_valid_job_id(job_id) {
            Ok(self.root.join(job_id))
        } else {
            Err(JOB_NOT_FOUND.into())
        }
    }

    /// Проверить исходник, создать папку и `state.json` со статусом `idle`.
    pub fn create(&self, source_path: &str, options: JobOptions) -> Result<JobState, String> {
        let source = fingerprint(Path::new(source_path))
            .ok_or_else(|| format!("Файл не найден: {source_path}"))?;
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("Не удалось создать папку задач: {e}"))?;

        let now = now_ms();
        for _ in 0..16 {
            let job_id = new_job_id(now);
            let dir = self.root.join(&job_id);
            match std::fs::create_dir(&dir) {
                Ok(()) => {
                    let state = JobState::new(job_id, source_path.to_owned(), source, options, now);
                    self.save(&state)
                        .map_err(|e| format!("Не удалось записать состояние задачи: {e}"))?;
                    return Ok(state);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Не удалось создать папку задачи: {e}")),
            }
        }
        Err("Не удалось подобрать имя папки задачи".into())
    }

    pub fn load(&self, job_id: &str) -> Result<JobState, String> {
        let path = self.job_dir(job_id)?.join(STATE_FILE);
        let text = std::fs::read_to_string(&path).map_err(|_| JOB_NOT_FOUND.to_owned())?;
        parse_state(&text).map_err(|e| format!("Файл состояния задачи повреждён: {e}"))
    }

    /// Записать `state.json` атомарно (`state.json.tmp` → rename с повторами).
    pub fn save(&self, state: &JobState) -> std::io::Result<()> {
        let dir = self.job_dir(&state.job_id).map_err(std::io::Error::other)?;
        let json = serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?;
        write_atomic(&dir.join(STATE_FILE), &json, STATE_TMP_SUFFIX)
    }

    /// Все задачи, новые сверху. Повреждённые и недописанные пропускаются с записью в
    /// stderr (общего лога приложения пока нет — этапы 7 и 12).
    pub fn list(&self) -> Vec<JobState> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut jobs: Vec<JobState> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let path = e.path().join(STATE_FILE);
                let text = match std::fs::read_to_string(&path) {
                    Ok(t) => t,
                    Err(err) => {
                        eprintln!("[jobs] пропущена {}: {err}", path.display());
                        return None;
                    }
                };
                match parse_state(&text) {
                    Ok(state) if e.file_name().to_string_lossy() == state.job_id => Some(state),
                    Ok(_) => {
                        eprintln!(
                            "[jobs] пропущена {}: jobId не совпадает с папкой",
                            path.display()
                        );
                        None
                    }
                    Err(err) => {
                        eprintln!("[jobs] пропущена {}: {err}", path.display());
                        None
                    }
                }
            })
            .collect();
        jobs.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.job_id.cmp(&a.job_id))
        });
        jobs
    }

    pub fn delete(&self, job_id: &str) -> Result<(), String> {
        let dir = self.job_dir(job_id)?;
        if !dir.join(STATE_FILE).is_file() {
            return Err(JOB_NOT_FOUND.into());
        }
        std::fs::remove_dir_all(&dir).map_err(|e| format!("Не удалось удалить задачу: {e}"))
    }
}

fn parse_state(text: &str) -> Result<JobState, String> {
    let state: JobState = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if state.schema_version != super::model::SCHEMA_VERSION {
        return Err(format!("неизвестная версия схемы {}", state.schema_version));
    }
    Ok(state)
}

/// Отпечаток файла: размер и mtime. `None` — файла нет или это не файл.
pub fn fingerprint(path: &Path) -> Option<SourceFingerprint> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some(SourceFingerprint {
        size_bytes: meta.len(),
        mtime_ms: meta.modified().map(to_ms).unwrap_or(0),
    })
}

/// Исходник на месте и не изменился.
/// Исходник не найден: удалён, флешка или сетевой диск отключены.
pub fn source_missing(path: &str) -> String {
    format!(
        "Исходный файл не найден: {path}. Если он на флешке или сетевом диске — подключите его и нажмите «Повторить»"
    )
}

/// Что не так с исходником — для правки роликов (этап 9): текст без «Повторить».
pub fn edit_source_problem(state: &JobState) -> Option<String> {
    source_problem(state).map(|(_, code)| match code {
        FailureCode::SourceChanged => format!(
            "Исходный файл {} изменился — править ролики этой задачи нельзя. Обработайте видео заново.",
            state.source_path
        ),
        _ => format!(
            "Для правки нужен исходный файл: {} — он перемещён или удалён. Верните его на место (или подключите диск).",
            state.source_path
        ),
    })
}

/// Что не так с исходником: `None` — на месте и не изменился.
pub fn source_problem(state: &JobState) -> Option<(String, FailureCode)> {
    match fingerprint(Path::new(&state.source_path)) {
        Some(fp) if fp == state.source => None,
        Some(_) => Some((SOURCE_CHANGED.into(), FailureCode::SourceChanged)),
        None => Some((
            source_missing(&state.source_path),
            FailureCode::SourceMissing,
        )),
    }
}

pub fn check_source(state: &JobState) -> Result<(), String> {
    source_problem(state).map_or(Ok(()), |(m, _)| Err(m))
}

/// `20261121-153012-a1b2`: время UTC + 4 hex-символа.
///
/// Суффикс — из `RandomState` (std засевает его случайно для каждого процесса) плюс
/// счётчик и наносекунды; без крейта `rand`. Коллизию папки ловит `create_dir`.
pub fn new_job_id(now_ms: u64) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.write_u32(std::process::id());
    format!(
        "{}-{:04x}",
        Utc::from_ms(now_ms).compact(),
        h.finish() & 0xffff
    )
}

/// `YYYYMMDD-HHMMSS-xxxx` (строчные hex).
pub fn is_valid_job_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 20
        && b[8] == b'-'
        && b[15] == b'-'
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[16..]
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::model::JobStatus;
    use crate::test_util::TempDir;

    fn source(tmp: &TempDir) -> String {
        let dir = tmp.path().join("Мои видео");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("ролик с пробелами.mp4");
        std::fs::write(&f, b"not really a video").unwrap();
        f.to_string_lossy().into_owned()
    }

    #[test]
    fn job_id_format() {
        let id = new_job_id(1_795_275_012_345);
        assert!(id.starts_with("20261121-153012-"), "{id}");
        assert!(is_valid_job_id(&id), "{id}");
        // Суффиксы различаются.
        let ids: std::collections::HashSet<_> =
            (0..50).map(|_| new_job_id(1_795_275_012_345)).collect();
        assert!(ids.len() > 40, "{}", ids.len());

        for bad in [
            "",
            "..\\..\\x",
            "20261121-153012-A1B2",
            "20261121_153012-a1b2",
            "20261121-153012-a1b2/",
        ] {
            assert!(!is_valid_job_id(bad), "{bad}");
        }
    }

    #[test]
    fn create_load_list_delete() {
        let tmp = TempDir::new("store-crud");
        let store = JobStore::new(tmp.path().join("jobs"));
        let src = source(&tmp);

        let a = store.create(&src, JobOptions::default()).unwrap();
        assert_eq!(a.status, JobStatus::Idle);
        assert_eq!(a.source.size_bytes, 18);
        assert!(store.job_dir(&a.job_id).unwrap().join(STATE_FILE).is_file());
        assert_eq!(store.load(&a.job_id).unwrap(), a);

        let mut b = store.create(&src, JobOptions::default()).unwrap();
        b.created_at = a.created_at + 1;
        store.save(&b).unwrap();
        let list = store.list();
        assert_eq!(
            list.iter().map(|j| &j.job_id).collect::<Vec<_>>(),
            [&b.job_id, &a.job_id]
        );

        store.delete(&a.job_id).unwrap();
        assert_eq!(store.load(&a.job_id).unwrap_err(), JOB_NOT_FOUND);
        assert_eq!(store.delete(&a.job_id).unwrap_err(), JOB_NOT_FOUND);
        assert_eq!(store.delete("..").unwrap_err(), JOB_NOT_FOUND);
    }

    #[test]
    fn create_requires_existing_file() {
        let tmp = TempDir::new("store-missing");
        let store = JobStore::new(tmp.path().join("jobs"));
        let err = store
            .create(
                &tmp.path().join("нет.mp4").to_string_lossy(),
                JobOptions::default(),
            )
            .unwrap_err();
        assert!(err.starts_with("Файл не найден"), "{err}");
        // Папка — тоже не файл.
        assert!(
            store
                .create(&tmp.path().to_string_lossy(), JobOptions::default())
                .is_err()
        );
    }

    #[test]
    fn list_skips_corrupt_state() {
        let tmp = TempDir::new("store-corrupt");
        let store = JobStore::new(tmp.path().join("jobs"));
        let src = source(&tmp);
        let good = store.create(&src, JobOptions::default()).unwrap();

        let bad = store.root.join("20261121-000000-dead");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join(STATE_FILE), b"{ \"schemaVersion\": 1, oops").unwrap();
        // Папка без state.json (create прервали).
        std::fs::create_dir_all(store.root.join("20261121-000000-beef")).unwrap();
        // Файл в корне — не задача.
        std::fs::write(store.root.join("stray.txt"), b"x").unwrap();

        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].job_id, good.job_id);
        assert!(
            store
                .load("20261121-000000-dead")
                .unwrap_err()
                .contains("повреждён")
        );
    }

    #[test]
    fn list_of_missing_root_is_empty() {
        let tmp = TempDir::new("store-empty");
        assert!(JobStore::new(tmp.path().join("nope")).list().is_empty());
    }

    #[test]
    fn fingerprint_mismatch() {
        let tmp = TempDir::new("store-fp");
        let store = JobStore::new(tmp.path().join("jobs"));
        let src = source(&tmp);
        let job = store.create(&src, JobOptions::default()).unwrap();
        assert_eq!(check_source(&job), Ok(()));

        // Изменился размер.
        std::fs::write(&src, b"changed content, longer").unwrap();
        assert_eq!(check_source(&job).unwrap_err(), SOURCE_CHANGED);

        // Тот же размер, другой mtime.
        let mut same_size = job.clone();
        same_size.source = fingerprint(Path::new(&src)).unwrap();
        assert_eq!(check_source(&same_size), Ok(()));
        same_size.source.mtime_ms += 1;
        assert_eq!(check_source(&same_size).unwrap_err(), SOURCE_CHANGED);

        // Файла нет.
        std::fs::remove_file(&src).unwrap();
        assert_eq!(
            source_problem(&job),
            Some((source_missing(&job.source_path), FailureCode::SourceMissing))
        );
    }
}
