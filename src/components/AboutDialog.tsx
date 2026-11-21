import { useEffect, useRef, useState } from "react";

import { errorText } from "../lib/format";
import { getAbout, type AboutInfo } from "../lib/ipc";

/** Модальное окно «О программе»: версии, лицензии и исходники сторонних программ. */
export function AboutDialog({ onClose }: { onClose: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const [about, setAbout] = useState<AboutInfo | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
    let cancelled = false;
    getAbout()
      .then((a) => !cancelled && setAbout(a))
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <dialog
      ref={ref}
      onClose={onClose}
      onClick={(e) => {
        // Клик по подложке (вне содержимого) закрывает окно.
        if (e.target === e.currentTarget) e.currentTarget.close();
      }}
      className="m-auto max-h-[85vh] w-[min(46rem,92vw)] overflow-hidden rounded-2xl border border-zinc-700 bg-zinc-900 p-0 text-zinc-100 backdrop:bg-black/60"
    >
      <div className="flex max-h-[85vh] flex-col">
        <header className="flex items-baseline gap-3 border-b border-zinc-800 px-6 py-4">
          <h2 className="text-lg font-semibold">Reels Maker</h2>
          {about && <span className="text-sm text-zinc-400">версия {about.appVersion}</span>}
          <button
            type="button"
            onClick={() => ref.current?.close()}
            className="btn-secondary ml-auto py-1.5"
          >
            Закрыть
          </button>
        </header>

        <div className="flex flex-col gap-5 overflow-y-auto px-6 py-5 text-sm select-text">
          {error && <p className="text-red-300">Не удалось получить сведения: {error}</p>}
          {!about && !error && <p className="text-zinc-400">Загрузка…</p>}

          {about && (
            <>
              <p className="text-zinc-300">
                ffmpeg и whisper.cpp — отдельные программы. Reels Maker не встраивает их код, а
                запускает их как внешние процессы.
              </p>

              <ul className="flex flex-col gap-3">
                {about.components.map((c) => (
                  <li key={c.name} className="rounded-xl bg-zinc-950/60 px-4 py-3">
                    <div className="flex flex-wrap items-baseline gap-x-3">
                      <span className="font-medium">{c.name}</span>
                      <span className="font-mono text-xs text-zinc-400">{c.version}</span>
                      <span className="ml-auto rounded bg-zinc-800 px-2 py-0.5 text-xs">
                        {c.license}
                      </span>
                    </div>
                    <p className="mt-1 text-xs text-zinc-400">
                      {c.build}
                      {!c.found && <span className="text-amber-300"> · бинарник не найден</span>}
                    </p>
                    <UrlLine label="Исходники" url={c.sourceUrl} />
                    {c.buildUrl && <UrlLine label="Скрипты сборки" url={c.buildUrl} />}
                  </li>
                ))}
              </ul>

              <div className="flex flex-col gap-2">
                <h3 className="font-medium text-zinc-300">Лицензии</h3>
                {about.licensesError && <p className="text-amber-300">{about.licensesError}</p>}
                {about.licenses.map((l) => (
                  <details key={l.file} className="rounded-xl bg-zinc-950/60 px-4 py-2">
                    <summary className="cursor-pointer">
                      {l.title} <span className="text-xs text-zinc-500">{l.file}</span>
                    </summary>
                    <pre className="mt-2 max-h-72 overflow-auto font-mono text-xs whitespace-pre-wrap text-zinc-400">
                      {l.text}
                    </pre>
                  </details>
                ))}
              </div>
            </>
          )}
        </div>
      </div>
    </dialog>
  );
}

/** Ссылка текстом + копирование: внешний браузер без плагина opener не открыть. */
function UrlLine({ label, url }: { label: string; url: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    navigator.clipboard
      .writeText(url)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      })
      .catch(() => setCopied(false));
  };
  return (
    <p className="mt-1 flex items-baseline gap-2 text-xs">
      <span className="shrink-0 text-zinc-500">{label}:</span>
      <span className="font-mono break-all text-violet-300">{url}</span>
      <button
        type="button"
        onClick={copy}
        className="shrink-0 cursor-pointer text-zinc-400 hover:text-zinc-200"
      >
        {copied ? "скопировано" : "копировать"}
      </button>
    </p>
  );
}
