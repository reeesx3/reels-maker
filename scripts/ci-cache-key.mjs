// Ключ кэша собранного whisper.cpp для GitHub Actions.
//
//   node scripts/ci-cache-key.mjs whisper <версия MSVC>
//
// Ключ меняется при любом изменении того, что влияет на бинарники: разделы whisper, whisperVad
// и vulkanSdk в versions.json (тег, коммит, флаги, генератор, модель VAD, версия SDK), патчи
// scripts/patches/whisper.cpp-*.patch, сам scripts/build-whisper.ps1 и версия MSVC раннера.
// Релизная сборка берёт кэш только при точном совпадении ключа.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

const sha = (data) => createHash("sha256").update(data).digest("hex").slice(0, 16);

export function whisperKey(versions, patches, script, msvc) {
  const cfg = JSON.stringify({
    whisper: versions.whisper,
    whisperVad: versions.whisperVad,
    vulkanSdk: versions.vulkanSdk,
  });
  const patchHash = sha(patches.map(([name, body]) => `${name}\n${body}`).join("\n\0\n"));
  return [
    "whisper",
    versions.whisper.version,
    `cfg-${sha(cfg)}`,
    `patches-${patchHash}`,
    `script-${sha(script)}`,
    `msvc-${msvc}`,
    `vk-${versions.vulkanSdk.version}`,
  ].join("-");
}

function main() {
  const [kind, msvc] = process.argv.slice(2);
  if (kind !== "whisper" || !msvc) {
    console.error("Использование: node scripts/ci-cache-key.mjs whisper <версия MSVC>");
    process.exit(2);
  }
  const versions = JSON.parse(
    readFileSync(join(root, "src-tauri", "binaries", "versions.json"), "utf8"),
  );
  const patchDir = join(root, "scripts", "patches");
  const patches = readdirSync(patchDir)
    .filter((f) => f.startsWith("whisper.cpp-") && f.endsWith(".patch"))
    .sort()
    .map((f) => [f, readFileSync(join(patchDir, f), "utf8").replaceAll("\r\n", "\n")]);
  const script = readFileSync(join(root, "scripts", "build-whisper.ps1"), "utf8").replaceAll(
    "\r\n",
    "\n",
  );
  console.log(whisperKey(versions, patches, script, msvc));
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
