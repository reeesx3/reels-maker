import { useEffect, useState, type ReactNode } from "react";

import { ClipsDev } from "../dev/HighlightsDev";
import { RenderDev } from "../dev/RenderDev";
import { SubtitlesDev } from "../dev/SubtitlesDev";
import { TranscriptDev } from "../dev/WhisperDev";
import { useJob } from "../hooks/useJob";
import { errorText, formatBytes, formatDateTime } from "../lib/format";
import {
  cancelJob,
  importModel,
  jobDir,
  listModels,
  pickModelFile,
  runPipeline,
  STAGES,
  type JobState,
  type ModelInfo,
  type Stage,
  type StageStatus,
} from "../lib/ipc";
import {
  fileName,
  formatEta,
  JOB_STATUS_LABELS,
  restartableStages,
  STAGE_LABELS,
} from "../lib/jobs";
import { useAppStore } from "../store/app";

/** Временный экран прогресса (этап 2): этапы, полоса текущего, отмена и повтор. */
export function Progress() {
  const jobId = useAppStore((s) => s.jobId);
  const goImport = useAppStore((s) => s.goImport);
  const { job, progress, loadError } = useJob(jobId);

  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [restartFrom, setRestartFrom] = useState<Stage | "">("");
  const [dir, setDir] = useState<string | null>(null);

  useEffect(() => {
    if (!import.meta.env.DEV || !jobId) return;
    let cancelled = false;
    jobDir(jobId)
      .then((d) => !cancelled && setDir(d))
      .catch(() => !cancelled && setDir(null));
    return () => {
      cancelled = true;
    };
  }, [jobId]);

  const act = async (action: () => Promise<void>) => {
    setBusy(true);
    setActionError(null);
    try {
      await action();
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  if (!jobId || loadError) {
    return (
      <Shell onBack={goImport}>
        <p role="alert" className="text-red-200">
          {loadError ?? "Задача не выбрана"}
        </p>
      </Shell>
    );
  }
  if (!job) {
    return (
      <Shell onBack={goImport}>
        <p className="text-zinc-400">Загрузка…</p>
      </Shell>
    );
  }

  const running = job.status === "running";
  const modelError =
    job.status === "error" &&
    (job.error?.code === "model_download" || job.error?.code === "model_corrupt");
  const restartable = restartableStages(job);
  const current =
    progress && progress.stage === job.stage && job.stages[job.stage] === "running"
      ? progress
      : null;

  return (
    <Shell onBack={goImport}>
      <div className="flex flex-col gap-1">
        <p className="text-sm tracking-wide text-zinc-400 uppercase">
          {JOB_STATUS_LABELS[job.status]}
        </p>
        <h2 className="text-2xl font-semibold break-all">{fileName(job.sourcePath)}</h2>
        <p className="text-xs text-zinc-500">Создана {formatDateTime(job.createdAt)}</p>
      </div>

      <ol className="flex flex-col gap-1 rounded-2xl border border-zinc-800 bg-zinc-900/60 p-3">
        {STAGES.map((stage) => {
          const status = job.stages[stage];
          const live = current && stage === job.stage ? current : null;
          return (
            <li key={stage} className="rounded-xl px-3 py-2">
              <div className="flex items-center gap-3">
                <StageIcon status={status} />
                <span className={status === "pending" ? "text-zinc-500" : "text-zinc-100"}>
                  {STAGE_LABELS[stage]}
                </span>
                {status === "running" && (
                  <span className="ml-auto font-mono text-sm text-zinc-300 tabular-nums">
                    {Math.floor(live?.pct ?? 0)} %
                    {live?.etaSec != null && (
                      <span className="text-zinc-500"> · осталось {formatEta(live.etaSec)}</span>
                    )}
                  </span>
                )}
              </div>
              {status === "running" && (
                <div className="mt-2 ml-8 flex flex-col gap-1">
                  <div className="h-2 overflow-hidden rounded-full bg-zinc-800">
                    <div
                      className="h-full rounded-full bg-violet-500 transition-[width] duration-200"
                      style={{ width: `${live?.pct ?? 0}%` }}
                    />
                  </div>
                  {live?.message && <p className="text-xs text-zinc-400">{live.message}</p>}
                </div>
              )}
            </li>
          );
        })}
      </ol>

      {job.status === "error" && job.error && (
        <p
          role="alert"
          className="rounded-xl border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-200 select-text"
        >
          {STAGE_LABELS[job.error.stage]}: {job.error.message}
        </p>
      )}
      {modelError && (
        <ModelErrorActions
          job={job}
          busy={busy}
          act={(action) => void act(action)}
          busyLabel={busy ? "Проверка файла модели…" : null}
        />
      )}
      {actionError && (
        <p
          role="alert"
          className="rounded-xl border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-200 select-text"
        >
          {actionError}
        </p>
      )}

      <div className="flex flex-wrap items-center gap-3">
        {running ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => void act(() => cancelJob(job.jobId))}
            className="btn-secondary disabled:opacity-50"
          >
            {busy ? "Отмена…" : "Отменить"}
          </button>
        ) : (
          <>
            {job.status !== "done" && !modelError && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void act(() => runPipeline(job.jobId))}
                className="btn-primary disabled:opacity-50"
              >
                {job.status === "idle" ? "Начать" : "Продолжить"}
              </button>
            )}
            <div className="flex items-center gap-2">
              <select
                value={restartFrom}
                onChange={(e) => setRestartFrom(e.target.value as Stage | "")}
                aria-label="Этап для повтора"
                className="rounded-xl border border-zinc-700 bg-zinc-900 px-3 py-2.5 text-sm"
              >
                <option value="">Повторить с этапа…</option>
                {restartable.map((s) => (
                  <option key={s} value={s}>
                    {STAGE_LABELS[s]}
                  </option>
                ))}
              </select>
              <button
                type="button"
                disabled={busy || !restartFrom}
                onClick={() => restartFrom && void act(() => runPipeline(job.jobId, restartFrom))}
                className="btn-secondary disabled:opacity-50"
              >
                Повторить
              </button>
            </div>
          </>
        )}
      </div>

      {import.meta.env.DEV && dir && (
        <p className="font-mono text-xs break-all text-amber-300/80 select-text">dev: {dir}</p>
      )}
      {import.meta.env.DEV && job.stages.transcribe === "done" && (
        <TranscriptDev key={job.updatedAt} jobId={job.jobId} />
      )}
      {import.meta.env.DEV && job.stages.highlights === "done" && (
        <ClipsDev key={job.updatedAt} jobId={job.jobId} />
      )}
      {import.meta.env.DEV && job.stages.highlights === "done" && (
        <SubtitlesDev
          key={`subs-${job.updatedAt}`}
          jobId={job.jobId}
          jobStyle={job.options.subtitleStyle}
          running={running}
        />
      )}
      {import.meta.env.DEV && job.stages.subtitles === "done" && (
        <RenderDev
          key={`render-${job.updatedAt}`}
          jobId={job.jobId}
          rendered={job.stages.render === "done"}
          running={running}
        />
      )}
    </Shell>
  );
}

/**
 * Модель не скачалась или скачалась битой: «Повторить» и «Указать файл модели…»
 * (проверка размера и SHA256, копирование в папку моделей, распознавание заново).
 */
function ModelErrorActions({
  job,
  busy,
  act,
  busyLabel,
}: {
  job: JobState;
  busy: boolean;
  act: (action: () => Promise<void>) => void;
  busyLabel: string | null;
}) {
  const [model, setModel] = useState<ModelInfo | null>(null);

  useEffect(() => {
    let cancelled = false;
    listModels()
      .then((list) => !cancelled && setModel(list.find((m) => m.recommended) ?? null))
      .catch(() => !cancelled && setModel(null));
    return () => {
      cancelled = true;
    };
  }, []);

  const importAndRetry = async () => {
    if (!model) return;
    const path = await pickModelFile();
    if (!path) return;
    await importModel(model.id, path);
    await runPipeline(job.jobId, "transcribe");
  };

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap gap-3">
        <button
          type="button"
          disabled={busy}
          onClick={() => act(() => runPipeline(job.jobId, "transcribe"))}
          className="btn-primary disabled:opacity-50"
        >
          Повторить
        </button>
        <button
          type="button"
          disabled={busy || !model}
          onClick={() => act(importAndRetry)}
          className="btn-secondary disabled:opacity-50"
        >
          {busyLabel ?? "Указать файл модели…"}
        </button>
      </div>
      {model && (
        <p className="text-xs text-zinc-400">
          Нужен файл <span className="font-mono text-zinc-300">{model.file}</span> (
          {formatBytes(model.sizeBytes)}) из репозитория ggerganov/whisper.cpp на Hugging Face. Его
          можно скачать на другом компьютере и указать здесь — файл будет проверен.
        </p>
      )}
    </div>
  );
}

function Shell({ onBack, children }: { onBack: () => void; children: ReactNode }) {
  return (
    <div className="flex h-full flex-col bg-zinc-950 text-zinc-100">
      <header className="flex items-center gap-4 px-8 pt-6">
        <button type="button" onClick={onBack} className="btn-secondary py-1.5">
          ← Назад
        </button>
        <h1 className="text-lg font-semibold tracking-tight">Обработка</h1>
      </header>
      <main className="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-8 py-6">
        <div className="flex w-full max-w-3xl flex-col gap-5">{children}</div>
      </main>
    </div>
  );
}

const ICONS: Record<StageStatus, { label: string; className: string; glyph: string }> = {
  pending: { label: "ожидает", className: "border-zinc-700 text-zinc-600", glyph: "" },
  running: {
    label: "выполняется",
    className: "border-violet-400 border-t-transparent animate-spin",
    glyph: "",
  },
  done: {
    label: "готово",
    className: "border-emerald-500 bg-emerald-500 text-zinc-950",
    glyph: "✓",
  },
  error: { label: "ошибка", className: "border-red-500 bg-red-500 text-zinc-950", glyph: "✕" },
};

function StageIcon({ status }: { status: StageStatus }) {
  const icon = ICONS[status];
  return (
    <span
      role="img"
      aria-label={icon.label}
      className={`flex size-5 shrink-0 items-center justify-center rounded-full border-2 text-xs font-bold ${icon.className}`}
    >
      {icon.glyph}
    </span>
  );
}
