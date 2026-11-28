/**
 * Тексты интерфейса: русский (`strings/ru.ts`) и английский (`strings/en.ts`) каталоги одной
 * формы (`Strings`). `t` — живая привязка ES-модуля: после `setLanguage` все обращения
 * `t.x.y` видят новый язык; экраны перерисовываются по `useUiLang` (контейнер экранов в
 * `App` перемонтируется по ключу языка).
 */

import { create } from "zustand";

import { en } from "./strings/en";
import { getLang, setCurrentLang, type Lang } from "./strings/lang";
import { ru, type Strings } from "./strings/ru";

export { getLang, locale, plural, type Lang, type PluralForms } from "./strings/lang";
export { LANG_NAMES, RENDER_FAILED_PREFIXES, type Strings } from "./strings/ru";

const catalogs: Record<Lang, Strings> = { ru, en };

/** Тексты текущего языка. */
export let t: Strings = ru;

interface UiLangState {
  lang: Lang;
}

/** Язык интерфейса для перерисовки (компоненты подписываются на `lang`). */
export const useUiLang = create<UiLangState>()(() => ({ lang: getLang() }));

/** Сменить язык интерфейса сразу на всех экранах. */
export function setLanguage(l: Lang): void {
  if (l === getLang() && t === catalogs[l]) return;
  setCurrentLang(l);
  t = catalogs[l];
  document.documentElement.lang = l;
  useUiLang.setState({ lang: l });
}
