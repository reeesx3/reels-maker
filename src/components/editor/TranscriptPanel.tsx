import { useEffect, useMemo, useRef, useState } from "react";

import { useModalLayer } from "../../hooks/useHotkeys";
import { previewCrop } from "../../lib/crop";
import { errorText } from "../../lib/format";
import {
  addClip,
  ensureProxyRange,
  getTranscript,
  subtitleLayout,
  type JobResultItem,
  type ProxyInfo,
  type SourceGeom,
  type SubtitleChoice,
  type SubtitleLayout,
  type TranscriptWord,
} from "../../lib/ipc";
import { PAD_END, PAD_START } from "../../lib/snap";
import { t } from "../../lib/strings";
import { Alert, Button, Dialog, Spinner } from "../../ui";
import { cx } from "../../ui/cx";
import { formatClock } from "./previewSync";
import { ProxyPlayer, type PlayerApi } from "./ProxyPlayer";

const MIN_LEN = 15;
const MAX_LEN = 60;

const norm = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "");

/**
 * «Добавить клип»: весь транскрипт абзацами (по паузам), поиск, клик по слову — начало,
 * Shift+клик — конец; занятые роликами слова подчёркнуты. Справа — превью выбранного куска
 * (прокси окна выбора, субтитры стилем задачи, кадр по центру — лицо найдётся при рендере).
 * Слова — один обработчик на контейнер (9000 слов на 60 минут без своих обработчиков).
 */
export function TranscriptPanel({
  jobId,
  clips,
  jobStyle,
  onClose,
  onAdded,
}: {
  jobId: string;
  clips: readonly JobResultItem[];
  jobStyle: SubtitleChoice;
  onClose: () => void;
  onAdded: (clipId: string) => void;
}) {
  useModalLayer();
  const [words, setWords] = useState<TranscriptWord[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [sel, setSel] = useState<{ s: number | null; e: number | null }>({ s: null, e: null });
  const [q, setQ] = useState("");
  const [hit, setHit] = useState(0);
  const [title, setTitle] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [preview, setPreview] = useState<{
    layout: SubtitleLayout;
    proxy: ProxyInfo;
    source: SourceGeom & { centerX: number; maxX: number };
  } | null>(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const text = useRef<HTMLDivElement>(null);
  const api = useRef<PlayerApi | null>(null);

  useEffect(() => {
    let alive = true;
    const t0 = performance.now();
    getTranscript(jobId)
      .then((tr) => {
        if (!alive) return;
        setWords(tr.words);
        if (import.meta.env.DEV) {
          requestAnimationFrame(() =>
            console.info(
              `[transcript] ${tr.words.length} words, panel in ${Math.round(performance.now() - t0)} ms`,
            ),
          );
        }
      })
      .catch((err: unknown) => alive && setError(errorText(err)));
    return () => {
      alive = false;
    };
  }, [jobId]);

  /** Абзацы: пауза > 1 с или конец предложения с паузой > 0,6 с. */
  const paragraphs = useMemo(() => {
    if (!words) return [];
    const out: number[][] = [];
    let cur: number[] = [];
    words.forEach((w, i) => {
      cur.push(i);
      const next = words[i + 1];
      const gap = next ? next.start - w.end : 0;
      if (!next || gap > 1 || (/[.!?…]["»”)]*$/.test(w.w) && gap > 0.6)) {
        out.push(cur);
        cur = [];
      }
    });
    return out;
  }, [words]);

  const covered = useMemo(() => {
    const set = new Set<number>();
    const start = new Map<number, number>();
    for (const c of clips) {
      if (c.hidden || !words) continue;
      const a = words.findIndex((w) => w.end > c.start + 0.01);
      for (let i = Math.max(0, a); i < words.length && words[i]!.start < c.end; i++) set.add(i);
      if (a >= 0) start.set(a, c.index);
    }
    return { set, start };
  }, [clips, words]);

  const matches = useMemo(() => {
    const n = norm(q);
    if (!words || n.length < 2) return [];
    return words.flatMap((w, i) => (norm(w.w).includes(n) ? [i] : []));
  }, [q, words]);
  const active = matches.length ? matches[Math.min(hit, matches.length - 1)] : undefined;

  useEffect(() => {
    if (active == null) return;
    text.current
      ?.querySelector(`[data-i="${active}"]`)
      ?.scrollIntoView({ block: "center", behavior: "smooth" });
  }, [active]);

  const s = sel.s;
  const e = sel.e;
  const range =
    words && s != null && e != null && e >= s
      ? {
          start: Math.max(words[s - 1]?.end ?? 0, (words[s]?.start ?? 0) - PAD_START),
          end: Math.min(words[e + 1]?.start ?? Infinity, (words[e]?.end ?? 0) + PAD_END),
        }
      : null;
  const len = range ? range.end - range.start : 0;
  const problem = !range
    ? t.transcript.pick
    : len < MIN_LEN
      ? t.transcript.tooShort
      : len > MAX_LEN
        ? t.transcript.tooLong
        : null;
  const defaultTitle =
    words && s != null && e != null
      ? words
          .slice(s, Math.min(e + 1, s + 6))
          .map((w) => w.w)
          .join(" ")
      : "";

  // Превью выбранного куска (с задержкой: пока выбирают — не дёргать ffmpeg).
  useEffect(() => {
    if (problem || s == null || e == null) return;
    let alive = true;
    const timer = setTimeout(() => {
      setPreviewBusy(true);
      void (async () => {
        try {
          const layout = await subtitleLayout(jobId, {
            startWord: s,
            endWord: e,
            style: jobStyle,
          });
          const r = await ensureProxyRange(jobId, layout.start, layout.end);
          if (alive) setPreview({ layout, ...r });
        } catch (err) {
          if (alive) setError(errorText(err));
        } finally {
          if (alive) setPreviewBusy(false);
        }
      })();
    }, 500);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [jobId, jobStyle, s, e, problem]);

  const add = async () => {
    if (problem || s == null || e == null) return;
    setAdding(true);
    try {
      const clip = await addClip(jobId, s, e, (title ?? defaultTitle).trim() || undefined);
      onAdded(clip.id);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setAdding(false);
    }
  };

  const pick = (i: number, shift: boolean) => {
    setSel((cur) => {
      if (shift && cur.s != null) return i >= cur.s ? { s: cur.s, e: i } : { s: i, e: cur.s };
      return { s: i, e: cur.e != null && cur.e >= i ? cur.e : null };
    });
    setTitle(null);
  };

  return (
    <Dialog bare onClose={onClose} className="h-[calc(100vh-3rem)] w-[min(78rem,calc(100vw-3rem))]">
      <div className="grid h-full max-h-[calc(100vh-3rem)] grid-cols-[1fr_20rem] gap-5 p-5">
        <section className="flex min-h-0 flex-col gap-2">
          <div className="flex items-center gap-3">
            <h2 className="text-base font-semibold">{t.transcript.title}</h2>
            <input
              value={q}
              onChange={(ev) => {
                setQ(ev.target.value);
                setHit(0);
              }}
              onKeyDown={(ev) => {
                if (!matches.length) return;
                if (ev.key === "Enter" || ev.key === "ArrowDown") {
                  ev.preventDefault();
                  setHit((h) => (h + 1) % matches.length);
                }
                if (ev.key === "ArrowUp") {
                  ev.preventDefault();
                  setHit((h) => (h - 1 + matches.length) % matches.length);
                }
              }}
              placeholder={t.transcript.search}
              aria-label={t.transcript.search}
              className="border-line bg-surface-0 focus:border-accent-500 min-w-0 flex-1 rounded-xl border px-3 py-1.5 text-sm outline-none"
            />
            {q.trim().length >= 2 && (
              <span className="text-dim text-xs whitespace-nowrap">
                {t.transcript.matches(
                  matches.length ? Math.min(hit, matches.length - 1) + 1 : 0,
                  matches.length,
                )}
              </span>
            )}
          </div>
          {error && <Alert tone="err">{error}</Alert>}
          <div
            ref={text}
            role="listbox"
            aria-label={t.transcript.title}
            onClick={(ev) => {
              const el = (ev.target as HTMLElement).closest<HTMLElement>("[data-i]");
              if (el) pick(Number(el.dataset.i), ev.shiftKey);
            }}
            className="bg-surface-2 min-h-0 flex-1 overflow-y-auto rounded-xl px-4 py-3 text-[14px] leading-7 select-none"
          >
            {!words && !error && (
              <p className="text-muted flex items-center gap-2">
                <Spinner /> {t.app.loading}
              </p>
            )}
            {paragraphs.map((p) => (
              <p key={p[0]} className="mb-2">
                <span className="text-dim mr-1.5 font-mono text-[10px]">
                  {formatClock(words![p[0]!]!.start).replace(/,\d$/, "")}
                </span>
                {p.map((i) => {
                  const w = words![i]!;
                  const inSel = s != null && i >= s && i <= (e ?? s);
                  return (
                    <span
                      key={i}
                      data-i={i}
                      role="option"
                      aria-selected={inSel}
                      className={cx(
                        "cursor-pointer rounded-sm px-[1px] hover:bg-white/10",
                        inSel && "bg-accent-500/30",
                        (i === s || i === e) && "bg-accent-600 text-white",
                        covered.set.has(i) &&
                          "underline decoration-emerald-400/60 decoration-2 underline-offset-4",
                        i === active && "bg-amber-500/50",
                        active !== i && matches.includes(i) && "bg-amber-500/20",
                      )}
                    >
                      {covered.start.has(i) && (
                        <sup className="mr-0.5 text-[9px] text-emerald-300">
                          {String(covered.start.get(i)).padStart(2, "0")}
                        </sup>
                      )}
                      {w.w}{" "}
                    </span>
                  );
                })}
              </p>
            ))}
          </div>
          <p className="text-dim text-[11px]">{t.transcript.hint}</p>
        </section>

        <aside className="flex min-h-0 flex-col gap-3">
          <div className="flex justify-center">
            {preview && !problem ? (
              <ProxyPlayer
                source={preview.source}
                blurParams={{ fgBottom: 1040, radius: 10, dim: 0.06 }}
                proxy={preview.proxy}
                preview={{
                  start: preview.layout.start,
                  end: preview.layout.end,
                  layout: preview.layout,
                  crop: previewCrop(
                    {
                      mode: "center",
                      jobMode: "center",
                      auto: "center",
                      keyframes: [],
                      faceShare: null,
                      overrides: [],
                      cropX: null,
                      blur: { fgBottom: 1040, radius: 10, dim: 0.06 },
                    },
                    preview.source.centerX,
                    "center",
                    [],
                    null,
                    preview.layout.end,
                  ),
                }}
                view="916"
                height={320}
                fullWidth={320}
                apiRef={api}
              />
            ) : (
              <div className="bg-surface-0 text-dim flex h-80 w-[180px] items-center justify-center rounded-lg p-3 text-center text-xs">
                {previewBusy ? <Spinner className="size-6" /> : problem}
              </div>
            )}
          </div>
          {range && (
            <p className={cx("text-xs", problem ? "text-amber-300" : "text-muted")}>
              {t.transcript.selection(
                formatClock(range.start),
                formatClock(range.end),
                t.units.sec(len.toFixed(1).replace(".", t.units.decimal)),
              )}
              {problem && ` — ${problem}`}
            </p>
          )}
          <label className="text-dim text-[11px] tracking-wide uppercase">
            {t.transcript.titleLabel}
            <input
              value={title ?? defaultTitle}
              maxLength={80}
              onChange={(ev) => setTitle(ev.target.value)}
              className="border-line bg-surface-0 focus:border-accent-500 text-fg mt-1 block w-full rounded-xl border px-3 py-1.5 text-sm normal-case outline-none"
            />
          </label>
          <div className="mt-auto flex flex-col gap-2">
            <p className="text-dim text-[11px]">{t.transcript.note}</p>
            <div className="flex gap-2">
              <Button onClick={onClose}>{t.app.cancel}</Button>
              <Button
                kind="primary"
                className="flex-1"
                disabled={!!problem || adding}
                onClick={() => void add()}
              >
                {adding ? t.transcript.adding : t.transcript.add}
              </Button>
            </div>
          </div>
        </aside>
      </div>
    </Dialog>
  );
}
