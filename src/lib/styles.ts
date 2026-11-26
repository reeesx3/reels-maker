import { useEffect, useState } from "react";

import { ensureFont } from "./fonts";
import { listSubtitleStyles, type StyleOption } from "./ipc";
import { t } from "./strings";

let stylesCache: Promise<StyleOption[]> | null = null;

/** Стили субтитров (один запрос на всё время работы) и их шрифты. */
export function useStyles(): StyleOption[] {
  const [styles, setStyles] = useState<StyleOption[]>([]);
  useEffect(() => {
    let alive = true;
    stylesCache ??= listSubtitleStyles().then(async (list) => {
      await Promise.all(
        list
          .filter((s) => s.preview)
          .map((s) => ensureFont(s.preview!.fontFile, s.preview!.fontPath).catch(() => undefined)),
      );
      return list;
    });
    stylesCache
      .then((s) => alive && setStyles(s))
      .catch((err: unknown) => {
        stylesCache = null;
        console.error("Стили субтитров не загрузились", err);
      });
    return () => {
      alive = false;
    };
  }, []);
  return styles;
}

/** Название стиля по id. */
export function styleName(id: string): string {
  return (t.styles as Record<string, string>)[id] ?? id;
}
