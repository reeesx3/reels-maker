/**
 * Единственная точка доступа к Tauri.
 *
 * Импорты `@tauri-apps/*` разрешены только в этом файле (правило ESLint
 * `no-restricted-imports`). Остальной код работает через типизированные обёртки ниже.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";

export type { UnlistenFn };

// ---------------------------------------------------------------------------
// Контракты данных
// ---------------------------------------------------------------------------

/** transcript.json */
export interface TranscriptWord {
  /** Порядковый номер слова. */
  i: number;
  w: string;
  /** Секунды от начала исходника. */
  start: number;
  end: number;
}

export interface Transcript {
  language: string;
  /** Длительность в секундах. */
  duration: number;
  words: TranscriptWord[];
}

/** clips.json */
export type ClipStatus = "candidate" | "approved" | "rendered" | "error";

export interface Clip {
  id: string;
  /** Индекс первого слова (`TranscriptWord.i`). */
  startWord: number;
  /** Индекс последнего слова (`TranscriptWord.i`). */
  endWord: number;
  start: number;
  end: number;
  title: string;
  hook: string;
  /** Оценка 0–100. */
  score: number;
  reason: string;
  status: ClipStatus;
}

export interface ClipsFile {
  clips: Clip[];
}

/** Трек кадрирования клипа. */
export type TrackMode = "track" | "blur";

export interface TrackKeyframe {
  /** Время в секундах. */
  t: number;
  /** Левый край окна кадрирования в пикселях исходника. */
  x: number;
}

export interface Track {
  clipId: string;
  srcW: number;
  srcH: number;
  cropW: number;
  cropH: number;
  mode: TrackMode;
  keyframes: TrackKeyframe[];
}

/** state.json */
export type Stage =
  "probe" | "audio" | "transcribe" | "highlights" | "facetrack" | "subtitles" | "render";

export const STAGES: readonly Stage[] = [
  "probe",
  "audio",
  "transcribe",
  "highlights",
  "facetrack",
  "subtitles",
  "render",
];

export type StageStatus = "pending" | "running" | "done" | "error";

export type JobStatus = "idle" | "running" | "done" | "error" | "cancelled" | "interrupted";

export interface JobOptions {
  /** `"auto"` или код языка (`"ru"`, `"en"`, …). */
  language: "auto" | (string & {});
  clipCount: number;
  minSec: number;
  maxSec: number;
  subtitleStyle: string;
}

export const DEFAULT_JOB_OPTIONS: JobOptions = {
  language: "auto",
  clipCount: 5,
  minSec: 15,
  maxSec: 30,
  subtitleStyle: "default",
};

/** Отпечаток исходника: по нему видно, что файл переместили или изменили. */
export interface SourceFingerprint {
  sizeBytes: number;
  /** mtime, мс Unix-времени. */
  mtimeMs: number;
}

export interface StageFailure {
  stage: Stage;
  /** По-русски, для пользователя. Подробности — в `job.log` папки задачи. */
  message: string;
}

/** `<localAppData>/jobs/<jobId>/state.json`. */
export interface JobState {
  schemaVersion: 1;
  /** `"20261121-153012-a1b2"`: время UTC + короткий суффикс. */
  jobId: string;
  sourcePath: string;
  source: SourceFingerprint;
  /** Мс Unix-времени. */
  createdAt: number;
  updatedAt: number;
  status: JobStatus;
  /** Текущий или последний запущенный этап. */
  stage: Stage;
  stages: Record<Stage, StageStatus>;
  error?: StageFailure;
  options: JobOptions;
}

/** Событие `job://progress`. */
export interface ProgressEvent {
  jobId: string;
  stage: Stage;
  /** 0–100. */
  pct: number;
  etaSec?: number;
  message?: string;
}

export const PROGRESS_EVENT = "job://progress";

/** Событие `job://state`: полный `JobState` при каждой смене статуса задачи или этапа. */
export const JOB_STATE_EVENT = "job://state";

/** Сведения о железе (`get_hw_info`), кэшируются в `<appData>/hw.json`. */
export type GpuVendor = "nvidia" | "amd" | "intel" | "other";

export interface GpuInfo {
  name: string;
  vendor: GpuVendor;
  dedicatedVramMb: number;
  /** Встроенная (общая с CPU память, D3D12 UMA). */
  integrated: boolean;
  /** Версия драйвера, например `"32.0.15.6094"`. */
  driverVersion: string | null;
}

export interface CpuInfo {
  name: string;
  physicalCores: number;
  logicalCores: number;
}

export interface FfmpegInfo {
  found: boolean;
  version: string | null;
  hasLibass: boolean;
  hasLibx264: boolean;
  error: string | null;
}

export interface WhisperInfo {
  /** Бинарник найден и `whisper-cli --help` отработал. */
  found: boolean;
  /** Тег сборки, например `"v1.9.5"`. */
  version: string | null;
  error: string | null;
}

export type EncoderName = "h264_nvenc" | "h264_qsv" | "h264_amf" | "libx264";

export interface EncoderProbe {
  name: EncoderName;
  ok: boolean;
  /** Время пробного кодирования 30 кадров, мс. */
  ms: number;
  error?: string;
}

export interface HwInfo {
  /** `std::env::consts::OS`, например `"windows"`. */
  os: string;
  /** Номер сборки Windows, например `"26100"`. */
  osVersion: string;
  /** `std::env::consts::ARCH`, например `"x86_64"`. */
  arch: string;
  cpu: CpuInfo;
  ramTotalMb: number;
  ramAvailableMb: number;
  gpus: GpuInfo[];
  /** Загружается ли `vulkan-1.dll`. */
  vulkanAvailable: boolean;
  ffmpeg: FfmpegInfo;
  whisper: WhisperInfo;
  /** Результаты проверки в порядке nvenc → qsv → amf → libx264 (только подходящие кандидаты). */
  encoders: EncoderProbe[];
  /** Первый рабочий энкодер; `null`, если не работает ни один (нет ffmpeg). */
  bestEncoder: EncoderName | null;
  /** Модель whisper, например `"large-v3-turbo-q5_0"`, `"small"`, `"base"`. */
  recommendedModel: string;
  modelReason: string;
  /** Когда проверялись энкодеры, мс Unix-времени. */
  detectedAt: number;
  /** Энкодеры взяты из кэша. */
  fromCache: boolean;
  /** Включён `REELS_HW_FORCE_CPU=1` (только debug). */
  forcedCpu: boolean;
}

/** Метаданные исходника (ffprobe), `source.json` задачи. */
export interface AudioInfo {
  codec: string;
  sampleRate: number;
  channels: number;
  /** Номер среди аудиодорожек (`-map 0:a:<N>`). */
  streamIndex: number;
  /** Начало дорожки, с. */
  startTime: number | null;
}

export interface SourceInfo {
  durationSec: number;
  /** Размер кадра как закодирован (до поворота). */
  width: number;
  height: number;
  fps: number;
  /** Поворот при показе по часовой: 0, 90, 180, 270. */
  rotation: 0 | 90 | 180 | 270;
  /** Размер на экране с учётом поворота. */
  displayWidth: number;
  displayHeight: number;
  videoCodec: string;
  pixFmt: string | null;
  /** Бит/с. */
  bitrate: number | null;
  sizeBytes: number;
  hasAudio: boolean;
  audio: AudioInfo | null;
  /** Начало контейнера, с — ноль шкалы видео. */
  startTime: number | null;
}

/** Окно «О программе». */
export interface AboutComponent {
  name: string;
  version: string;
  license: string;
  sourceUrl: string;
  build: string;
  buildUrl: string | null;
  found: boolean;
}

export interface LicenseText {
  file: string;
  title: string;
  text: string;
}

export interface AboutInfo {
  appVersion: string;
  components: AboutComponent[];
  licenses: LicenseText[];
  licensesError: string | null;
}

/** TODO(этап 10): описать поля настроек. */
export type Settings = Record<string, unknown>;

// ---------------------------------------------------------------------------
// Команды
// ---------------------------------------------------------------------------

/**
 * Сведения о железе. По умолчанию — из кэша (или ждёт фонового определения, запущенного
 * при старте); `refresh: true` перепроверяет всё, включая энкодеры (несколько секунд).
 */
export const getHwInfo = (refresh = false): Promise<HwInfo> =>
  invoke<HwInfo>("get_hw_info", { refresh });

export const getAbout = (): Promise<AboutInfo> => invoke<AboutInfo>("get_about");

/**
 * DEV-ONLY: команда зарегистрирована только в debug-сборке (`cfg(debug_assertions)`),
 * в release вызов вернёт ошибку. Используется dev-панелью; в пайплайне probe — первый
 * этап задачи.
 */
export const probeFile = (path: string): Promise<SourceInfo> =>
  invoke<SourceInfo>("probe_file", { path });

/** Проверяет, что файл есть, создаёт папку задачи и `state.json` (`idle`). Ничего не запускает. */
export const createJob = (path: string, options: JobOptions): Promise<JobState> =>
  invoke<JobState>("create_job", { path, options });

export const getJob = (jobId: string): Promise<JobState> => invoke<JobState>("get_job", { jobId });

/** Все задачи, новые сверху. Повреждённые `state.json` пропускаются. */
export const listJobs = (): Promise<JobState[]> => invoke<JobState[]>("list_jobs");

/** Удалить папку задачи. Для идущей задачи — ошибка. */
export const deleteJob = (jobId: string): Promise<void> => invoke<void>("delete_job", { jobId });

/**
 * Запустить обработку; возвращается сразу после старта, дальше — события `job://state` и
 * `job://progress`. С `fromStage` этот этап и следующие сбрасываются; без — с первого
 * не `done`. Одновременно идёт одна задача: для другой вернётся ошибка.
 */
export const runPipeline = (jobId: string, fromStage?: Stage): Promise<void> =>
  invoke<void>("run_pipeline", { jobId, fromStage: fromStage ?? null });

/** Возвращается, когда процессы убиты и состояние записано. Повторный вызов безопасен. */
export const cancelJob = (jobId: string): Promise<void> => invoke<void>("cancel_job", { jobId });

/** DEV-ONLY (как `probeFile`): путь к папке задачи. */
export const jobDir = (jobId: string): Promise<string> => invoke<string>("job_dir", { jobId });

export const updateClip = (jobId: string, clip: Clip): Promise<void> =>
  invoke<void>("update_clip", { jobId, clip });

export const saveTrack = (jobId: string, track: Track): Promise<void> =>
  invoke<void>("save_track", { jobId, track });

export const exportClips = (jobId: string, clipIds: string[]): Promise<void> =>
  invoke<void>("export_clips", { jobId, clipIds });

export const getSettings = (): Promise<Settings> => invoke<Settings>("get_settings");

export const setSettings = (settings: Settings): Promise<void> =>
  invoke<void>("set_settings", { settings });

// ---------------------------------------------------------------------------
// События
// ---------------------------------------------------------------------------

export const onProgress = (cb: (event: ProgressEvent) => void): Promise<UnlistenFn> =>
  listen<ProgressEvent>(PROGRESS_EVENT, (e) => cb(e.payload));

export const onJobState = (cb: (state: JobState) => void): Promise<UnlistenFn> =>
  listen<JobState>(JOB_STATE_EVENT, (e) => cb(e.payload));

// ---------------------------------------------------------------------------
// Ввод файла
// ---------------------------------------------------------------------------

export const VIDEO_EXTENSIONS = ["mp4", "mov", "mkv", "webm", "avi", "m4v"] as const;

export interface FileDropHandlers {
  /** Файлы занесены над окном. */
  onEnter?: (paths: string[]) => void;
  /** Курсор с файлами движется над окном. */
  onOver?: () => void;
  /** Файлы брошены; пути — настоящие пути файловой системы. */
  onDrop: (paths: string[]) => void;
  /** Файлы унесены из окна или перетаскивание отменено. */
  onLeave?: () => void;
}

/**
 * Подписка на перетаскивание файлов в окно.
 * HTML5 drop не даёт путей к файлам, поэтому используется событие вебвью Tauri.
 */
export const onFileDrop = (handlers: FileDropHandlers): Promise<UnlistenFn> =>
  getCurrentWebview().onDragDropEvent((event) => {
    const p = event.payload;
    switch (p.type) {
      case "enter":
        handlers.onEnter?.(p.paths);
        break;
      case "over":
        handlers.onOver?.();
        break;
      case "drop":
        handlers.onDrop(p.paths);
        break;
      case "leave":
        handlers.onLeave?.();
        break;
    }
  });

/** Системный диалог выбора одного видеофайла. `null`, если пользователь отменил выбор. */
export const pickVideoFile = (): Promise<string | null> =>
  open({
    multiple: false,
    directory: false,
    title: "Выберите видео",
    filters: [{ name: "Видео", extensions: [...VIDEO_EXTENSIONS] }],
  });
