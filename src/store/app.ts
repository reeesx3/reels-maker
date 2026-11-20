import { create } from "zustand";

import type { HwInfo } from "../lib/ipc";

interface AppState {
  /** Путь к выбранному исходному видео. */
  sourcePath: string | null;
  /** Текст ошибки для пользователя. */
  error: string | null;
  hwInfo: HwInfo | null;

  /** Выбрать файл и сбросить ошибку. */
  selectSource: (path: string) => void;
  setError: (error: string | null) => void;
  setHwInfo: (hwInfo: HwInfo) => void;
  /** Сбросить выбранный файл и ошибку. */
  resetSource: () => void;
}

export const useAppStore = create<AppState>()((set) => ({
  sourcePath: null,
  error: null,
  hwInfo: null,

  selectSource: (path) => set({ sourcePath: path, error: null }),
  setError: (error) => set({ error }),
  setHwInfo: (hwInfo) => set({ hwInfo }),
  resetSource: () => set({ sourcePath: null, error: null }),
}));
