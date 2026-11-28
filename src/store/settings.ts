import { create } from "zustand";

import { errorText } from "../lib/format";
import {
  getSettings,
  onModelProgress,
  setSettings,
  type ModelProgress,
  type SettingsPatch,
  type SettingsView,
} from "../lib/ipc";
import { setLanguage } from "../lib/strings";

interface SettingsState {
  /** `null` — ещё не загружены. */
  view: SettingsView | null;
  loadError: string | null;
  /** Прочитать `settings.json` (и применить язык интерфейса). */
  load: () => Promise<SettingsView | null>;
  /** Изменить настройки; отказ Rust — исключение с текстом на языке интерфейса. */
  patch: (p: SettingsPatch) => Promise<SettingsView>;
}

export const useSettings = create<SettingsState>()((set) => ({
  view: null,
  loadError: null,
  load: async () => {
    try {
      const view = await getSettings();
      setLanguage(view.settings.uiLanguage);
      set({ view, loadError: null });
      return view;
    } catch (err) {
      set({ loadError: errorText(err) });
      return null;
    }
  },
  patch: async (p) => {
    const view = await setSettings(p);
    setLanguage(view.settings.uiLanguage);
    set({ view });
    return view;
  },
}));

/** Идущие загрузки моделей (`model://progress`): мастер, настройки, индикатор в шапке. */
interface DownloadsState {
  byModel: Record<string, ModelProgress>;
}

export const useDownloads = create<DownloadsState>()(() => ({ byModel: {} }));

/** Слушатель `model://progress` на всё время работы приложения. */
export function startModelProgressListener(): () => void {
  let unlisten: (() => void) | undefined;
  let disposed = false;
  onModelProgress((e) => {
    useDownloads.setState((s) => ({ byModel: { ...s.byModel, [e.modelId]: e } }));
  })
    .then((fn) => (disposed ? fn() : (unlisten = fn)))
    .catch((err: unknown) => console.error("model://progress listener failed", err));
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/** Загрузка идёт (не завершилась, не отменена, без ошибки). */
export const isActiveDownload = (
  e: ModelProgress | undefined,
): e is ModelProgress & { phase: "waiting" | "download" | "verify" } =>
  !!e && (e.phase === "waiting" || e.phase === "download" || e.phase === "verify");
