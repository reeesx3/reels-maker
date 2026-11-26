import { useEffect, useState, type ReactNode } from "react";

import { estimateStage } from "../lib/eta";
import { t } from "../lib/strings";
import { Confirm } from "../ui";

import { FacetrackDev } from "../dev/FacetrackDev";
import { ClipsDev } from "../dev/HighlightsDev";
import { RenderDev } from "../dev/RenderDev";
import { SubtitlesDev } from "../dev/SubtitlesDev";
import { TranscriptDev } from "../dev/WhisperDev";
import { useJob } from "../hooks/useJob";
import { errorText, formatBytes, formatDateTime } from "../lib/format";
import {
  cancelJob,
  createJob,
  importModel,
  jobDir,
  listJobs,
  listModels,
  openJobLog,
  pickModelFile,
  runPipeline,
  type JobState,
  type ModelInfo,
  type ProgressEvent,
  type Stage,
  type StageStatus,
} from "../lib/ipc";
import {
  EXPORT_LABEL,
  fileName,
  formatEta,
  isExporting,
  JOB_STATUS_LABELS,
  restartableStages,
  STAGE_LABELS,
  VISIBLE_STAGES,
} from "../lib/jobs";
import { useAppStore } from "../store/app";

/**
 * Экран прогресса: этапы, копирование в папку, отмена, ошибки с действиями. Когда задача
 * становится `done`, сам переходит на экран результатов. Финальный вид — этап 9.
 */
export function Progress() {
  const jobId = useAppStore((s) => s.jobId);
  const goImport = useAppStore((s) => s.goImport);
  const openJob = useAppStore((s) => s.openJob);
  const openClips = useAppStore((s) => s.openClips);
  const { job, progress, loadError } = useJob(jobId);

  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [restartFrom, setRestartFrom] = useState<Stage | "">("");
  const [dir, setDir] = useState<string | null>(null);
  const [confirmCancel, setConfirmCancel] = useState(false);
  /** Прошлые задачи — для оценки времени ожидающих этапов. */
  const [history, setHistory] = useState<JobState[]>([]);

  useEffect(() => {
    let alive = true;
    listJobs()
      .then((l) => alive && setHistory(l))
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, []);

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

  // Готово — сразу к роликам.
  useEffect(() => {
    if (job?.status === "done") openClips(job.jobId);
  }, [job?.status, job?.jobId, openClips]);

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
  const exporting = isExporting(job);
  const code = job.status === "error" ? job.error?.code : undefined;
  const modelError = code === "model_download" || code === "model_corrupt";
  const restartable = restartableStages(job);

  // Оценка: у идущего этапа — ETA события, у ожидающих — по прошлым задачам.
  const duration = job.sourceDurationSec ?? 600;
  const others = history.filter((h) => h.jobId !== job.jobId);
  const est = (st: Stage | "export") => estimateStage(st, duration, job.options.clipCount, others);
  const pendingStages = VISIBLE_STAGES.filter((st) => job.stages[st] === "pending");
  const current = VISIBLE_STAGES.find((st) => job.stages[st] === "running");
  const currentLeft =
    current && progress?.stage === current && progress.etaSec != null
      ? progress.etaSec
      : current
        ? est(current) * (1 - (progress?.stage === current ? progress.pct / 100 : 0))
        : 0;
  const totalLeft =
    running && !exporting
      ? currentLeft + pendingStages.reduce((a, st) => a + est(st), 0) + est("export")
      : null;
  const cancelStage = current ?? job.stage;

  /** Исходник изменился: та же задача не запустится — новая из того же файла. */
  const recreate = async () => {
    const fresh = await createJob(job.sourcePath, job.options);
    await runPipeline(fresh.jobId);
    openJob(fresh.jobId);
  };

  return (
    <Shell onBack={goImport}>
      <div className="flex flex-col gap-1">
        <p className="text-sm tracking-wide text-zinc-400 uppercase">
          {exporting ? EXPORT_LABEL : JOB_STATUS_LABELS[job.status]}
          {totalLeft != null && totalLeft > 1 && (
            <span className="normal-case"> · {t.progress.totalLeft(formatEta(totalLeft))}</span>
          )}
        </p>
        <h2 className="text-2xl font-semibold break-words">{fileName(job.sourcePath)}</h2>
        <p className="text-xs text-zinc-500">{t.progress.created(formatDateTime(job.createdAt))}</p>
      </div>

      <ol className="flex flex-col gap-1 rounded-2xl border border-zinc-800 bg-zinc-900/60 p-3">
        {VISIBLE_STAGES.map((stage) => {
          const status = job.stages[stage];
          const live =
            progress && progress.stage === stage && status === "running" ? progress : null;
          return (
            <StageRow
              key={stage}
              label={STAGE_LABELS[stage]}
              status={status}
              live={live}
              note={
                status === "pending" && running
                  ? t.progress.approx(formatEta(est(stage)))
                  : status === "done" && job.stageMs?.[stage] != null
                    ? formatSec((job.stageMs[stage] ?? 0) / 1000)
                    : null
              }
            />
          );
        })}
        <StageRow
          label={EXPORT_LABEL}
          status={exporting ? "running" : job.status === "done" ? "done" : "pending"}
          live={exporting && progress?.stage === "export" ? progress : null}
          note={running && !exporting ? t.progress.approx(formatEta(est("export"))) : null}
        />
      </ol>

      {job.status === "error" && job.error && (
        <div
          role="alert"
          className="flex flex-col gap-3 rounded-xl border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-200"
        >
          <p className="select-text">
            <span className="text-red-300">{STAGE_LABELS[job.error.stage]}:</span>{" "}
            {job.error.message}
          </p>
          <div className="flex flex-wrap gap-3">
            {code === "source_changed" ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => void act(recreate)}
                className="btn-primary disabled:opacity-50"
              >
                Создать задачу заново
              </button>
            ) : (
              !modelError && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void act(() => runPipeline(job.jobId))}
                  className="btn-primary disabled:opacity-50"
                >
                  Повторить
                </button>
              )
            )}
            <button
              type="button"
              onClick={() => void act(() => openJobLog(job.jobId))}
              className="btn-secondary"
            >
              Открыть журнал
            </button>
            <button type="button" onClick={goImport} className="btn-secondary">
              Новое видео
            </button>
          </div>
        </div>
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

      {running && !exporting && (
        <p className="rounded-xl border border-sky-500/30 bg-sky-500/10 px-4 py-2.5 text-sm text-sky-100">
          {t.progress.minimize}
        </p>
      )}

      <div className="flex flex-wrap items-center gap-3">
        {running ? (
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              exporting ? void act(() => cancelJob(job.jobId)) : setConfirmCancel(true)
            }
            className="btn-secondary disabled:opacity-50"
          >
            {busy ? t.progress.cancelling : exporting ? t.progress.stopCopy : t.progress.cancel}
          </button>
        ) : (
          <>
            {(job.status === "cancelled" ||
              job.status === "interrupted" ||
              job.status === "idle") && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void act(() => runPipeline(job.jobId))}
                className="btn-primary disabled:opacity-50"
              >
                {job.status === "idle" ? t.progress.start : t.progress.continue}
              </button>
            )}
            {import.meta.env.DEV && (
              <div className="flex items-center gap-2">
                <select
                  value={restartFrom}
                  onChange={(e) => setRestartFrom(e.target.value as Stage | "")}
                  aria-label="Этап для повтора"
                  className="rounded-xl border border-zinc-700 bg-zinc-900 px-3 py-2.5 text-sm"
                >
                  <option value="">dev: повторить с этапа…</option>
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
            )}
          </>
        )}
      </div>

      {confirmCancel && (
        <Confirm
          title={t.progress.cancelTitle}
          text={t.progress.cancelText(STAGE_LABELS[cancelStage])}
          confirm={t.progress.cancelYes}
          cancel={t.progress.cancelNo}
          danger
          onAnswer={(ok) => {
            setConfirmCancel(false);
            if (ok) void act(() => cancelJob(job.jobId));
          }}
        />
      )}

      {import.meta.env.DEV && dir && (
        <p className="font-mono text-xs break-all text-amber-300/80 select-text">dev: {dir}</p>
      )}
      {import.meta.env.DEV && job.stages.transcribe === "done" && (
        <TranscriptDev key={`transcript-${job.updatedAt}`} jobId={job.jobId} />
      )}
      {import.meta.env.DEV && job.stages.highlights === "done" && (
        <ClipsDev key={`clips-${job.updatedAt}`} jobId={job.jobId} />
      )}
      {import.meta.env.DEV && job.stages.facetrack === "done" && (
        <FacetrackDev key={`facetrack-${job.updatedAt}`} jobId={job.jobId} running={running} />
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

/** 0,3 с / 2 мин 9 с. */
function formatSec(s: number): string {
  if (s < 10) return `${s.toFixed(1).replace(".", ",")} с`;
  return formatEta(s).replace("~", "");
}

function StageRow({
  label,
  status,
  live,
  note,
}: {
  label: string;
  status: StageStatus;
  live: ProgressEvent | null;
  /** Справа у ожидающего (≈ оценка) или готового (сколько шёл) этапа. */
  note?: string | null;
}) {
  return (
    <li className="rounded-xl px-3 py-2">
      <div className="flex items-center gap-3">
        <StageIcon status={status} />
        <span className={status === "pending" ? "text-zinc-500" : "text-zinc-100"}>{label}</span>
        {status !== "running" && note && (
          <span className="ml-auto font-mono text-xs text-zinc-500 tabular-nums">{note}</span>
        )}
        {status === "running" && (
          <span className="ml-auto font-mono text-sm text-zinc-300 tabular-nums">
            {Math.floor(live?.pct ?? 0)} %
            {live?.etaSec != null && (
              <span className="text-zinc-500">
                {" "}
                · {t.progress.remaining(formatEta(live.etaSec))}
              </span>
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
          {t.app.back}
        </button>
        <h1 className="text-lg font-semibold tracking-tight">{t.progress.title}</h1>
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
