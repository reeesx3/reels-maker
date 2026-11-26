import type { ClipPhase, JobResultItem } from "../../lib/ipc";

export const ACTIVE_PHASES: readonly ClipPhase[] = [
  "queued",
  "frames",
  "faces",
  "render",
  "export",
];

/** Что сейчас с роликом — для бейджа и действий карточки. */
export type CardState =
  | { kind: "updating"; phase: ClipPhase; pct: number }
  | { kind: "error"; why: string }
  | { kind: "notApplied" }
  | { kind: "noRender"; why: string }
  | { kind: "stale" }
  | { kind: "ready" };

export function cardState(item: JobResultItem): CardState {
  const r = item.rerender;
  if (r && ACTIVE_PHASES.includes(r.phase)) return { kind: "updating", phase: r.phase, pct: r.pct };
  if (r?.phase === "error" && item.rev > item.renderedRev) {
    return { kind: "error", why: r.error ?? "" };
  }
  if (item.rev > item.renderedRev) return { kind: "notApplied" };
  if (item.status !== "done") return { kind: "noRender", why: item.error ?? "" };
  if (item.copyStale) return { kind: "stale" };
  return { kind: "ready" };
}
