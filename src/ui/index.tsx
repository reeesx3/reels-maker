/**
 * Набор компонентов интерфейса (этап 9): один стиль для всех экранов. Цвета и радиусы —
 * токены `@theme` в `index.css`. Тексты — из `lib/strings.ts`.
 */
import {
  useEffect,
  useId,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type ReactNode,
} from "react";

import { t } from "../lib/strings";
import { cx } from "./cx";

// ---------------------------------------------------------------------------
// Кнопки
// ---------------------------------------------------------------------------

type ButtonKind = "primary" | "secondary" | "ghost" | "danger";

export function Button({
  kind = "secondary",
  size = "md",
  className,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { kind?: ButtonKind; size?: "sm" | "md" }) {
  return (
    <button
      type="button"
      {...rest}
      className={cx(
        "focus-visible:outline-accent-400 inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-xl font-medium whitespace-nowrap transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 disabled:cursor-not-allowed disabled:opacity-45",
        size === "sm" ? "px-3 py-1.5 text-xs" : "px-4 py-2 text-sm",
        kind === "primary" && "bg-accent-600 hover:bg-accent-500 active:bg-accent-700 text-white",
        kind === "secondary" && "bg-surface-3 text-fg hover:bg-zinc-700 active:bg-zinc-900",
        kind === "ghost" && "text-muted hover:text-fg hover:bg-surface-3",
        kind === "danger" && "bg-red-800 text-white hover:bg-red-700",
        className,
      )}
    />
  );
}

/** Клавиша в подсказке. */
export function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd className="border-line-strong text-muted inline-block rounded-md border border-b-2 px-1.5 font-mono text-[11px] leading-4">
      {children}
    </kbd>
  );
}

export function Spinner({ className }: { className?: string }) {
  return (
    <span
      aria-hidden
      className={cx(
        "border-accent-400 inline-block size-4 animate-spin rounded-full border-2 border-t-transparent",
        className,
      )}
    />
  );
}

export function ProgressBar({ pct, className }: { pct: number; className?: string }) {
  return (
    <div
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(pct)}
      className={cx("bg-surface-3 h-1.5 overflow-hidden rounded-full", className)}
    >
      <div
        className="bg-accent-500 h-full rounded-full transition-[width] duration-200"
        style={{ width: `${Math.max(0, Math.min(100, pct))}%` }}
      />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Бейджи, предупреждения, пустые состояния
// ---------------------------------------------------------------------------

export type Tone = "neutral" | "ok" | "warn" | "err" | "info" | "accent";

const TONES: Record<Tone, string> = {
  neutral: "border-line text-muted",
  ok: "border-emerald-500/40 text-emerald-300",
  warn: "border-amber-500/40 text-amber-300",
  err: "border-red-500/40 text-red-300",
  info: "border-sky-500/40 text-sky-300",
  accent: "border-accent-400/40 text-accent-300",
};

export function Badge({ tone = "neutral", children }: { tone?: Tone; children: ReactNode }) {
  return (
    <span
      className={cx(
        "inline-flex items-center rounded-md border px-1.5 text-[11px] leading-[18px] whitespace-nowrap",
        TONES[tone],
      )}
    >
      {children}
    </span>
  );
}

export function Alert({
  tone = "warn",
  children,
  action,
}: {
  tone?: "warn" | "err" | "info";
  children: ReactNode;
  action?: ReactNode;
}) {
  const colors =
    tone === "err"
      ? "border-red-500/40 bg-red-500/10 text-red-200"
      : tone === "info"
        ? "border-sky-500/40 bg-sky-500/10 text-sky-100"
        : "border-amber-500/40 bg-amber-500/10 text-amber-100";
  return (
    <div
      role={tone === "err" ? "alert" : undefined}
      className={cx(
        "flex flex-wrap items-center gap-3 rounded-xl border px-4 py-2.5 text-sm",
        colors,
      )}
    >
      <div className="min-w-0 flex-1 select-text">{children}</div>
      {action}
    </div>
  );
}

export function EmptyState({
  icon,
  title,
  text,
  actions,
}: {
  icon?: ReactNode;
  title: string;
  text?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="text-muted flex flex-col items-center gap-2 px-6 py-10 text-center">
      {icon && <div className="text-3xl opacity-60">{icon}</div>}
      <p className="text-fg text-base">{title}</p>
      {text && <p className="max-w-md text-sm">{text}</p>}
      {actions && <div className="mt-2 flex flex-wrap justify-center gap-2">{actions}</div>}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Переключатели
// ---------------------------------------------------------------------------

/** Сегменты (радиогруппа): ←/→ — соседний вариант. */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
  size = "md",
}: {
  value: T;
  options: readonly { value: T; label: ReactNode; title?: string }[];
  onChange: (v: T) => void;
  label: string;
  size?: "sm" | "md";
}) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const idx = options.findIndex((o) => o.value === value);
  const move = (d: number) => {
    const n = (idx + d + options.length) % options.length;
    const o = options[n];
    if (o) {
      onChange(o.value);
      refs.current[n]?.focus();
    }
  };
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className="border-line bg-surface-1 inline-flex overflow-hidden rounded-xl border"
      onKeyDown={(e) => {
        if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
          e.preventDefault();
          move(e.key === "ArrowRight" ? 1 : -1);
        }
      }}
    >
      {options.map((o, i) => {
        const on = o.value === value;
        return (
          <button
            key={o.value}
            ref={(el) => {
              refs.current[i] = el;
            }}
            type="button"
            role="radio"
            aria-checked={on}
            tabIndex={on ? 0 : -1}
            title={o.title}
            onClick={() => onChange(o.value)}
            className={cx(
              "border-line focus-visible:outline-accent-400 cursor-pointer border-r whitespace-nowrap transition-colors last:border-r-0 focus-visible:-outline-offset-2 focus-visible:outline-2",
              size === "sm" ? "px-2.5 py-1 text-xs" : "px-3 py-1.5 text-sm",
              on ? "bg-accent-600 text-white" : "text-muted hover:text-fg hover:bg-surface-3",
            )}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

/** Число с кнопками − / +. */
export function Stepper({
  value,
  min,
  max,
  onChange,
  label,
  decLabel,
  incLabel,
}: {
  value: number;
  min: number;
  max: number;
  onChange: (v: number) => void;
  label: string;
  decLabel: string;
  incLabel: string;
}) {
  return (
    <div
      role="spinbutton"
      tabIndex={0}
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      onKeyDown={(e) => {
        if (e.key === "ArrowUp" || e.key === "ArrowRight") {
          e.preventDefault();
          onChange(Math.min(max, value + 1));
        }
        if (e.key === "ArrowDown" || e.key === "ArrowLeft") {
          e.preventDefault();
          onChange(Math.max(min, value - 1));
        }
      }}
      className="border-line bg-surface-1 focus-visible:outline-accent-400 inline-flex items-center rounded-xl border focus-visible:outline-2"
    >
      <button
        type="button"
        tabIndex={-1}
        aria-label={decLabel}
        disabled={value <= min}
        onClick={() => onChange(Math.max(min, value - 1))}
        className="text-muted hover:text-fg cursor-pointer px-3 py-1.5 disabled:opacity-30"
      >
        −
      </button>
      <span className="min-w-6 text-center text-sm font-semibold tabular-nums">{value}</span>
      <button
        type="button"
        tabIndex={-1}
        aria-label={incLabel}
        disabled={value >= max}
        onClick={() => onChange(Math.min(max, value + 1))}
        className="text-muted hover:text-fg cursor-pointer px-3 py-1.5 disabled:opacity-30"
      >
        +
      </button>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Выпадающий список с поиском (язык видео)
// ---------------------------------------------------------------------------

export interface ComboOption {
  value: string;
  label: string;
  /** Подпись справа (например, название на своём языке). */
  hint?: string;
  group?: string;
}

export function Combobox({
  value,
  options,
  onChange,
  label,
  searchPlaceholder,
  emptyText,
  className,
}: {
  value: string;
  options: readonly ComboOption[];
  onChange: (v: string) => void;
  label: string;
  searchPlaceholder: string;
  emptyText: string;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState("");
  const [active, setActive] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const listId = useId();
  const current = options.find((o) => o.value === value);
  const query = q.trim().toLowerCase();
  const shown = query
    ? options.filter(
        (o) =>
          o.label.toLowerCase().includes(query) ||
          o.value.toLowerCase().startsWith(query) ||
          (o.hint ?? "").toLowerCase().includes(query),
      )
    : options;

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);

  const choose = (o: ComboOption | undefined) => {
    if (!o) return;
    onChange(o.value);
    setOpen(false);
    setQ("");
  };

  return (
    <div ref={root} className={cx("relative", className)}>
      <button
        type="button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={`${label}: ${current?.label ?? value}`}
        onClick={() => {
          setOpen((o) => !o);
          setActive(0);
          setTimeout(() => input.current?.focus(), 0);
        }}
        className="border-line bg-surface-1 hover:border-line-strong focus-visible:outline-accent-400 flex w-full cursor-pointer items-center gap-2 rounded-xl border px-3 py-1.5 text-left text-sm focus-visible:outline-2"
      >
        <span className="min-w-0 flex-1 truncate">{current?.label ?? value}</span>
        <span aria-hidden className="text-dim text-xs">
          ▾
        </span>
      </button>
      {open && (
        <div className="border-line bg-surface-2 shadow-pop absolute z-30 mt-1 w-72 rounded-xl border p-1.5">
          <input
            ref={input}
            value={q}
            onChange={(e) => {
              setQ(e.target.value);
              setActive(0);
            }}
            role="combobox"
            aria-controls={listId}
            aria-expanded
            aria-activedescendant={`${listId}-${active}`}
            placeholder={searchPlaceholder}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setActive((a) => Math.min(shown.length - 1, a + 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setActive((a) => Math.max(0, a - 1));
              } else if (e.key === "Enter") {
                e.preventDefault();
                choose(shown[active]);
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                setOpen(false);
              }
            }}
            className="border-line bg-surface-1 focus:border-accent-500 mb-1 w-full rounded-lg border px-2.5 py-1.5 text-sm outline-none"
          />
          <ul id={listId} role="listbox" aria-label={label} className="max-h-72 overflow-y-auto">
            {shown.length === 0 && <li className="text-dim px-2.5 py-2 text-sm">{emptyText}</li>}
            {shown.map((o, i) => {
              const header = !query && o.group && o.group !== shown[i - 1]?.group;
              return (
                <li key={o.value} role="presentation">
                  {header && (
                    <div className="text-dim px-2.5 pt-2 pb-1 text-[11px] tracking-wide uppercase">
                      {o.group}
                    </div>
                  )}
                  <div
                    id={`${listId}-${i}`}
                    role="option"
                    aria-selected={o.value === value}
                    onMouseEnter={() => setActive(i)}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      choose(o);
                    }}
                    className={cx(
                      "flex cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-sm",
                      i === active && "bg-surface-3",
                      o.value === value && "text-accent-300",
                    )}
                  >
                    <span className="min-w-0 flex-1 truncate">{o.label}</span>
                    {o.hint && <span className="text-dim text-xs">{o.hint}</span>}
                    {o.value === value && <span aria-hidden>✓</span>}
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Меню
// ---------------------------------------------------------------------------

export interface MenuItem {
  label: ReactNode;
  onSelect: () => void;
  disabled?: boolean;
  hint?: ReactNode;
}

export function Menu({
  label,
  trigger,
  items,
  align = "right",
}: {
  label: string;
  trigger: ReactNode;
  items: readonly MenuItem[];
  align?: "left" | "right";
}) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    first.current?.focus();
    const close = (e: MouseEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);
  return (
    <div ref={root} className="relative">
      <Button
        size="sm"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={label}
        onClick={() => setOpen((o) => !o)}
      >
        {trigger}
      </Button>
      {open && (
        <div
          role="menu"
          aria-label={label}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.stopPropagation();
              setOpen(false);
            }
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              const btns = Array.from(
                e.currentTarget.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"),
              );
              const i = btns.indexOf(document.activeElement as HTMLButtonElement);
              btns[(i + (e.key === "ArrowDown" ? 1 : -1) + btns.length) % btns.length]?.focus();
            }
          }}
          className={cx(
            "border-line bg-surface-2 shadow-pop absolute z-30 mt-1 min-w-48 rounded-xl border p-1",
            align === "right" ? "right-0" : "left-0",
          )}
        >
          {items.map((it, i) => (
            <button
              key={i}
              ref={i === 0 ? first : undefined}
              type="button"
              role="menuitem"
              disabled={it.disabled}
              onClick={() => {
                setOpen(false);
                it.onSelect();
              }}
              className="hover:bg-surface-3 focus:bg-surface-3 flex w-full cursor-pointer items-center gap-3 rounded-lg px-3 py-1.5 text-left text-sm outline-none disabled:cursor-not-allowed disabled:opacity-40"
            >
              <span className="flex-1">{it.label}</span>
              {it.hint}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Диалоги
// ---------------------------------------------------------------------------

/**
 * Модальное окно на `<dialog>`: фокус внутри, Esc закрывает (`onCancel` может запретить —
 * вернуть `false`), клик по подложке закрывает.
 */
export function Dialog({
  title,
  children,
  footer,
  onClose,
  onCancel,
  className,
  bare = false,
}: {
  title?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  onClose: () => void;
  /** Esc или подложка; `false` — не закрывать. */
  onCancel?: () => boolean | void;
  className?: string;
  /** Без заголовка и отступов (своя раскладка внутри). */
  bare?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (d && !d.open) d.showModal();
  }, []);
  const tryClose = () => {
    if (onCancel?.() === false) return;
    ref.current?.close();
  };
  return (
    <dialog
      ref={ref}
      onClose={onClose}
      onCancel={(e) => {
        e.preventDefault();
        tryClose();
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) tryClose();
      }}
      className={cx(
        "border-line bg-surface-1 text-fg shadow-modal m-auto max-h-[90vh] overflow-hidden rounded-2xl border p-0 backdrop:bg-black/65",
        className ?? "w-[min(30rem,92vw)]",
      )}
    >
      {bare ? (
        children
      ) : (
        <div className="flex max-h-[90vh] flex-col">
          {title && <h2 className="px-5 pt-5 text-base font-semibold">{title}</h2>}
          <div className="text-muted overflow-y-auto px-5 py-3 text-sm select-text">{children}</div>
          {footer && <div className="flex flex-wrap justify-end gap-2 px-5 pb-5">{footer}</div>}
        </div>
      )}
    </dialog>
  );
}

/** Подтверждение: возвращает выбор через `onAnswer`. */
export function Confirm({
  title,
  text,
  confirm,
  cancel = t.app.cancel,
  danger = false,
  extra,
  onAnswer,
}: {
  title: string;
  text?: ReactNode;
  confirm: string;
  cancel?: string;
  danger?: boolean;
  /** Третья кнопка (например, «Отменить правки»). */
  extra?: { label: string; onClick: () => void };
  onAnswer: (ok: boolean) => void;
}) {
  const answered = useRef(false);
  const answer = (ok: boolean) => {
    if (answered.current) return;
    answered.current = true;
    onAnswer(ok);
  };
  return (
    <Dialog
      title={title}
      onClose={() => answer(false)}
      footer={
        <>
          {extra && (
            <Button
              onClick={() => {
                answered.current = true;
                extra.onClick();
              }}
            >
              {extra.label}
            </Button>
          )}
          <Button onClick={() => answer(false)}>{cancel}</Button>
          <Button kind={danger ? "danger" : "primary"} autoFocus onClick={() => answer(true)}>
            {confirm}
          </Button>
        </>
      }
    >
      {text}
    </Dialog>
  );
}
