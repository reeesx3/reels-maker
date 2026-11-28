import { create } from "zustand";

import {
  DEFAULT_JOB_OPTIONS,
  type CropMode,
  type JobOptions,
  type SubtitleChoice,
} from "../lib/ipc";
import { useSettings } from "./settings";

/**
 * Опции новой задачи на экране Import. С этапа 10 хранятся в `settings.json` (`defaults`):
 * строка опций Import и раздел «Для новых видео» в настройках правят одно и то же.
 */
export interface ImportOptions {
  language: string;
  clipCount: number;
  subtitleStyle: SubtitleChoice;
  crop: CropMode;
}

interface OptionsState extends ImportOptions {
  /** Изменить (сразу на экране, затем `set_settings`; отказ — откат). */
  set: (patch: Partial<ImportOptions>) => void;
}

export const CLIP_COUNT_MIN = 3;
export const CLIP_COUNT_MAX = 10;

/** Ключ опций этапа 9 в localStorage (переносится в `settings.json` один раз). */
const LEGACY_KEY = "reels-maker:options";

export const useOptions = create<OptionsState>()((set, get) => ({
  language: "auto",
  clipCount: DEFAULT_JOB_OPTIONS.clipCount,
  subtitleStyle: "classic",
  crop: "auto",
  set: (patch) => {
    const before = get();
    set(patch);
    useSettings
      .getState()
      .patch({ defaults: patch })
      .catch((err: unknown) => {
        console.error("defaults not saved", err);
        set({
          language: before.language,
          clipCount: before.clipCount,
          subtitleStyle: before.subtitleStyle,
          crop: before.crop,
        });
      });
  },
}));

/** Опции из настроек (после загрузки и при каждом изменении в разделе настроек). */
export function syncOptionsFromSettings(): () => void {
  const apply = () => {
    const d = useSettings.getState().view?.settings.defaults;
    if (d) {
      useOptions.setState({
        language: d.language,
        clipCount: d.clipCount,
        subtitleStyle: d.subtitleStyle,
        crop: d.crop,
      });
    }
  };
  apply();
  return useSettings.subscribe(apply);
}

/**
 * Перенос опций этапа 9 из localStorage в `settings.json` — один раз: после переноса ключ
 * удаляется. Неверные значения Rust отклонит — тогда остаются значения по умолчанию.
 */
export async function migrateLegacyOptions(): Promise<void> {
  const raw = localStorage.getItem(LEGACY_KEY);
  if (raw === null) return;
  try {
    const parsed = JSON.parse(raw) as { state?: Partial<ImportOptions> };
    const s = parsed.state ?? {};
    const defaults: Partial<ImportOptions> = {};
    if (typeof s.language === "string") defaults.language = s.language;
    if (typeof s.clipCount === "number") defaults.clipCount = s.clipCount;
    if (typeof s.subtitleStyle === "string") defaults.subtitleStyle = s.subtitleStyle;
    if (typeof s.crop === "string") defaults.crop = s.crop;
    if (Object.keys(defaults).length > 0) {
      await useSettings.getState().patch({ defaults });
    }
  } catch (err) {
    console.error("legacy options not migrated", err);
  }
  localStorage.removeItem(LEGACY_KEY);
}

/** Опции задачи из выбора на экране. */
export function jobOptions(o: ImportOptions): JobOptions {
  return {
    ...DEFAULT_JOB_OPTIONS,
    language: o.language,
    clipCount: Math.min(CLIP_COUNT_MAX, Math.max(CLIP_COUNT_MIN, o.clipCount)),
    subtitleStyle: o.subtitleStyle,
    crop: o.crop,
  };
}
