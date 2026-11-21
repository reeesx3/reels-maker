import { useEffect, useState } from "react";

import { AboutDialog } from "../components/AboutDialog";
import { DropZone } from "../components/DropZone";
import { DevPanel } from "../dev/DevPanel";
import { errorText } from "../lib/format";
import { VIDEO_EXTENSIONS, getHwInfo, pickVideoFile, type HwInfo } from "../lib/ipc";
import { useAppStore } from "../store/app";

const VIDEO_PATH_RE = new RegExp(`\\.(${VIDEO_EXTENSIONS.join("|")})$`, "i");
const EXTENSIONS_LABEL = VIDEO_EXTENSIONS.map((ext) => ext.toUpperCase()).join(", ");

const fileName = (path: string): string => path.split(/[\\/]/).pop() ?? path;

const formatHw = ({ os, osVersion, arch, bestEncoder }: HwInfo): string =>
  [
    `${os === "windows" ? "Windows" : os} ${osVersion}`.trim(),
    arch,
    bestEncoder && `энкодер ${bestEncoder}`,
  ]
    .filter(Boolean)
    .join(" · ");

export function Import() {
  const sourcePath = useAppStore((s) => s.sourcePath);
  const error = useAppStore((s) => s.error);
  const hwInfo = useAppStore((s) => s.hwInfo);
  const selectSource = useAppStore((s) => s.selectSource);
  const setError = useAppStore((s) => s.setError);
  const setHwInfo = useAppStore((s) => s.setHwInfo);
  const resetSource = useAppStore((s) => s.resetSource);

  const [hwError, setHwError] = useState<string | null>(null);
  const [aboutOpen, setAboutOpen] = useState(false);

  useEffect(() => {
    getHwInfo()
      .then(setHwInfo)
      .catch((err: unknown) => setHwError(errorText(err)));
  }, [setHwInfo]);

  const acceptPath = (path: string) => {
    if (VIDEO_PATH_RE.test(path)) {
      selectSource(path);
    } else {
      resetSource();
      setError(`«${fileName(path)}» — не видеофайл. Поддерживаются: ${EXTENSIONS_LABEL}.`);
    }
  };

  const handleDrop = (paths: string[]) => {
    const first = paths[0];
    if (first) acceptPath(first);
  };

  const handlePick = async () => {
    try {
      const path = await pickVideoFile();
      if (path) acceptPath(path);
    } catch (err) {
      setError(`Не удалось открыть диалог выбора файла: ${errorText(err)}`);
    }
  };

  return (
    <div className="flex h-full flex-col bg-zinc-950 text-zinc-100">
      <header className="flex items-start gap-4 px-8 pt-6">
        <div>
          <h1 className="text-lg font-semibold tracking-tight">Reels Maker</h1>
          <p className="text-sm text-zinc-400">
            Вертикальные ролики 9:16 с субтитрами из горизонтального видео
          </p>
        </div>
        <button
          type="button"
          onClick={() => setAboutOpen(true)}
          className="ml-auto cursor-pointer text-sm text-zinc-400 hover:text-zinc-200"
        >
          О программе
        </button>
      </header>

      <main className="flex min-h-0 flex-1 flex-col items-center gap-4 overflow-y-auto px-8 py-6 [overflow-anchor:none] [&>:first-child]:mt-auto [&>:last-child]:mb-auto">
        <DropZone onDrop={handleDrop}>
          {sourcePath ? (
            <div className="flex w-full flex-col items-center gap-4">
              <p className="text-sm tracking-wide text-zinc-400 uppercase">Выбран файл</p>
              <p className="text-2xl font-semibold break-all">{fileName(sourcePath)}</p>
              <p className="w-full rounded-xl bg-zinc-950/70 px-4 py-3 text-left font-mono text-sm break-all whitespace-pre-wrap text-zinc-300 select-text">
                {sourcePath}
              </p>
              <div className="flex gap-3">
                <button type="button" onClick={resetSource} className="btn-secondary">
                  Сбросить
                </button>
              </div>
              <p className="text-xs text-zinc-500">Перетащите другой файл, чтобы заменить</p>
            </div>
          ) : (
            <div className="flex flex-col items-center gap-4">
              <svg
                aria-hidden
                viewBox="0 0 24 24"
                className="size-14 text-zinc-500"
                fill="none"
                stroke="currentColor"
                strokeWidth={1.5}
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <rect x="2" y="5" width="15" height="14" rx="2" />
                <path d="m17 10 5-3v10l-5-3" />
              </svg>
              <p className="text-2xl font-semibold">Перетащите видео сюда</p>
              <p className="text-sm text-zinc-400">{EXTENSIONS_LABEL}</p>
              <p className="text-sm text-zinc-500">или</p>
              <button type="button" onClick={() => void handlePick()} className="btn-primary">
                Выбрать файл
              </button>
            </div>
          )}
        </DropZone>

        {error && (
          <p
            role="alert"
            className="w-full max-w-3xl rounded-xl border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-200"
          >
            {error}
          </p>
        )}

        {import.meta.env.DEV && <DevPanel sourcePath={sourcePath} />}
      </main>

      <footer className="px-8 pb-3 text-xs text-zinc-500">
        {hwInfo ? formatHw(hwInfo) : hwError ? `Нет связи с ядром приложения: ${hwError}` : "…"}
      </footer>

      {aboutOpen && <AboutDialog onClose={() => setAboutOpen(false)} />}
    </div>
  );
}
