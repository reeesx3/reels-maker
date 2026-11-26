import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { ApiKeysDialog } from "../components/ApiKeysDialog";
import { cardState } from "../components/clips/cardState";
import { ClipCard } from "../components/clips/ClipCard";
import { StyleSample } from "../components/common";
import { ClipEditor } from "../components/editor/ClipEditor";
import { TranscriptPanel } from "../components/editor/TranscriptPanel";
import { useHotkeys } from "../hooks/useHotkeys";
import { errorText } from "../lib/format";
import {
  cancelRerender,
  exportClips,
  getApiKeys,
  getBusy,
  getJobResult,
  onClipProgress,
  onJobState,
  openJobLog,
  openPath,
  rerenderClips,
  runPipeline,
  setClipHidden,
  setStyleForAll,
  updateClip,
  type Busy,
  type JobResult,
  type Stage,
  type SubtitleChoice,
  type UnlistenFn,
} from "../lib/ipc";
import { anyKeySet, fileName } from "../lib/jobs";
import { t } from "../lib/strings";
import { styleName, useStyles } from "../lib/styles";
import { useAppStore } from "../store/app";
import { toast } from "../store/toasts";
import { Alert, Button, Confirm, EmptyState, Kbd, Menu } from "../ui";

const FINISHED = ["done", "error", "cancelled"];

/**
 * Экран «Ролики»: папка с роликами, предупреждения с кнопками исправления, сетка карточек
 * 9:16 (заголовок на месте, правка, скрытие), «Стиль для всех», «Добавить клип». Правка —
 * редактор поверх сетки; «Применить» перерендеривает только этот ролик, копия в папке
 * обновляется сама.
 */
export function Clips() {
  const jobId = useAppStore((s) => s.jobId);
  const goImport = useAppStore((s) => s.goImport);
  const openJob = useAppStore((s) => s.openJob);
  const setHelp = useAppStore((s) => s.setHelp);

  const [result, setResult] = useState<JobResult | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [busyNow, setBusyNow] = useState<Busy | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [keysFor, setKeysFor] = useState<"retry" | "header" | null>(null);
  /** Видео сняты с экрана: перед перезапуском этапа WebView должен отпустить файлы `out/`. */
  const [released, setReleased] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [showHidden, setShowHidden] = useState(false);
  const [ask, setAsk] = useState<{
    title: string;
    text: string;
    confirm: string;
    run: () => void;
  } | null>(null);
  const grid = useRef<HTMLUListElement>(null);
  const styles = useStyles();

  const load = useCallback(async () => {
    if (!jobId) return;
    try {
      const [r, b] = await Promise.all([getJobResult(jobId), getBusy()]);
      setResult(r);
      setBusyNow(b);
      setLoadError(null);
    } catch (err) {
      setLoadError(errorText(err));
    }
  }, [jobId]);

  useEffect(() => {
    let disposed = false;
    const offs: UnlistenFn[] = [];
    const keep = (p: Promise<UnlistenFn>) =>
      p.then((fn) => (disposed ? fn() : offs.push(fn))).catch(() => undefined);
    if (jobId) {
      Promise.all([getJobResult(jobId), getBusy()])
        .then(([r, b]) => {
          if (disposed) return;
          setResult(r);
          setBusyNow(b);
        })
        .catch((err: unknown) => !disposed && setLoadError(errorText(err)));
    }
    keep(onJobState(() => void load()));
    keep(
      onClipProgress((e) => {
        if (e.jobId !== jobId) return;
        setResult(
          (r) =>
            r && {
              ...r,
              items: r.items.map((i) => (i.id === e.clipId ? { ...i, rerender: e } : i)),
            },
        );
        if (FINISHED.includes(e.phase) || e.phase === "queued") void load();
        if (e.phase === "done" && e.warning) toast({ text: e.warning });
      }),
    );
    return () => {
      disposed = true;
      offs.forEach((f) => f());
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

  const rerender = (ids: string[]) =>
    act("rerender", async () => {
      if (!jobId || ids.length === 0) return;
      await rerenderClips(jobId, ids);
      await load();
    });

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
        const items = result?.items ?? [];
        const edited = items.filter((i) => i.origin === "ai" && (i.edited || i.hidden)).length;
        const own = items.filter((i) => i.origin === "user").length;
        if (edited + own > 0) {
          setAsk({
            title: t.clips.retryAiTitle,
            text: t.clips.retryAiText(edited, own),
            confirm: t.clips.retryAiYes,
            run: () => void rerun("highlights"),
          });
        } else {
          await rerun("highlights");
        }
      } else {
        setKeysFor("retry");
      }
    });

  const closeKeys = (changed: boolean) => {
    const reason = keysFor;
    setKeysFor(null);
    if (reason === "retry" && changed) void retryWithAi();
  };

  const hide = (id: string, title: string) =>
    act("hide", async () => {
      if (!jobId) return;
      await setClipHidden(jobId, id, true);
      await load();
      toast({
        text: t.clips.hiddenToast(title),
        action: { label: t.clips.restore, run: () => void restore(id) },
      });
    });

  const restore = (id: string) =>
    act("restore", async () => {
      if (!jobId) return;
      await setClipHidden(jobId, id, false);
      await load();
    });

  const styleForAll = (style: SubtitleChoice) => {
    const items = result?.items.filter((i) => !i.hidden) ?? [];
    const n = items.filter((i) => i.style !== style).length;
    if (n === 0) {
      toast({ text: t.clips.styleAllNothing });
      return;
    }
    setAsk({
      title: t.clips.styleAllTitle(styleName(style)),
      text: t.clips.styleAllText(n),
      confirm: t.clips.styleAll,
      run: () =>
        void act("style", async () => {
          if (!jobId) return;
          const ids = await setStyleForAll(jobId, style);
          await rerenderClips(jobId, ids);
          await load();
        }),
    });
  };

  // Клавиатура: стрелки по сетке, Enter — править, Пробел — пуск/пауза, Delete — скрыть.
  const items = result?.items ?? [];
  const visible = items.filter((i) => !i.hidden);
  const hiddenItems = items.filter((i) => i.hidden);
  const canEdit = !!result?.clips && !result.sourceProblem;
  const moveSel = (dx: number, dy: number) => {
    const list = visible;
    if (!list.length) return;
    const i = Math.max(
      0,
      list.findIndex((x) => x.id === selected),
    );
    const cards = grid.current?.querySelectorAll<HTMLElement>("[data-clip]");
    const top = cards?.[0]?.offsetTop;
    const cols = cards ? Array.from(cards).filter((c) => c.offsetTop === top).length || 1 : 1;
    const n = Math.min(list.length - 1, Math.max(0, i + dx + dy * cols));
    const next = list[n];
    if (next) {
      setSelected(next.id);
      grid.current
        ?.querySelector(`[data-clip="${next.id}"]`)
        ?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }
  };
  const sel = visible.find((i) => i.id === selected) ?? null;
  useHotkeys(
    0,
    [
      { key: "ArrowRight", handler: () => moveSel(1, 0) },
      { key: "ArrowLeft", handler: () => moveSel(-1, 0) },
      { key: "ArrowDown", handler: () => moveSel(0, 1) },
      { key: "ArrowUp", handler: () => moveSel(0, -1) },
      {
        key: "Enter",
        handler: () => sel && canEdit && cardState(sel).kind !== "updating" && setEditing(sel.id),
      },
      {
        key: " ",
        handler: () => {
          const v =
            sel && document.querySelector<HTMLVideoElement>(`[data-card-video="${sel.id}"]`);
          if (v) void (v.paused ? v.play() : v.pause());
        },
      },
      { key: "Delete", handler: () => sel && void hide(sel.id, sel.title) },
    ],
    !editing && !adding && !ask,
  );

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
        <p className="text-muted">{t.app.loading}</p>
      </Shell>
    );
  }

  const { job, clips, render } = result;
  const exp = result.export;
  const done = items.filter((i) => i.status === "done");
  const failed = items.filter((i) => i.status === "error" && i.rev <= i.renderedRev);
  const usedHeuristic =
    !!clips && (clips.meta.providers.includes("heuristic") || !!clips.meta.fallbackReason);
  const renderWarnings = (render?.warnings ?? []).filter(
    (w) => !w.startsWith("Не удалось сделать"),
  );
  const folder = exp?.dir ?? null;
  const disabled = busy !== null;
  const updating = items.filter((i) => cardState(i).kind === "updating").length;
  const otherBusy = busyNow && busyNow.jobId !== job.jobId ? busyNow : null;

  return (
    <Shell
      onBack={goImport}
      subtitle={fileName(job.sourcePath)}
      right={
        <>
          <Button kind="ghost" size="sm" onClick={() => setKeysFor("header")}>
            {t.app.keys}
          </Button>
          <Button kind="ghost" size="sm" aria-label={t.app.hotkeys} onClick={() => setHelp(true)}>
            <Kbd>?</Kbd>
          </Button>
        </>
      }
    >
      <div className="bg-surface-1 flex flex-wrap items-center gap-2 rounded-xl px-3 py-2">
        <span aria-hidden>📁</span>
        <span
          className="text-muted min-w-0 flex-1 truncate font-mono text-xs select-text"
          title={folder ?? undefined}
        >
          {folder ?? "—"}
        </span>
        {folder && (
          <Button size="sm" kind="primary" onClick={() => void act("open", () => openPath(folder))}>
            {t.clips.openFolder}
          </Button>
        )}
        {render && done.length > 0 && (
          <Button
            size="sm"
            disabled={disabled}
            onClick={() =>
              void act("export", async () => {
                await exportClips(job.jobId, null);
                await load();
              })
            }
          >
            {busy === "export" ? t.clips.copying : t.clips.copyAgain}
          </Button>
        )}
        {canEdit && render && (
          <Menu
            label={t.clips.styleAll}
            trigger={`${t.clips.styleAll} ▾`}
            items={styles.map((s) => ({
              label: <StyleSample style={s} />,
              onSelect: () => styleForAll(s.id),
            }))}
          />
        )}
        {canEdit && (
          <Button size="sm" onClick={() => setAdding(true)}>
            {t.clips.addClip}
          </Button>
        )}
      </div>

      {result.sourceProblem && (
        <Alert tone="err">{t.clips.sourceProblem(result.sourceProblem)}</Alert>
      )}
      {otherBusy?.kind === "pipeline" && (
        <Alert tone="info">{t.clips.busyOther(otherBusy.fileName)}</Alert>
      )}
      {updating > 0 && (
        <Alert
          tone="info"
          action={
            <Button size="sm" onClick={() => void cancelRerender(job.jobId, null)}>
              {t.clips.cancelAll}
            </Button>
          }
        >
          {t.clips.updating(updating)}
        </Alert>
      )}
      {usedHeuristic && (
        <Alert
          action={
            <Button size="sm" disabled={disabled} onClick={() => void retryWithAi()}>
              {busy === "ai" ? "Запуск…" : t.clips.noAi}
            </Button>
          }
        >
          {clips?.meta.fallbackReason ?? "Часть моментов выбрана без AI."}
        </Alert>
      )}
      {render && failed.length > 0 && (
        <Alert
          action={
            <Button size="sm" disabled={disabled} onClick={() => void rerun("render")}>
              {t.clips.retryRender}
            </Button>
          }
        >
          {done.length > 0 ? t.clips.partial(done.length, items.length) : t.clips.noneDone}
        </Alert>
      )}
      {renderWarnings.map((w) => (
        <Alert key={w}>{w}</Alert>
      ))}
      {exp?.error && (
        <Alert
          tone="err"
          action={
            <Button
              size="sm"
              disabled={disabled}
              onClick={() =>
                void act("export", async () => {
                  await exportClips(job.jobId, null);
                  await load();
                })
              }
            >
              {busy === "export" ? t.clips.copying : t.clips.copyAgain}
            </Button>
          }
        >
          {exp.error.message}
        </Alert>
      )}
      {render && !exp && done.length > 0 && (
        <Alert
          action={
            <Button
              size="sm"
              disabled={disabled}
              onClick={() =>
                void act("export", async () => {
                  await exportClips(job.jobId, null);
                  await load();
                })
              }
            >
              {busy === "export" ? t.clips.copying : t.clips.copyToFolder}
            </Button>
          }
        >
          {t.clips.notCopied}
        </Alert>
      )}
      {actionError && <Alert tone="err">{actionError}</Alert>}

      {!render && (
        <div className="border-line bg-surface-1 flex flex-col gap-3 rounded-2xl border p-5">
          <p>{t.clips.noRender}</p>
          <div className="flex flex-wrap gap-3">
            <Button
              kind="primary"
              disabled={disabled}
              onClick={() => void rerun(clips ? "render" : "probe")}
            >
              {clips ? t.clips.remake : t.clips.reprocess}
            </Button>
            <Button onClick={() => void act("log", () => openJobLog(job.jobId))}>
              {t.app.openLog}
            </Button>
          </div>
        </div>
      )}

      {render && visible.length === 0 && hiddenItems.length > 0 && (
        <EmptyState
          icon="🙈"
          title={t.clips.allHidden}
          text={t.clips.allHiddenText(hiddenItems.length)}
          actions={
            <>
              <Button kind="primary" onClick={() => setShowHidden(true)}>
                {t.clips.showHidden}
              </Button>
              {canEdit && <Button onClick={() => setAdding(true)}>{t.clips.addClip}</Button>}
            </>
          }
        />
      )}

      {visible.length > 0 && (
        <ul
          ref={grid}
          aria-label={t.clips.title}
          className="grid grid-cols-[repeat(auto-fill,minmax(12.5rem,1fr))] gap-4"
        >
          {visible.map((item) => (
            <ClipCard
              key={item.id}
              item={item}
              selected={item.id === selected}
              canEdit={canEdit}
              released={released}
              onSelect={() => setSelected(item.id)}
              onEdit={() => setEditing(item.id)}
              onHide={() => void hide(item.id, item.title)}
              onRestore={() => void restore(item.id)}
              onApply={() => void rerender([item.id])}
              onCancel={() => void cancelRerender(job.jobId, item.id)}
              onCopy={() =>
                void act("copy", async () => {
                  await exportClips(job.jobId, [item.id]);
                  await load();
                })
              }
              onRename={(title) =>
                void act("rename", async () => {
                  await updateClip(job.jobId, item.id, { title });
                  await load();
                })
              }
              onError={setActionError}
            />
          ))}
        </ul>
      )}

      {hiddenItems.length > 0 && (
        <section className="flex flex-col gap-3">
          <button
            type="button"
            aria-expanded={showHidden}
            onClick={() => setShowHidden((v) => !v)}
            className="text-muted hover:text-fg w-fit cursor-pointer text-sm"
          >
            {showHidden ? "▾" : "▸"} {t.clips.hidden(hiddenItems.length)}
          </button>
          {showHidden && (
            <ul className="grid grid-cols-[repeat(auto-fill,minmax(10rem,1fr))] gap-3">
              {hiddenItems.map((item) => (
                <ClipCard
                  key={item.id}
                  item={item}
                  selected={false}
                  canEdit={canEdit}
                  released={released}
                  onSelect={() => undefined}
                  onEdit={() => setEditing(item.id)}
                  onHide={() => undefined}
                  onRestore={() => void restore(item.id)}
                  onApply={() => void rerender([item.id])}
                  onCancel={() => void cancelRerender(job.jobId, item.id)}
                  onCopy={() => undefined}
                  onRename={(title) =>
                    void act("rename", async () => {
                      await updateClip(job.jobId, item.id, { title });
                      await load();
                    })
                  }
                  onError={setActionError}
                />
              ))}
            </ul>
          )}
        </section>
      )}

      {render && (
        <p className="text-dim text-xs">
          <button
            type="button"
            onClick={() => void act("log", () => openJobLog(job.jobId))}
            className="hover:text-fg cursor-pointer underline-offset-2 hover:underline"
          >
            {t.clips.log}
          </button>
        </p>
      )}

      {editing && (
        <ClipEditor
          jobId={job.jobId}
          clipId={editing}
          busy={otherBusy?.kind === "pipeline" ? otherBusy : null}
          sourceProblem={result.sourceProblem ?? null}
          onClose={() => {
            setEditing(null);
            void load();
          }}
          onApply={(id) => void rerender([id])}
        />
      )}
      {adding && (
        <TranscriptPanel
          jobId={job.jobId}
          clips={items}
          jobStyle={job.options.subtitleStyle as SubtitleChoice}
          onClose={() => setAdding(false)}
          onAdded={(id) => {
            setAdding(false);
            setSelected(id);
            void rerender([id]);
          }}
        />
      )}
      {ask && (
        <Confirm
          title={ask.title}
          text={ask.text}
          confirm={ask.confirm}
          onAnswer={(ok) => {
            const run = ask.run;
            setAsk(null);
            if (ok) run();
          }}
        />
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

function Shell({
  onBack,
  subtitle,
  right,
  children,
}: {
  onBack: () => void;
  subtitle?: string;
  right?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="bg-surface-0 text-fg flex h-full flex-col">
      <header className="flex items-center gap-4 px-6 pt-5">
        <Button size="sm" onClick={onBack}>
          {t.app.newVideo}
        </Button>
        <h1 className="text-lg font-semibold tracking-tight">{t.clips.title}</h1>
        {subtitle && <span className="text-muted min-w-0 truncate text-sm">{subtitle}</span>}
        <div className="ml-auto flex items-center gap-1">{right}</div>
      </header>
      <main className="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-6 py-4">
        <div className="flex w-full max-w-7xl flex-col gap-3">{children}</div>
      </main>
    </div>
  );
}
