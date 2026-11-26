import type { EditorWord } from "./ipc";

/** Отступы границ, как у этапа выбора моментов (окончательная привязка — Rust). */
export const PAD_START = 0.15;
export const PAD_END = 0.3;

/**
 * Привязка ручки к словам на лету (TS-копия правил Rust ради отзывчивости ручек):
 * начало — перед первым словом, которое кончается после `t`, конец — после последнего
 * слова, которое начинается до `t`; без захода в соседнее слово.
 */
export function snapLocal(
  words: readonly EditorWord[],
  tPos: number,
  handle: "start" | "end",
): { t: number; word: number } | null {
  if (!words.length) return null;
  if (handle === "start") {
    const k = words.findIndex((w) => w.end > tPos);
    const i = k < 0 ? words.length - 1 : k;
    const w = words[i]!;
    const prev = words[i - 1];
    return { t: Math.max(prev ? prev.end : 0, w.start - PAD_START), word: w.i };
  }
  let k = -1;
  for (let j = words.length - 1; j >= 0; j--) {
    if (words[j]!.start < tPos) {
      k = j;
      break;
    }
  }
  const i = Math.max(0, k);
  const w = words[i]!;
  const next = words[i + 1];
  return { t: next ? Math.min(next.start, w.end + PAD_END) : w.end + PAD_END, word: w.i };
}
