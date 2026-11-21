import { useEffect, useState } from "react";

import { formatDateTime } from "../lib/format";
import type { JobState } from "../lib/ipc";
import { fileName, JOB_STATUS_LABELS, STAGE_LABELS } from "../lib/jobs";

interface JobCardProps {
  job: JobState;
  busy: boolean;
  onContinue: () => void;
  onOpen: () => void;
  onDelete: () => void;
}

/** Карточка незавершённой задачи на экране Import. */
export function JobCard({ job, busy, onContinue, onOpen, onDelete }: JobCardProps) {
  const [confirming, setConfirming] = useState(false);
  const running = job.status === "running";

  // Подтверждение удаления сбрасывается через несколько секунд.
  useEffect(() => {
    if (!confirming) return;
    const t = setTimeout(() => setConfirming(false), 4000);
    return () => clearTimeout(t);
  }, [confirming]);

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
            onClick={onContinue}
            className="btn-primary disabled:opacity-50"
          >
            Продолжить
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
