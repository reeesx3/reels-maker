/** Язык интерфейса и формы множественного числа (без i18n-библиотек). */

export type Lang = "ru" | "en";

let current: Lang = "ru";

/** Текущий язык интерфейса (меняет `setLanguage` из `strings.ts`). */
export const getLang = (): Lang => current;

export function setCurrentLang(l: Lang): void {
  current = l;
}

/** Локаль для `Intl`: числа, даты, названия языков. */
export const locale = (): string => (current === "en" ? "en-US" : "ru-RU");

/** Три формы слова: `[одна, несколько, много]`; у английского — `[one, other, other]`. */
export type PluralForms = readonly [string, string, string];

const rules = new Map<Lang, Intl.PluralRules>();

/** Число и слово в нужной форме: `plural(5, ["ролик", "ролика", "роликов"])` → «5 роликов». */
export function plural(n: number, [one, few, many]: PluralForms): string {
  let r = rules.get(current);
  if (!r) {
    r = new Intl.PluralRules(locale());
    rules.set(current, r);
  }
  const cat = r.select(n);
  const word = cat === "one" ? one : cat === "few" ? few : many;
  return `${n} ${word}`;
}
