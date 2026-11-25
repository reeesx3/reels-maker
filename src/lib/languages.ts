import type { ComboOption } from "../ui";
import { t } from "./strings";

/**
 * Языки whisper (`-l`) — тот же список, что `pipeline/transcribe/languages.rs`. Названия —
 * через `Intl.DisplayNames` (на этапе 10 — на языке интерфейса без своей таблицы).
 */
export const WHISPER_LANGUAGES = [
  "en",
  "zh",
  "de",
  "es",
  "ru",
  "ko",
  "fr",
  "ja",
  "pt",
  "tr",
  "pl",
  "ca",
  "nl",
  "ar",
  "sv",
  "it",
  "id",
  "hi",
  "fi",
  "vi",
  "he",
  "uk",
  "el",
  "ms",
  "cs",
  "ro",
  "da",
  "hu",
  "ta",
  "no",
  "th",
  "ur",
  "hr",
  "bg",
  "lt",
  "la",
  "mi",
  "ml",
  "cy",
  "sk",
  "te",
  "fa",
  "lv",
  "bn",
  "sr",
  "az",
  "sl",
  "kn",
  "et",
  "mk",
  "br",
  "eu",
  "is",
  "hy",
  "ne",
  "mn",
  "bs",
  "kk",
  "sq",
  "sw",
  "gl",
  "mr",
  "pa",
  "si",
  "km",
  "sn",
  "yo",
  "so",
  "af",
  "oc",
  "ka",
  "be",
  "tg",
  "sd",
  "gu",
  "am",
  "yi",
  "lo",
  "uz",
  "fo",
  "ht",
  "ps",
  "tk",
  "nn",
  "mt",
  "sa",
  "lb",
  "my",
  "bo",
  "tl",
  "mg",
  "as",
  "tt",
  "haw",
  "ln",
  "ha",
  "ba",
  "jw",
  "su",
  "yue",
] as const;

/** Закреплены сверху. */
const PINNED = ["ru", "en"] as const;
/** У whisper свои коды, у `Intl` — стандартные. */
const INTL_CODE: Record<string, string> = { jw: "jv" };

function names(uiLang: string) {
  let shown: Intl.DisplayNames | null = null;
  try {
    shown = new Intl.DisplayNames([uiLang], { type: "language" });
  } catch {
    shown = null;
  }
  return (code: string) => {
    const n = shown?.of(INTL_CODE[code] ?? code);
    return n && n !== code ? n.charAt(0).toUpperCase() + n.slice(1) : code;
  };
}

/** Варианты для выбора языка видео: «Определить автоматически», закреплённые, все. */
export function languageOptions(uiLang = "ru"): ComboOption[] {
  const name = names(uiLang);
  const own = (code: string) => {
    try {
      const n = new Intl.DisplayNames([INTL_CODE[code] ?? code], { type: "language" }).of(
        INTL_CODE[code] ?? code,
      );
      return n && n !== code ? n : undefined;
    } catch {
      return undefined;
    }
  };
  const rest = WHISPER_LANGUAGES.filter((c) => !(PINNED as readonly string[]).includes(c))
    .map((c) => ({ value: c, label: name(c), hint: own(c), group: t.import.langAll }))
    .sort((a, b) => a.label.localeCompare(b.label, uiLang));
  return [
    { value: "auto", label: t.import.langAuto, group: t.import.langPinned },
    ...PINNED.map((c) => ({ value: c, label: name(c), hint: own(c), group: t.import.langPinned })),
    ...rest,
  ];
}
