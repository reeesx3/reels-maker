import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

import {
  DEFAULT_JOB_OPTIONS,
  type CropMode,
  type JobOptions,
  type SubtitleChoice,
} from "../lib/ipc";

/** Опции новой задачи на экране Import; запоминаются между запусками (перенос в настройки — этап 10). */
export interface ImportOptions {
  language: string;
  clipCount: number;
  subtitleStyle: SubtitleChoice;
  crop: CropMode;
}

interface OptionsState extends ImportOptions {
  set: (patch: Partial<ImportOptions>) => void;
}

export const CLIP_COUNT_MIN = 3;
export const CLIP_COUNT_MAX = 10;

export const useOptions = create<OptionsState>()(
  persist(
    (set) => ({
      language: "auto",
      clipCount: DEFAULT_JOB_OPTIONS.clipCount,
      subtitleStyle: "classic",
      crop: "auto",
      set: (patch) => set(patch),
    }),
    {
      name: "reels-maker:options",
      storage: createJSONStorage(() => localStorage),
      version: 1,
      partialize: ({ language, clipCount, subtitleStyle, crop }) => ({
        language,
        clipCount,
        subtitleStyle,
        crop,
      }),
    },
  ),
);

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
