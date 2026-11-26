import type { JobState, Stage } from "./ipc";

/**
 * Оценка времени этапов, которые ещё не начались (экран обработки, пустой Import).
 * Распознавание и звук растут с длиной видео — считаем секунды этапа на секунду исходника;
 * остальные этапы почти не зависят от длины — считаем секунды на ролик или на задачу.
 * Берём медиану по прошлым задачам на этом компьютере (`stageMs` в `state.json`), без
 * истории — значения базовой линии этапа 9 (машина разработки, распознавание на CPU).
 */
type Kind = "perSec" | "perClip" | "fixed";

const MODEL: Record<Stage | "export", { kind: Kind; def: number }> = {
  probe: { kind: "fixed", def: 0.3 },
  audio: { kind: "perSec", def: 0.002 },
  transcribe: { kind: "perSec", def: 0.22 },
  highlights: { kind: "fixed", def: 20 },
  facetrack: { kind: "perClip", def: 1.2 },
  subtitles: { kind: "fixed", def: 0.2 },
  render: { kind: "perClip", def: 4.2 },
  export: { kind: "fixed", def: 0.5 },
};

function median(v: number[]): number | null {
  if (!v.length) return null;
  const s = [...v].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? (s[m] ?? null) : ((s[m - 1] ?? 0) + (s[m] ?? 0)) / 2;
}

/** Коэффициент этапа по прошлым задачам (последние 8 с замером). */
function rate(stage: Stage | "export", history: readonly JobState[]): number {
  const m = MODEL[stage];
  const samples = history
    .filter((j) => j.status === "done" && j.stageMs?.[stage] != null)
    .slice(0, 8)
    .map((j) => {
      const sec = (j.stageMs?.[stage] ?? 0) / 1000;
      if (m.kind === "perSec") return j.sourceDurationSec ? sec / j.sourceDurationSec : NaN;
      if (m.kind === "perClip") return sec / Math.max(1, j.options.clipCount);
      return sec;
    })
    .filter((x) => Number.isFinite(x));
  return median(samples) ?? m.def;
}

/** Оценка этапа в секундах для видео длиной `durationSec` и `clips` роликов. */
export function estimateStage(
  stage: Stage | "export",
  durationSec: number,
  clips: number,
  history: readonly JobState[],
): number {
  const r = rate(stage, history);
  const m = MODEL[stage];
  if (m.kind === "perSec") return r * durationSec;
  if (m.kind === "perClip") return r * clips;
  return r;
}

/** Вся обработка видео длиной `durationSec` (для пустого экрана Import). */
export function estimateTotal(durationSec: number, clips: number, history: readonly JobState[]) {
  return (Object.keys(MODEL) as (Stage | "export")[]).reduce(
    (sum, s) => sum + estimateStage(s, durationSec, clips, history),
    0,
  );
}
