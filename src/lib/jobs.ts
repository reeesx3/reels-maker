/** Подписи и помощники для задач обработки (экраны Import и Progress). */
import { STAGES, type JobState, type JobStatus, type Stage } from "./ipc";

export const STAGE_LABELS: Record<Stage, string> = {
  probe: "Анализ видео",
  audio: "Извлечение звука",
  transcribe: "Распознавание речи",
  highlights: "Поиск моментов",
  facetrack: "Кадрирование",
  subtitles: "Субтитры",
  render: "Рендер",
};

export const JOB_STATUS_LABELS: Record<JobStatus, string> = {
  idle: "Не запущена",
  running: "Обработка",
  done: "Готово",
  error: "Ошибка",
  cancelled: "Отменена",
  interrupted: "Прервана",
};

/** Первый этап, который не `done`; `null` — всё готово. */
export const firstUnfinished = (job: JobState): Stage | null =>
  STAGES.find((s) => job.stages[s] !== "done") ?? null;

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

/** 7 → «~7 с», 125 → «~2 мин 5 с». */
export const formatEta = (sec: number): string => {
  const s = Math.max(0, Math.round(sec));
  if (s < 60) return `~${s} с`;
  const m = Math.floor(s / 60);
  const rest = s % 60;
  return rest ? `~${m} мин ${rest} с` : `~${m} мин`;
};
