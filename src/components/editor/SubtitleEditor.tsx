import { useEffect, useRef, useState } from "react";

import type { EditorWord, SubtitleLayout } from "../../lib/ipc";
import { t } from "../../lib/strings";
import { cx } from "../../ui/cx";
import { formatClock } from "./previewSync";

/**
 * Строки субтитров в той же разбивке, что в ролике (раскладка из Rust). Клик — перейти к
 * строке, двойной клик или Enter — править; Enter — сохранить, Esc — отмена.
 */
export function SubtitleEditor({
  layout,
  transcript,
  currentLine,
  onSeek,
  onEdit,
}: {
  layout: SubtitleLayout;
  /** Слова транскрипта вокруг клипа — пометить изменённые строки. */
  transcript: readonly EditorWord[];
  /** Номер строки под плейхедом (−1 — нет). */
  currentLine: number;
  onSeek: (tv: number) => void;
  onEdit: (from: number, to: number, text: string) => void;
}) {
  const [editing, setEditing] = useState<number | null>(null);
  const list = useRef<HTMLOListElement>(null);
  const original = new Set(transcript.map((w) => `${w.w}@${w.start.toFixed(2)}`));

  useEffect(() => {
    if (currentLine < 0 || editing !== null) return;
    list.current
      ?.querySelector(`[data-line="${currentLine}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [currentLine, editing]);

  return (
    <ol
      ref={list}
      aria-label={t.editor.text}
      className="bg-surface-2 flex max-h-56 flex-col gap-0.5 overflow-y-auto rounded-xl p-1.5"
    >
      {layout.lines.map((l, i) => {
        const words = layout.words.slice(l.from, l.to + 1);
        const text = words.map((w) => w.w).join(" ");
        const changed = words.some((w) => !original.has(`${w.w}@${w.start.toFixed(2)}`));
        return (
          <li
            key={`${i}-${l.from}-${l.to}-${text}`}
            data-line={i}
            className={cx(
              "flex items-center gap-2 rounded-lg px-2 py-1 text-sm",
              i === currentLine && editing === null && "bg-accent-500/15",
              editing === i && "bg-surface-0 outline-accent-500 outline-1",
            )}
          >
            <span className="text-dim w-11 shrink-0 font-mono text-[11px]">
              {formatClock(l.start)}
            </span>
            {editing === i ? (
              <LineInput
                initial={text}
                onDone={(v) => {
                  setEditing(null);
                  if (v !== null && v.trim() !== text) onEdit(l.from, l.to, v);
                }}
              />
            ) : (
              <button
                type="button"
                title={t.editor.lineEdit}
                onClick={() => onSeek(layout.start + l.start)}
                onDoubleClick={() => setEditing(i)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    e.stopPropagation();
                    setEditing(i);
                  }
                }}
                className="focus-visible:outline-accent-400 min-w-0 flex-1 cursor-pointer truncate rounded text-left focus-visible:outline-2"
              >
                {text || <span className="text-dim">—</span>}
              </button>
            )}
            {changed && editing !== i && (
              <span className="shrink-0 text-[10px] text-amber-300">{t.editor.lineChanged}</span>
            )}
          </li>
        );
      })}
    </ol>
  );
}

function LineInput({ initial, onDone }: { initial: string; onDone: (v: string | null) => void }) {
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
      aria-label={t.editor.lineEdit}
      onChange={(e) => setV(e.target.value)}
      onFocus={(e) => e.currentTarget.select()}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.ctrlKey) {
          e.preventDefault();
          finish(v);
        }
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          finish(null);
        }
      }}
      onBlur={() => finish(v)}
      className="min-w-0 flex-1 bg-transparent outline-none"
    />
  );
}
