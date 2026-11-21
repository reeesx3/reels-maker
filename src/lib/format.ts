/** Форматирование чисел для интерфейса (русская локаль). */

const nf1 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
const nf3 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 3 });

export const formatMb = (mb: number): string =>
  mb >= 1024 ? `${nf1.format(mb / 1024)} ГБ` : `${Math.round(mb)} МБ`;

export const formatBytes = (bytes: number): string => {
  if (bytes >= 1024 ** 3) return `${nf1.format(bytes / 1024 ** 3)} ГБ`;
  if (bytes >= 1024 ** 2) return `${nf1.format(bytes / 1024 ** 2)} МБ`;
  if (bytes >= 1024) return `${nf1.format(bytes / 1024)} КБ`;
  return `${bytes} Б`;
};

export const formatBitrate = (bps: number): string =>
  bps >= 1_000_000 ? `${nf1.format(bps / 1_000_000)} Мбит/с` : `${Math.round(bps / 1000)} кбит/с`;

/** 3725.4 → «1:02:05.4». */
export const formatDuration = (sec: number): string => {
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  const ss = s.toFixed(1).padStart(4, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
};

export const formatFps = (fps: number): string => nf3.format(fps);

export const formatDateTime = (ms: number): string =>
  new Date(ms).toLocaleString("ru-RU", { dateStyle: "short", timeStyle: "medium" });

export const errorText = (err: unknown): string =>
  err instanceof Error ? err.message : String(err);
