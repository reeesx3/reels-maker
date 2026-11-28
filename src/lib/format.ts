/** Форматирование чисел для интерфейса (локаль и единицы — по языку интерфейса). */

import { locale, t } from "./strings";

const nf = (digits: number) => new Intl.NumberFormat(locale(), { maximumFractionDigits: digits });

export const formatMb = (mb: number): string =>
  mb >= 1024 ? t.units.gb(nf(1).format(mb / 1024)) : t.units.mb(String(Math.round(mb)));

export const formatBytes = (bytes: number): string => {
  if (bytes >= 1024 ** 3) return t.units.gb(nf(1).format(bytes / 1024 ** 3));
  if (bytes >= 1024 ** 2) return t.units.mb(nf(1).format(bytes / 1024 ** 2));
  if (bytes >= 1024) return t.units.kb(nf(1).format(bytes / 1024));
  return t.units.b(String(bytes));
};

/** «120 МБ из 547 МБ». */
export const formatBytesPair = (done: number, total: number): string =>
  t.onboarding.downloading(formatBytes(done), formatBytes(total));

export const formatBitrate = (bps: number): string =>
  bps >= 1_000_000
    ? t.units.mbps(nf(1).format(bps / 1_000_000))
    : t.units.kbps(String(Math.round(bps / 1000)));

/** 3725.4 → «1:02:05.4». */
export const formatDuration = (sec: number): string => {
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  const ss = s.toFixed(1).padStart(4, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
};

export const formatFps = (fps: number): string => nf(3).format(fps);

export const formatDateTime = (ms: number): string =>
  new Date(ms).toLocaleString(locale(), { dateStyle: "short", timeStyle: "medium" });

export const errorText = (err: unknown): string =>
  err instanceof Error ? err.message : String(err);
