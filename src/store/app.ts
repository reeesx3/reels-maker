import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

import type { HwInfo } from "../lib/ipc";

export type Screen = "import" | "progress" | "clips" | "settings" | "onboarding";

/** Раздел экрана настроек, к которому прокрутить при открытии. */
export type SettingsSection =
  "keys" | "speech" | "folder" | "defaults" | "language" | "updates" | "about";

interface AppState {
  /** Текущий экран (без роутера). */
  screen: Screen;
  /** Задача, открытая на экране Progress или «Ролики». */
  jobId: string | null;
  /** Последний перетащенный или выбранный файл (dev-панель показывает его ffprobe). */
  sourcePath: string | null;
  /** Текст ошибки для пользователя на экране Import. */
  error: string | null;
  hwInfo: HwInfo | null;
  /** Окно горячих клавиш. */
  helpOpen: boolean;
  /** Экран, на который вернуться из настроек и мастера. */
  prevScreen: Exclude<Screen, "settings" | "onboarding">;
  /** Раздел настроек, к которому прокрутить. */
  settingsSection: SettingsSection | null;

  /** Открыть экран прогресса задачи. */
  openJob: (jobId: string) => void;
  /** Открыть экран роликов готовой задачи. */
  openClips: (jobId: string) => void;
  /** Вернуться на экран Import. */
  goImport: () => void;
  selectSource: (path: string | null) => void;
  setError: (error: string | null) => void;
  setHwInfo: (hwInfo: HwInfo) => void;
  setHelp: (open: boolean) => void;
  /** Открыть настройки (с любого экрана, кроме мастера). */
  openSettings: (section?: SettingsSection) => void;
  /** Открыть мастер первого запуска. */
  openOnboarding: () => void;
  /** Закрыть настройки или мастер — на прежний экран. */
  goBack: () => void;
}

/**
 * `screen` и `jobId` хранятся в sessionStorage: после перезагрузки WebView (F5 в dev)
 * открывается тот же экран, а состояние задачи перечитывается. Неизвестный экран
 * (`"results"` до этапа 9) — Import.
 */
export const useAppStore = create<AppState>()(
  persist(
    (set) => ({
      screen: "import",
      jobId: null,
      sourcePath: null,
      error: null,
      hwInfo: null,
      helpOpen: false,
      prevScreen: "import",
      settingsSection: null,

      openJob: (jobId) => set({ screen: "progress", jobId, error: null }),
      openClips: (jobId) => set({ screen: "clips", jobId, error: null }),
      goImport: () => set({ screen: "import", error: null }),
      selectSource: (path) => set({ sourcePath: path }),
      setError: (error) => set({ error }),
      setHwInfo: (hwInfo) => set({ hwInfo }),
      setHelp: (helpOpen) => set({ helpOpen }),
      openSettings: (section) =>
        set((s) =>
          s.screen === "onboarding"
            ? {}
            : {
                screen: "settings",
                settingsSection: section ?? null,
                prevScreen: s.screen === "settings" ? s.prevScreen : s.screen,
              },
        ),
      openOnboarding: () =>
        set((s) => ({
          screen: "onboarding",
          prevScreen:
            s.screen === "settings" || s.screen === "onboarding" ? s.prevScreen : s.screen,
        })),
      goBack: () =>
        set((s) => ({
          screen: s.prevScreen === "import" || s.jobId ? s.prevScreen : "import",
          settingsSection: null,
        })),
    }),
    {
      name: "reels-maker:app",
      storage: createJSONStorage(() => sessionStorage),
      // Настройки и мастер после перезагрузки не восстанавливаются: мастер решает запуск.
      partialize: (s) => ({
        screen: s.screen === "settings" || s.screen === "onboarding" ? s.prevScreen : s.screen,
        jobId: s.jobId,
      }),
      merge: (persisted, current) => {
        const p = (persisted ?? {}) as Partial<AppState> & { screen?: string };
        const screen: Screen =
          p.screen === "progress" || p.screen === "clips" ? p.screen : "import";
        return { ...current, jobId: p.jobId ?? null, screen };
      },
    },
  ),
);
