// Копирует WASM MediaPipe Tasks Vision из node_modules в public/mediapipe/wasm/ (перед `vite` и
// `vite build`): файлы грузятся с собственного источника приложения, без CDN и сети. В git их нет
// (~14 МБ на вариант), версия закреплена в package.json. Модели .tflite лежат в
// public/mediapipe/models/ в git (их SHA256 — в src-tauri/binaries/VERSIONS.md).
import { copyFileSync, existsSync, mkdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "node_modules", "@mediapipe", "tasks-vision", "wasm");
const dst = join(root, "public", "mediapipe", "wasm");

// Классический вариант (главный поток и classic worker) и ES-модуль (module worker).
const files = [
  "vision_wasm_internal.js",
  "vision_wasm_internal.wasm",
  "vision_wasm_module_internal.js",
  "vision_wasm_module_internal.wasm",
];

if (!existsSync(src)) {
  console.error(`[copy-mediapipe] нет ${src} — выполните npm install`);
  process.exit(1);
}
mkdirSync(dst, { recursive: true });
for (const f of files) {
  const from = join(src, f);
  const to = join(dst, f);
  const a = statSync(from);
  if (existsSync(to)) {
    const b = statSync(to);
    if (b.size === a.size && b.mtimeMs >= a.mtimeMs) continue;
  }
  copyFileSync(from, to);
}
console.log(`[copy-mediapipe] ${files.length} файлов → public/mediapipe/wasm/`);
