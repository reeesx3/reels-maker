import { useEffect, useState } from "react";

import { errorText } from "../lib/format";
import {
  getJob,
  onJobState,
  onProgress,
  type JobState,
  type ProgressEvent,
  type UnlistenFn,
} from "../lib/ipc";

interface JobView {
  job: JobState | null;
  /** Последнее событие прогресса этой задачи. */
  progress: ProgressEvent | null;
  /** Не удалось прочитать задачу (`get_job`). */
  loadError: string | null;
}

type Keyed = JobView & { jobId: string | null };

const EMPTY: JobView = { job: null, progress: null, loadError: null };

/** Из двух снимков состояния — более свежий. */
const newer = (a: JobState | null, b: JobState): JobState =>
  a && a.updatedAt > b.updatedAt ? a : b;

/**
 * Состояние задачи: подписка на `job://state` и `job://progress` (с отпиской) и начальное
 * чтение через `get_job` — оно же восстанавливает экран после перезагрузки WebView.
 */
export function useJob(jobId: string | null): JobView {
  const [view, setView] = useState<Keyed>({ jobId: null, ...EMPTY });

  useEffect(() => {
    if (!jobId) return;
    let disposed = false;
    const unlisteners: UnlistenFn[] = [];
    const keep = (p: Promise<UnlistenFn>) =>
      p
        .then((fn) => (disposed ? fn() : unlisteners.push(fn)))
        .catch((err: unknown) => console.error("Не удалось подписаться на события задачи", err));
    // Данные другой (прошлой) задачи отбрасываются.
    const update = (fn: (v: JobView) => Partial<JobView>) =>
      setView((v) => {
        const base: Keyed = v.jobId === jobId ? v : { jobId, ...EMPTY };
        return { ...base, ...fn(base) };
      });

    // Сначала подписка, потом чтение: событие между ними не потеряется, а из двух
    // снимков берётся более свежий.
    keep(
      onJobState((state) => {
        if (state.jobId === jobId) update((v) => ({ job: newer(v.job, state) }));
      }),
    );
    keep(
      onProgress((event) => {
        if (event.jobId === jobId) update(() => ({ progress: event }));
      }),
    );
    getJob(jobId)
      .then((state) => !disposed && update((v) => ({ job: newer(v.job, state) })))
      .catch((err: unknown) => !disposed && update(() => ({ loadError: errorText(err) })));

    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, [jobId]);

  return view.jobId === jobId ? view : EMPTY;
}
