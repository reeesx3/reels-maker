import { useEffect, useState } from "react";

import { formatDateTime } from "../lib/format";
import { getJobResult, type JobResult, type JobState } from "../lib/ipc";
import { clipsWord, fileName, JOB_STATUS_LABELS, STAGE_LABELS } from "../lib/jobs";

/** Подтверждение удаления сбрасывается через несколько секунд. */
function useConfirm(ms = 5000): [boolean, (v: boolean) => void] {
  const [confirming, setConfirming] = useState(false);
  useEffect(() => {
    if (!confirming) return;
    const t = setTimeout(() => setConfirming(false), ms);
    return () => clearTimeout(t);
  }, [confirming, ms]);
  return [confirming, setConfirming];
}

interface JobCardProps {
  job: JobState;
  busy: boolean;
  onContinue: () => void;
  onOpen: () => void;
  onDelete: () => void;
}

/** Карточка незавершённой задачи на экране Import. */
export function JobCard({ job, busy, onContinue, onOpen, onDelete }: JobCardProps) {
  const [confirming, setConfirming] = useConfirm(4000);
  const running = job.status === "running";

  return (
    <li className="flex items-center gap-4 rounded-2xl border border-zinc-800 bg-zinc-900/60 px-5 py-4">
      <div className="min-w-0 flex-1">
        <p className="truncate font-medium" title={job.sourcePath}>
          {fileName(job.sourcePath)}
        </p>
        <p className="text-sm text-zinc-400">
          {JOB_STATUS_LABELS[job.status]} · {STAGE_LABELS[job.stage]} ·{" "}
          {formatDateTime(job.createdAt)}
        </p>
        {job.status === "error" && job.error && (
          <p className="truncate text-sm text-red-300" title={job.error.message}>
            {job.error.message}
          </p>
        )}
      </div>
      {running ? (
        <button type="button" onClick={onOpen} className="btn-primary">
          Открыть
        </button>
      ) : (
        <>
          <button
            type="button"
            disabled={busy}
            onClick={job.status === "error" ? onOpen : onContinue}
            className="btn-primary disabled:opacity-50"
          >
            {job.status === "error" ? "Открыть" : "Продолжить"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => (confirming ? onDelete() : setConfirming(true))}
            className={
              confirming
                ? "btn bg-red-600 text-white hover:bg-red-500 disabled:opacity-50"
                : "btn-secondary disabled:opacity-50"
            }
          >
            {confirming ? "Точно удалить?" : "Удалить"}
          </button>
        </>
      )}
    </li>
  );
}

interface DoneJobCardProps {
  job: JobState;
  busy: boolean;
  onOpen: () => void;
  onDelete: () => void;
}

/** Карточка готовой задачи: число роликов, «Открыть результаты», «Удалить». */
export function DoneJobCard({ job, busy, onOpen, onDelete }: DoneJobCardProps) {
  const [confirming, setConfirming] = useConfirm(8000);
  const [result, setResult] = useState<JobResult | null>(null);

  useEffect(() => {
    let cancelled = false;
    getJobResult(job.jobId)
      .then((r) => !cancelled && setResult(r))
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [job.jobId, job.updatedAt]);

  const done = result?.items.filter((i) => i.status === "done" && !i.hidden).length ?? null;
  const edited = result?.items.filter((i) => i.edited || i.origin === "user").length ?? 0;
  const exportDir = result?.export?.files.length ? result.export.dir : null;

  return (
    <li className="flex flex-col gap-3 rounded-2xl border border-zinc-800 bg-zinc-900/60 px-5 py-4">
      <div className="flex items-center gap-4">
        <div className="min-w-0 flex-1">
          <p className="truncate font-medium" title={job.sourcePath}>
            {fileName(job.sourcePath)}
          </p>
          <p className="text-sm text-zinc-400">
            {formatDateTime(job.updatedAt)}
            {done !== null && ` · ${done > 0 ? clipsWord(done) : "роликов нет"}`}
            {edited > 0 && ` · правок: ${edited}`}
          </p>
        </div>
        <button type="button" disabled={busy} onClick={onOpen} className="btn-primary">
          Ролики
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => (confirming ? onDelete() : setConfirming(true))}
          className={
            confirming
              ? "btn bg-red-600 text-white hover:bg-red-500 disabled:opacity-50"
              : "btn-secondary disabled:opacity-50"
          }
        >
          {confirming ? "Удалить задачу" : "Удалить"}
        </button>
      </div>
      {confirming && (
        <p className="text-xs text-zinc-400">
          Будут удалены данные задачи в папке программы.{" "}
          {exportDir ? (
            <>
              Скопированные ролики в <span className="break-all text-zinc-300">{exportDir}</span>{" "}
              останутся.
            </>
          ) : (
            "Скопированные ролики останутся."
          )}
        </p>
      )}
    </li>
  );
}
