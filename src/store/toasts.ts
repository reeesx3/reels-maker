import { create } from "zustand";

export interface Toast {
  id: number;
  text: string;
  /** Кнопка в тосте («Вернуть»). */
  action?: { label: string; run: () => void };
  tone?: "info" | "err";
}

interface ToastState {
  toasts: Toast[];
  show: (t: Omit<Toast, "id">, ms?: number) => void;
  dismiss: (id: number) => void;
}

let next = 1;

/** Короткие сообщения внизу окна (скрыт клип, ошибка копирования…). */
export const useToasts = create<ToastState>()((set, get) => ({
  toasts: [],
  show: (t, ms = 6000) => {
    const id = next++;
    set({ toasts: [...get().toasts.slice(-2), { ...t, id }] });
    setTimeout(() => get().dismiss(id), ms);
  },
  dismiss: (id) => set({ toasts: get().toasts.filter((t) => t.id !== id) }),
}));

export const toast = (t: Omit<Toast, "id">, ms?: number) => useToasts.getState().show(t, ms);
