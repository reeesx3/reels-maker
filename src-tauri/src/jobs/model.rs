//! Модель `state.json` и переходы состояний задачи.
//!
//! Переходы — чистые методы [`JobState`]: они не трогают диск и время, поэтому покрыты
//! юнит-тестами. Удаление файлов этапов, запись `state.json` и события делает
//! [`JobManager`](super::JobManager).

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

/// Этап пайплайна. Порядок объявления = порядок выполнения.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Probe,
    Audio,
    Transcribe,
    Highlights,
    Facetrack,
    Subtitles,
    Render,
}

impl Stage {
    pub const ALL: [Stage; 7] = [
        Stage::Probe,
        Stage::Audio,
        Stage::Transcribe,
        Stage::Highlights,
        Stage::Facetrack,
        Stage::Subtitles,
        Stage::Render,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::Audio => "audio",
            Self::Transcribe => "transcribe",
            Self::Highlights => "highlights",
            Self::Facetrack => "facetrack",
            Self::Subtitles => "subtitles",
            Self::Render => "render",
        }
    }

    #[cfg(test)]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|st| st.as_str() == s)
    }

    /// Этот этап и все следующие.
    pub fn and_after(self) -> impl Iterator<Item = Stage> {
        Self::ALL.into_iter().filter(move |s| *s >= self)
    }
}

impl std::fmt::Display for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StageStatus {
    Pending,
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Idle,
    Running,
    Done,
    Error,
    Cancelled,
    Interrupted,
}

/// `stages: Record<Stage, StageStatus>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageMap {
    pub probe: StageStatus,
    pub audio: StageStatus,
    pub transcribe: StageStatus,
    pub highlights: StageStatus,
    pub facetrack: StageStatus,
    pub subtitles: StageStatus,
    pub render: StageStatus,
}

impl StageMap {
    pub fn all(status: StageStatus) -> Self {
        Self {
            probe: status,
            audio: status,
            transcribe: status,
            highlights: status,
            facetrack: status,
            subtitles: status,
            render: status,
        }
    }

    pub fn get(&self, stage: Stage) -> StageStatus {
        match stage {
            Stage::Probe => self.probe,
            Stage::Audio => self.audio,
            Stage::Transcribe => self.transcribe,
            Stage::Highlights => self.highlights,
            Stage::Facetrack => self.facetrack,
            Stage::Subtitles => self.subtitles,
            Stage::Render => self.render,
        }
    }

    pub fn set(&mut self, stage: Stage, status: StageStatus) {
        let slot = match stage {
            Stage::Probe => &mut self.probe,
            Stage::Audio => &mut self.audio,
            Stage::Transcribe => &mut self.transcribe,
            Stage::Highlights => &mut self.highlights,
            Stage::Facetrack => &mut self.facetrack,
            Stage::Subtitles => &mut self.subtitles,
            Stage::Render => &mut self.render,
        };
        *slot = status;
    }
}

/// Отпечаток исходника: по нему видно, что файл переместили или изменили.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceFingerprint {
    pub size_bytes: u64,
    pub mtime_ms: u64,
}

/// Код ошибки этапа: по нему UI показывает нужную кнопку.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    /// Модель не скачалась (нет сети) — «Повторить» / «Указать файл модели…».
    ModelDownload,
    /// Модель скачалась битой — те же кнопки.
    ModelCorrupt,
    /// Не хватает места на диске.
    DiskFull,
    /// Исходник не найден (удалён, флешка или сетевой диск отключены) — «Повторить»
    /// после подключения.
    SourceMissing,
    /// Исходник изменился после создания задачи — «Создать задачу заново».
    SourceChanged,
}

/// `error` в `state.json`: текст по-русски, для пользователя.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageFailure {
    pub stage: Stage,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<FailureCode>,
}

/// Кадрирование: слежение за лицом (с размытым фоном, если лица мало), по центру или
/// всегда размытый фон (этап 9; опция задачи и переопределение у клипа).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CropMode {
    #[default]
    Auto,
    Center,
    Blur,
}

impl CropMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Center => "center",
            Self::Blur => "blur",
        }
    }
}

/// Параметры задачи (UI выбора — этап 9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOptions {
    /// `"auto"` или код языка.
    pub language: String,
    pub clip_count: u32,
    pub min_sec: f64,
    pub max_sec: f64,
    /// Id пресета (`pipeline::subtitles::styles::SubtitleStyleId`). Строка, а не перечисление:
    /// в старых `state.json` бывает `"default"`, а неизвестный id — не ошибка чтения задачи
    /// (этап `subtitles` возьмёт «Классику» и запишет это в `job.log`).
    pub subtitle_style: String,
    /// Кадрирование; в старых `state.json` поля нет — `auto`.
    #[serde(default)]
    pub crop: CropMode,
    /// Режим распознавания речи (этап 10; фиксируется при `create_job`, чтобы «Продолжить» и
    /// «Повторить» шли тем же путём). В старых `state.json` поля нет — `local`.
    #[serde(default)]
    pub transcription: crate::settings::TranscriptionMode,
    /// Язык текстов задачи: ошибки, предупреждения, `reason` клипов (этап 10). В старых
    /// `state.json` поля нет — `ru`.
    #[serde(default)]
    pub ui_language: crate::i18n::Lang,
}

impl JobOptions {
    /// Проверка опций новой задачи; текст отказа — на языке `l`.
    pub fn validate(&self, l: crate::i18n::Lang) -> Result<(), String> {
        use crate::i18n::{jobs as m, settings as ms};
        if !crate::pipeline::transcribe::languages::is_known(self.language.trim()) {
            return Err(ms::invalid_video_language(l, &self.language));
        }
        if !(1..=10).contains(&self.clip_count) {
            return Err(m::clip_count_1_10(l));
        }
        let style = self.subtitle_style.as_str();
        if style != "none"
            && style != "default"
            && crate::pipeline::subtitles::styles::SubtitleStyleId::parse(style).is_none()
        {
            return Err(ms::unknown_style(l, style));
        }
        if !(self.min_sec > 0.0 && self.min_sec <= self.max_sec) {
            return Err(m::bad_clip_length(l));
        }
        Ok(())
    }
}

impl Default for JobOptions {
    fn default() -> Self {
        Self {
            language: "auto".into(),
            clip_count: 5,
            min_sec: 15.0,
            max_sec: 30.0,
            subtitle_style: "classic".into(),
            crop: CropMode::Auto,
            transcription: crate::settings::TranscriptionMode::Local,
            ui_language: crate::i18n::Lang::Ru,
        }
    }
}

/// `state.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobState {
    pub schema_version: u32,
    pub job_id: String,
    pub source_path: String,
    pub source: SourceFingerprint,
    /// Мс Unix-времени.
    pub created_at: u64,
    pub updated_at: u64,
    pub status: JobStatus,
    /// Текущий или последний запущенный этап.
    pub stage: Stage,
    pub stages: StageMap,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<StageFailure>,
    pub options: JobOptions,
    /// Длительность исходника, с (после `probe`; для оценки времени этапов).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_duration_sec: Option<f64>,
    /// Время этапов (и `"export"`) последнего успешного прохода, мс — для оценки времени
    /// ожидающих этапов следующих задач.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub stage_ms: std::collections::BTreeMap<String, u64>,
}

/// Почему остановили задачу.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// Пользователь нажал «Отменить».
    Cancelled,
    /// Закрыли окно во время обработки.
    Interrupted,
}

impl JobState {
    pub fn new(
        job_id: String,
        source_path: String,
        source: SourceFingerprint,
        options: JobOptions,
        now_ms: u64,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            job_id,
            source_path,
            source,
            created_at: now_ms,
            updated_at: now_ms,
            status: JobStatus::Idle,
            stage: Stage::Probe,
            stages: StageMap::all(StageStatus::Pending),
            error: None,
            options,
            source_duration_sec: None,
            stage_ms: Default::default(),
        }
    }

    /// Первый этап, который не `done`.
    pub fn first_unfinished(&self) -> Option<Stage> {
        Stage::ALL
            .into_iter()
            .find(|s| self.stages.get(*s) != StageStatus::Done)
    }

    /// Этот этап и все следующие → `pending`.
    pub fn reset_from(&mut self, stage: Stage) {
        for s in stage.and_after() {
            self.stages.set(s, StageStatus::Pending);
        }
    }

    /// Начать запуск. С `from` — с этого этапа (он и следующие сбрасываются), без —
    /// с первого не `done`. Этапы с первого запускаемого и дальше всегда сбрасываются:
    /// их выходы зависят от предыдущих. Если раньше `from` остался недоделанный этап,
    /// запуск начинается с него (иначе после конца задача осталась бы с `pending`-этапом
    /// и не стала `done`). Возвращает первый этап; `None` — делать нечего, задача
    /// помечена `done`.
    pub fn start(&mut self, from: Option<Stage>) -> Option<Stage> {
        self.error = None;
        let first = match (from, self.first_unfinished()) {
            (Some(f), Some(u)) => Some(f.min(u)),
            (f, u) => f.or(u),
        };
        let Some(first) = first else {
            self.status = JobStatus::Done;
            return None;
        };
        self.reset_from(first);
        self.status = JobStatus::Running;
        self.stage = first;
        Some(first)
    }

    pub fn stage_started(&mut self, stage: Stage) {
        self.stage = stage;
        self.stages.set(stage, StageStatus::Running);
    }

    pub fn stage_done(&mut self, stage: Stage) {
        self.stages.set(stage, StageStatus::Done);
        if self.first_unfinished().is_none() {
            self.status = JobStatus::Done;
        }
    }

    pub fn stage_failed(&mut self, stage: Stage, message: String, code: Option<FailureCode>) {
        self.stage = stage;
        self.stages.set(stage, StageStatus::Error);
        self.status = JobStatus::Error;
        self.error = Some(StageFailure {
            stage,
            message,
            code,
        });
    }

    /// Отмена или закрытие окна: идущий этап → `pending`, готовые остаются `done`.
    pub fn stop(&mut self, reason: StopReason) {
        for s in Stage::ALL {
            if self.stages.get(s) == StageStatus::Running {
                self.stages.set(s, StageStatus::Pending);
            }
        }
        self.status = match reason {
            StopReason::Cancelled => JobStatus::Cancelled,
            StopReason::Interrupted => JobStatus::Interrupted,
        };
    }

    /// При старте приложения: задача, оставшаяся `running` (приложение упало или его
    /// сняли), становится `interrupted`, её `running`-этап — `pending`. Возвращает этот
    /// этап (его недописанные файлы надо удалить) или `None`, если менять нечего.
    pub fn recover(&mut self) -> Option<Stage> {
        // Упали во время копирования в папку пользователя: все этапы готовы, ролики в
        // `out/` целы — задача готова, копирование можно повторить с экрана результатов.
        if self.status == JobStatus::Running && self.first_unfinished().is_none() {
            self.status = JobStatus::Done;
            return None;
        }
        let running_stage = Stage::ALL
            .into_iter()
            .find(|s| self.stages.get(*s) == StageStatus::Running);
        if self.status != JobStatus::Running && running_stage.is_none() {
            return None;
        }
        self.stop(StopReason::Interrupted);
        Some(running_stage.unwrap_or(self.stage))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> JobState {
        JobState::new(
            "20261121-153012-a1b2".into(),
            "C:\\Видео\\мой ролик.mp4".into(),
            SourceFingerprint {
                size_bytes: 10,
                mtime_ms: 20,
            },
            JobOptions::default(),
            1000,
        )
    }

    fn statuses(j: &JobState) -> Vec<StageStatus> {
        Stage::ALL.iter().map(|s| j.stages.get(*s)).collect()
    }

    use StageStatus::{Done as D, Error as E, Pending as P, Running as R};

    #[test]
    fn serde_shape_matches_contract() {
        let mut j = job();
        let v = serde_json::to_value(&j).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["status"], "idle");
        assert_eq!(v["stage"], "probe");
        assert_eq!(v["stages"]["facetrack"], "pending");
        assert_eq!(v["source"]["sizeBytes"], 10);
        assert_eq!(v["source"]["mtimeMs"], 20);
        assert_eq!(v["options"]["clipCount"], 5);
        assert!(v.get("error").is_none());

        j.stage_failed(Stage::Audio, "текст".into(), None);
        let v = serde_json::to_value(&j).unwrap();
        assert_eq!(v["error"]["stage"], "audio");
        assert_eq!(v["error"]["message"], "текст");
        assert!(v["error"].get("code").is_none());
        let back: JobState = serde_json::from_value(v).unwrap();
        assert_eq!(back, j);

        j.stage_failed(
            Stage::Transcribe,
            "нет сети".into(),
            Some(FailureCode::ModelDownload),
        );
        let v = serde_json::to_value(&j).unwrap();
        assert_eq!(v["error"]["code"], "model_download");
        assert_eq!(
            serde_json::to_value(FailureCode::DiskFull).unwrap(),
            "disk_full"
        );
        let back: JobState = serde_json::from_value(v).unwrap();
        assert_eq!(back, j);
    }

    #[test]
    fn stage_order_and_parse() {
        assert!(Stage::Probe < Stage::Render);
        assert_eq!(Stage::parse("transcribe"), Some(Stage::Transcribe));
        assert_eq!(Stage::parse("nope"), None);
        assert_eq!(
            Stage::Subtitles.and_after().collect::<Vec<_>>(),
            [Stage::Subtitles, Stage::Render]
        );
    }

    #[test]
    fn full_run() {
        let mut j = job();
        assert_eq!(j.start(None), Some(Stage::Probe));
        assert_eq!(j.status, JobStatus::Running);
        for s in Stage::ALL {
            j.stage_started(s);
            assert_eq!(j.stages.get(s), R);
            j.stage_done(s);
        }
        assert_eq!(j.status, JobStatus::Done);
        assert_eq!(statuses(&j), [D; 7]);
        // Повторный запуск без fromStage: делать нечего.
        assert_eq!(j.start(None), None);
        assert_eq!(j.status, JobStatus::Done);
    }

    #[test]
    fn fail_then_retry_continues_from_failed_stage() {
        let mut j = job();
        j.start(None);
        j.stage_started(Stage::Probe);
        j.stage_done(Stage::Probe);
        j.stage_started(Stage::Audio);
        j.stage_done(Stage::Audio);
        j.stage_started(Stage::Transcribe);
        j.stage_failed(Stage::Transcribe, "ошибка".into(), None);
        assert_eq!(j.status, JobStatus::Error);
        assert_eq!(statuses(&j), [D, D, E, P, P, P, P]);

        assert_eq!(j.start(None), Some(Stage::Transcribe));
        assert_eq!(j.error, None);
        assert_eq!(statuses(&j), [D, D, P, P, P, P, P]);
    }

    #[test]
    fn cancel_keeps_done_stages() {
        let mut j = job();
        j.start(None);
        j.stage_started(Stage::Probe);
        j.stage_done(Stage::Probe);
        j.stage_started(Stage::Audio);
        j.stop(StopReason::Cancelled);
        assert_eq!(j.status, JobStatus::Cancelled);
        assert_eq!(statuses(&j), [D, P, P, P, P, P, P]);
        assert_eq!(j.start(None), Some(Stage::Audio));
    }

    #[test]
    fn reset_from_stage() {
        let mut j = job();
        j.start(None);
        for s in Stage::ALL {
            j.stage_started(s);
            j.stage_done(s);
        }
        assert_eq!(j.start(Some(Stage::Highlights)), Some(Stage::Highlights));
        assert_eq!(j.stage, Stage::Highlights);
        assert_eq!(statuses(&j), [D, D, D, P, P, P, P]);
    }

    /// Ошибка этапа 2: запуск «с рендера», когда раньше остался `pending`-этап, после
    /// успеха давал `cancelled`. Теперь запуск начинается с недоделанного этапа.
    #[test]
    fn from_stage_after_pending_stage_starts_from_pending() {
        let mut j = job();
        j.start(None);
        for s in Stage::ALL {
            j.stage_started(s);
            j.stage_done(s);
        }
        j.stages.set(Stage::Facetrack, StageStatus::Pending);
        assert_eq!(j.start(Some(Stage::Render)), Some(Stage::Facetrack));
        assert_eq!(statuses(&j), [D, D, D, D, P, P, P]);
        for s in Stage::Facetrack.and_after() {
            j.stage_started(s);
            j.stage_done(s);
        }
        assert_eq!(j.status, JobStatus::Done);
    }

    #[test]
    fn recover_after_crash() {
        let mut j = job();
        j.start(None);
        j.stage_started(Stage::Probe);
        j.stage_done(Stage::Probe);
        j.stage_started(Stage::Audio);
        assert_eq!(j.recover(), Some(Stage::Audio));
        assert_eq!(j.status, JobStatus::Interrupted);
        assert_eq!(statuses(&j), [D, P, P, P, P, P, P]);
        // Повторно — уже нечего восстанавливать.
        assert_eq!(j.recover(), None);

        // Упали между этапами: статус running, но ни один этап не running.
        let mut j = job();
        j.start(None);
        assert_eq!(j.recover(), Some(Stage::Probe));
        assert_eq!(j.status, JobStatus::Interrupted);

        // Готовые, отменённые и упавшие задачи не трогаем.
        for status in [JobStatus::Done, JobStatus::Cancelled, JobStatus::Error] {
            let mut j = job();
            j.status = status;
            assert_eq!(j.recover(), None);
            assert_eq!(j.status, status);
        }
    }
}
