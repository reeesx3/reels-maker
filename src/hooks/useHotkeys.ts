import { useEffect, useRef } from "react";

/**
 * Горячие клавиши по слоям: экран (0) → редактор (1) → окно поверх (2). Срабатывают только
 * клавиши самого верхнего открытого слоя; при вводе в поле — только помеченные
 * `inInput` (Esc, Ctrl+Enter, Ctrl+S).
 */
export interface Hotkey {
  /** `KeyboardEvent.key` (регистр не важен для букв) или `code` вида `"Slash"`. */
  key: string;
  ctrl?: boolean;
  shift?: boolean;
  /** Работает и при вводе в поле. */
  inInput?: boolean;
  handler: (e: KeyboardEvent) => void;
}

interface Scope {
  level: number;
  keys: () => readonly Hotkey[];
}

const scopes = new Set<Scope>();
let installed = false;

function typing(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true;
  if (target instanceof HTMLInputElement) {
    return !["range", "checkbox", "radio", "button", "submit"].includes(target.type);
  }
  return false;
}

function matches(h: Hotkey, e: KeyboardEvent): boolean {
  const ctrl = e.ctrlKey || e.metaKey;
  if (!!h.ctrl !== ctrl) return false;
  if (h.shift !== undefined && h.shift !== e.shiftKey) return false;
  return h.key.length === 1
    ? e.key.toLowerCase() === h.key.toLowerCase() || e.code === `Key${h.key.toUpperCase()}`
    : e.key === h.key || e.code === h.key;
}

function onKey(e: KeyboardEvent) {
  if (e.defaultPrevented || e.isComposing) return;
  let top = -1;
  for (const s of scopes) top = Math.max(top, s.level);
  const inInput = typing(e.target);
  for (const s of scopes) {
    if (s.level !== top) continue;
    for (const h of s.keys()) {
      if (!matches(h, e) || (inInput && !h.inInput)) continue;
      e.preventDefault();
      h.handler(e);
      return;
    }
  }
}

/** Подключить клавиши слоя `level`, пока компонент на экране и `active`. */
export function useHotkeys(level: number, keys: readonly Hotkey[], active = true) {
  const ref = useRef(keys);
  useEffect(() => {
    ref.current = keys;
  });
  useEffect(() => {
    if (!active) return;
    if (!installed) {
      window.addEventListener("keydown", onKey);
      installed = true;
    }
    const scope: Scope = { level, keys: () => ref.current };
    scopes.add(scope);
    return () => {
      scopes.delete(scope);
    };
  }, [level, active]);
}

/** Слой окна поверх: пока открыт, клавиши нижних слоёв не срабатывают. */
export function useModalLayer(active = true) {
  useHotkeys(2, [], active);
}
