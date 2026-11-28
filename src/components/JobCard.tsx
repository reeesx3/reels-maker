import { useEffect, useState } from "react";

import { formatDateTime } from "../lib/format";
import { getJobResult, type JobResult, type JobState } from "../lib/ipc";
import { clipsWord, fileName, jobStatusLabel, stageLabel } from "../lib/jobs";
import { t } from "../lib/strings";

/** Подтверждение удаления сбрасывается через несколько секунд. */
function useConfirm(ms = 5000): [boolean, (v: boolean) => void] {
  const [confirming, setConfirming] = useState(false);
  useEffect(() => {
    if (!confirming) return;
    const timer = setTimeout(() => setConfirming(false), ms);
    return () => clearTimeout(timer);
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
          {jobStatusLabel(job.status)} · {stageLabel(job.stage)} · {formatDateTime(job.createdAt)}
        </p>
        {job.status === "error" && job.error && (
          <p className="truncate text-sm text-red-300" title={job.error.message}>
            {job.error.message}
          </p>
        )}
      </div>
      {running ? (
        <button type="button" onClick={onOpen} className="btn-primary">
          {t.jobCard.open}
        </button>
      ) : (
        <>
          <button
            type="button"
            disabled={busy}
            onClick={job.status === "error" ? onOpen : onContinue}
            className="btn-primary disabled:opacity-50"
          >
            {job.status === "error" ? t.jobCard.open : t.jobCard.continue}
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
            {confirming ? t.jobCard.deleteConfirm : t.jobCard.delete}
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
            {done !== null && ` · ${done > 0 ? clipsWord(done) : t.jobCard.noClips}`}
            {edited > 0 && ` · ${t.jobCard.edits(edited)}`}
          </p>
        </div>
        <button type="button" disabled={busy} onClick={onOpen} className="btn-primary">
          {t.jobCard.clips}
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
          {confirming ? t.jobCard.deleteJob : t.jobCard.delete}
        </button>
      </div>
      {confirming && (
        <p className="text-xs text-zinc-400">
          {t.jobCard.deleteText}{" "}
          {exportDir ? (
            <>
              {t.jobCard.copiesStayIn} <span className="break-all text-zinc-300">{exportDir}</span>{" "}
              {t.jobCard.stay}
            </>
          ) : (
            t.jobCard.copiesStay
          )}
        </p>
      )}
    </li>
  );
}
