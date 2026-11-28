/** Подписи и помощники для задач обработки (экраны Import, Progress, Results). */
import {
  STAGES,
  type ApiKeyStatus,
  type ClipProvider,
  type JobState,
  type JobStatus,
  type Stage,
} from "./ipc";
import { plural, t } from "./strings";

/** Название этапа на языке интерфейса. */
export const stageLabel = (s: Stage): string => t.jobs.stages[s];

/** Строка копирования в папку на экране прогресса (не этап конвейера). */
export const exportLabel = (): string => t.jobs.export;

/** Этапы на экране прогресса — все. */
export const VISIBLE_STAGES: readonly Stage[] = STAGES;

export const jobStatusLabel = (s: JobStatus): string => t.jobs.status[s];

/** Источник момента — без жаргона. */
export const providerLabel = (p: ClipProvider): string => t.jobs.providers[p];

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
  if (sec < 1) return t.jobs.etaLess1;
  const s = Math.max(0, Math.round(sec));
  if (s < 60) return t.jobs.etaSec(s);
  const m = Math.floor(s / 60);
  const rest = s % 60;
  return rest ? t.jobs.etaMinSec(m, rest) : t.jobs.etaMin(m);
};

/** 24.3 → «0:24». */
export const formatClipLength = (sec: number): string => {
  const s = Math.max(0, Math.round(sec));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/** «1 ролик», «3 ролика», «5 роликов». */
export const clipsWord = (n: number): string => plural(n, t.jobs.clipsForms);
