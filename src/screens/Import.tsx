import { useCallback, useEffect, useState } from "react";

import { DropZone } from "../components/DropZone";
import { HeaderTools } from "../components/HeaderTools";
import { DoneJobCard, JobCard } from "../components/JobCard";
import { OptionsBar } from "../components/OptionsBar";
import { DevPanel } from "../dev/DevPanel";
import { useHotkeys } from "../hooks/useHotkeys";
import { estimateTotal } from "../lib/eta";
import { errorText } from "../lib/format";
import {
  createJob,
  deleteJob,
  getBusy,
  getHwInfo,
  listJobs,
  onJobState,
  pickVideoFile,
  runPipeline,
  VIDEO_EXTENSIONS,
  type Busy,
  type HwInfo,
  type JobState,
  type UnlistenFn,
} from "../lib/ipc";
import { fileName, formatEta } from "../lib/jobs";
import { t } from "../lib/strings";
import { useAppStore } from "../store/app";
import { jobOptions, useOptions } from "../store/options";
import { useSettings } from "../store/settings";
import { useUpdate } from "../store/update";
import { Alert, Badge, Button } from "../ui";

const VIDEO_PATH_RE = new RegExp(`\\.(${VIDEO_EXTENSIONS.join("|")})$`, "i");
const EXTENSIONS_LABEL = VIDEO_EXTENSIONS.map((ext) => ext.toUpperCase()).join(", ");

const formatHw = ({ os, osVersion, arch, bestEncoder }: HwInfo): string =>
  [
    `${os === "windows" ? "Windows" : os} ${osVersion}`.trim(),
    arch,
    bestEncoder && t.import.hwEncoder(bestEncoder),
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
  const openClips = useAppStore((s) => s.openClips);
  const openSettings = useAppStore((s) => s.openSettings);
  const turbo = useSettings((s) => s.view?.settings.transcription.mode === "turbo");

  const [hwError, setHwError] = useState<string | null>(null);
  const [jobs, setJobs] = useState<JobState[] | null>(null);
  const [busy, setBusy] = useState(false);
  const appVersion = useUpdate((s) => s.currentVersion);
  /** Идущая работа, из-за которой не стартовала новая («Открыть» рядом с ошибкой). */
  const [blocking, setBlocking] = useState<Busy | null>(null);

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
      console.error("list_jobs failed", err);
      return [];
    }
  }, []);

  // Список задач перечитывается при каждой смене состояния любой задачи.
  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    listJobs()
      .then((list) => !disposed && setJobs(list))
      .catch((err: unknown) => console.error("list_jobs failed", err));
    onJobState(() => void refreshJobs())
      .then((fn) => (disposed ? fn() : (unlisten = fn)))
      .catch((err: unknown) => console.error("job state listener failed", err));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [refreshJobs]);

  const all = jobs ?? [];
  const unfinished = all.filter((j) => j.status !== "done");
  const finished = all.filter((j) => j.status === "done").sort((a, b) => b.updatedAt - a.updatedAt);
  const clipCount = useOptions((s) => s.clipCount);
  const firstTime = jobs !== null && all.length === 0;

  const showError = (text: string, busyNow: Busy | null = null) => {
    setError(text);
    setBlocking(busyNow);
  };

  /** Перетащили или выбрали файл: сразу задача и обработка с выбранными опциями. */
  const start = async (path: string) => {
    selectSource(path);
    if (!VIDEO_PATH_RE.test(path)) {
      showError(t.import.notVideo(fileName(path), EXTENSIONS_LABEL));
      return;
    }
    setBusy(true);
    setError(null);
    setBlocking(null);
    try {
      const job = await createJob(path, jobOptions(useOptions.getState()));
      try {
        await runPipeline(job.jobId);
      } catch (err) {
        // Не стартовала (идёт обработка или обновление роликов) — пустую задачу убираем.
        await deleteJob(job.jobId).catch(() => undefined);
        throw err;
      }
      openJob(job.jobId);
    } catch (err) {
      await refreshJobs();
      showError(errorText(err), await getBusy().catch(() => null));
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
      await refreshJobs();
      showError(errorText(err), await getBusy().catch(() => null));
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
      showError(t.import.pickFailed(errorText(err)));
    }
  };

  useHotkeys(0, [{ key: "o", ctrl: true, handler: () => !busy && void handlePick() }]);

  return (
    <div className="bg-surface-0 text-fg flex h-full flex-col">
      <header className="flex items-start gap-4 px-8 pt-6">
        <div>
          <h1 className="text-lg font-semibold tracking-tight">{t.app.name}</h1>
          <p className="text-muted text-sm">{t.app.tagline}</p>
        </div>
        <div className="ml-auto">
          <HeaderTools />
        </div>
      </header>

      <main className="flex min-h-0 flex-1 flex-col items-center gap-5 overflow-y-auto px-8 py-6 [overflow-anchor:none] [&>:first-child]:mt-auto [&>:last-child]:mb-auto">
        <DropZone onDrop={handleDrop}>
          <div className="flex flex-col items-center gap-4">
            <svg
              aria-hidden
              viewBox="0 0 24 24"
              className="text-dim size-14"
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
              <p className="text-2xl font-semibold">{t.import.starting}</p>
            ) : (
              <>
                <p className="text-2xl font-semibold">{t.import.drop}</p>
                <p className="text-muted text-sm">{t.import.dropHint(EXTENSIONS_LABEL)}</p>
                <p className="text-dim text-sm">{t.import.or}</p>
                <Button
                  kind="primary"
                  onClick={() => void handlePick()}
                  aria-keyshortcuts="Control+O"
                >
                  {t.import.pick}
                  <span className="ml-1 rounded border border-white/30 px-1 font-mono text-[11px]">
                    Ctrl+O
                  </span>
                </Button>
              </>
            )}
          </div>
        </DropZone>

        <OptionsBar />
        {turbo && (
          <button
            type="button"
            title={t.import.turboBadgeHint}
            onClick={() => openSettings("speech")}
            className="cursor-pointer"
          >
            <Badge tone="accent">{t.import.turboBadge}</Badge>
          </button>
        )}

        {error && (
          <div className="w-full max-w-3xl">
            <Alert
              tone="err"
              action={
                blocking && (
                  <Button
                    size="sm"
                    onClick={() =>
                      blocking.kind === "rerender"
                        ? openClips(blocking.jobId)
                        : openJob(blocking.jobId)
                    }
                  >
                    {t.import.open}
                  </Button>
                )
              }
            >
              {error}
            </Alert>
          </div>
        )}

        {firstTime && (
          <p className="text-muted max-w-3xl text-center text-sm">
            {t.import.empty}{" "}
            {t.import.emptyTime(formatEta(estimateTotal(600, clipCount, [])).replace("~", ""))}{" "}
            {t.import.optionsHint}
          </p>
        )}

        {unfinished.length > 0 && (
          <section className="flex w-full max-w-3xl flex-col gap-2">
            <h2 className="text-dim text-[11px] tracking-wide uppercase">{t.import.unfinished}</h2>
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
          <section className="flex w-full max-w-3xl flex-col gap-2">
            <h2 className="text-dim text-[11px] tracking-wide uppercase">{t.import.finished}</h2>
            <ul className="flex flex-col gap-2">
              {finished.map((job) => (
                <DoneJobCard
                  key={job.jobId}
                  job={job}
                  busy={busy}
                  onOpen={() => openClips(job.jobId)}
                  onDelete={() => void handleDelete(job.jobId)}
                />
              ))}
            </ul>
          </section>
        )}

        {import.meta.env.DEV && <DevPanel sourcePath={sourcePath} />}
      </main>

      <footer className="text-dim px-8 pb-3 text-xs">
        {appVersion && `${t.import.appVersion(appVersion)} · `}
        {hwInfo ? formatHw(hwInfo) : hwError ? t.import.coreError(hwError) : "…"}
      </footer>
    </div>
  );
}
