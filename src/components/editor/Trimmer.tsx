import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";

import type { BoundLimit, ClipLimits, EditorWord, OtherClip } from "../../lib/ipc";
import { t } from "../../lib/strings";
import { cx } from "../../ui";
import { formatClock } from "./previewSync";

/** Отступы границ, как у этапа выбора моментов (окончательная привязка — Rust). */
const PAD_START = 0.15;
const PAD_END = 0.3;

/**
 * Привязка ручки к словам на лету (TS-копия правил Rust ради отзывчивости ручек):
 * начало — перед первым словом, которое кончается после `t`, конец — после последнего
 * слова, которое начинается до `t`; без захода в соседнее слово.
 */
export function snapLocal(
  words: readonly EditorWord[],
  tPos: number,
  handle: "start" | "end",
): { t: number; word: number } | null {
  if (!words.length) return null;
  if (handle === "start") {
    const k = words.findIndex((w) => w.end > tPos);
    const i = k < 0 ? words.length - 1 : k;
    const w = words[i]!;
    const prev = words[i - 1];
    return { t: Math.max(prev ? prev.end : 0, w.start - PAD_START), word: w.i };
  }
  let k = -1;
  for (let j = words.length - 1; j >= 0; j--) {
    if (words[j]!.start < tPos) {
      k = j;
      break;
    }
  }
  const i = Math.max(0, k);
  const w = words[i]!;
  const next = words[i + 1];
  return { t: next ? Math.min(next.start, w.end + PAD_END) : w.end + PAD_END, word: w.i };
}

export interface TrimmerProps {
  words: readonly EditorWord[];
  limits: ClipLimits;
  /** Исходные границы (как предложил AI). */
  base: { start: number; end: number };
  start: number;
  end: number;
  cuts: readonly number[];
  others: readonly OtherClip[];
  limitedStart: BoundLimit | null;
  limitedEnd: BoundLimit | null;
  /** Плейхед обновляется снаружи без React (кадр за кадром). */
  playheadRef: RefObject<((tv: number) => void) | null>;
  /** Тянут ручку (`final` — отпустили). */
  onDrag: (start: number, end: number, handle: "start" | "end", final: boolean) => void;
  onSeek: (tv: number) => void;
}

const LIMIT_TEXT: Record<BoundLimit, string> = {
  range: t.editor.limit.range,
  length: "",
  video: t.editor.limit.video,
};

/** Шкала обрезки: окно хода ручек (±10 с от исходных границ). */
export function Trimmer({
  words,
  limits,
  base,
  start,
  end,
  cuts,
  others,
  limitedStart,
  limitedEnd,
  playheadRef,
  onDrag,
  onSeek,
}: TrimmerProps) {
  const box = useRef<HTMLDivElement>(null);
  const head = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(800);
  const w0 = Math.max(0, limits.startMin - 1);
  const w1 = limits.endMax + 1;
  const px = (tt: number) => ((tt - w0) / (w1 - w0)) * width;
  const tAt = (x: number) => w0 + (x / width) * (w1 - w0);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    playheadRef.current = (tv) => {
      if (head.current) head.current.style.transform = `translateX(${px(tv)}px)`;
    };
    return () => {
      playheadRef.current = null;
    };
  });

  // Перетаскивание ручки.
  const drag = useRef<"start" | "end" | null>(null);
  const move = (clientX: number, final: boolean) => {
    const h = drag.current;
    const el = box.current;
    if (!h || !el) return;
    const tt = tAt(clientX - el.getBoundingClientRect().left);
    const s = snapLocal(words, tt, h);
    if (!s) return;
    if (h === "start") {
      const v = Math.min(Math.max(s.t, limits.startMin), limits.startMax, end - limits.minLen);
      onDrag(Math.max(v, end - limits.maxLen), end, "start", final);
    } else {
      const v = Math.max(Math.min(s.t, limits.endMax), limits.endMin, start + limits.minLen);
      onDrag(start, Math.min(v, start + limits.maxLen), "end", final);
    }
  };
  const handleProps = (h: "start" | "end") => ({
    role: "slider" as const,
    tabIndex: 0,
    "aria-label": h === "start" ? t.editor.handleStart : t.editor.handleEnd,
    "aria-valuemin": h === "start" ? limits.startMin : limits.endMin,
    "aria-valuemax": h === "start" ? limits.startMax : limits.endMax,
    "aria-valuenow": h === "start" ? start : end,
    "aria-valuetext": formatClock(h === "start" ? start : end),
    onPointerDown: (e: React.PointerEvent) => {
      e.stopPropagation();
      drag.current = h;
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    },
    onPointerMove: (e: React.PointerEvent) => drag.current && move(e.clientX, false),
    onPointerUp: (e: React.PointerEvent) => {
      if (drag.current) move(e.clientX, true);
      drag.current = null;
    },
    // ←/→ на ручке — к соседнему слову (не плейхед).
    onKeyDown: (e: React.KeyboardEvent) => {
      if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
      e.preventDefault();
      e.stopPropagation();
      const dir = e.key === "ArrowRight" ? 1 : -1;
      const cur = h === "start" ? start : end;
      const next =
        dir > 0
          ? words.find((w) => (h === "start" ? w.start - PAD_START : w.end + PAD_END) > cur + 0.01)
          : [...words]
              .reverse()
              .find((w) => (h === "start" ? w.start - PAD_START : w.end + PAD_END) < cur - 0.01);
      if (!next) return;
      const tt = h === "start" ? next.start : next.end;
      if (h === "start") onDrag(snapLocal(words, tt, "start")?.t ?? cur, end, "start", true);
      else onDrag(start, snapLocal(words, tt + 0.001, "end")?.t ?? cur, "end", true);
    },
  });

  // Подписи слов — где помещаются.
  let lastX = -Infinity;
  const labels = words.map((w) => {
    const x = px(w.start);
    const show = x > lastX + 4 && x >= 0 && x < width;
    if (show) lastX = x + w.w.length * 6.2;
    return { w, x, show };
  });

  const len = end - start;
  const lenWarn =
    len <= limits.minLen + 0.05
      ? t.editor.limit.lengthMin
      : len >= limits.maxLen - 0.05
        ? t.editor.limit.lengthMax
        : "";
  const why = [
    limitedStart && LIMIT_TEXT[limitedStart],
    limitedEnd && LIMIT_TEXT[limitedEnd],
    lenWarn,
  ]
    .filter(Boolean)
    .join(" · ");

  const ticks: number[] = [];
  const step = w1 - w0 > 60 ? 10 : 5;
  for (let s = Math.ceil(w0 / step) * step; s <= w1; s += step) ticks.push(s);

  return (
    <div className="flex flex-col gap-1">
      <div className="text-dim relative h-4 font-mono text-[10px]">
        {ticks.map((s) => (
          <span key={s} className="absolute -translate-x-1/2" style={{ left: px(s) }}>
            {formatClock(s).replace(/,\d$/, "")}
          </span>
        ))}
      </div>
      <div
        ref={box}
        className="bg-surface-2 relative h-20 cursor-pointer overflow-hidden rounded-xl"
        onPointerDown={(e) => {
          const el = box.current;
          if (el) onSeek(tAt(e.clientX - el.getBoundingClientRect().left));
        }}
      >
        {/* Другие ролики. */}
        {others
          .filter((o) => !o.hidden && o.end > w0 && o.start < w1)
          .map((o) => (
            <div
              key={o.id}
              title={`${String(o.index).padStart(2, "0")} · ${o.title}`}
              className="absolute bottom-0 h-2 bg-emerald-500/25"
              style={{ left: px(o.start), width: px(o.end) - px(o.start) }}
            />
          ))}
        {/* Склейки. */}
        {cuts
          .filter((c) => c > w0 && c < w1)
          .map((c) => (
            <div
              key={c}
              className="absolute top-0 h-3 w-px bg-sky-400/60"
              style={{ left: px(c) }}
            />
          ))}
        {/* Предел ±10 с. */}
        <div
          className="absolute inset-y-0 w-px bg-red-500/70"
          style={{ left: px(limits.startMin) }}
        />
        <div
          className="absolute inset-y-0 w-px bg-red-500/70"
          style={{ left: px(limits.endMax) }}
        />
        {/* Слова. */}
        {labels.map(({ w, x, show }) => (
          <div key={w.i} className="pointer-events-none absolute top-5" style={{ left: x }}>
            <div className={cx("w-px bg-white/25", w.sentenceEnd ? "h-6" : "h-3")} />
            {show && (
              <span className="text-muted absolute top-3 left-0.5 text-[11px] whitespace-nowrap">
                {w.w}
              </span>
            )}
          </div>
        ))}
        {/* Как предложил AI. */}
        <div
          className="absolute bottom-3 h-1 rounded bg-white/30"
          style={{ left: px(base.start), width: px(base.end) - px(base.start) }}
        />
        {/* Выбранный кусок. */}
        <div
          className="bg-accent-500/20 border-accent-400 pointer-events-none absolute inset-y-0 border-x-2"
          style={{ left: px(start), width: px(end) - px(start) }}
        />
        <div
          {...handleProps("start")}
          className="bg-accent-400 focus-visible:outline-accent-300 absolute inset-y-0 w-2.5 -translate-x-1/2 cursor-ew-resize rounded-sm focus-visible:outline-2"
          style={{ left: px(start) }}
        />
        <div
          {...handleProps("end")}
          className="bg-accent-400 focus-visible:outline-accent-300 absolute inset-y-0 w-2.5 -translate-x-1/2 cursor-ew-resize rounded-sm focus-visible:outline-2"
          style={{ left: px(end) }}
        />
        <div
          ref={head}
          className="pointer-events-none absolute inset-y-0 left-0 w-0.5 bg-yellow-300"
        />
      </div>
      <div className="text-dim flex flex-wrap gap-x-4 text-xs">
        <span className="text-muted">
          {t.editor.trimInfo(
            formatClock(start),
            formatClock(end),
            `${len.toFixed(1).replace(".", ",")} с`,
          )}
        </span>
        {why && <span className="text-amber-300">{why}</span>}
        <span>{t.editor.trimLegend}</span>
        <span className="ml-auto">{t.editor.trimKeys}</span>
      </div>
    </div>
  );
}
