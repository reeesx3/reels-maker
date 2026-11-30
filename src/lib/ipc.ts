/**
 * Единственная точка доступа к Tauri.
 *
 * Импорты `@tauri-apps/*` разрешены только в этом файле (правило ESLint
 * `no-restricted-imports`). Остальной код работает через типизированные обёртки ниже.
 */
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";

import { t, type Lang } from "./strings";

export type { UnlistenFn };

// ---------------------------------------------------------------------------
// Контракты данных
// ---------------------------------------------------------------------------

/** transcript.json */
export interface TranscriptWord {
  /** Порядковый номер слова, подряд с 0. */
  i: number;
  /** Слово с прилегающей пунктуацией, без ведущего пробела: `"Привет,"`. */
  w: string;
  /** Секунды на шкале видео (те же, что в `-ss` рендера); `start < end`. */
  start: number;
  end: number;
  /** Средняя вероятность токенов слова, 0–1. */
  p: number;
}

/** `"groq"` — «Турбо», распознавание в облаке Groq (этап 10). */
export type WhisperBackend = "vulkan" | "cpu" | "groq";

export interface Transcript {
  /** Код языка: определённый whisper (`"auto"`) или заданный в опциях. */
  language: string;
  /** Длительность в секундах. */
  duration: number;
  /** Модель whisper, например `"large-v3-turbo-q5_0"`. */
  model: string;
  backend: WhisperBackend;
  /** По возрастанию времени, всё в `[0, duration]`. */
  words: TranscriptWord[];
  /** «Турбо» не сработал — речь распознана на компьютере (язык задачи). */
  fallbackReason?: string;
}

/** clips.json */
export type ClipStatus = "candidate" | "approved" | "rendered" | "error";

/** Кто выбрал клип: AI (Gemini, Groq), локальная эвристика без сети или пользователь. */
export type ClipProvider = "gemini" | "groq" | "heuristic" | "user";

/** Кадрирование: слежение за лицом, по центру, размытый фон (опция задачи и клипа). */
export type CropMode = "auto" | "center" | "blur";

/** Стиль субтитров вместе с «Без субтитров». */
export type SubtitleChoice = SubtitleStyleId | "none";

/** Клип в исходном виде (для «Вернуть как предложил AI» и пределов обрезки). */
export interface ClipOriginal {
  start: number;
  end: number;
  startWord: number;
  endWord: number;
  title: string;
}

/** Ручной сдвиг кропа на сцене: `[from; to)` — шкала видео, `x` — px кадра рендера. */
export interface CropOverride {
  from: number;
  to: number;
  x: number;
}

/** Слово субтитров после правки (шкала видео). */
export interface EditedWord {
  w: string;
  start: number;
  end: number;
}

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
  /** Оценка 0–100 (у эвристики — не выше 60); у своих клипов нет. */
  score?: number;
  /** Почему момент хорош — по-русски. */
  reason: string;
  provider: ClipProvider;
  status: ClipStatus;
  // --- Правка (этап 9); у старых файлов полей нет ---
  /** Нет — `"ai"`. */
  origin?: "ai" | "user";
  hidden?: boolean;
  original?: ClipOriginal;
  /** Стиль клипа вместо стиля задачи. */
  subtitleStyle?: SubtitleChoice;
  /** Кадр клипа вместо опции задачи. */
  crop?: CropMode;
  cropOverrides?: CropOverride[];
  /** «Для всего клипа»: x кропа на весь клип. */
  cropX?: number;
  /** Текст субтитров после правки; нет — слова транскрипта. */
  words?: EditedWord[];
  /** Номер правки (нет — 0). */
  rev?: number;
}

export interface ClipsMeta {
  /** Кто реально дал клипы, по порядку частей транскрипта. */
  providers: ClipProvider[];
  models: string[];
  promptVersion: string;
  chunks: number;
  /** По-русски, для UI: почему без AI или почему частично через Groq. */
  fallbackReason?: string;
  createdAt: number;
}

/**
 * Инварианты: `clips` отсортированы по score ↓, не пересекаются, `minSec ≤ end − start ≤ maxSec`,
 * `words[startWord−1].end ≤ start ≤ words[startWord].start`,
 * `words[endWord].end ≤ end ≤ words[endWord+1].start`; `id` — `c01`, `c02`, … в этом порядке.
 */
export interface ClipsFile {
  schemaVersion: 1;
  meta: ClipsMeta;
  clips: Clip[];
}

/** Пресет стиля субтитров. */
export type SubtitleStyleId = "classic" | "box" | "minimal";

/** Пресет для экрана Import (`list_subtitle_styles`). */
export interface SubtitleStyleInfo {
  id: SubtitleStyleId;
  /** По-русски: «Классика», «Плашка», «Минимал». */
  name: string;
  isDefault: boolean;
  /** Шрифт, например `Montserrat ExtraBold`. */
  font: string;
  /** Цвет активного слова, `#RRGGBB`. */
  accent: string;
}

/** Только debug: результат `export_subtitle_preview` — пути к файлам в `preview/`. */
export interface SubtitlePreview {
  /** Кроп 9:16 540×960 без субтитров (для mpv с `--sub-file`). */
  video: string;
  /** То же с вшитыми субтитрами. */
  videoWithSubs: string;
  ass: string;
}

/** Источник AI для выбора моментов. */
export type LlmProvider = "gemini" | "groq";

/** Состояние ключа API: полный ключ на фронтенд не уходит никогда, только маска. */
export interface ApiKeyStatus {
  provider: LlmProvider;
  set: boolean;
  /** `AIza…x4Q` */
  masked: string | null;
  /** Ключ взят из переменной окружения (только debug), а не из Credential Manager. */
  fromEnv: boolean;
}

/** Результат «Проверить». */
export interface ApiKeyCheck {
  ok: boolean;
  code: "ok" | "invalid_key" | "region" | "quota" | "network" | "other";
  /** По-русски. */
  message: string;
}

/** Режим кадрирования клипа в `track/<clipId>.json`. */
export type TrackMode = "track" | "blur";
/** Как кадрирован ролик (`render.json`, `JobResultItem`). */
export type ClipCrop = "center" | "track" | "blur";

export interface TrackKeyframe {
  /** Время от начала клипа, с. */
  t: number;
  /** Левый край кропа в пикселях кадра `srcW×srcH`. */
  x: number;
}

/** `track/<clipId>.json` — трек кропа (читает рендер). */
export interface TrackFile {
  schemaVersion: 1;
  clipId: string;
  /** Кадр рендера после поворота и квадратного пикселя. */
  srcW: number;
  srcH: number;
  cropW: number;
  cropH: number;
  mode: TrackMode;
  keyframes: TrackKeyframe[];
  /** Доля времени клипа с найденным главным лицом, 0–1. */
  faceShare: number;
  /** Склейки, с от начала клипа. */
  cuts: number[];
}

/** Рамка лица в долях кадра 0–1. */
export interface FaceBox {
  x: number;
  y: number;
  w: number;
  h: number;
  score: number;
}

export interface FaceFrame {
  t: number;
  faces: FaceBox[];
}

export type FaceDelegate = "gpu" | "cpu";

/** Ответ детектора по клипу (`save_faces`). */
export interface FacesPayload {
  frameW: number;
  frameH: number;
  model: string;
  delegate: FaceDelegate;
  frames: FaceFrame[];
}

/** `track/<clipId>.faces.json` — сырые рамки. */
export interface FacesFile extends FacesPayload {
  schemaVersion: 1;
  clipId: string;
  srcW: number;
  srcH: number;
  cuts: number[];
}

/** Кадры одного клипа для детекции. */
export interface FacetrackClipRequest {
  clipId: string;
  frameW: number;
  frameH: number;
  frames: FrameRef[];
}

/** Событие `facetrack://request` и ответ `facetrack_pending`. */
export interface FacetrackRequest {
  jobId: string;
  runId: string;
  clips: FacetrackClipRequest[];
}

/** Событие `facetrack://cancel`. */
export interface FacetrackCancel {
  jobId: string;
  runId: string;
}

/** Только debug: промежуточные данные расчёта трека. */
export interface FaceTrackDebug {
  /** `[время, номер рамки в кадре]`. */
  points: [number, number][];
  meanW: number;
  meanScore: number;
  weight: number;
  isStatic: boolean;
  dropped: boolean;
}

export interface SceneDebug {
  start: number;
  end: number;
  frames: number;
  tracks: FaceTrackDebug[];
  main: number | null;
}

export interface TrackDebug {
  scenes: SceneDebug[];
  /** Центр главного лица, px: `[t, cx]`. */
  raw: [number, number][];
  /** После медианы. */
  target: [number, number][];
  /** Левый край кропа по симуляции, px. */
  sim: [number, number][];
}

/** Только debug: всё о клипе для `FacetrackDev`. */
export interface TrackView {
  clipId: string;
  len: number;
  srcW: number;
  srcH: number;
  cropW: number;
  cropH: number;
  track: TrackFile | null;
  faces: FacesFile | null;
  debug: TrackDebug | null;
  frames: FrameRef[];
}

/** Подмена параметров траектории (`recompute_track`). */
export interface TrackParamsPatch {
  minScore?: number;
  keepScore?: number;
  deadZone?: number;
  settle?: number;
  edgeZone?: number;
  vMax?: number;
  vFast?: number;
  accel?: number;
  medianWindow?: number;
  trackShare?: number;
  staticWeight?: number;
}

/** Кадр для детекции лиц (этап `facetrack`). */
export interface FrameRef {
  /** Время от начала клипа, с. */
  t: number;
  /** Абсолютный путь к JPEG в `frames/<clipId>/`. */
  file: string;
}

/** Кадры и склейки клипа. */
export interface ExtractedClip {
  clipId: string;
  frameW: number;
  frameH: number;
  frames: FrameRef[];
  /** Склейки, с от начала клипа. */
  cuts: number[];
  ms: number;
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
  /**
   * Пресет субтитров. В старых `state.json` бывает `"default"`: этап `subtitles` (как и для
   * неизвестных id) берёт «Классику» и пишет об этом в `job.log`.
   */
  subtitleStyle: SubtitleChoice | (string & {});
  /** Кадрирование (этап 9; в старых `state.json` нет — `"auto"`). */
  crop?: CropMode;
  /** Режим распознавания (этап 10; ставит `create_job` из настроек; нет — `"local"`). */
  transcription?: TranscriptionMode;
  /** Язык текстов задачи (этап 10; ставит `create_job`; нет — `"ru"`). */
  uiLanguage?: Lang;
}

export const DEFAULT_JOB_OPTIONS: JobOptions = {
  language: "auto",
  clipCount: 5,
  minSec: 15,
  maxSec: 30,
  subtitleStyle: "classic",
  crop: "auto",
};

/** Отпечаток исходника: по нему видно, что файл переместили или изменили. */
export interface SourceFingerprint {
  sizeBytes: number;
  /** mtime, мс Unix-времени. */
  mtimeMs: number;
}

/** Код ошибки: по нему UI показывает нужные кнопки. */
export type FailureCode =
  | "model_download"
  | "model_corrupt"
  | "disk_full"
  /** Исходник не найден (удалён, флешка отключена) — «Повторить» после подключения. */
  | "source_missing"
  /** Исходник изменился — «Создать задачу заново». */
  | "source_changed";

export interface StageFailure {
  stage: Stage;
  /** По-русски, для пользователя. Подробности — в `job.log` папки задачи. */
  message: string;
  code?: FailureCode;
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
  /** Длительность исходника, с (после `probe`). */
  sourceDurationSec?: number;
  /** Время этапов (и `"export"`) последнего успешного прохода, мс. */
  stageMs?: Partial<Record<Stage | "export", number>>;
}

/**
 * Чей прогресс: этап или `"export"` — копирование готовых роликов в папку пользователя
 * (не этап: в `state.json` его нет; задача на это время `running` со всеми этапами `done`).
 */
export type ProgressStage = Stage | "export";

/** Событие `job://progress`. */
export interface ProgressEvent {
  jobId: string;
  stage: ProgressStage;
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
  /** PCI vendor ID (`0x10DE` — NVIDIA) и device ID. */
  pciVendorId: number;
  pciDeviceId: number;
  /** LUID адаптера (16 hex-цифр), совпадает с `deviceLUID` в Vulkan. */
  luid: string | null;
}

export type VulkanDeviceType = "discrete" | "integrated" | "virtual" | "cpu" | "other";

/** Устройство Vulkan; `index` — значение для `GGML_VK_VISIBLE_DEVICES`. */
export interface VulkanDevice {
  index: number;
  name: string;
  vendorId: number;
  deviceId: number;
  type: VulkanDeviceType;
  luid: string | null;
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
  /** Устройства Vulkan в порядке `vkEnumeratePhysicalDevices` (кэшируются с энкодерами). */
  vulkanDevices: VulkanDevice[];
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
  /** Цвет первого видеопотока (с этапа 6; у старых задач поля нет). */
  color?: ColorInfo;
  /** Форма пикселя `"1:1"`, `"16:15"`. */
  sar?: string;
  /** `r_frame_rate` и `avg_frame_rate` дробью (`"30000/1001"`). */
  frameRate?: string;
  avgFrameRate?: string;
}

/** Метки цвета как их называет ffprobe; `null` — не указано. */
export interface ColorInfo {
  space: string | null;
  primaries: string | null;
  transfer: string | null;
  range: "tv" | "pc" | null;
  /** Из `color_transfer`: `smpte2084` → PQ, `arib-std-b67` → HLG. */
  hdr: "pq" | "hlg" | null;
}

/** Как нормализована громкость клипа. */
export type LoudnessMode = "linear" | "dynamic" | "skipped";

/** `out/render.json` → `clips[]`. */
export interface ClipRenderReport {
  id: string;
  status: "done" | "error";
  /** `"out/c01.mp4"` относительно папки задачи. */
  file?: string;
  /** Кто реально дал файл. */
  encoder?: EncoderName;
  width?: number;
  height?: number;
  /** Дробью: `"30000/1001"`. */
  fps?: string;
  durationSec?: number;
  sizeBytes?: number;
  /** Средний битрейт файла, бит/с. */
  bitrate?: number;
  loudness?: {
    mode: LoudnessMode;
    inputI: number | null;
    outputI: number | null;
    truePeak: number | null;
  };
  hdr?: "pq" | "hlg" | null;
  tonemapped?: boolean;
  /** Кадрирование (этап 8; у старых отчётов нет). */
  crop?: ClipCrop;
  /** Время рендера клипа, включая замер громкости. */
  ms: number;
  /** По-русски; подробности — в job.log. */
  error?: string;
  /** `rev` клипа, из которой сделан ролик (нет — 0). */
  rev?: number;
}

/** `out/render.json` — отчёт этапа рендера. */
export interface RenderReport {
  schemaVersion: 1;
  createdAt: number;
  /** Выбранный по железу (или `REELS_RENDER_ENCODER`). */
  encoder: EncoderName;
  /** Размер пула. */
  parallel: number;
  /** По-русски, для UI: HDR без тонмаппинга, апскейл, откат на libx264, частичный успех. */
  warnings: string[];
  clips: ClipRenderReport[];
}

/** Скопированный ролик (`export.json` → `files[]`). */
export interface ExportFile {
  clipId: string;
  /** Абсолютный путь копии. */
  path: string;
  sizeBytes: number;
  mtimeMs: number;
  /** `rev` скопированного ролика (нет — 0). */
  rev?: number;
}

/** `export.json` в папке задачи: куда и какие ролики скопированы. */
export interface ExportInfo {
  schemaVersion: 1;
  /** Абсолютный путь папки с роликами (`out/` задачи, если папки пользователя недоступны). */
  dir: string;
  /** Мс Unix-времени. */
  at: number;
  files: ExportFile[];
  /** По-русски; задача при этом `done`, ролики — в `out/`. */
  error?: { message: string; code?: "disk_full" };
}

/** Ролик на экране результатов. */
export interface JobResultItem {
  id: string;
  /** Номер в `clips.json`: 1, 2, … (совпадает с номером в имени файла). */
  index: number;
  title: string;
  hook: string;
  start: number;
  end: number;
  /** У своих клипов нет. */
  score?: number;
  provider: ClipProvider;
  status: "done" | "error";
  /** Абсолютный путь `out/<id>.mp4` (превью, «Открыть»). */
  file?: string;
  /** Абсолютный путь копии в папке пользователя. */
  exported?: string;
  sizeBytes?: number;
  durationSec?: number;
  /** Кадрирование ролика. */
  crop?: ClipCrop;
  /** По-русски. */
  error?: string;
  // --- Правка (этап 9) ---
  origin: "ai" | "user";
  hidden: boolean;
  /** Клип отличается от предложенного. */
  edited: boolean;
  /** Номер правки клипа, ролика и скопированного ролика. */
  rev: number;
  renderedRev: number;
  exportedRev?: number;
  /** Копии нет, она старее ролика или названа по старому заголовку. */
  copyStale: boolean;
  cropMode: CropMode;
  style: SubtitleChoice;
  /** Последнее состояние перерендера (очередь, идёт, ошибка). */
  rerender?: ClipEvent;
}

/** `get_job_result`: всё для экрана результатов одним вызовом. */
export interface JobResult {
  job: JobState;
  /** `null` — нет `clips.json`. */
  clips: ClipsFile | null;
  /** `null` — нет `out/render.json`. */
  render: RenderReport | null;
  export: ExportInfo | null;
  /** Пусто, если нет `clips.json` или `render.json`. Все клипы, включая скрытые. */
  items: JobResultItem[];
  /** Исходник пропал или изменился (язык интерфейса): править ролики нельзя. */
  sourceProblem?: string;
  /** «Турбо» не сработал — речь распознана на компьютере (`transcript.json`). */
  transcriptFallback?: string;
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

/** Модель whisper (`list_models`). */
export interface ModelInfo {
  id: string;
  file: string;
  sizeBytes: number;
  /** Файл на месте и нужного размера. */
  installed: boolean;
  /** Рекомендована по железу. */
  recommended: boolean;
  /** Её возьмёт следующая задача (отладка → настройки → железо). */
  effective: boolean;
  /** Выбрана в настройках явно. */
  selected: boolean;
  /** Нужна идущей задаче: удалить и отменить загрузку нельзя. */
  inUse: boolean;
  /** Идёт загрузка: последнее событие. */
  download?: ModelProgress;
}

/** Событие `model://progress`: ход любой загрузки модели (мастер, настройки, задача). */
export interface ModelProgress {
  modelId: string;
  phase: "waiting" | "download" | "verify" | "done" | "cancelled" | "error";
  done: number;
  total: number;
  /** Текст ошибки (`phase: "error"`), язык интерфейса. */
  error?: string;
}

export const MODEL_PROGRESS_EVENT = "model://progress";
export const UPDATE_PROGRESS_EVENT = "update://progress";
export const UPDATE_AVAILABLE_EVENT = "update://available";

/** Новая версия программы (`check_update`, `update://available`). */
export interface UpdateInfo {
  version: string;
  currentVersion: string;
  /** Заметки к релизу на языке интерфейса, простой текст (без HTML). */
  notes: string;
  /** `pub_date` из `latest.json` (RFC 3339). */
  date: string | null;
}

/** Почему сейчас нельзя ставить обновление. */
export type UpdateBlock =
  | { kind: "pipeline"; fileName: string }
  | { kind: "rerender"; fileName: string }
  | { kind: "modelDownload"; modelId: string };

/** `get_update_state`. */
export interface UpdateStateView {
  /** Проверка возможна (release; debug — только с REELS_UPDATER_ENDPOINT). */
  enabled: boolean;
  currentVersion: string;
  available: UpdateInfo | null;
  phase: "idle" | "download" | "install";
  done: number;
  total: number | null;
  blocked: UpdateBlock | null;
  /** Текст запрета на языке интерфейса. */
  blockedMessage: string | null;
}

/** `update://progress`. */
export interface UpdateProgress {
  phase: "download" | "install" | "error" | "cancelled";
  done: number;
  total: number | null;
  /** Текст ошибки (`error`, `cancelled`), язык интерфейса. */
  error?: string;
}
export const FACETRACK_REQUEST_EVENT = "facetrack://request";
export const FACETRACK_CANCEL_EVENT = "facetrack://cancel";

export type GpuMode = "cpu" | "noCoopmat";

/** Запись `<appData>/whisper-gpu.json`: сбой GPU, запомненный для следующих задач. */
export interface GpuRecord {
  key: string;
  mode: GpuMode;
  reason: string;
  atMs: number;
}

/** DEV-ONLY: что выберет whisper и что записано в `whisper-gpu.json`. */
export interface WhisperGpuInfo {
  model: string;
  /** `"Vulkan: <устройство> (по LUID)"` или `"CPU: <причина>"`. */
  choice: string;
  deviceIndex: number | null;
  statePath: string | null;
  record: GpuRecord | null;
  /** Запись относится к текущему железу и модели. */
  recordApplies: boolean;
}

/** Режим распознавания речи. */
export type TranscriptionMode = "local" | "turbo";

/** `<appData>/settings.json` (этап 10). */
export interface Settings {
  schemaVersion: 1;
  onboardingDone: boolean;
  uiLanguage: Lang;
  transcription: {
    mode: TranscriptionMode;
    /** `"auto"` или id модели whisper. */
    model: string;
    /** Когда пользователь согласился, что аудио уходит в Groq (мс Unix). */
    turboConsentAt?: number;
  };
  /** `null` — `<Видео>\Reels Maker`. */
  outputDir: string | null;
  defaults: {
    language: string;
    clipCount: number;
    subtitleStyle: SubtitleChoice;
    crop: CropMode;
  };
  /** Обновления программы (этап 11). */
  updates: {
    /** Проверять при запуске. */
    autoCheck: boolean;
    /** Последняя проверка (мс Unix), удачная или нет. */
    lastCheckAt?: number;
  };
}

/** Часть настроек для `set_settings` (+ `turboConsent`, `outputDirDefault`). */
export interface SettingsPatch {
  onboardingDone?: boolean;
  uiLanguage?: Lang;
  transcription?: { mode?: TranscriptionMode; model?: string };
  turboConsent?: true;
  outputDir?: string;
  outputDirDefault?: true;
  defaults?: Partial<Settings["defaults"]>;
  updates?: { autoCheck?: boolean };
}

/** Ответ `get_settings` / `set_settings`. */
export interface SettingsView {
  settings: Settings;
  resolved: {
    /** Корень папки роликов следующей задачи. */
    outputDir: string;
    outputDirIsDefault: boolean;
    groqKey: boolean;
  };
  /** Значения из переменных окружения (отладка, проверка «чистой установки»). */
  overrides: { model?: string; outputDir?: string; dataDir?: string; keyringService?: string };
}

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

/** Рамки лиц клипа (этап `facetrack`). Чужой `runId` — ошибка «Устаревший запуск…». */
export const saveFaces = (
  jobId: string,
  runId: string,
  clipId: string,
  faces: FacesPayload,
): Promise<void> => invoke<void>("save_faces", { jobId, runId, clipId, faces });

/** Прогресс детекции клипа («пульс» для таймаута этапа) или ошибка детектора (по-русски). */
export const facetrackProgress = (
  jobId: string,
  runId: string,
  clipId: string,
  done: number,
  error?: string,
): Promise<void> =>
  invoke<void>("facetrack_progress", { jobId, runId, clipId, done, error: error ?? null });

/** Необработанные запросы текущего сеанса детекции (`null` — этап не ждёт). */
export const facetrackPending = (): Promise<FacetrackRequest | null> =>
  invoke<FacetrackRequest | null>("facetrack_pending");

/** Только debug: трек, сырые рамки и кадры клипа. */
export const getTrack = (jobId: string, clipId: string): Promise<TrackView> =>
  invoke<TrackView>("get_track", { jobId, clipId });

/** Только debug: пересчитать трек по сохранённым рамкам (без детекции). */
export const recomputeTrack = (
  jobId: string,
  clipId: string,
  params?: TrackParamsPatch,
): Promise<TrackView> =>
  invoke<TrackView>("recompute_track", { jobId, clipId, params: params ?? null });

/** Только debug: превью 360p с рамкой кропа поверх полного кадра → путь (asset protocol). */
export const exportTrackPreview = (jobId: string, clipId: string): Promise<string> =>
  invoke<string>("export_track_preview", { jobId, clipId });

/** Всё для экрана результатов: состояние, клипы, отчёт рендера, экспорт, ролики. */
export const getJobResult = (jobId: string): Promise<JobResult> =>
  invoke<JobResult>("get_job_result", { jobId });

/**
 * Скопировать готовые ролики в папку пользователя: `null` — все («Скопировать снова»),
 * список — только выбранные (этап 9). Ошибка копирования — в `ExportInfo.error`.
 */
export const exportClips = (jobId: string, clipIds: string[] | null): Promise<ExportInfo> =>
  invoke<ExportInfo>("export_clips", { jobId, clipIds });

/** Открыть файл или папку в программе по умолчанию (только ролики и папки программы). */
export const openPath = (path: string): Promise<void> => invoke<void>("open_path", { path });

/** Показать файл в Проводнике с выделением (только ролики и папки программы). */
export const revealPath = (path: string): Promise<void> => invoke<void>("reveal_path", { path });

/** Открыть `job.log` задачи в программе по умолчанию. */
export const openJobLog = (jobId: string): Promise<void> => invoke<void>("open_job_log", { jobId });

/** Открыть ссылку в браузере по умолчанию (только страницы получения ключей AI). */
export const openUrl = (url: string): Promise<void> => invoke<void>("open_url", { url });

/** Адрес файла `out/*.mp4` для `<video>` (asset protocol; другие пути не отдаются). */
export const previewSrc = (path: string): string => convertFileSrc(path);

// ---------------------------------------------------------------------------
// Редактор клипа (этап 9)
// ---------------------------------------------------------------------------

/** Окно на шкале видео, с. */
export interface TimeWindow {
  start: number;
  end: number;
}

/** Прокси клипа для превью (`proxy/<id>.mp4`): полный кадр в геометрии рендера, уменьшенный. */
export interface ProxyInfo {
  /** Абсолютный путь (asset protocol). */
  file: string;
  /** Окно исходника, которое покрывает прокси. */
  window: TimeWindow;
  width: number;
  height: number;
  /** Кадр рендера — координаты трека кропа. */
  srcW: number;
  srcH: number;
}

/** Слово строки субтитров превью на холсте 1080×1920. */
export interface LayoutWord {
  text: string;
  /** Центр по горизонтали. */
  x: number;
  width: number;
  scaleX: number;
  /** Подсветка [on; off), с от начала клипа. */
  on: number;
  off: number;
}

export interface LayoutLine {
  /** [start; end), с от начала клипа (те же сотые, что в ASS). */
  start: number;
  end: number;
  words: LayoutWord[];
  plate: { x: number; y: number; w: number; h: number } | null;
  /** Слова черновика строки: `words[from..=to]` раскладки. */
  from: number;
  to: number;
}

/** Стиль субтитров превью (размеры — на холсте). */
export interface PreviewStyle {
  id: SubtitleStyleId;
  /** Файл шрифта — он же имя семейства `FontFace`. */
  fontFile: string;
  fontPath: string;
  /** em в px холста. */
  fontSize: number;
  /** Высота строки (кегль ASS). */
  cell: number;
  text: string;
  accent: string;
  outline: number;
  outlineColor: string;
  shadow: number;
  shadowColor: string;
  blur: number;
  bounce: { peak: number; upMs: number; endMs: number } | null;
  plate: { color: string; radius: number } | null;
  uppercase: boolean;
  centerY: number;
}

/** Раскладка субтитров для превью — та же разбивка, что в ASS ролика. */
export interface SubtitleLayout {
  /** `null` — без субтитров (строки есть — для правки текста). */
  style: PreviewStyle | null;
  lines: LayoutLine[];
  /** Слова черновика (шкала видео). */
  words: EditedWord[];
  /** Текст отличается от транскрипта. */
  edited: boolean;
  /** Границы клипа черновика, шкала видео. */
  start: number;
  end: number;
  canvasW: number;
  canvasH: number;
}

export interface SourceGeom {
  durationSec: number;
  srcW: number;
  srcH: number;
  cropW: number;
  cropH: number;
  fps: number;
}

/** Кадрирование клипа для превью (время — шкала видео). */
export interface CropView {
  /** Выбор у клипа (или у задачи) и опция задачи. */
  mode: CropMode;
  jobMode: CropMode;
  /** Что даёт «Авто»: трек лица, центр (трека нет) или размытый фон (лица мало). */
  auto: ClipCrop;
  /** Ключевые кадры трека на шкале видео (у `center` — одна точка центра). */
  keyframes: TrackKeyframe[];
  faceShare: number | null;
  overrides: CropOverride[];
  cropX: number | null;
  /** Параметры `blur` рендера (холст 1080×1920). */
  blur: { fgBottom: number; radius: number; dim: number };
}

/** Пределы ручек обрезки (шкала видео). */
export interface ClipLimits {
  startMin: number;
  startMax: number;
  endMin: number;
  endMax: number;
  minLen: number;
  maxLen: number;
}

/** Слово транскрипта для обрезки. */
export interface EditorWord {
  i: number;
  w: string;
  start: number;
  end: number;
  sentenceEnd: boolean;
  pauseAfter: number;
}

export interface OtherClip {
  id: string;
  index: number;
  title: string;
  start: number;
  end: number;
  hidden: boolean;
}

/** `get_clip_editor` — всё для редактора одним вызовом. */
export interface ClipEditorData {
  clip: Clip;
  /** 1, 2, … — позиция в `clips.json`. */
  index: number;
  edited: boolean;
  source: SourceGeom & { centerX: number; maxX: number };
  limits: ClipLimits;
  /** Слова транскрипта вокруг клипа (ход ручек ± 1 с). */
  words: EditorWord[];
  others: OtherClip[];
  /** Склейки на шкале видео. */
  cuts: number[];
  crop: CropView;
  /** Стиль клипа и стиль задачи. */
  style: SubtitleChoice;
  jobStyle: SubtitleChoice;
  subtitles: SubtitleLayout;
  /** `null` — прокси ещё нет (`ensureProxy`). */
  proxy: ProxyInfo | null;
  rendered: { file: string | null; rev: number };
}

export const getClipEditor = (jobId: string, clipId: string): Promise<ClipEditorData> =>
  invoke<ClipEditorData>("get_clip_editor", { jobId, clipId });

/** Почему ручка обрезки остановилась. */
export type BoundLimit = "range" | "length" | "video";

export interface SnapResult {
  start: number;
  end: number;
  startWord: number;
  endWord: number;
  limitedStart: BoundLimit | null;
  limitedEnd: BoundLimit | null;
  overlaps: { clipId: string; sec: number }[];
}

/** Ручки обрезки → границы по словам (окончательная проверка — Rust). */
export const snapClipBounds = (
  jobId: string,
  clipId: string,
  start: number,
  end: number,
  handle: "start" | "end" | "both",
): Promise<SnapResult> =>
  invoke<SnapResult>("snap_clip_bounds", { jobId, clipId, start, end, handle });

/** Черновик для раскладки субтитров (и правки строки). */
export interface LayoutDraft {
  startWord: number;
  endWord: number;
  words?: EditedWord[];
  /** Для каких слов транскрипта `words`. */
  wordsFor?: [number, number];
  style: SubtitleChoice;
  edit?: { from: number; to: number; text: string };
}

export const subtitleLayout = (jobId: string, draft: LayoutDraft): Promise<SubtitleLayout> =>
  invoke<SubtitleLayout>("subtitle_layout", { jobId, draft });

/** Что меняет правка (нет поля — не менять; `cropX: null` — снять). */
export interface ClipPatch {
  startWord?: number;
  endWord?: number;
  title?: string;
  words?: EditedWord[];
  subtitleStyle?: SubtitleChoice;
  crop?: CropMode;
  cropOverrides?: CropOverride[];
  cropX?: number | null;
}

/** Проверить, нормализовать и сохранить правку (без рендера). */
export const updateClip = (jobId: string, clipId: string, patch: ClipPatch): Promise<Clip> =>
  invoke<Clip>("update_clip", { jobId, clipId, patch });

/** Свой клип по словам транскрипта. */
export const addClip = (
  jobId: string,
  startWord: number,
  endWord: number,
  title?: string,
): Promise<Clip> => invoke<Clip>("add_clip", { jobId, startWord, endWord, title: title ?? null });

export const setClipHidden = (jobId: string, clipId: string, hidden: boolean): Promise<Clip> =>
  invoke<Clip>("set_clip_hidden", { jobId, clipId, hidden });

/** «Вернуть как предложил AI». */
export const resetClip = (jobId: string, clipId: string): Promise<Clip> =>
  invoke<Clip>("reset_clip", { jobId, clipId });

/** «Стиль для всех»: возвращает клипы, которые нужно перерендерить. */
export const setStyleForAll = (jobId: string, style: SubtitleChoice): Promise<string[]> =>
  invoke<string[]>("set_style_for_all", { jobId, style });

export const rerenderClips = (jobId: string, clipIds: string[]): Promise<void> =>
  invoke<void>("rerender_clips", { jobId, clipIds });

export const cancelRerender = (jobId: string, clipId: string | null): Promise<void> =>
  invoke<void>("cancel_rerender", { jobId, clipId });

/** Фаза перерендера клипа. */
export type ClipPhase =
  "queued" | "frames" | "faces" | "render" | "export" | "done" | "error" | "cancelled";

/** Событие `clip://progress`. */
export interface ClipEvent {
  jobId: string;
  clipId: string;
  phase: ClipPhase;
  pct: number;
  error?: string;
  warning?: string;
}

export const CLIP_EVENT = "clip://progress";

/** Превью куска для «Добавить клип». */
export const ensureProxyRange = (
  jobId: string,
  start: number,
  end: number,
): Promise<{ proxy: ProxyInfo; source: SourceGeom & { centerX: number; maxX: number } }> =>
  invoke("ensure_proxy_range", { jobId, start, end });

/** Что сейчас обрабатывается. */
export interface Busy {
  jobId: string;
  fileName: string;
  kind: "pipeline" | "rerender";
}

export const getBusy = (): Promise<Busy | null> => invoke<Busy | null>("get_busy");

export const onClipProgress = (handler: (e: ClipEvent) => void): Promise<UnlistenFn> =>
  listen<ClipEvent>(CLIP_EVENT, (e) => handler(e.payload));

/** Прокси клипа: готовый или создать (ждёт готовности). */
export const ensureProxy = (jobId: string, clipId: string): Promise<ProxyInfo> =>
  invoke<ProxyInfo>("ensure_proxy", { jobId, clipId });

/** Адрес файла программы для `<video>` / `FontFace` (asset protocol, только разрешённые пути). */
export const assetSrc = (path: string): string => convertFileSrc(path);

/** Модели whisper из таблицы приложения. */
export const listModels = (): Promise<ModelInfo[]> => invoke<ModelInfo[]>("list_models");

/**
 * «Указать файл модели…»: проверяет размер и SHA256 и копирует файл в папку моделей
 * (исходный не трогает). Чужой файл → ошибка «Это не файл модели <id>».
 */
export const importModel = (modelId: string, path: string): Promise<ModelInfo> =>
  invoke<ModelInfo>("import_model", { modelId, path });

/**
 * Скачать модель (общая загрузка: если уже качается, в том числе задачей, — ждёт ту же);
 * прогресс — `onModelProgress`. Ошибка `Отменено` / `Cancelled` — загрузку отменили.
 */
export const downloadModel = (modelId: string): Promise<ModelInfo> =>
  invoke<ModelInfo>("download_model", { modelId });

/** Отменить загрузку модели (`.part` остаётся для докачки); нужна задаче — ошибка. */
export const cancelModelDownload = (modelId: string): Promise<void> =>
  invoke<void>("cancel_model_download", { modelId });

/** Удалить модель (файл, отметку о хэше, `.part`); нужна задаче или качается — ошибка. */
export const deleteModel = (modelId: string): Promise<void> =>
  invoke<void>("delete_model", { modelId });

/** DEV-ONLY: выбор устройства whisper и `whisper-gpu.json`. */
export const whisperGpuInfo = (): Promise<WhisperGpuInfo> =>
  invoke<WhisperGpuInfo>("whisper_gpu_info");

/** DEV-ONLY: «Перепроверить GPU» — удалить `whisper-gpu.json`. */
export const resetWhisperGpu = (): Promise<void> => invoke<void>("reset_whisper_gpu");

/** `transcript.json` задачи (панель «Добавить клип»; с этапа 9 — не только dev). */
export const getTranscript = (jobId: string): Promise<Transcript> =>
  invoke<Transcript>("get_transcript", { jobId });

/** DEV-ONLY: SRT «одно слово — одна реплика» рядом с `transcript.json`; возвращает путь. */
export const exportTranscriptSrt = (jobId: string): Promise<string> =>
  invoke<string>("export_transcript_srt", { jobId });

/** Ключи AI: задан ли, маска, взят ли из окружения. */
export const getApiKeys = (): Promise<ApiKeyStatus[]> => invoke<ApiKeyStatus[]>("get_api_keys");

/** Сохранить ключ в Windows Credential Manager; `null` — удалить. */
export const setApiKey = (provider: LlmProvider, key: string | null): Promise<void> =>
  invoke<void>("set_api_key", { provider, key });

/** Лёгкий запрос к API: различает неверный ключ, регион, квоту и отсутствие сети. */
export const testApiKey = (provider: LlmProvider): Promise<ApiKeyCheck> =>
  invoke<ApiKeyCheck>("test_api_key", { provider });

/** Только debug: быстрое превью клипа (360p, без кропа и субтитров); возвращает путь к файлу. */
export const exportClipPreview = (jobId: string, clipId: string): Promise<string> =>
  invoke<string>("export_clip_preview", { jobId, clipId });

/** Только debug: кадры всех клипов задачи шириной `width` в `frames/<clipId><suffix>/`. */
export const facetrackExtract = (
  jobId: string,
  width: number,
  suffix?: string,
): Promise<ExtractedClip[]> =>
  invoke<ExtractedClip[]>("facetrack_extract", { jobId, width, suffix: suffix ?? null });

/** URL кадра `frames/<clipId>/*.jpg` для `<img>` / `Image` (asset protocol). */
export const frameSrc = (path: string): string => convertFileSrc(path);

/** Пресеты стиля субтитров (экран Import, этап 9). */
/** Стили субтитров: пресеты (с образцом) и «Без субтитров». */
export interface StyleOption {
  id: SubtitleChoice;
  name: string;
  isDefault: boolean;
  font: string;
  accent: string;
  /** Для образца; у «Без субтитров» — `null`. */
  preview: PreviewStyle | null;
}

export const listSubtitleStyles = (): Promise<StyleOption[]> =>
  invoke<StyleOption[]>("list_subtitle_styles");

/**
 * Только debug: ASS выбранным стилем (без стиля — стиль задачи) в `preview/` и быстрый кроп
 * 9:16 540×960 без субтитров и с вшитыми. `REELS_SUBS_SAFEZONE=1` — рамка безопасной зоны.
 */
export const exportSubtitlePreview = (
  jobId: string,
  clipId: string,
  styleId?: SubtitleStyleId,
): Promise<SubtitlePreview> =>
  invoke<SubtitlePreview>("export_subtitle_preview", { jobId, clipId, styleId: styleId ?? null });

/** Только debug: папка шрифтов субтитров (для `mpv --sub-fonts-dir`). */
export const subtitleFontsDir = (): Promise<string> => invoke<string>("subtitle_fonts_dir");

export const getSettings = (): Promise<SettingsView> => invoke<SettingsView>("get_settings");

/** Изменить настройки патчем; проверка в Rust, отказ — текст на языке интерфейса. */
export const setSettings = (patch: SettingsPatch): Promise<SettingsView> =>
  invoke<SettingsView>("set_settings", { patch });

// ---------------------------------------------------------------------------
// Обновление программы (этап 11)
// ---------------------------------------------------------------------------

/** Проверить обновление: `null` — установлена последняя версия; ошибка — понятный текст. */
export const checkUpdate = (): Promise<UpdateInfo | null> =>
  invoke<UpdateInfo | null>("check_update");

/**
 * Скачать и поставить найденное обновление (прогресс — `update://progress`). Отказ, если
 * идёт обработка или загрузка модели. При успехе программа закрывается и запускается снова.
 */
export const installUpdate = (): Promise<void> => invoke<void>("install_update");

/** Отменить загрузку обновления. */
export const cancelUpdate = (): Promise<void> => invoke<void>("cancel_update");

export const getUpdateState = (): Promise<UpdateStateView> =>
  invoke<UpdateStateView>("get_update_state");

// ---------------------------------------------------------------------------
// События
// ---------------------------------------------------------------------------

export const onProgress = (cb: (event: ProgressEvent) => void): Promise<UnlistenFn> =>
  listen<ProgressEvent>(PROGRESS_EVENT, (e) => cb(e.payload));

export const onJobState = (cb: (state: JobState) => void): Promise<UnlistenFn> =>
  listen<JobState>(JOB_STATE_EVENT, (e) => cb(e.payload));

/** DEV-ONLY: прогресс загрузки модели из dev-панели. */
export const onUpdateProgress = (cb: (event: UpdateProgress) => void): Promise<UnlistenFn> =>
  listen<UpdateProgress>(UPDATE_PROGRESS_EVENT, (e) => cb(e.payload));

export const onUpdateAvailable = (cb: (info: UpdateInfo) => void): Promise<UnlistenFn> =>
  listen<UpdateInfo>(UPDATE_AVAILABLE_EVENT, (e) => cb(e.payload));

export const onModelProgress = (cb: (event: ModelProgress) => void): Promise<UnlistenFn> =>
  listen<ModelProgress>(MODEL_PROGRESS_EVENT, (e) => cb(e.payload));

/** Кадры клипа готовы — найти лица (`facetrack://request`). */
export const onFacetrackRequest = (cb: (req: FacetrackRequest) => void): Promise<UnlistenFn> =>
  listen<FacetrackRequest>(FACETRACK_REQUEST_EVENT, (e) => cb(e.payload));

/** Этап кадрирования закончился, отменён или перестал ждать (`facetrack://cancel`). */
export const onFacetrackCancel = (cb: (ev: FacetrackCancel) => void): Promise<UnlistenFn> =>
  listen<FacetrackCancel>(FACETRACK_CANCEL_EVENT, (e) => cb(e.payload));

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
    title: t.dialogs.pickVideo,
    filters: [{ name: t.dialogs.videoFilter, extensions: [...VIDEO_EXTENSIONS] }],
  });

/** Диалог выбора файла модели whisper (`*.bin`). `null`, если пользователь отменил выбор. */
export const pickModelFile = (): Promise<string | null> =>
  open({
    multiple: false,
    directory: false,
    title: t.dialogs.pickModel,
    filters: [{ name: t.dialogs.modelFilter, extensions: ["bin"] }],
  });

/** Открыть папку роликов следующей задачи (нет — создаётся). */
export const openOutputDir = (): Promise<void> => invoke<void>("open_output_dir");

/** Диалог выбора папки роликов. `null`, если пользователь отменил выбор. */
export const pickFolder = (defaultPath?: string): Promise<string | null> =>
  open({ multiple: false, directory: true, title: t.dialogs.pickFolder, defaultPath });
