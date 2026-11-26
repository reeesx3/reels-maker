import { useEffect, useMemo, useRef, useState } from "react";

import { useHotkeys } from "../../hooks/useHotkeys";
import { previewCrop, sceneAt } from "../../lib/crop";
import { errorText } from "../../lib/format";
import {
  ensureProxy,
  getClipEditor,
  resetClip,
  snapClipBounds,
  subtitleLayout,
  updateClip,
  type BoundLimit,
  type Busy,
  type ClipEditorData,
  type ClipPatch,
  type CropMode,
  type CropOverride,
  type EditedWord,
  type ProxyInfo,
  type SubtitleChoice,
  type SubtitleLayout,
} from "../../lib/ipc";
import { snapLocal } from "../../lib/snap";
import { t } from "../../lib/strings";
import { useAppStore } from "../../store/app";
import { Alert, Badge, Button, Confirm, Kbd, Segmented, Spinner } from "../../ui";
import { StylePicker } from "../common";
import { formatClock } from "./previewSync";
import { ProxyPlayer, type PlayerApi, type PlayerView, type PreviewState } from "./ProxyPlayer";
import { SubtitleEditor } from "./SubtitleEditor";
import { Trimmer } from "./Trimmer";

/** Черновик правки (шкала видео). */
interface Draft {
  startWord: number;
  endWord: number;
  /** Слова субтитров, если текст правлен; иначе — транскрипт. */
  words?: EditedWord[];
  style: SubtitleChoice;
  crop: CropMode;
  overrides: CropOverride[];
  cropX: number | null;
}

function initial(d: ClipEditorData): Draft {
  return {
    startWord: d.clip.startWord,
    endWord: d.clip.endWord,
    words: d.subtitles.edited ? d.subtitles.words : undefined,
    style: d.style,
    crop: d.crop.mode,
    overrides: d.crop.overrides,
    cropX: d.crop.cropX,
  };
}

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** Что изменилось относительно сохранённого клипа. */
function patchOf(d: Draft, base: Draft): ClipPatch {
  const p: ClipPatch = {};
  if (d.startWord !== base.startWord || d.endWord !== base.endWord) {
    p.startWord = d.startWord;
    p.endWord = d.endWord;
  }
  if (!same(d.words, base.words) || p.startWord !== undefined) {
    if (d.words) p.words = d.words;
  }
  if (d.style !== base.style) p.subtitleStyle = d.style;
  if (d.crop !== base.crop) p.crop = d.crop;
  if (!same(d.overrides, base.overrides)) p.cropOverrides = d.overrides;
  if (d.cropX !== base.cropX) p.cropX = d.cropX;
  return p;
}

const CROP_OPTIONS: readonly { value: CropMode; label: string }[] = [
  { value: "auto", label: t.crop.autoShort },
  { value: "center", label: t.crop.center },
  { value: "blur", label: t.crop.blur },
];

/**
 * Редактор клипа — модальная панель над сеткой: превью до рендера (прокси, кроп, субтитры),
 * обрезка по словам, текст субтитров, стиль, кадр и ручной сдвиг. «Применить» сохраняет
 * правку и ставит перерендер только этого ролика.
 */
export function ClipEditor({
  jobId,
  clipId,
  busy,
  sourceProblem,
  onClose,
  onApply,
}: {
  jobId: string;
  clipId: string;
  /** Идёт обработка другой задачи — «Применить» недоступно. */
  busy: Busy | null;
  sourceProblem: string | null;
  onClose: () => void;
  /** Правка сохранена — перерендерить этот ролик. */
  onApply: (clipId: string) => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const api = useRef<PlayerApi | null>(null);
  const playhead = useRef<((tv: number) => void) | null>(null);
  const setHelp = useAppStore((s) => s.setHelp);
  const [data, setData] = useState<ClipEditorData | null>(null);
  const [base, setBase] = useState<Draft | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [layout, setLayout] = useState<SubtitleLayout | null>(null);
  const [live, setLive] = useState<{ start: number; end: number } | null>(null);
  const [limited, setLimited] = useState<{ s: BoundLimit | null; e: BoundLimit | null }>({
    s: null,
    e: null,
  });
  const [overlaps, setOverlaps] = useState<{ clipId: string; sec: number }[]>([]);
  const [proxy, setProxy] = useState<ProxyInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [proxyError, setProxyError] = useState<string | null>(null);
  const [view, setView] = useState<PlayerView>("916");
  const [scope, setScope] = useState<"scene" | "clip">("scene");
  const [line, setLine] = useState(-1);
  /** Сцена под плейхедом (для ручного сдвига «этой сцены»). */
  const [scene, setScene] = useState<{ from: number; to: number } | null>(null);
  const [saving, setSaving] = useState(false);
  const [askClose, setAskClose] = useState(false);
  const [size, setSize] = useState(() => ({ w: window.innerWidth, h: window.innerHeight }));
  const lastTv = useRef(0);

  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
    const onResize = () => setSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  const adopt = (d: ClipEditorData) => {
    const init = initial(d);
    setData(d);
    setBase(init);
    setDraft(init);
    setLayout(d.subtitles);
  };

  useEffect(() => {
    let alive = true;
    const started = performance.now();
    getClipEditor(jobId, clipId)
      .then(async (d) => {
        if (!alive) return;
        adopt(d);
        if (import.meta.env.DEV) {
          console.info(`[editor] данные за ${Math.round(performance.now() - started)} мс`);
        }
        if (d.proxy) {
          setProxy(d.proxy);
        } else {
          try {
            const p = await ensureProxy(jobId, clipId);
            if (alive) setProxy(p);
          } catch (err) {
            if (alive) setProxyError(errorText(err));
          }
        }
      })
      .catch((err: unknown) => alive && setError(errorText(err)));
    return () => {
      alive = false;
    };
  }, [jobId, clipId]);

  /** Пересчитать раскладку черновика (Rust) и принять слова/границы из ответа. */
  const relayout = async (
    next: Draft,
    edit?: { from: number; to: number; text: string },
  ): Promise<void> => {
    const cur = draft;
    const lay = await subtitleLayout(jobId, {
      startWord: next.startWord,
      endWord: next.endWord,
      words: next.words ?? (edit ? layout?.words : undefined),
      wordsFor: cur ? [cur.startWord, cur.endWord] : undefined,
      style: next.style,
      edit,
    });
    setLayout(lay);
    setDraft({ ...next, words: lay.edited ? lay.words : undefined });
  };

  const run = (p: Promise<unknown>) => void p.catch((err: unknown) => setError(errorText(err)));

  const dirty = !!(draft && base && !same(draft, base));
  const pending = !!data && (data.clip.rev ?? 0) > data.rendered.rev;
  const blocked = busy
    ? t.editor.busy(busy.fileName)
    : sourceProblem
      ? t.editor.sourceMissing(sourceProblem)
      : null;

  const apply = async () => {
    if (!draft || !base || blocked || saving || !(dirty || pending)) return;
    setSaving(true);
    try {
      const patch = patchOf(draft, base);
      if (Object.keys(patch).length > 0) await updateClip(jobId, clipId, patch);
      onApply(clipId);
      ref.current?.close();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  const tryClose = () => {
    if (dirty) setAskClose(true);
    else ref.current?.close();
  };

  const undo = () => {
    if (!data || !base) return;
    setDraft(base);
    setLayout(data.subtitles);
    setLimited({ s: null, e: null });
    setOverlaps([]);
  };

  const resetAi = () =>
    run(
      (async () => {
        await resetClip(jobId, clipId);
        adopt(await getClipEditor(jobId, clipId));
      })(),
    );

  /** Ручка обрезки: на лету — только положение, при отпускании — привязка в Rust. */
  const onTrim = (start: number, end: number, handle: "start" | "end", final: boolean) => {
    if (!final || !draft) {
      setLive({ start, end });
      return;
    }
    run(
      (async () => {
        const r = await snapClipBounds(jobId, clipId, start, end, handle);
        setLimited({ s: r.limitedStart, e: r.limitedEnd });
        setOverlaps(r.overlaps);
        await relayout({ ...draft, startWord: r.startWord, endWord: r.endWord });
        setLive(null);
        api.current?.seek(handle === "start" ? r.start : Math.max(r.start, r.end - 3));
      })(),
    );
  };

  /** «Весь кадр»: рамку перетащили. */
  const onRectDrag = (x: number, done: boolean) => {
    if (!draft || !layout || !data) return;
    if (scope === "clip") {
      setDraft({ ...draft, cropX: Math.round(x) });
      return;
    }
    const sc = sceneAt(data.cuts, layout.start, layout.end, lastTv.current);
    const rest = draft.overrides.filter((o) => o.to <= sc.from || o.from >= sc.to);
    const overrides = [...rest, { from: sc.from, to: sc.to, x: Math.round(x) }].sort(
      (a, b) => a.from - b.from,
    );
    setDraft({ ...draft, overrides, cropX: null });
    if (done) api.current?.seek(lastTv.current);
  };

  // Горячие клавиши редактора (слой 1).
  const wordNav = (dir: 1 | -1) => {
    if (!data) return;
    const tv = api.current?.time() ?? 0;
    const w =
      dir > 0
        ? data.words.find((x) => x.start > tv + 0.05)
        : [...data.words].reverse().find((x) => x.start < tv - 0.05);
    if (w) api.current?.seek(w.start);
  };
  const setEdgeAtPlayhead = (h: "start" | "end") => {
    if (!data || !layout) return;
    const tv = api.current?.time() ?? 0;
    const s = snapLocal(data.words, tv, h);
    if (!s) return;
    if (h === "start") onTrim(s.t, layout.end, "start", true);
    else onTrim(layout.start, s.t, "end", true);
  };
  useHotkeys(
    1,
    [
      { key: " ", handler: () => api.current?.toggle() },
      { key: "ArrowLeft", handler: () => wordNav(-1) },
      { key: "ArrowRight", handler: () => wordNav(1) },
      { key: "[", handler: () => setEdgeAtPlayhead("start") },
      { key: "]", handler: () => setEdgeAtPlayhead("end") },
      { key: "Enter", ctrl: true, inInput: true, handler: () => void apply() },
      { key: "s", ctrl: true, inInput: true, handler: () => void apply() },
      { key: "z", ctrl: true, handler: undo },
      { key: "?", shift: true, handler: () => setHelp(true) },
      { key: "F1", handler: () => setHelp(true) },
    ],
    !askClose,
  );

  const preview = useMemo<PreviewState | null>(() => {
    if (!data || !draft || !layout) return null;
    return {
      start: layout.start,
      end: layout.end,
      layout,
      crop: previewCrop(
        data.crop,
        data.source.centerX,
        draft.crop,
        draft.overrides,
        draft.cropX,
        layout.end,
      ),
    };
  }, [data, draft, layout]);

  const playerH = Math.max(280, Math.min(600, size.h - 400));
  const fullW = Math.min(size.w - 560, 900);
  const blur = preview?.crop.blur ?? false;

  return (
    <dialog
      ref={ref}
      onClose={onClose}
      onCancel={(e) => {
        e.preventDefault();
        tryClose();
      }}
      aria-label={data?.clip.title}
      className="border-line bg-surface-1 text-fg shadow-modal m-auto h-[calc(100vh-2rem)] w-[calc(100vw-2rem)] max-w-none overflow-hidden rounded-2xl border p-0 backdrop:bg-black/70"
    >
      <div className="flex h-full flex-col">
        <header className="border-line flex items-center gap-3 border-b px-5 py-2.5">
          {data && (
            <>
              <span className="text-dim font-mono text-sm">
                {String(data.index).padStart(2, "0")}
              </span>
              <h2 className="min-w-0 truncate font-semibold">{data.clip.title}</h2>
              {data.clip.score != null && (
                <Badge tone="accent">
                  {t.clips.sourceAi} · {t.clips.score(data.clip.score)}
                </Badge>
              )}
              {data.clip.origin === "user" && <Badge tone="accent">{t.clips.sourceUser}</Badge>}
              {dirty && <Badge tone="warn">{t.editor.unsaved}</Badge>}
            </>
          )}
          <div className="ml-auto flex items-center gap-1">
            <Button kind="ghost" size="sm" onClick={() => setHelp(true)}>
              {t.app.hotkeys} <Kbd>?</Kbd>
            </Button>
            <Button kind="ghost" size="sm" onClick={tryClose} aria-keyshortcuts="Escape">
              ✕ <Kbd>Esc</Kbd>
            </Button>
          </div>
        </header>

        {error && (
          <div className="px-5 pt-3">
            <Alert tone="err">{error}</Alert>
          </div>
        )}
        {!error && !data && <p className="text-muted p-6">{t.app.loading}</p>}

        {data && draft && layout && (
          <div className="flex min-h-0 flex-1 flex-col">
            <div className="grid min-h-0 flex-1 grid-cols-[auto_minmax(20rem,1fr)] gap-5 overflow-auto px-5 pt-4 pb-2">
              <section className="flex flex-col items-center gap-2">
                {proxy && preview ? (
                  <ProxyPlayer
                    source={data.source}
                    blurParams={data.crop.blur}
                    proxy={proxy}
                    preview={preview}
                    view={view}
                    height={playerH}
                    fullWidth={fullW}
                    apiRef={api}
                    onFrame={(tv) => {
                      lastTv.current = tv;
                      playhead.current?.(tv);
                      const tt = tv - layout.start;
                      const li = layout.lines.findIndex((l) => tt >= l.start && tt < l.end);
                      if (li !== line) setLine(li);
                      const sc = sceneAt(data.cuts, layout.start, layout.end, tv);
                      if (!scene || sc.from !== scene.from || sc.to !== scene.to) setScene(sc);
                    }}
                    onRectDrag={blur ? undefined : onRectDrag}
                  />
                ) : (
                  <div
                    className="text-muted flex flex-col items-center justify-center gap-2 rounded-lg bg-black p-4 text-center text-sm"
                    style={{ width: (playerH * 9) / 16, height: playerH }}
                  >
                    {proxyError ? (
                      <span className="text-red-200">{t.editor.previewFailed(proxyError)}</span>
                    ) : (
                      <>
                        <Spinner className="size-6" />
                        {t.editor.preparing}
                      </>
                    )}
                  </div>
                )}
                <Segmented
                  value={view}
                  options={[
                    { value: "916", label: t.editor.view916 },
                    { value: "full", label: t.editor.viewFull },
                  ]}
                  onChange={setView}
                  label={t.editor.crop}
                  size="sm"
                />
                <p className="text-dim max-w-xs text-center text-[11px]">{t.editor.approx}</p>
              </section>

              <section className="flex min-w-0 flex-col gap-4">
                <div>
                  <h3 className="text-dim mb-1.5 text-[11px] tracking-wide uppercase">
                    {t.editor.text}
                  </h3>
                  <SubtitleEditor
                    layout={layout}
                    transcript={data.words}
                    currentLine={line}
                    onSeek={(tv) => api.current?.seek(tv)}
                    onEdit={(from, to, text) =>
                      run(relayout({ ...draft, words: layout.words }, { from, to, text }))
                    }
                  />
                  <p className="text-dim mt-1 text-[11px]">{t.editor.textHint}</p>
                </div>
                <div>
                  <h3 className="text-dim mb-1.5 text-[11px] tracking-wide uppercase">
                    {t.editor.style}
                  </h3>
                  <StylePicker
                    value={draft.style}
                    jobStyle={data.jobStyle}
                    onChange={(style) => run(relayout({ ...draft, style }))}
                    label={t.editor.style}
                  />
                </div>
                <div className="flex flex-col gap-2">
                  <h3 className="text-dim text-[11px] tracking-wide uppercase">{t.editor.crop}</h3>
                  <Segmented
                    value={draft.crop}
                    options={CROP_OPTIONS}
                    onChange={(crop) => setDraft({ ...draft, crop })}
                    label={t.editor.crop}
                    size="sm"
                  />
                  {blur ? (
                    <p className="text-dim text-[11px]">{t.editor.blurNoShift}</p>
                  ) : view === "full" ? (
                    <div className="text-muted flex flex-wrap items-center gap-2 text-xs">
                      <span>{t.editor.shiftScope}</span>
                      <Segmented
                        value={scope}
                        options={[
                          {
                            value: "scene",
                            label: scene
                              ? t.editor.shiftScene(
                                  formatClock(scene.from - layout.start),
                                  formatClock(scene.to - layout.start),
                                )
                              : t.editor.shiftClip,
                          },
                          { value: "clip", label: t.editor.shiftClip },
                        ]}
                        onChange={setScope}
                        label={t.editor.shiftScope}
                        size="sm"
                      />
                      {(draft.overrides.length > 0 || draft.cropX != null) && (
                        <Button
                          size="sm"
                          onClick={() => setDraft({ ...draft, overrides: [], cropX: null })}
                        >
                          {t.editor.shiftReset}
                        </Button>
                      )}
                    </div>
                  ) : (
                    <p className="text-dim text-[11px]">{t.editor.cropHint}</p>
                  )}
                </div>
              </section>
            </div>
            <section className="border-line flex flex-col gap-1.5 border-t px-5 pt-2 pb-1">
              <Trimmer
                words={data.words}
                limits={data.limits}
                base={{
                  start: data.clip.original?.start ?? data.clip.start,
                  end: data.clip.original?.end ?? data.clip.end,
                }}
                start={live?.start ?? layout.start}
                end={live?.end ?? layout.end}
                cuts={data.cuts}
                others={data.others}
                limitedStart={limited.s}
                limitedEnd={limited.e}
                playheadRef={playhead}
                onDrag={onTrim}
                onSeek={(tv) => api.current?.seek(tv)}
              />
              {overlaps.map((o) => {
                const other = data.others.find((x) => x.id === o.clipId);
                return (
                  <p key={o.clipId} className="text-xs text-emerald-300">
                    {t.editor.overlap(
                      String(other?.index ?? "").padStart(2, "0"),
                      o.sec.toFixed(1).replace(".", ","),
                    )}
                  </p>
                );
              })}
            </section>
          </div>
        )}

        {data && draft && (
          <footer className="border-line flex flex-wrap items-center gap-2 border-t px-5 py-3">
            <Button disabled={!dirty} onClick={undo} aria-keyshortcuts="Control+Z">
              {t.editor.undo} <Kbd>Ctrl+Z</Kbd>
            </Button>
            <Button disabled={!data.edited || !!blocked} onClick={resetAi}>
              {data.clip.origin === "user" ? t.editor.resetOwn : t.editor.resetAi}
            </Button>
            <span className="text-dim ml-auto max-w-md text-right text-xs">
              {blocked ?? t.editor.applyHint}
            </span>
            <Button
              kind="primary"
              disabled={!!blocked || saving || !(dirty || pending)}
              onClick={() => void apply()}
              aria-keyshortcuts="Control+Enter"
            >
              {saving ? t.editor.applying : t.editor.apply}
              <span className="rounded border border-white/30 px-1 font-mono text-[11px]">
                Ctrl+Enter
              </span>
            </Button>
          </footer>
        )}
      </div>

      {askClose && data && (
        <Confirm
          title={t.editor.closeTitle(String(data.index).padStart(2, "0"))}
          text={t.editor.closeText}
          confirm={t.editor.closeApply}
          cancel={t.editor.closeStay}
          extra={{
            label: t.editor.closeDiscard,
            onClick: () => {
              setAskClose(false);
              ref.current?.close();
            },
          }}
          onAnswer={(ok) => {
            setAskClose(false);
            if (ok) void apply();
          }}
        />
      )}
    </dialog>
  );
}
