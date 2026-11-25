import { useEffect, useMemo, useRef, useState } from "react";

import { previewCrop } from "../../lib/crop";
import { errorText } from "../../lib/format";
import { ensureProxy, getClipEditor, type ClipEditorData, type ProxyInfo } from "../../lib/ipc";
import { t } from "../../lib/strings";
import { ProxyPlayer, type PlayerApi, type PlayerView, type PreviewState } from "./ProxyPlayer";

/**
 * Редактор клипа — модальная панель над сеткой роликов. Пока: превью до рендера (прокси,
 * кроп, субтитры поверх) и «Весь кадр»; обрезка, текст, стиль и «Применить» — следующий шаг.
 */
export function ClipEditor({
  jobId,
  clipId,
  onClose,
}: {
  jobId: string;
  clipId: string;
  onClose: () => void;
  /** Идёт обработка другой задачи — «Применить» недоступно (полный редактор — следующий шаг). */
  busy?: unknown;
  sourceProblem?: string | null;
  onApply?: (clipId: string) => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const api = useRef<PlayerApi | null>(null);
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
    getClipEditor(jobId, clipId)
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

  const preview = useMemo<PreviewState | null>(
    () =>
      data && {
        start: data.clip.start,
        end: data.clip.end,
        layout: data.subtitles,
        crop: previewCrop(
          data.crop,
          data.source.centerX,
          data.crop.mode,
          data.crop.overrides,
          data.crop.cropX,
          data.clip.end,
        ),
      },
    [data],
  );

  const playerH = Math.max(320, Math.min(640, size.h - 240));
  const fullW = Math.min(size.w - 120, 1100);

  return (
    <dialog
      ref={ref}
      onClose={onClose}
      className="border-line bg-surface-1 text-fg m-auto h-[calc(100vh-3rem)] w-[calc(100vw-3rem)] max-w-none overflow-hidden rounded-2xl border p-0 backdrop:bg-black/70"
    >
      <div className="flex h-full flex-col">
        <header className="border-line flex items-center gap-3 border-b px-5 py-3">
          {data && (
            <>
              <span className="text-dim font-mono text-sm">
                {String(data.index).padStart(2, "0")}
              </span>
              <h2 className="min-w-0 truncate font-semibold">{data.clip.title}</h2>
            </>
          )}
          <div className="ml-auto flex items-center gap-3">
            <div className="border-line flex overflow-hidden rounded-lg border text-sm">
              {(["916", "full"] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  onClick={() => setView(v)}
                  className={`px-3 py-1 ${view === v ? "bg-accent-600 text-white" : "bg-surface-1 text-muted hover:bg-surface-3"}`}
                >
                  {v === "916" ? t.editor.view916 : t.editor.viewFull}
                </button>
              ))}
            </div>
            <button
              type="button"
              onClick={() => ref.current?.close()}
              className="btn-secondary py-1.5"
            >
              {t.app.close}
            </button>
          </div>
        </header>
        <main className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 overflow-auto p-5">
          {error && (
            <p role="alert" className="text-red-200">
              {error}
            </p>
          )}
          {!error && !data && <p className="text-muted">{t.app.loading}</p>}
          {data && !proxy && !proxyError && (
            <div
              className="text-muted flex flex-col items-center justify-center gap-2 rounded-lg bg-black"
              style={{ width: (playerH * 9) / 16, height: playerH }}
            >
              <span className="border-accent-400 size-6 animate-spin rounded-full border-2 border-t-transparent" />
              {t.editor.preparing}
            </div>
          )}
          {proxyError && (
            <p role="alert" className="max-w-lg text-center text-red-200">
              {t.editor.previewFailed(proxyError)}
            </p>
          )}
          {data && proxy && preview && (
            <ProxyPlayer
              source={data.source}
              blurParams={data.crop.blur}
              proxy={proxy}
              preview={preview}
              view={view}
              height={playerH}
              fullWidth={fullW}
              apiRef={api}
            />
          )}
          {data && proxy && <p className="text-dim text-xs">{t.editor.approx}</p>}
        </main>
      </div>
    </dialog>
  );
}
