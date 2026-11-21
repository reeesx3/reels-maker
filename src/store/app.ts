import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

import type { HwInfo } from "../lib/ipc";

export type Screen = "import" | "progress";

interface AppState {
  /** Текущий экран (без роутера). */
  screen: Screen;
  /** Задача, открытая на экране Progress. */
  jobId: string | null;
  /** Путь к выбранному исходному видео. */
  sourcePath: string | null;
  /** Текст ошибки для пользователя. */
  error: string | null;
  hwInfo: HwInfo | null;

  /** Открыть экран прогресса задачи. */
  openJob: (jobId: string) => void;
  /** Вернуться на экран Import. */
  goImport: () => void;
  /** Выбрать файл и сбросить ошибку. */
  selectSource: (path: string) => void;
  setError: (error: string | null) => void;
  setHwInfo: (hwInfo: HwInfo) => void;
  /** Сбросить выбранный файл и ошибку. */
  resetSource: () => void;
}

/**
 * `screen` и `jobId` хранятся в sessionStorage: после перезагрузки WebView (F5 в dev)
 * открывается тот же экран, а состояние задачи перечитывается через `get_job`.
 */
export const useAppStore = create<AppState>()(
  persist(
    (set) => ({
      screen: "import",
      jobId: null,
      sourcePath: null,
      error: null,
      hwInfo: null,

      openJob: (jobId) => set({ screen: "progress", jobId, error: null }),
      goImport: () => set({ screen: "import", error: null }),
      selectSource: (path) => set({ sourcePath: path, error: null }),
      setError: (error) => set({ error }),
      setHwInfo: (hwInfo) => set({ hwInfo }),
      resetSource: () => set({ sourcePath: null, error: null }),
    }),
    {
      name: "reels-maker:app",
      storage: createJSONStorage(() => sessionStorage),
      partialize: (s) => ({ screen: s.screen, jobId: s.jobId }),
    },
  ),
);
