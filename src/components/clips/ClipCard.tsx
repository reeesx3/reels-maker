import { useEffect, useRef, useState } from "react";

import { errorText, formatBytes } from "../../lib/format";
import {
  openPath,
  previewSrc,
  revealPath,
  type ClipPhase,
  type JobResultItem,
} from "../../lib/ipc";
import { formatClipLength } from "../../lib/jobs";
import { t } from "../../lib/strings";
import { Badge, Button, cx, Menu, ProgressBar, type Tone } from "../../ui";

const ACTIVE: readonly ClipPhase[] = ["queued", "frames", "faces", "render", "export"];

/** Что сейчас с роликом — для бейджа и действий карточки. */
export type CardState =
  | { kind: "updating"; phase: ClipPhase; pct: number }
  | { kind: "error"; why: string }
  | { kind: "notApplied" }
  | { kind: "noRender"; why: string }
  | { kind: "stale" }
  | { kind: "ready" };

export function cardState(item: JobResultItem): CardState {
  const r = item.rerender;
  if (r && ACTIVE.includes(r.phase)) return { kind: "updating", phase: r.phase, pct: r.pct };
  if (r?.phase === "error" && item.rev > item.renderedRev) {
    return { kind: "error", why: r.error ?? "" };
  }
  if (item.rev > item.renderedRev) return { kind: "notApplied" };
  if (item.status !== "done") return { kind: "noRender", why: item.error ?? "" };
  if (item.copyStale) return { kind: "stale" };
  return { kind: "ready" };
}

const SOURCE: Record<JobResultItem["provider"], string> = {
  gemini: t.clips.sourceAi,
  groq: t.clips.sourceAi,
  heuristic: t.clips.sourceHeuristic,
  user: t.clips.sourceUser,
};

const CROP: Record<string, string> = {
  track: t.crop.track,
  center: t.crop.centerShort,
  blur: t.crop.blurShort,
};

/** Сигнал «играет этот ролик»: остальные карточки ставят свои на паузу. */
const PLAY_EVENT = "reels:card-play";

export interface CardActions {
  onEdit: () => void;
  onHide: () => void;
  onRestore: () => void;
  onApply: () => void;
  onCancel: () => void;
  onCopy: () => void;
  onRename: (title: string) => void;
  onError: (text: string) => void;
  onSelect: () => void;
}

/**
 * Карточка ролика 9:16. Видео играет по клику (или Пробелу на выбранной карточке), а не
 * при наведении: 10 карточек, проснувшихся при движении мыши, — рывки и лишняя нагрузка
 * на декодер; одновременно играет одна. Пока ролик обновляется, видео снято с экрана:
 * WebView2 держит файл открытым, а он заменяется.
 */
export function ClipCard({
  item,
  selected,
  canEdit,
  released,
  ...a
}: {
  item: JobResultItem;
  selected: boolean;
  /** Править можно (исходник на месте). */
  canEdit: boolean;
  /** Видео сняты (перезапуск этапа). */
  released: boolean;
} & CardActions) {
  const st = cardState(item);
  const showVideo = item.status === "done" && item.file && !released && st.kind !== "updating";
  const [editing, setEditing] = useState(false);
  const target = item.exported ?? item.file;
  const run = (action: (p: string) => Promise<void>) =>
    target && action(target).catch((err: unknown) => a.onError(errorText(err)));

  const badge: { tone: Tone; text: string } = (() => {
    switch (st.kind) {
      case "updating":
        return {
          tone: "info",
          text: st.phase === "queued" ? t.clips.statusQueued : t.clips.statusUpdating(st.pct),
        };
      case "error":
        return { tone: "err", text: t.clips.statusError(st.why) };
      case "notApplied":
        return { tone: "warn", text: t.clips.statusNotApplied };
      case "noRender":
        return { tone: "err", text: t.clips.statusError(st.why || t.clips.statusNoRender) };
      case "stale":
        return { tone: "warn", text: t.clips.statusStale };
      case "ready":
        return { tone: "ok", text: t.clips.statusReady };
    }
  })();

  const primary = (() => {
    if (item.hidden) return { label: t.clips.restore, run: a.onRestore };
    switch (st.kind) {
      case "updating":
        return null;
      case "error":
        return canEdit ? { label: t.clips.applyAgain, run: a.onApply } : null;
      case "notApplied":
        return canEdit ? { label: t.clips.apply, run: a.onApply } : null;
      case "stale":
        return { label: t.clips.copy, run: a.onCopy };
      default:
        return canEdit ? { label: t.clips.edit, run: a.onEdit } : null;
    }
  })();

  return (
    <li
      data-clip={item.id}
      aria-selected={selected}
      onClick={a.onSelect}
      className={cx(
        "bg-surface-1 flex flex-col gap-2 rounded-2xl border p-2.5 transition-colors",
        selected ? "border-accent-500 ring-accent-500/60 ring-1" : "border-line/60",
        item.hidden && "opacity-70",
      )}
    >
      <div className="relative">
        {showVideo ? (
          <CardVideo id={item.id} file={item.file!} rev={item.renderedRev} />
        ) : (
          <div className="bg-surface-0 flex aspect-[9/16] w-full flex-col items-center justify-center gap-2 rounded-lg p-4 text-center">
            {st.kind === "updating" ? (
              <>
                <span className="text-sm text-sky-200">
                  {t.clips.statusPhase[st.phase]}
                  {st.phase !== "queued" && ` · ${Math.round(st.pct)} %`}
                </span>
                <ProgressBar pct={st.pct} className="w-4/5" />
                <Button size="sm" onClick={a.onCancel}>
                  {t.clips.cancelUpdate}
                </Button>
              </>
            ) : (
              <span className="text-sm text-red-200">{item.error ?? "…"}</span>
            )}
          </div>
        )}
        {(st.kind === "notApplied" || st.kind === "error") && showVideo && (
          <div className="pointer-events-none absolute inset-x-1.5 top-1.5">
            <Badge tone={badge.tone}>{badge.text}</Badge>
          </div>
        )}
      </div>

      {editing ? (
        <TitleEditor
          initial={item.title}
          onDone={(v) => {
            setEditing(false);
            if (v !== null && v.trim() && v.trim() !== item.title) a.onRename(v.trim());
          }}
        />
      ) : (
        <button
          type="button"
          title={t.clips.titleEdit}
          disabled={!canEdit}
          onClick={(e) => {
            e.stopPropagation();
            setEditing(true);
          }}
          className="hover:bg-surface-3 -mx-1 cursor-text rounded-md px-1 text-left text-sm leading-snug font-semibold disabled:cursor-default disabled:hover:bg-transparent"
        >
          <span className="text-dim mr-1.5 font-mono font-normal">
            {String(item.index).padStart(2, "0")}
          </span>
          {item.title || t.app.untitled}
        </button>
      )}

      <div className="text-dim flex flex-wrap items-center gap-1.5 text-[11px]">
        {!((st.kind === "notApplied" || st.kind === "error") && showVideo) && (
          <Badge tone={badge.tone}>{badge.text}</Badge>
        )}
        <span>{formatClipLength(item.durationSec ?? item.end - item.start)}</span>
        {item.score != null && <span>· {t.clips.score(item.score)}</span>}
        <span>
          · {SOURCE[item.provider]}
          {item.edited && item.origin !== "user" && `, ${t.clips.editedMark}`}
        </span>
        {item.crop && <span>· {CROP[item.crop]}</span>}
        {item.sizeBytes != null && <span>· {formatBytes(item.sizeBytes)}</span>}
      </div>

      <div className="mt-auto flex gap-1.5">
        {primary && (
          <Button
            size="sm"
            kind="primary"
            className="flex-1"
            onClick={(e) => {
              e.stopPropagation();
              primary.run();
            }}
          >
            {primary.label}
          </Button>
        )}
        {item.status === "done" && !item.hidden && (
          <Button
            size="sm"
            className="flex-1"
            disabled={!target}
            onClick={(e) => {
              e.stopPropagation();
              void run(openPath);
            }}
          >
            {t.clips.open}
          </Button>
        )}
        <Menu
          label={t.clips.more}
          trigger="⋯"
          items={[
            ...(primary?.label !== t.clips.edit && canEdit && !item.hidden
              ? [{ label: t.clips.edit, onSelect: a.onEdit }]
              : []),
            { label: t.clips.reveal, onSelect: () => void run(revealPath), disabled: !target },
            item.hidden
              ? { label: t.clips.restore, onSelect: a.onRestore }
              : {
                  label: t.clips.hide,
                  onSelect: a.onHide,
                  hint: <span className="text-dim text-xs">Del</span>,
                },
          ]}
        />
      </div>
    </li>
  );
}

/** Видео карточки: по клику, со звуком, одновременно одно. `src` снимается при уходе. */
function CardVideo({ id, file, rev }: { id: string; file: string; rev: number }) {
  const ref = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const v = ref.current;
    if (!v) return;
    v.src = previewSrc(file);
    const onPlay = () => window.dispatchEvent(new CustomEvent(PLAY_EVENT, { detail: id }));
    const onOther = (e: Event) => {
      if ((e as CustomEvent<string>).detail !== id) v.pause();
    };
    v.addEventListener("play", onPlay);
    window.addEventListener(PLAY_EVENT, onOther);
    return () => {
      v.removeEventListener("play", onPlay);
      window.removeEventListener(PLAY_EVENT, onOther);
      v.pause();
      v.removeAttribute("src");
      v.load();
    };
  }, [file, id, rev]);
  return (
    <video
      ref={ref}
      data-card-video={id}
      controls
      preload="metadata"
      className="aspect-[9/16] w-full rounded-lg bg-black"
    />
  );
}

/** Заголовок на месте: Enter — сохранить, Esc — отмена. */
function TitleEditor({ initial, onDone }: { initial: string; onDone: (v: string | null) => void }) {
  const [v, setV] = useState(initial);
  const done = useRef(false);
  const finish = (x: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(x);
  };
  return (
    <input
      autoFocus
      value={v}
      maxLength={80}
      aria-label={t.clips.titleEdit}
      title={t.clips.titleHint}
      onChange={(e) => setV(e.target.value)}
      onClick={(e) => e.stopPropagation()}
      onFocus={(e) => e.currentTarget.select()}
      onKeyDown={(e) => {
        if (e.key === "Enter") finish(v);
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          finish(null);
        }
      }}
      onBlur={() => finish(v)}
      className="border-accent-500 bg-surface-0 -mx-1 rounded-md border px-1 py-0.5 text-sm font-semibold outline-none"
    />
  );
}
