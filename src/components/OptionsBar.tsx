/**
 * Опции новой задачи: язык видео, число роликов, стиль субтитров, кадр. Экран Import и раздел
 * настроек «Для новых видео» показывают одну и ту же строку (`settings.json` → `defaults`).
 */
import { useMemo } from "react";

import type { CropMode } from "../lib/ipc";
import { languageOptions } from "../lib/languages";
import { getLang, t } from "../lib/strings";
import { CLIP_COUNT_MAX, CLIP_COUNT_MIN, useOptions } from "../store/options";
import { cx } from "../ui/cx";
import { Combobox, Segmented, Stepper } from "../ui";
import { StylePicker } from "./common";

const cropOptions = (): readonly { value: CropMode; label: string }[] => [
  { value: "auto", label: t.crop.auto },
  { value: "center", label: t.crop.center },
  { value: "blur", label: t.crop.blur },
];

export function OptionsBar({ align = "center" }: { align?: "center" | "start" }) {
  const o = useOptions();
  const lang = getLang();
  const languages = useMemo(() => languageOptions(lang), [lang]);
  const label = "text-dim mb-1 block text-[11px] tracking-wide uppercase";
  return (
    <section
      aria-label={t.import.optionsLabel}
      className={cx(
        "flex w-full max-w-4xl flex-wrap items-end gap-x-6 gap-y-3",
        align === "center" ? "justify-center" : "justify-start",
      )}
    >
      <div className="w-60">
        <span className={label}>{t.import.optLanguage}</span>
        <Combobox
          value={o.language}
          options={languages}
          onChange={(language) => o.set({ language })}
          label={t.import.optLanguage}
          searchPlaceholder={t.import.langSearch}
          emptyText={t.import.langNone}
        />
      </div>
      <div>
        <span className={label}>{t.import.optClips}</span>
        <Stepper
          value={o.clipCount}
          min={CLIP_COUNT_MIN}
          max={CLIP_COUNT_MAX}
          onChange={(clipCount) => o.set({ clipCount })}
          label={t.import.optClips}
          decLabel={t.import.fewer}
          incLabel={t.import.more}
        />
      </div>
      <div>
        <span className={label}>{t.import.optSubtitles}</span>
        <StylePicker
          value={o.subtitleStyle}
          onChange={(subtitleStyle) => o.set({ subtitleStyle })}
          label={t.import.optSubtitles}
        />
      </div>
      <div>
        <span className={label}>{t.import.optCrop}</span>
        <Segmented
          value={o.crop}
          options={cropOptions()}
          onChange={(crop) => o.set({ crop })}
          label={t.import.optCrop}
        />
      </div>
    </section>
  );
}
