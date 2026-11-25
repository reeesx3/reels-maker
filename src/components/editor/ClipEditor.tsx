import { useEffect, useRef, useState } from "react";

import { errorText } from "../../lib/format";
import {
  ensureProxy,
  getClipEditor,
  type ClipEditorData,
  type ProxyInfo,
  type SubtitleStyleId,
} from "../../lib/ipc";
import { ProxyPlayer, type PlayerView } from "./ProxyPlayer";

declare global {
  interface Window {
    /** Только dev: стиль субтитров превью вместо стиля задачи (кадры «превью vs рендер»). */
    __editorStyle?: SubtitleStyleId;
  }
}

const CROP_LABELS = {
  track: "Слежение за лицом",
  center: "По центру",
  blur: "Размытый фон",
} as const;

/**
 * Редактор клипа — модальная панель над сеткой роликов. Шаг 1 этапа 9: превью до рендера
 * (прокси, кроп по треку, субтитры поверх) и «Весь кадр». Обрезка, текст, стиль и
 * «Применить» — следующие шаги.
 */
export function ClipEditor({
  jobId,
  clipId,
  onClose,
}: {
  jobId: string;
  clipId: string;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const [data, setData] = useState<ClipEditorData | null>(null);
  const [proxy, setProxy] = useState<ProxyInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [proxyError, setProxyError] = useState<string | null>(null);
  const [view, setView] = useState<PlayerView>("916");
  const [size, setSize] = useState(() => ({ w: window.innerWidth, h: window.innerHeight }));

  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
    const onResize = () => setSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    let alive = true;
    const started = performance.now();
    getClipEditor(jobId, clipId, import.meta.env.DEV ? window.__editorStyle : undefined)
      .then(async (d) => {
        if (!alive) return;
        setData(d);
        if (d.proxy) {
          setProxy(d.proxy);
        } else {
          try {
            const p = await ensureProxy(jobId, clipId);
            if (alive) setProxy(p);
          } catch (err) {
            if (alive) setProxyError(errorText(err));
          }
        }
        if (import.meta.env.DEV) {
          console.info(`[editor] открыт за ${Math.round(performance.now() - started)} мс`);
        }
      })
      .catch((err: unknown) => alive && setError(errorText(err)));
    return () => {
      alive = false;
    };
  }, [jobId, clipId]);

  const playerH = Math.max(320, Math.min(640, size.h - 240));
  const fullW = Math.min(size.w - 120, 1100);

  return (
    <dialog
      ref={ref}
      onClose={onClose}
      className="m-auto h-[calc(100vh-3rem)] w-[calc(100vw-3rem)] max-w-none overflow-hidden rounded-2xl border border-zinc-700 bg-zinc-900 p-0 text-zinc-100 backdrop:bg-black/70"
    >
      <div className="flex h-full flex-col">
        <header className="flex items-center gap-3 border-b border-zinc-800 px-5 py-3">
          {data && (
            <>
              <span className="font-mono text-sm text-zinc-500">
                {String(data.index).padStart(2, "0")}
              </span>
              <h2 className="min-w-0 truncate font-semibold">
                {data.clip.title || "Без названия"}
              </h2>
              <span className="rounded-md border border-zinc-700 px-2 text-xs text-zinc-400">
                {CROP_LABELS[data.crop.mode]}
              </span>
            </>
          )}
          <div className="ml-auto flex items-center gap-3">
            <div className="flex overflow-hidden rounded-lg border border-zinc-700 text-sm">
              {(["916", "full"] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  onClick={() => setView(v)}
                  className={`px-3 py-1 ${view === v ? "bg-violet-600 text-white" : "bg-zinc-900 text-zinc-300 hover:bg-zinc-800"}`}
                >
                  {v === "916" ? "9:16" : "Весь кадр"}
                </button>
              ))}
            </div>
            <button
              type="button"
              onClick={() => ref.current?.close()}
              className="btn-secondary py-1.5"
            >
              Закрыть
            </button>
          </div>
        </header>
        <main className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 overflow-auto p-5">
          {error && (
            <p role="alert" className="text-red-200">
              {error}
            </p>
          )}
          {!error && !data && <p className="text-zinc-400">Загрузка…</p>}
          {data && !proxy && !proxyError && (
            <div
              className="flex flex-col items-center justify-center gap-2 rounded-lg bg-black text-zinc-400"
              style={{ width: (playerH * 9) / 16, height: playerH }}
            >
              <span className="size-6 animate-spin rounded-full border-2 border-violet-400 border-t-transparent" />
              Готовлю превью…
            </div>
          )}
          {proxyError && (
            <p role="alert" className="max-w-lg text-center text-red-200">
              Превью не создалось: {proxyError}
            </p>
          )}
          {data && proxy && (
            <ProxyPlayer data={data} proxy={proxy} view={view} height={playerH} fullWidth={fullW} />
          )}
          {data && proxy && (
            <p className="text-xs text-zinc-500">
              Превью: кроп и субтитры приблизительно. Точный вид — в готовом ролике.
            </p>
          )}
        </main>
      </div>
    </dialog>
  );
}
