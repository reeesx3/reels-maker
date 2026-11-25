import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { ApiKeysDialog } from "../components/ApiKeysDialog";
import { ClipEditor } from "../components/editor/ClipEditor";
import { errorText, formatBytes } from "../lib/format";
import {
  exportClips,
  getApiKeys,
  getJobResult,
  onJobState,
  openJobLog,
  openPath,
  previewSrc,
  revealPath,
  runPipeline,
  type JobResult,
  type JobResultItem,
  type Stage,
  type UnlistenFn,
} from "../lib/ipc";
import { anyKeySet, fileName, formatClipLength, PROVIDER_LABELS } from "../lib/jobs";
import { useAppStore } from "../store/app";

/**
 * Экран результатов готовой задачи: папка с роликами, предупреждения (без AI, частичный
 * успех рендера, ошибка копирования) с кнопками исправления, сетка роликов с превью 9:16.
 * Минимально законченный вид; финальный дизайн и правка клипов — этап 9.
 */
export function Results() {
  const jobId = useAppStore((s) => s.jobId);
  const goImport = useAppStore((s) => s.goImport);
  const openJob = useAppStore((s) => s.openJob);

  const [result, setResult] = useState<JobResult | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [keysFor, setKeysFor] = useState<"retry" | "header" | null>(null);
  /** Видео сняты с экрана: перед перезапуском этапа WebView должен отпустить файлы `out/`. */
  const [released, setReleased] = useState(false);
  /** Клип, открытый в редакторе. */
  const [editing, setEditing] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!jobId) return;
    try {
      setResult(await getJobResult(jobId));
      setLoadError(null);
    } catch (err) {
      setLoadError(errorText(err));
    }
  }, [jobId]);

  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    if (jobId) {
      getJobResult(jobId)
        .then((r) => !disposed && setResult(r))
        .catch((err: unknown) => !disposed && setLoadError(errorText(err)));
    }
    onJobState((s) => s.jobId === jobId && void load())
      .then((fn) => (disposed ? fn() : (unlisten = fn)))
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [jobId, load]);

  const act = async (label: string, action: () => Promise<void>) => {
    setBusy(label);
    setActionError(null);
    try {
      await action();
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  /** Перезапуск с этапа: сначала убрать видео (файлы `out/` будут удалены), потом Progress. */
  const rerun = (from: Stage) =>
    act("rerun", async () => {
      if (!jobId) return;
      setReleased(true);
      await new Promise((r) => setTimeout(r, 150));
      try {
        await runPipeline(jobId, from);
      } catch (err) {
        setReleased(false);
        throw err;
      }
      openJob(jobId);
    });

  const retryWithAi = () =>
    act("ai", async () => {
      if (anyKeySet(await getApiKeys())) {
        setBusy(null);
        await rerun("highlights");
      } else {
        setKeysFor("retry");
      }
    });

  const closeKeys = (changed: boolean) => {
    const reason = keysFor;
    setKeysFor(null);
    if (reason === "retry" && changed) {
      void act("ai", async () => {
        if (anyKeySet(await getApiKeys())) {
          setBusy(null);
          await rerun("highlights");
        }
      });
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
  if (!result) {
    return (
      <Shell onBack={goImport}>
        <p className="text-zinc-400">Загрузка…</p>
      </Shell>
    );
  }

  const { job, clips, render, items } = result;
  const exp = result.export;
  const done = items.filter((i) => i.status === "done");
  const failed = items.filter((i) => i.status === "error");
  const usedHeuristic =
    !!clips && (clips.meta.providers.includes("heuristic") || !!clips.meta.fallbackReason);
  const renderWarnings = (render?.warnings ?? []).filter(
    (w) => !w.startsWith("Не удалось сделать"),
  );
  const folder = exp?.dir ?? null;
  const disabled = busy !== null;

  return (
    <Shell
      onBack={goImport}
      right={
        <button
          type="button"
          onClick={() => setKeysFor("header")}
          className="cursor-pointer text-sm text-zinc-400 hover:text-zinc-200"
        >
          Ключи AI
        </button>
      }
    >
      <div className="flex flex-col gap-2">
        <p className="text-sm tracking-wide text-zinc-400 uppercase">Готово</p>
        <h2 className="text-2xl font-semibold break-all">{fileName(job.sourcePath)}</h2>
        {folder && (
          <div className="flex flex-wrap items-center gap-3 rounded-xl bg-zinc-900/60 px-4 py-3">
            <span aria-hidden>📁</span>
            <span className="min-w-0 flex-1 font-mono text-sm break-all text-zinc-300 select-text">
              {folder}
            </span>
            <button
              type="button"
              onClick={() => void act("open", () => openPath(folder))}
              className="btn-primary py-1.5"
            >
              Открыть папку
            </button>
          </div>
        )}
      </div>

      {usedHeuristic && (
        <Warning
          action={
            <button
              type="button"
              disabled={disabled}
              onClick={() => void retryWithAi()}
              className="btn-secondary py-1.5 disabled:opacity-50"
            >
              {busy === "ai" ? "Запуск…" : "Повторить с AI"}
            </button>
          }
        >
          {clips?.meta.fallbackReason ?? "Часть моментов выбрана без AI."}
        </Warning>
      )}
      {render && failed.length > 0 && (
        <Warning
          action={
            <button
              type="button"
              disabled={disabled}
              onClick={() => void rerun("render")}
              className="btn-secondary py-1.5 disabled:opacity-50"
            >
              Повторить рендер
            </button>
          }
        >
          {done.length > 0
            ? `Готово ${done.length} из ${items.length} — ${failed.length} не удалось.`
            : "Не удалось сделать ни одного ролика."}
        </Warning>
      )}
      {renderWarnings.map((w) => (
        <Warning key={w}>{w}</Warning>
      ))}
      {exp?.error && (
        <Warning
          tone="error"
          action={
            <button
              type="button"
              disabled={disabled}
              onClick={() =>
                void act("export", async () => {
                  await exportClips(job.jobId, null);
                  await load();
                })
              }
              className="btn-secondary py-1.5 disabled:opacity-50"
            >
              {busy === "export" ? "Копирую…" : "Скопировать снова"}
            </button>
          }
        >
          {exp.error.message}
        </Warning>
      )}
      {render && !exp && done.length > 0 && (
        <Warning
          action={
            <button
              type="button"
              disabled={disabled}
              onClick={() =>
                void act("export", async () => {
                  await exportClips(job.jobId, null);
                  await load();
                })
              }
              className="btn-secondary py-1.5 disabled:opacity-50"
            >
              {busy === "export" ? "Копирую…" : "Скопировать в папку"}
            </button>
          }
        >
          Ролики ещё не скопированы в папку «Видео».
        </Warning>
      )}
      {actionError && (
        <Warning tone="error">
          <span className="select-text">{actionError}</span>
        </Warning>
      )}

      {!render && (
        <div className="flex flex-col gap-3 rounded-2xl border border-zinc-800 bg-zinc-900/60 p-5">
          <p>
            Ролики этой задачи не найдены: задача создана старой версией программы или её файлы
            повреждены.
          </p>
          <div className="flex flex-wrap gap-3">
            <button
              type="button"
              disabled={disabled}
              onClick={() => void rerun(clips ? "render" : "probe")}
              className="btn-primary disabled:opacity-50"
            >
              {clips ? "Создать ролики заново" : "Обработать заново"}
            </button>
            <button
              type="button"
              onClick={() => void act("log", () => openJobLog(job.jobId))}
              className="btn-secondary"
            >
              Открыть журнал
            </button>
          </div>
        </div>
      )}

      {items.length > 0 && (
        <ul className="grid grid-cols-[repeat(auto-fill,minmax(13rem,1fr))] gap-4">
          {items.map((item) => (
            <ClipCard
              key={`${item.id}-${job.updatedAt}`}
              item={item}
              released={released}
              onError={setActionError}
              onEdit={() => setEditing(item.id)}
            />
          ))}
        </ul>
      )}

      {render && (
        <p className="text-xs text-zinc-500">
          <button
            type="button"
            onClick={() => void act("log", () => openJobLog(job.jobId))}
            className="cursor-pointer underline-offset-2 hover:text-zinc-300 hover:underline"
          >
            Журнал обработки
          </button>
        </p>
      )}

      {editing && (
        <ClipEditor jobId={job.jobId} clipId={editing} onClose={() => setEditing(null)} />
      )}
      {keysFor && (
        <ApiKeysDialog
          onClose={closeKeys}
          intro={
            keysFor === "retry"
              ? "Чтобы выбрать моменты с AI, добавьте ключ Gemini или Groq. Распознавание речи повторять не нужно — после сохранения ключа моменты выберутся заново."
              : undefined
          }
        />
      )}
    </Shell>
  );
}

function ClipCard({
  item,
  released,
  onError,
  onEdit,
}: {
  item: JobResultItem;
  released: boolean;
  onError: (text: string) => void;
  onEdit: () => void;
}) {
  const target = item.exported ?? item.file;

  const run = (action: (p: string) => Promise<void>) =>
    target && action(target).catch((err: unknown) => onError(errorText(err)));

  return (
    <li className="flex flex-col gap-2 rounded-2xl border border-zinc-800 bg-zinc-900/60 p-3">
      {item.status === "done" && item.file && !released ? (
        <Preview file={item.file} />
      ) : (
        <div className="flex aspect-[9/16] w-full flex-col items-center justify-center gap-2 rounded-lg bg-zinc-950 p-4 text-center">
          {item.status === "error" ? (
            <>
              <span className="text-2xl text-red-400">✕</span>
              <span className="text-sm text-red-200">{item.error}</span>
            </>
          ) : (
            <span className="text-sm text-zinc-500">…</span>
          )}
        </div>
      )}
      <div className="flex items-baseline gap-2">
        <span className="font-mono text-sm text-zinc-500">
          {String(item.index).padStart(2, "0")}
        </span>
        <h3 className="min-w-0 flex-1 font-medium break-words">{item.title || "Без названия"}</h3>
      </div>
      {item.hook && <p className="text-sm text-zinc-400">{item.hook}</p>}
      <p className="text-xs text-zinc-500">
        {formatClipLength(item.durationSec ?? item.end - item.start)}
        {item.sizeBytes != null && ` · ${formatBytes(item.sizeBytes)}`} · оценка {item.score} ·{" "}
        {PROVIDER_LABELS[item.provider]}
      </p>
      {item.status === "done" && item.crop === "blur" && (
        <p className="text-xs text-sky-300">Лицо не найдено — размытый фон</p>
      )}
      {item.status === "done" && (
        <div className="mt-auto flex flex-wrap gap-2">
          <button type="button" onClick={onEdit} className="btn-primary flex-1 px-3 py-1.5">
            Править
          </button>
          <button
            type="button"
            onClick={() => void run(openPath)}
            className="btn-secondary flex-1 px-3 py-1.5"
          >
            Открыть
          </button>
          <button
            type="button"
            onClick={() => void run(revealPath)}
            className="btn-secondary flex-1 px-3 py-1.5"
          >
            Показать в папке
          </button>
        </div>
      )}
    </li>
  );
}

/**
 * Превью ролика через asset protocol. `src` задаётся в эффекте, а при размонтировании
 * снимается: WebView2 держит файл открытым, а `out/` удаляется при перезапуске рендера.
 * (Через JSX-атрибут нельзя: двойной монтаж StrictMode оставил бы видео без `src`.)
 */
function Preview({ file }: { file: string }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const v = video.current;
    if (!v) return;
    v.src = previewSrc(file);
    return () => {
      v.pause();
      v.removeAttribute("src");
      v.load();
    };
  }, [file]);
  return (
    <video
      ref={video}
      controls
      preload="metadata"
      className="aspect-[9/16] w-full rounded-lg bg-black"
    />
  );
}

function Warning({
  children,
  action,
  tone = "warn",
}: {
  children: ReactNode;
  action?: ReactNode;
  tone?: "warn" | "error";
}) {
  const colors =
    tone === "error"
      ? "border-red-500/40 bg-red-500/10 text-red-200"
      : "border-amber-500/40 bg-amber-500/10 text-amber-100";
  return (
    <div
      role={tone === "error" ? "alert" : undefined}
      className={`flex flex-wrap items-center gap-3 rounded-xl border px-4 py-3 text-sm ${colors}`}
    >
      <p className="min-w-0 flex-1">{children}</p>
      {action}
    </div>
  );
}

function Shell({
  onBack,
  right,
  children,
}: {
  onBack: () => void;
  right?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="flex h-full flex-col bg-zinc-950 text-zinc-100">
      <header className="flex items-center gap-4 px-8 pt-6">
        <button type="button" onClick={onBack} className="btn-secondary py-1.5">
          ← Новое видео
        </button>
        <h1 className="text-lg font-semibold tracking-tight">Ролики</h1>
        <div className="ml-auto">{right}</div>
      </header>
      <main className="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-8 py-6">
        <div className="flex w-full max-w-5xl flex-col gap-4">{children}</div>
      </main>
    </div>
  );
}
