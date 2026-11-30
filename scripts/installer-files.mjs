// Список файлов установленной программы и сверка с эталоном src-tauri/installer-files.txt.
//
//   node scripts/installer-files.mjs --list <папка установки>            — напечатать список
//   node scripts/installer-files.mjs --write <папка установки>           — переписать эталон
//   node scripts/installer-files.mjs --check <папка установки> [эталон]  — сверить (код 1 при расхождении)
//
// Формат эталона: «путь<TAB>размер» по строке, пути через «/», сортировка по пути. Размер «*» —
// любой (reels-maker.exe и uninstall.exe меняются с каждой сборкой). Строки с «#» — комментарии.
// Хэшей нет: сборка whisper.cpp не воспроизводима побайтно между машинами (размеры — да).
// Эталон обновляется вместе с versions.json (новый ffmpeg / whisper.cpp / шрифты / лицензии).
import { readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const ANY_SIZE = new Set(["reels-maker.exe", "uninstall.exe"]);

export function listFiles(dir) {
  const out = [];
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p);
      else out.push([relative(dir, p).replaceAll("\\", "/"), statSync(p).size]);
    }
  };
  walk(dir);
  return out.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
}

export function formatList(files) {
  const header =
    "# Эталон файлов установленной программы (scripts/installer-files.mjs). Путь<TAB>размер, «*» — любой.\n";
  return header + files.map(([p, s]) => `${p}\t${ANY_SIZE.has(p) ? "*" : s}`).join("\n") + "\n";
}

export function parseList(text) {
  return text
    .replaceAll("\r\n", "\n")
    .split("\n")
    .filter((l) => l.trim() && !l.startsWith("#"))
    .map((l) => {
      const [p, s] = l.split("\t");
      return [p, s === "*" ? "*" : Number(s)];
    });
}

/** Расхождения: нет в установке, лишний файл, другой размер. Пусто — совпадает. */
export function compare(actual, reference) {
  const act = new Map(actual);
  const ref = new Map(reference);
  const errors = [];
  for (const [p, s] of ref) {
    if (!act.has(p)) errors.push(`нет файла: ${p}`);
    else if (s !== "*" && act.get(p) !== s)
      errors.push(`другой размер: ${p} — ${act.get(p)}, в эталоне ${s}`);
  }
  for (const p of act.keys()) if (!ref.has(p)) errors.push(`лишний файл: ${p}`);
  return errors;
}

function main() {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..");
  const [mode, dir, refArg] = process.argv.slice(2);
  const refPath = refArg ?? join(root, "src-tauri", "installer-files.txt");
  if (!mode || !dir) {
    console.error(
      "Использование: node scripts/installer-files.mjs --list|--write|--check <папка> [эталон]",
    );
    process.exit(2);
  }
  const files = listFiles(dir);
  if (mode === "--list") {
    process.stdout.write(formatList(files));
  } else if (mode === "--write") {
    writeFileSync(refPath, formatList(files));
    console.log(`Эталон записан: ${refPath} (${files.length} файлов)`);
  } else if (mode === "--check") {
    const errors = compare(files, parseList(readFileSync(refPath, "utf8")));
    if (errors.length) {
      console.error(
        `Файлы установки не совпадают с эталоном ${refPath}:\n  ${errors.join("\n  ")}`,
      );
      process.exit(1);
    }
    const total = files.reduce((s, [, n]) => s + n, 0);
    console.log(`Файлы установки совпадают с эталоном: ${files.length} файлов, ${total} байт.`);
  } else {
    console.error(`Неизвестный режим ${mode}`);
    process.exit(2);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
