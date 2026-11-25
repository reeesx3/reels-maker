/** Общие для экранов компоненты: тосты, окно горячих клавиш, выбор стиля субтитров. */
import { useEffect, useState } from "react";

import { useModalLayer } from "../hooks/useHotkeys";
import { ensureFont } from "../lib/fonts";
import { listSubtitleStyles, type StyleOption, type SubtitleChoice } from "../lib/ipc";
import { t } from "../lib/strings";
import { useAppStore } from "../store/app";
import { useToasts } from "../store/toasts";
import { Button, cx, Dialog, Kbd } from "../ui";

/** Тосты внизу окна. */
export function Toasts() {
  const toasts = useToasts((s) => s.toasts);
  const dismiss = useToasts((s) => s.dismiss);
  return (
    <div
      aria-live="polite"
      className="pointer-events-none fixed inset-x-0 bottom-5 z-50 flex flex-col items-center gap-2"
    >
      {toasts.map((x) => (
        <div
          key={x.id}
          className={cx(
            "border-line bg-surface-3 shadow-pop pointer-events-auto flex items-center gap-4 rounded-xl border px-4 py-2 text-sm",
            x.tone === "err" && "border-red-500/50 text-red-200",
          )}
        >
          <span>{x.text}</span>
          {x.action && (
            <Button
              size="sm"
              kind="primary"
              onClick={() => {
                dismiss(x.id);
                x.action?.run();
              }}
            >
              {x.action.label}
            </Button>
          )}
          <button
            type="button"
            aria-label={t.app.close}
            onClick={() => dismiss(x.id)}
            className="text-dim hover:text-fg cursor-pointer"
          >
            ✕
          </button>
        </div>
      ))}
    </div>
  );
}

/** Окно горячих клавиш (`?` / F1). */
export function KeyboardHelp() {
  const open = useAppStore((s) => s.helpOpen);
  const setHelp = useAppStore((s) => s.setHelp);
  useModalLayer(open);
  if (!open) return null;
  return (
    <Dialog
      title={t.help.title}
      onClose={() => setHelp(false)}
      className="w-[min(36rem,92vw)]"
      footer={<Button onClick={() => setHelp(false)}>{t.app.close}</Button>}
    >
      <table className="w-full text-sm">
        <tbody>
          {t.help.rows.map(([k, what]) => (
            <tr key={k} className="border-line border-b last:border-0">
              <td className="py-1.5 pr-4 whitespace-nowrap">
                {k.split(" · ").map((part, i) => (
                  <span key={part}>
                    {i > 0 && <span className="text-dim"> · </span>}
                    <Kbd>{part}</Kbd>
                  </span>
                ))}
              </td>
              <td className="text-fg py-1.5">{what}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="text-dim mt-3 text-xs">{t.help.note}</p>
    </Dialog>
  );
}

let stylesCache: Promise<StyleOption[]> | null = null;

/** Стили субтитров (один запрос на всё время работы) и их шрифты. */
export function useStyles(): StyleOption[] {
  const [styles, setStyles] = useState<StyleOption[]>([]);
  useEffect(() => {
    let alive = true;
    stylesCache ??= listSubtitleStyles().then(async (list) => {
      await Promise.all(
        list
          .filter((s) => s.preview)
          .map((s) => ensureFont(s.preview!.fontFile, s.preview!.fontPath).catch(() => undefined)),
      );
      return list;
    });
    stylesCache
      .then((s) => alive && setStyles(s))
      .catch((err: unknown) => {
        stylesCache = null;
        console.error("Стили субтитров не загрузились", err);
      });
    return () => {
      alive = false;
    };
  }, []);
  return styles;
}

/** Образец стиля: слово шрифтом пресета, обводкой и цветом акцента. */
export function StyleSample({ style }: { style: StyleOption }) {
  const p = style.preview;
  if (!p) return <span className="text-muted text-xs">{t.styles.none}</span>;
  const outline =
    p.outline > 0 && p.blur === 0 ? `${p.outline * 0.25}px ${p.outlineColor}` : undefined;
  return (
    <span
      className="inline-block rounded px-1.5 text-[13px] leading-5"
      style={{
        fontFamily: `"${p.fontFile}"`,
        color: p.accent,
        WebkitTextStroke: outline,
        paintOrder: "stroke fill",
        textShadow: p.blur > 0 ? `0 0 3px ${p.outlineColor}` : undefined,
        background: p.plate?.color,
      }}
    >
      {style.name}
    </span>
  );
}

/** Выбор стиля субтитров: образцы-кнопки (радиогруппа). */
export function StylePicker({
  value,
  onChange,
  label,
  jobStyle,
}: {
  value: SubtitleChoice;
  onChange: (v: SubtitleChoice) => void;
  label: string;
  /** Стиль задачи: у него пометка «как у задачи». */
  jobStyle?: SubtitleChoice;
}) {
  const styles = useStyles();
  return (
    <div role="radiogroup" aria-label={label} className="flex flex-wrap gap-1.5">
      {styles.map((s) => {
        const on = s.id === value;
        return (
          <button
            key={s.id}
            type="button"
            role="radio"
            aria-checked={on}
            title={s.id === jobStyle ? `${s.name} — ${t.editor.styleAsJob}` : s.name}
            onClick={() => onChange(s.id)}
            onKeyDown={(e) => {
              const i = styles.findIndex((x) => x.id === s.id);
              const d = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
              if (!d) return;
              e.preventDefault();
              const n = styles[(i + d + styles.length) % styles.length];
              if (n) onChange(n.id);
              (
                e.currentTarget.parentElement?.children[(i + d + styles.length) % styles.length] as
                  HTMLElement | undefined
              )?.focus();
            }}
            tabIndex={on ? 0 : -1}
            className={cx(
              "bg-surface-1 focus-visible:outline-accent-400 flex min-w-20 cursor-pointer items-center justify-center rounded-xl border px-2 py-1.5 focus-visible:outline-2",
              on
                ? "border-accent-500 ring-accent-500 ring-1"
                : "border-line hover:border-line-strong",
            )}
          >
            <StyleSample style={s} />
          </button>
        );
      })}
    </div>
  );
}

/** Название стиля по id. */
export function styleName(id: string): string {
  return (t.styles as Record<string, string>)[id] ?? id;
}
