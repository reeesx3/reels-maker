import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

import type { HwInfo } from "../lib/ipc";

export type Screen = "import" | "progress" | "results";

interface AppState {
  /** Текущий экран (без роутера). */
  screen: Screen;
  /** Задача, открытая на экране Progress или Results. */
  jobId: string | null;
  /** Последний перетащенный или выбранный файл (dev-панель показывает его ffprobe). */
  sourcePath: string | null;
  /** Текст ошибки для пользователя на экране Import. */
  error: string | null;
  hwInfo: HwInfo | null;

  /** Открыть экран прогресса задачи. */
  openJob: (jobId: string) => void;
  /** Открыть экран результатов готовой задачи. */
  openResults: (jobId: string) => void;
  /** Вернуться на экран Import. */
  goImport: () => void;
  selectSource: (path: string | null) => void;
  setError: (error: string | null) => void;
  setHwInfo: (hwInfo: HwInfo) => void;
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
      openResults: (jobId) => set({ screen: "results", jobId, error: null }),
      goImport: () => set({ screen: "import", error: null }),
      selectSource: (path) => set({ sourcePath: path }),
      setError: (error) => set({ error }),
      setHwInfo: (hwInfo) => set({ hwInfo }),
    }),
    {
      name: "reels-maker:app",
      storage: createJSONStorage(() => sessionStorage),
      partialize: (s) => ({ screen: s.screen, jobId: s.jobId }),
    },
  ),
);
