import type { CropMode, CropOverride, CropView, TrackKeyframe } from "./ipc";

/**
 * Левый край кропа в момент `t` — кусочно-линейно по ключевым кадрам, так же, как `x_at`
 * в `track.rs` и выражение `crop` рендера. До первого и после последнего ключевого кадра —
 * крайнее значение.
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

/** Кадрирование превью: всё на шкале видео. */
export interface PreviewCrop {
  /** Размытый фон: кропа нет. */
  blur: boolean;
  /** Трек (или одна точка центра). */
  keys: readonly TrackKeyframe[];
  overrides: readonly CropOverride[];
  /** «Для всего клипа». */
  cropX: number | null;
  /** Конец клипа: сдвиг до конца клипа держится и в последней точке (как в Rust). */
  clipEnd: number;
}

/** Кадрирование превью для режима `mode` (как его сделает рендер: `plan_for_clip`). */
export function previewCrop(
  view: CropView,
  centerX: number,
  mode: CropMode,
  overrides: readonly CropOverride[],
  cropX: number | null,
  clipEnd: number,
): PreviewCrop {
  const blur = mode === "blur" || (mode === "auto" && view.auto === "blur");
  const center = mode === "center" || view.auto === "center";
  return {
    blur,
    keys: center ? [{ t: 0, x: centerX }] : view.keyframes,
    overrides,
    cropX,
    clipEnd,
  };
}

/** x кропа в момент `tv` (шкала видео): «для всего клипа» → сдвиг сцены → трек. */
export function cropAt(c: PreviewCrop, tv: number): number {
  if (c.cropX != null) return c.cropX;
  for (const o of c.overrides) {
    if (tv >= o.from && (tv < o.to || (o.to >= c.clipEnd - 0.001 && tv <= c.clipEnd))) return o.x;
  }
  return xAt(c.keys, tv);
}

/** Сцена (между склейками) вокруг момента `tv` в пределах клипа `[start; end]`. */
export function sceneAt(cuts: readonly number[], start: number, end: number, tv: number) {
  let from = start;
  let to = end;
  for (const c of cuts) {
    if (c <= tv && c > from) from = c;
    if (c > tv && c < to) to = c;
  }
  return { from, to };
}
