import { useEffect, useState } from "react";

import { ensureFont } from "./fonts";
import { listSubtitleStyles, type StyleOption } from "./ipc";
import { getLang, t, type Lang } from "./strings";

/** Названия стилей приходят на языке интерфейса — кэш по языку. */
const stylesCache = new Map<Lang, Promise<StyleOption[]>>();

/** Стили субтитров (один запрос на язык) и их шрифты. */
export function useStyles(): StyleOption[] {
  const [styles, setStyles] = useState<StyleOption[]>([]);
  useEffect(() => {
    let alive = true;
    const lang = getLang();
    let pending = stylesCache.get(lang);
    pending ??= listSubtitleStyles().then(async (list) => {
      await Promise.all(
        list
          .filter((s) => s.preview)
          .map((s) => ensureFont(s.preview!.fontFile, s.preview!.fontPath).catch(() => undefined)),
      );
      return list;
    });
    stylesCache.set(lang, pending);
    pending
      .then((s) => alive && setStyles(s))
      .catch((err: unknown) => {
        stylesCache.delete(lang);
        console.error("subtitle styles failed to load", err);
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
