/** Подписи и помощники для задач обработки (экраны Import, Progress, Results). */
import {
  STAGES,
  type ApiKeyStatus,
  type ClipProvider,
  type JobState,
  type JobStatus,
  type Stage,
} from "./ipc";

export const STAGE_LABELS: Record<Stage, string> = {
  probe: "Анализ видео",
  audio: "Извлечение звука",
  transcribe: "Распознавание речи",
  highlights: "Выбор лучших моментов",
  facetrack: "Кадрирование",
  subtitles: "Субтитры",
  render: "Создание роликов",
};

/** Строка копирования в папку на экране прогресса (не этап конвейера). */
export const EXPORT_LABEL = "Копирование в папку";

/**
 * Этапы на экране прогресса. `facetrack` до этапа 8 — мгновенная заглушка (кроп по центру):
 * строка с мгновенной галочкой была бы шумом.
 */
export const VISIBLE_STAGES: readonly Stage[] = STAGES.filter((s) => s !== "facetrack");

export const JOB_STATUS_LABELS: Record<JobStatus, string> = {
  idle: "Не запущена",
  running: "Обработка",
  done: "Готово",
  error: "Ошибка",
  cancelled: "Отменена",
  interrupted: "Прервана",
};

/** Источник момента — без жаргона. */
export const PROVIDER_LABELS: Record<ClipProvider, string> = {
  gemini: "AI (Gemini)",
  groq: "AI (Groq)",
  heuristic: "Без AI",
};

/** Есть ли хотя бы один заданный ключ AI. */
export const anyKeySet = (keys: ApiKeyStatus[]): boolean => keys.some((k) => k.set);

/** Первый этап, который не `done`; `null` — всё готово. */
export const firstUnfinished = (job: JobState): Stage | null =>
  STAGES.find((s) => job.stages[s] !== "done") ?? null;

/** Задача копирует ролики в папку: все этапы готовы, а статус ещё `running`. */
export const isExporting = (job: JobState): boolean =>
  job.status === "running" && firstUnfinished(job) === null;

/**
 * Этапы, с которых можно перезапустить: все готовые и первый неготовый (дальше запускать
 * нельзя — нет выходов предыдущих этапов).
 */
export const restartableStages = (job: JobState): Stage[] => {
  const first = firstUnfinished(job);
  const end = first ? STAGES.indexOf(first) + 1 : STAGES.length;
  return STAGES.slice(0, end);
};

/** `C:\Видео\ролик.mp4` → `ролик.mp4`. */
export const fileName = (path: string): string => path.split(/[\\/]/).pop() ?? path;

/** `C:\Видео\ролик.mp4` → `ролик`. */
export const fileStem = (path: string): string => fileName(path).replace(/\.[^.]+$/, "");

/** 7 → «~7 с», 125 → «~2 мин 5 с». */
export const formatEta = (sec: number): string => {
  const s = Math.max(0, Math.round(sec));
  if (s < 60) return `~${s} с`;
  const m = Math.floor(s / 60);
  const rest = s % 60;
  return rest ? `~${m} мин ${rest} с` : `~${m} мин`;
};

/** 24.3 → «0:24». */
export const formatClipLength = (sec: number): string => {
  const s = Math.max(0, Math.round(sec));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/** «1 ролик», «3 ролика», «5 роликов». */
export const clipsWord = (n: number): string => {
  const d10 = n % 10;
  const d100 = n % 100;
  if (d10 === 1 && d100 !== 11) return `${n} ролик`;
  if (d10 >= 2 && d10 <= 4 && (d100 < 12 || d100 > 14)) return `${n} ролика`;
  return `${n} роликов`;
};
