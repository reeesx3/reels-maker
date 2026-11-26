import { cropAt, type PreviewCrop } from "../../lib/crop";
import type { LayoutLine, PreviewStyle } from "../../lib/ipc";

export type PlayerView = "916" | "full";

/** Всё, от чего зависит кадр превью (меняется при смене вида, размера, черновика). */
export interface SyncParams {
  view: PlayerView;
  /** px экрана на px кадра рендера: 9:16 и «Весь кадр». */
  k: number;
  kf: number;
  /** Начало окна прокси и клипа черновика (шкала видео), длина клипа. */
  windowStart: number;
  clipStart: number;
  len: number;
  crop: PreviewCrop;
  lines: readonly LayoutLine[];
  style: PreviewStyle | null;
}

/** Элементы, которые меняются на каждом кадре. */
export interface SyncElements {
  video: HTMLVideoElement;
  canvas: () => HTMLCanvasElement | null;
  rect: () => HTMLDivElement | null;
  subs: () => HTMLDivElement | null;
  time: () => HTMLSpanElement | null;
  seek: () => HTMLInputElement | null;
  /** Показан кадр видео `tv` (шкала видео) — плейхед обрезки и т. п. */
  onFrame?: (tv: number) => void;
}

/** Состояние для проверки через CDP (только dev). */
export interface PlayerDebug {
  video: HTMLVideoElement;
  /** Время клипа последнего показанного кадра, с. */
  lastT: number;
  /** `mediaTime` последнего кадра из `requestVideoFrameCallback`. */
  lastMediaTime: number;
  frames: number;
  rvfc: boolean;
  /** x кропа последнего кадра, px кадра рендера. */
  lastX: number;
  /** Перейти ко времени клипа и дождаться показа кадра. */
  seekClip: (t: number) => Promise<void>;
}

declare global {
  interface Window {
    __proxyPlayer?: PlayerDebug;
  }
}

export const formatClock = (t: number): string => {
  const s = Math.max(0, t);
  const m = Math.floor(s / 60);
  const sec = s - m * 60;
  return `${m}:${sec.toFixed(1).padStart(4, "0").replace(".", ",")}`;
};

/** «Прыжок» активного слова, как `\t(on, up, \fscx…)\t(up, end, …)` в ASS. */
function bounceScale(style: PreviewStyle, dtMs: number): number {
  const b = style.bounce;
  if (!b || dtMs < 0) return 1;
  if (dtMs < b.upMs) return 1 + ((b.peak - 1) * dtMs) / b.upMs;
  if (dtMs < b.endMs) return b.peak - ((b.peak - 1) * (dtMs - b.upMs)) / (b.endMs - b.upMs);
  return 1;
}

/**
 * Синхронизация кропа, рамки «Весь кадр», размытого фона и субтитров с показанным кадром:
 * `requestVideoFrameCallback` даёт `mediaTime` кадра, который реально на экране (а не
 * `currentTime`, который убегает вперёд). DOM меняется напрямую — без React на кадр.
 */
export class PreviewSync {
  private params: SyncParams;
  private readonly el: SyncElements;
  private lastLine = -1;
  private handle = 0;
  private raf = 0;
  readonly debug: PlayerDebug;

  constructor(el: SyncElements, params: SyncParams) {
    this.el = el;
    this.params = params;
    const v = el.video;
    this.debug = {
      video: v,
      lastT: 0,
      lastMediaTime: 0,
      frames: 0,
      rvfc: "requestVideoFrameCallback" in HTMLVideoElement.prototype,
      lastX: 0,
      seekClip: (t) =>
        new Promise((res) => {
          if (this.debug.rvfc) v.requestVideoFrameCallback(() => res());
          else v.addEventListener("seeked", () => res(), { once: true });
          v.currentTime = this.toMedia(this.params.clipStart + t);
        }),
    };
  }

  /** Время видео → время прокси. */
  toMedia(tv: number): number {
    return Math.max(0, tv - this.params.windowStart);
  }

  setParams(params: SyncParams): void {
    if (params.lines !== this.params.lines) {
      // Строки пересозданы React: показать заново.
      this.lastLine = -1;
    }
    this.params = params;
    this.apply(this.el.video.currentTime + params.windowStart);
  }

  start(): void {
    const v = this.el.video;
    if (this.debug.rvfc) {
      const cb = (_now: number, meta: VideoFrameCallbackMetadata) => {
        this.onFrame(meta.mediaTime);
        this.handle = v.requestVideoFrameCallback(cb);
      };
      this.handle = v.requestVideoFrameCallback(cb);
    } else {
      const tick = () => {
        this.onFrame(v.currentTime);
        this.raf = requestAnimationFrame(tick);
      };
      this.raf = requestAnimationFrame(tick);
    }
  }

  stop(): void {
    if (this.debug.rvfc) this.el.video.cancelVideoFrameCallback(this.handle);
    cancelAnimationFrame(this.raf);
  }

  private onFrame(mediaTime: number): void {
    const tv = mediaTime + this.params.windowStart;
    this.debug.lastMediaTime = mediaTime;
    this.debug.lastT = tv - this.params.clipStart;
    this.debug.frames += 1;
    this.debug.lastX = this.apply(tv);
    const v = this.el.video;
    if (!v.paused && tv >= this.params.clipStart + this.params.len) v.pause();
  }

  /** Обновить кадр для времени видео `tv`; возвращает x кропа. */
  apply(tv: number): number {
    const p = this.params;
    const v = this.el.video;
    const t = tv - p.clipStart;
    const x = cropAt(p.crop, tv);
    v.style.transform = p.view === "916" && !p.crop.blur ? `translateX(${-x * p.k}px)` : "";
    const rect = this.el.rect();
    if (rect && p.view === "full" && !p.crop.blur)
      rect.style.transform = `translateX(${x * p.kf}px)`;

    const canvas = this.el.canvas();
    if (canvas && p.crop.blur && p.view === "916" && v.videoWidth > 0) {
      const ctx = canvas.getContext("2d");
      if (ctx) {
        const sc = Math.max(canvas.width / v.videoWidth, canvas.height / v.videoHeight);
        const w = v.videoWidth * sc;
        const h = v.videoHeight * sc;
        ctx.drawImage(v, (canvas.width - w) / 2, (canvas.height - h) / 2, w, h);
      }
    }

    this.applySubs(t);
    const time = this.el.time();
    if (time) time.textContent = `${formatClock(t)} / ${formatClock(p.len)}`;
    const seek = this.el.seek();
    if (seek && document.activeElement !== seek) {
      seek.value = String(Math.min(Math.max(t, 0), p.len));
    }
    this.el.onFrame?.(tv);
    return x;
  }

  /** Видна строка, в чьё окно попадает `t`; у слов — подсветка и «прыжок». */
  private applySubs(t: number): void {
    const { lines, style } = this.params;
    const root = this.el.subs();
    if (!root || !style) return;
    const li =
      t >= 0 && t < this.params.len ? lines.findIndex((l) => t >= l.start && t < l.end) : -1;
    if (li !== this.lastLine) {
      for (const child of Array.from(root.children)) (child as HTMLElement).style.display = "none";
      const cur = root.children[li] as HTMLElement | undefined;
      if (cur) cur.style.display = "";
      this.lastLine = li;
    }
    const line = lines[li];
    const el = root.children[li] as HTMLElement | undefined;
    if (!line || !el) return;
    line.words.forEach((w, wi) => {
      const span = el.querySelector<HTMLElement>(`[data-w="${wi}"]`);
      if (!span) return;
      const on = t >= w.on && t < w.off;
      span.style.color = on ? style.accent : style.text;
      const b = on ? bounceScale(style, (t - w.on) * 1000) : 1;
      span.style.transform = `translate(-50%, -50%) scale(${w.scaleX * b}, ${b})`;
    });
  }
}
