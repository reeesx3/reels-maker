// Проверка перед `tauri build`: sidecar-бинарники и шрифты субтитров на месте, иначе установщик
// соберётся без них. В `tauri dev` не вызывается: там приложение само скажет, чего не хватает.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bin = join(root, "src-tauri", "binaries");

const groups = [
  {
    dir: "ffmpeg",
    script: "scripts\\fetch-ffmpeg.ps1",
    files: ["ffmpeg.exe", "ffprobe.exe", "LICENSE.txt"],
    patterns: [/^avcodec-\d+\.dll$/i],
  },
  {
    dir: "whisper",
    script: "scripts\\build-whisper.ps1",
    files: [
      "whisper-cli.exe",
      "whisper.dll",
      "ggml.dll",
      "ggml-base.dll",
      "version.txt",
      "ggml-silero-v6.2.0.bin",
    ],
    patterns: [/^ggml-cpu-.+\.dll$/i, /^ggml-vulkan\.dll$/i],
  },
];

const problems = [];
for (const { dir, script, files, patterns } of groups) {
  const path = join(bin, dir);
  const present = existsSync(path) ? readdirSync(path) : [];
  const missing = [
    ...files.filter((f) => !present.includes(f)),
    ...patterns.filter((re) => !present.some((f) => re.test(f))).map((re) => re.source),
  ];
  if (missing.length > 0) {
    problems.push(`  ${dir}: нет ${missing.join(", ")} — запустите ${script}`);
  }
}

// Шрифты субтитров лежат в git (src-tauri/resources/fonts); список — `fonts` в versions.json
// (тот же, что FONT_FILES в src-tauri/src/pipeline/subtitles/fonts.rs, сверяется тестом).
const versions = JSON.parse(readFileSync(join(bin, "versions.json"), "utf8"));
const fontsDir = join(root, "src-tauri", "resources", "fonts");
const missingFonts = versions.fonts
  .map((f) => f.file)
  .filter((f) => !existsSync(join(fontsDir, f)));
if (missingFonts.length > 0) {
  problems.push(
    `  fonts: нет ${missingFonts.join(", ")} в src-tauri/resources/fonts (см. VERSIONS.md)`,
  );
}

if (problems.length > 0) {
  console.error("Не хватает файлов для сборки установщика:\n" + problems.join("\n"));
  process.exit(1);
}
console.log("Sidecar-бинарники и шрифты субтитров на месте.");
