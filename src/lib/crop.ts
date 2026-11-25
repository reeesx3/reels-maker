import type { TrackKeyframe } from "./ipc";

/**
 * Левый край кропа в момент `t` (с от начала клипа) — кусочно-линейно по ключевым кадрам,
 * так же, как `x_at` в `track.rs` и выражение `crop` рендера. До первого и после последнего
 * ключевого кадра — крайнее значение.
 */
export function xAt(keys: readonly TrackKeyframe[], t: number): number {
  // Первый ключевой кадр с k.t > t (partition_point).
  let lo = 0;
  let hi = keys.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if ((keys[mid]?.t ?? Infinity) <= t) lo = mid + 1;
    else hi = mid;
  }
  const a = keys[lo - 1];
  const b = keys[lo];
  if (!a) return b?.x ?? 0;
  if (!b) return a.x;
  return a.x + ((b.x - a.x) * (t - a.t)) / (b.t - a.t);
}
