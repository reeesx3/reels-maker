import { useCallback, useEffect, useState } from "react";

import { AboutDialog } from "../components/AboutDialog";
import { ApiKeysDialog } from "../components/ApiKeysDialog";
import { DropZone } from "../components/DropZone";
import { DoneJobCard, JobCard } from "../components/JobCard";
import { DevPanel } from "../dev/DevPanel";
import { errorText } from "../lib/format";
import {
  createJob,
  DEFAULT_JOB_OPTIONS,
  deleteJob,
  getHwInfo,
  listJobs,
  onJobState,
  pickVideoFile,
  runPipeline,
  VIDEO_EXTENSIONS,
  type HwInfo,
  type JobState,
  type UnlistenFn,
} from "../lib/ipc";
import { fileName } from "../lib/jobs";
import { useAppStore } from "../store/app";

const VIDEO_PATH_RE = new RegExp(`\\.(${VIDEO_EXTENSIONS.join("|")})$`, "i");
const EXTENSIONS_LABEL = VIDEO_EXTENSIONS.map((ext) => ext.toUpperCase()).join(", ");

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
  const openJob = useAppStore((s) => s.openJob);
  const openResults = useAppStore((s) => s.openResults);

  const [hwError, setHwError] = useState<string | null>(null);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [keysOpen, setKeysOpen] = useState(false);
  const [jobs, setJobs] = useState<JobState[]>([]);
  const [busy, setBusy] = useState(false);
  /** Идущая задача, из-за которой не стартовала новая («Открыть» рядом с ошибкой). */
  const [blockingJob, setBlockingJob] = useState<string | null>(null);

  useEffect(() => {
    getHwInfo()
      .then(setHwInfo)
      .catch((err: unknown) => setHwError(errorText(err)));
  }, [setHwInfo]);

  const refreshJobs = useCallback(async (): Promise<JobState[]> => {
    try {
      const list = await listJobs();
      setJobs(list);
      return list;
    } catch (err) {
      console.error("Не удалось прочитать задачи", err);
      return [];
    }
  }, []);

  // Список задач перечитывается при каждой смене состояния любой задачи.
  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    listJobs()
      .then((list) => !disposed && setJobs(list))
      .catch((err: unknown) => console.error("Не удалось прочитать задачи", err));
    onJobState(() => void refreshJobs())
      .then((fn) => (disposed ? fn() : (unlisten = fn)))
      .catch((err: unknown) => console.error("Не удалось подписаться на задачи", err));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [refreshJobs]);

  const unfinished = jobs.filter((j) => j.status !== "done");
  const finished = jobs
    .filter((j) => j.status === "done")
    .sort((a, b) => b.updatedAt - a.updatedAt);

  const showError = (text: string, blocking: JobState | null = null) => {
    setError(text);
    setBlockingJob(blocking?.jobId ?? null);
  };

  /** Перетащили или выбрали файл: сразу задача и обработка, без промежуточных кнопок. */
  const start = async (path: string) => {
    selectSource(path);
    if (!VIDEO_PATH_RE.test(path)) {
      showError(`«${fileName(path)}» — не видеофайл. Поддерживаются: ${EXTENSIONS_LABEL}.`);
      return;
    }
    const running = (await refreshJobs()).find((j) => j.status === "running");
    if (running) {
      showError(`Уже идёт обработка «${fileName(running.sourcePath)}»`, running);
      return;
    }
    setBusy(true);
    setError(null);
    setBlockingJob(null);
    try {
      const job = await createJob(path, DEFAULT_JOB_OPTIONS);
      try {
        await runPipeline(job.jobId);
      } catch (err) {
        // Не стартовала (например, другая задача успела начаться) — пустую задачу убираем.
        await deleteJob(job.jobId).catch(() => undefined);
        throw err;
      }
      openJob(job.jobId);
    } catch (err) {
      const list = await refreshJobs();
      showError(errorText(err), list.find((j) => j.status === "running") ?? null);
    } finally {
      setBusy(false);
    }
  };

  const handleContinue = async (jobId: string) => {
    setBusy(true);
    setError(null);
    try {
      await runPipeline(jobId);
      openJob(jobId);
    } catch (err) {
      const list = await refreshJobs();
      showError(errorText(err), list.find((j) => j.status === "running") ?? null);
    } finally {
      setBusy(false);
    }
  };

  const handleDelete = async (jobId: string) => {
    try {
      await deleteJob(jobId);
    } catch (err) {
      showError(errorText(err));
    }
    void refreshJobs();
  };

  const handleDrop = (paths: string[]) => {
    const first = paths[0];
    if (first && !busy) void start(first);
  };

  const handlePick = async () => {
    try {
      const path = await pickVideoFile();
      if (path) await start(path);
    } catch (err) {
      showError(`Не удалось открыть диалог выбора файла: ${errorText(err)}`);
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
        <div className="ml-auto flex gap-4">
          <button
            type="button"
            onClick={() => setKeysOpen(true)}
            className="cursor-pointer text-sm text-zinc-400 hover:text-zinc-200"
          >
            Ключи AI
          </button>
          <button
            type="button"
            onClick={() => setAboutOpen(true)}
            className="cursor-pointer text-sm text-zinc-400 hover:text-zinc-200"
          >
            О программе
          </button>
        </div>
      </header>

      <main className="flex min-h-0 flex-1 flex-col items-center gap-4 overflow-y-auto px-8 py-6 [overflow-anchor:none] [&>:first-child]:mt-auto [&>:last-child]:mb-auto">
        <DropZone onDrop={handleDrop}>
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
            {busy ? (
              <p className="text-2xl font-semibold">Запуск обработки…</p>
            ) : (
              <>
                <p className="text-2xl font-semibold">Перетащите видео сюда</p>
                <p className="text-sm text-zinc-400">
                  {EXTENSIONS_LABEL} · обработка начнётся сразу, ролики появятся в папке «Видео»
                </p>
                <p className="text-sm text-zinc-500">или</p>
                <button type="button" onClick={() => void handlePick()} className="btn-primary">
                  Выбрать файл
                </button>
              </>
            )}
          </div>
        </DropZone>

        {error && (
          <div
            role="alert"
            className="flex w-full max-w-3xl items-center gap-4 rounded-xl border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-200"
          >
            <p className="flex-1">{error}</p>
            {blockingJob && (
              <button
                type="button"
                onClick={() => openJob(blockingJob)}
                className="btn-secondary py-1.5"
              >
                Открыть
              </button>
            )}
          </div>
        )}

        {unfinished.length > 0 && (
          <section className="flex w-full max-w-3xl flex-col gap-3">
            <h2 className="text-sm tracking-wide text-zinc-400 uppercase">Незавершённые</h2>
            <ul className="flex flex-col gap-2">
              {unfinished.map((job) => (
                <JobCard
                  key={job.jobId}
                  job={job}
                  busy={busy}
                  onOpen={() => openJob(job.jobId)}
                  onContinue={() => void handleContinue(job.jobId)}
                  onDelete={() => void handleDelete(job.jobId)}
                />
              ))}
            </ul>
          </section>
        )}

        {finished.length > 0 && (
          <section className="flex w-full max-w-3xl flex-col gap-3">
            <h2 className="text-sm tracking-wide text-zinc-400 uppercase">Готовые</h2>
            <ul className="flex flex-col gap-2">
              {finished.map((job) => (
                <DoneJobCard
                  key={job.jobId}
                  job={job}
                  busy={busy}
                  onOpen={() => openResults(job.jobId)}
                  onDelete={() => void handleDelete(job.jobId)}
                />
              ))}
            </ul>
          </section>
        )}

        {import.meta.env.DEV && <DevPanel sourcePath={sourcePath} />}
      </main>

      <footer className="px-8 pb-3 text-xs text-zinc-500">
        {hwInfo ? formatHw(hwInfo) : hwError ? `Нет связи с ядром приложения: ${hwError}` : "…"}
      </footer>

      {aboutOpen && <AboutDialog onClose={() => setAboutOpen(false)} />}
      {keysOpen && <ApiKeysDialog onClose={() => setKeysOpen(false)} />}
    </div>
  );
}
