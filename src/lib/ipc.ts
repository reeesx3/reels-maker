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

export interface JobState {
  jobId: string;
  sourcePath: string;
  stage: Stage;
  stages: Record<Stage, StageStatus>;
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

export interface HwInfo {
  /** `std::env::consts::OS`, например `"windows"`. */
  os: string;
  /** `std::env::consts::ARCH`, например `"x86_64"`. */
  arch: string;
}

/** TODO(этап 10): описать поля настроек. */
export type Settings = Record<string, unknown>;

// ---------------------------------------------------------------------------
// Команды
// ---------------------------------------------------------------------------

export const getHwInfo = (): Promise<HwInfo> => invoke<HwInfo>("get_hw_info");

export const createJob = (path: string, options: JobOptions): Promise<JobState> =>
  invoke<JobState>("create_job", { path, options });

export const getJob = (jobId: string): Promise<JobState> => invoke<JobState>("get_job", { jobId });

export const runPipeline = (jobId: string, fromStage?: Stage): Promise<void> =>
  invoke<void>("run_pipeline", { jobId, fromStage: fromStage ?? null });

export const cancelJob = (jobId: string): Promise<void> => invoke<void>("cancel_job", { jobId });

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
