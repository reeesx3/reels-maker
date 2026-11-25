import { useEffect, useRef, useState, type CSSProperties } from "react";

import { ensureFont } from "../../lib/fonts";
import { assetSrc, type ClipEditorData, type PreviewStyle, type ProxyInfo } from "../../lib/ipc";
import { formatClock, PreviewSync, type PlayerView, type SyncParams } from "./previewSync";

export type { PlayerView };

interface Props {
  data: ClipEditorData;
  proxy: ProxyInfo;
  view: PlayerView;
  /** Высота кадра 9:16 на экране, px. «Весь кадр» вписывается в `fullWidth` × эту высоту. */
  height: number;
  /** Ширина, доступная «Весь кадр». */
  fullWidth: number;
}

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
 * Размытие фона рендера в CSS: `boxblur` радиуса r в два прохода на кадре в ¼ размера —
 * на холсте 1080×1920 это коробка 4r; σ коробки = √(((8r+1)² − 1)/12), два прохода — ×√2.
 */
const blurSigma = (r: number): number => Math.sqrt(((8 * r + 1) ** 2 - 1) / 12) * Math.SQRT2;

/**
 * Превью клипа до рендера: прокси (полный кадр в геометрии рендера) с кропом 9:16 по
 * треку и субтитрами поверх (та же раскладка, что в ASS). Кроп и подсветка обновляются на
 * каждом показанном кадре ([`PreviewSync`]). «Весь кадр» — тот же `<video>` целиком с
 * рамкой кропа поверх.
 */
export function ProxyPlayer({ data, proxy, view, height, fullWidth }: Props) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rectRef = useRef<HTMLDivElement>(null);
  const subsRef = useRef<HTMLDivElement>(null);
  const timeRef = useRef<HTMLSpanElement>(null);
  const seekRef = useRef<HTMLInputElement>(null);
  const syncRef = useRef<PreviewSync | null>(null);
  const [playing, setPlaying] = useState(false);
  const [fontReady, setFontReady] = useState(false);

  const { source, crop, subtitles, clip } = data;
  const len = clip.end - clip.start;
  const offset = clip.start - proxy.window.start;
  const style = subtitles.style;
  const blur = crop.mode === "blur";

  const k = height / source.srcH;
  const boxW = Math.round(source.cropW * k);
  const fullH = Math.min(height, (fullWidth * source.srcH) / source.srcW);
  const fullW = (fullH * source.srcW) / source.srcH;
  const kf = fullH / source.srcH;
  const canvasScale = height / subtitles.canvasH;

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
    offset,
    len,
    blur,
    keys: crop.keyframes,
    lines: subtitles.lines,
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
      },
      paramsRef.current,
    );
    syncRef.current = sync;
    if (import.meta.env.DEV) window.__proxyPlayer = sync.debug;
    sync.start();
    const onMeta = () => {
      v.currentTime = paramsRef.current.offset;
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

  // Смена вида, размера, данных или шрифта — перерисовать текущий кадр сразу.
  useEffect(() => {
    syncRef.current?.setParams(paramsRef.current);
  }, [view, k, kf, offset, len, blur, crop.keyframes, subtitles.lines, style, fontReady]);

  const toggle = () => {
    const v = videoRef.current;
    if (!v) return;
    if (v.paused) {
      const t = v.currentTime - offset;
      if (t >= len - 0.05 || t < 0) v.currentTime = offset;
      void v.play();
    } else v.pause();
  };

  // Видео: в 9:16 — на высоту кадра (сдвиг — transform), при blur — по ширине над строкой
  // субтитров (как `blur_fg_bottom` рендера); во «Весь кадр» — целиком.
  const fgH = (boxW * source.srcH) / source.srcW;
  const fgTop = Math.max(0, Math.min(height - fgH, crop.blur.fgBottom * canvasScale - fgH));
  const videoStyle: CSSProperties =
    view === "full"
      ? { position: "absolute", left: 0, top: 0, width: fullW, height: fullH }
      : blur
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
        {view === "916" && blur && (
          <canvas
            ref={canvasRef}
            width={Math.max(2, Math.round(boxW / 4))}
            height={Math.max(2, Math.round(height / 4))}
            className="absolute inset-0 h-full w-full"
            style={{
              filter: `blur(${blurSigma(crop.blur.radius) * canvasScale}px) brightness(${1 - crop.blur.dim})`,
              transform: "scale(1.08)",
            }}
          />
        )}
        <video ref={videoRef} playsInline preload="auto" style={videoStyle} />
        {view === "full" && (
          <div
            ref={rectRef}
            className="pointer-events-none absolute top-0 left-0 h-full border-2 border-violet-400"
            style={{
              width: blur ? fullW : source.cropW * kf,
              boxShadow: "0 0 0 9999px rgba(0,0,0,0.55)",
            }}
          />
        )}
        {view === "916" && style && (
          <div
            className="pointer-events-none absolute top-0 left-0"
            style={{
              width: subtitles.canvasW,
              height: subtitles.canvasH,
              transform: `scale(${canvasScale})`,
              transformOrigin: "0 0",
            }}
          >
            <div ref={subsRef}>
              {subtitles.lines.map((l, li) => (
                <div key={li} style={{ display: "none" }}>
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
        <button type="button" onClick={toggle} className="btn-primary px-4 py-1.5">
          {playing ? "Пауза" : "▶ Пуск"}
        </button>
        <input
          ref={seekRef}
          type="range"
          min={0}
          max={len}
          step={0.01}
          defaultValue={0}
          aria-label="Позиция в клипе"
          onChange={(e) => {
            const v = videoRef.current;
            if (v) v.currentTime = offset + Number(e.target.value);
          }}
          className="min-w-0 flex-1 accent-violet-500"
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
