import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";

import type { PreviewCrop } from "../../lib/crop";
import { ensureFont } from "../../lib/fonts";
import {
  assetSrc,
  type ProxyInfo,
  type PreviewStyle,
  type SourceGeom,
  type SubtitleLayout,
} from "../../lib/ipc";
import { t } from "../../lib/strings";
import { formatClock, PreviewSync, type PlayerView, type SyncParams } from "./previewSync";

export type { PlayerView };

/** Что показывает превью: клип черновика, его субтитры и кадрирование. */
export interface PreviewState {
  start: number;
  end: number;
  layout: SubtitleLayout;
  crop: PreviewCrop;
}

/** Управление плеером снаружи (горячие клавиши, обрезка). */
export interface PlayerApi {
  toggle: () => void;
  /** Перейти к моменту видео `tv` (шкала видео). */
  seek: (tv: number) => void;
  /** Текущий момент видео. */
  time: () => number;
}

interface Props {
  source: SourceGeom & { maxX: number };
  blurParams: { fgBottom: number; radius: number; dim: number };
  proxy: ProxyInfo;
  preview: PreviewState;
  view: PlayerView;
  /** Высота кадра 9:16 на экране, px. «Весь кадр» вписывается в `fullWidth` × эту высоту. */
  height: number;
  fullWidth: number;
  apiRef?: RefObject<PlayerApi | null>;
  /** Показан кадр видео `tv`. */
  onFrame?: (tv: number) => void;
  /** «Весь кадр»: рамку перетащили на `x` (`done` — отпустили). */
  onRectDrag?: (x: number, done: boolean) => void;
}

/**
 * Размытие фона рендера в CSS: `boxblur` радиуса r в два прохода на кадре в ¼ размера —
 * на холсте 1080×1920 это коробка 4r; σ коробки = √(((8r+1)² − 1)/12), два прохода — ×√2.
 */
const blurSigma = (r: number): number => Math.sqrt(((8 * r + 1) ** 2 - 1) / 12) * Math.SQRT2;

function wordStyle(st: PreviewStyle): CSSProperties {
  const shadows: string[] = [];
  let stroke: string | undefined;
  if (st.blur > 0) {
    // Размытая обводка («Минимал»): ореол вместо чёткого контура.
    if (st.outline > 0) {
      shadows.push(`0 0 ${st.blur}px ${st.outlineColor}`, `0 0 ${st.outline}px ${st.outlineColor}`);
    }
    if (st.shadow > 0) shadows.push(`${st.shadow}px ${st.shadow}px ${st.blur}px ${st.shadowColor}`);
  } else {
    if (st.outline > 0) stroke = `${st.outline * 2}px ${st.outlineColor}`;
    if (st.shadow > 0) {
      const d = st.shadow + st.outline;
      shadows.push(`${d}px ${d}px 0 ${st.shadowColor}`);
    }
  }
  return {
    position: "absolute",
    top: st.centerY,
    whiteSpace: "pre",
    fontFamily: `"${st.fontFile}"`,
    fontSize: st.fontSize,
    lineHeight: `${st.cell}px`,
    color: st.text,
    WebkitTextStroke: stroke,
    paintOrder: "stroke fill",
    textShadow: shadows.length ? shadows.join(", ") : undefined,
    textTransform: st.uppercase ? "uppercase" : undefined,
    willChange: "transform",
  };
}

/**
 * Превью клипа до рендера: прокси (полный кадр в геометрии рендера) с кропом 9:16 и
 * субтитрами поверх (та же раскладка, что в ASS). Кроп и подсветка обновляются на каждом
 * показанном кадре ([`PreviewSync`]). «Весь кадр» — тот же `<video>` целиком с рамкой кропа,
 * которую можно перетащить.
 */
export function ProxyPlayer({
  source,
  blurParams,
  proxy,
  preview,
  view,
  height,
  fullWidth,
  apiRef,
  onFrame,
  onRectDrag,
}: Props) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rectRef = useRef<HTMLDivElement>(null);
  const subsRef = useRef<HTMLDivElement>(null);
  const timeRef = useRef<HTMLSpanElement>(null);
  const seekRef = useRef<HTMLInputElement>(null);
  const syncRef = useRef<PreviewSync | null>(null);
  const onFrameRef = useRef(onFrame);
  const [playing, setPlaying] = useState(false);
  const [fontReady, setFontReady] = useState(false);

  const { layout, crop } = preview;
  const len = preview.end - preview.start;
  const style = layout.style;

  const k = height / source.srcH;
  const boxW = Math.round(source.cropW * k);
  const fullH = Math.min(height, (fullWidth * source.srcH) / source.srcW);
  const fullW = (fullH * source.srcW) / source.srcH;
  const kf = fullH / source.srcH;
  const canvasScale = height / layout.canvasH;

  useEffect(() => {
    onFrameRef.current = onFrame;
  });

  useEffect(() => {
    if (!style) return;
    let alive = true;
    ensureFont(style.fontFile, style.fontPath)
      .then(() => alive && setFontReady(true))
      .catch((err: unknown) => console.error("Шрифт субтитров не загрузился", err));
    return () => {
      alive = false;
    };
  }, [style]);

  const params: SyncParams = {
    view,
    k,
    kf,
    windowStart: proxy.window.start,
    clipStart: preview.start,
    len,
    crop,
    lines: layout.lines,
    style,
  };
  const paramsRef = useRef(params);
  useEffect(() => {
    paramsRef.current = params;
  });

  // Источник, начальная позиция, синхронизация кадров. `src` снимается при размонтировании
  // (WebView2 держит файл открытым).
  useEffect(() => {
    const v = videoRef.current;
    if (!v) return;
    const sync = new PreviewSync(
      {
        video: v,
        canvas: () => canvasRef.current,
        rect: () => rectRef.current,
        subs: () => subsRef.current,
        time: () => timeRef.current,
        seek: () => seekRef.current,
        onFrame: (tv) => onFrameRef.current?.(tv),
      },
      paramsRef.current,
    );
    syncRef.current = sync;
    if (import.meta.env.DEV) window.__proxyPlayer = sync.debug;
    sync.start();
    const onMeta = () => {
      v.currentTime = sync.toMedia(paramsRef.current.clipStart);
    };
    const onPlay = () => setPlaying(true);
    const onPause = () => setPlaying(false);
    v.addEventListener("loadedmetadata", onMeta);
    v.addEventListener("play", onPlay);
    v.addEventListener("pause", onPause);
    v.src = assetSrc(proxy.file);
    return () => {
      sync.stop();
      syncRef.current = null;
      v.removeEventListener("loadedmetadata", onMeta);
      v.removeEventListener("play", onPlay);
      v.removeEventListener("pause", onPause);
      v.pause();
      v.removeAttribute("src");
      v.load();
      if (window.__proxyPlayer === sync.debug) delete window.__proxyPlayer;
    };
  }, [proxy.file]);

  // Смена вида, размера, черновика или шрифта — перерисовать текущий кадр сразу.
  useEffect(() => {
    syncRef.current?.setParams(paramsRef.current);
  }, [view, k, kf, preview, fontReady, proxy.window.start]);

  useEffect(() => {
    if (!apiRef) return;
    apiRef.current = {
      toggle: () => {
        const v = videoRef.current;
        const s = syncRef.current;
        if (!v || !s) return;
        if (v.paused) {
          const p = paramsRef.current;
          const tv = v.currentTime + p.windowStart;
          if (tv >= p.clipStart + p.len - 0.05 || tv < p.clipStart - 0.05) {
            v.currentTime = s.toMedia(p.clipStart);
          }
          void v.play();
        } else v.pause();
      },
      seek: (tv) => {
        const v = videoRef.current;
        const s = syncRef.current;
        if (v && s) v.currentTime = s.toMedia(tv);
      },
      time: () => (videoRef.current?.currentTime ?? 0) + paramsRef.current.windowStart,
    };
    return () => {
      apiRef.current = null;
    };
  }, [apiRef]);

  // Перетаскивание рамки «Весь кадр».
  const drag = useRef<{ dx: number } | null>(null);
  const rectPointer = {
    onPointerDown: (e: React.PointerEvent<HTMLDivElement>) => {
      if (!onRectDrag || crop.blur) return;
      const box = e.currentTarget.parentElement?.getBoundingClientRect();
      if (!box) return;
      const v = videoRef.current;
      const x0 = syncRef.current ? syncRef.current.debug.lastX : 0;
      drag.current = { dx: e.clientX - box.left - x0 * kf };
      e.currentTarget.setPointerCapture(e.pointerId);
      v?.pause();
    },
    onPointerMove: (e: React.PointerEvent<HTMLDivElement>) => {
      const d = drag.current;
      const box = e.currentTarget.parentElement?.getBoundingClientRect();
      if (!d || !box || !onRectDrag) return;
      const x = Math.min(source.maxX, Math.max(0, (e.clientX - box.left - d.dx) / kf));
      onRectDrag(x, false);
    },
    onPointerUp: (e: React.PointerEvent<HTMLDivElement>) => {
      const d = drag.current;
      const box = e.currentTarget.parentElement?.getBoundingClientRect();
      drag.current = null;
      if (!d || !box || !onRectDrag) return;
      const x = Math.min(source.maxX, Math.max(0, (e.clientX - box.left - d.dx) / kf));
      onRectDrag(x, true);
    },
  };

  // Видео: в 9:16 — на высоту кадра (сдвиг — transform), при blur — по ширине над строкой
  // субтитров (как `blur_fg_bottom` рендера); во «Весь кадр» — целиком.
  const fgH = (boxW * source.srcH) / source.srcW;
  const fgTop = Math.max(0, Math.min(height - fgH, blurParams.fgBottom * canvasScale - fgH));
  const videoStyle: CSSProperties =
    view === "full"
      ? { position: "absolute", left: 0, top: 0, width: fullW, height: fullH }
      : crop.blur
        ? { position: "absolute", left: 0, top: fgTop, width: boxW, height: fgH }
        : {
            position: "absolute",
            left: 0,
            top: 0,
            width: (height * source.srcW) / source.srcH,
            height,
            maxWidth: "none",
          };

  return (
    <div className="flex flex-col items-center gap-3">
      <div
        className="relative overflow-hidden rounded-lg bg-black"
        style={view === "full" ? { width: fullW, height: fullH } : { width: boxW, height }}
      >
        {view === "916" && crop.blur && (
          <canvas
            ref={canvasRef}
            width={Math.max(2, Math.round(boxW / 4))}
            height={Math.max(2, Math.round(height / 4))}
            className="absolute inset-0 h-full w-full"
            style={{
              filter: `blur(${blurSigma(blurParams.radius) * canvasScale}px) brightness(${1 - blurParams.dim})`,
              transform: "scale(1.08)",
            }}
          />
        )}
        <video ref={videoRef} playsInline preload="auto" style={videoStyle} />
        {view === "full" && (
          <div
            ref={rectRef}
            role="slider"
            tabIndex={crop.blur ? -1 : 0}
            aria-label={t.editor.cropFrame}
            aria-valuemin={0}
            aria-valuemax={source.maxX}
            className={`absolute top-0 left-0 h-full border-2 border-accent-400 ${
              crop.blur || !onRectDrag ? "pointer-events-none" : "cursor-ew-resize"
            }`}
            style={{
              width: crop.blur ? fullW : source.cropW * kf,
              boxShadow: "0 0 0 9999px rgba(0,0,0,0.55)",
            }}
            {...rectPointer}
          />
        )}
        {view === "916" && style && (
          <div
            className="pointer-events-none absolute top-0 left-0"
            style={{
              width: layout.canvasW,
              height: layout.canvasH,
              transform: `scale(${canvasScale})`,
              transformOrigin: "0 0",
            }}
          >
            <div ref={subsRef}>
              {layout.lines.map((l, li) => (
                <div key={`${li}-${l.from}-${l.to}`} style={{ display: "none" }}>
                  {l.plate && style.plate && (
                    <div
                      style={{
                        position: "absolute",
                        left: l.plate.x,
                        top: l.plate.y,
                        width: l.plate.w,
                        height: l.plate.h,
                        background: style.plate.color,
                        borderRadius: style.plate.radius,
                      }}
                    />
                  )}
                  {l.words.map((w, wi) => (
                    <span
                      key={wi}
                      data-w={wi}
                      style={{
                        ...wordStyle(style),
                        left: w.x,
                        transform: `translate(-50%, -50%) scale(${w.scaleX}, 1)`,
                      }}
                    >
                      {w.text}
                    </span>
                  ))}
                </div>
              ))}
            </div>
          </div>
        )}
      </div>

      <div className="flex w-full max-w-md items-center gap-3">
        <button
          type="button"
          onClick={() => apiRef?.current?.toggle() ?? undefined}
          className="btn-primary px-4 py-1.5"
          aria-keyshortcuts="Space"
        >
          {playing ? t.editor.pause : t.editor.play}
        </button>
        <input
          ref={seekRef}
          type="range"
          min={0}
          max={len}
          step={0.01}
          defaultValue={0}
          aria-label={t.editor.position}
          onChange={(e) => {
            const v = videoRef.current;
            const s = syncRef.current;
            if (v && s) v.currentTime = s.toMedia(preview.start + Number(e.target.value));
          }}
          className="accent-accent-500 min-w-0 flex-1"
        />
        <span
          ref={timeRef}
          className="font-mono text-xs whitespace-nowrap text-zinc-400 tabular-nums"
        >
          {formatClock(0)} / {formatClock(len)}
        </span>
      </div>
    </div>
  );
}
