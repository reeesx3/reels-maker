/**
 * Все тексты интерфейса в одном месте. Этап 10 добавит английский: второй объект той же
 * формы (`typeof ru`) и выбор языка — экраны менять не придётся.
 */

/** Число и слово в нужном падеже: plural(5, ["ролик", "ролика", "роликов"]) → «5 роликов». */
export function plural(n: number, [one, few, many]: readonly [string, string, string]): string {
  const d10 = n % 10;
  const d100 = n % 100;
  const word =
    d10 === 1 && d100 !== 11 ? one : d10 >= 2 && d10 <= 4 && (d100 < 12 || d100 > 14) ? few : many;
  return `${n} ${word}`;
}

const ru = {
  app: {
    name: "Reels Maker",
    tagline: "Вертикальные ролики 9:16 с субтитрами из горизонтального видео",
    keys: "Ключи AI",
    about: "О программе",
    hotkeys: "Горячие клавиши",
    back: "← На главную",
    newVideo: "← Новое видео",
    close: "Закрыть",
    cancel: "Отмена",
    loading: "Загрузка…",
    openLog: "Открыть журнал",
    retry: "Повторить",
  },
  import: {
    drop: "Перетащите видео сюда",
    dropHint: (exts: string) =>
      `${exts} · обработка начнётся сразу, ролики появятся в папке «Видео»`,
    or: "или",
    pick: "Выбрать файл",
    starting: "Запуск обработки…",
    notVideo: (name: string, exts: string) => `«${name}» — не видеофайл. Поддерживаются: ${exts}.`,
    pickFailed: (err: string) => `Не удалось открыть диалог выбора файла: ${err}`,
    empty: "Здесь появятся ваши задачи.",
    unfinished: "Незавершённые",
    finished: "Готовые",
    open: "Открыть",
    optLanguage: "Язык видео",
    optClips: "Роликов",
    optSubtitles: "Субтитры",
    optCrop: "Кадр",
    langAuto: "Определить автоматически",
    langSearch: "Найти язык…",
    langPinned: "Чаще всего",
    langAll: "Все языки",
    langNone: "Ничего не найдено",
    fewer: "Меньше роликов",
    more: "Больше роликов",
  },
  styles: {
    classic: "Классика",
    box: "Плашка",
    minimal: "Минимал",
    none: "Без субтитров",
    sample: "Пример",
  },
  crop: {
    auto: "Авто (слежение за лицом)",
    autoShort: "Авто (лицо)",
    center: "По центру",
    blur: "Размытый фон",
    face: "лицо",
  },
  editor: {
    play: "▶ Пуск",
    pause: "Пауза",
    position: "Позиция в клипе",
    cropFrame: "Рамка кадра",
    view916: "9:16",
    viewFull: "Весь кадр",
    preparing: "Готовлю превью…",
    previewFailed: (why: string) =>
      `Превью не создалось: ${why}. Править можно — проверьте результат после «Применить».`,
    approx: "Превью: кроп и субтитры приблизительно. Точный вид — после «Применить».",
  },
} as const;

/** Тексты текущего языка (пока только русский). */
export const t = ru;
export type Strings = typeof ru;
