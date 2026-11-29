// Файлы релиза из собранного NSIS-установщика (release.yml, после tauri build с ключом подписи).
//
//   node scripts/release-assets.mjs --tag v0.11.0 --repo owner/name --out <папка>
//
// Берёт src-tauri/target/release/bundle/nsis/<productName>_<версия>_x64-setup.exe и его .sig и
// кладёт в <папка>:
//   Reels-Maker_<версия>_x64-setup.exe (+ .sig) — без пробела в имени: GitHub заменяет пробелы
//                                               в именах файлов релиза, и URL бы не совпал;
//   latest.json      — манифест tauri-plugin-updater (ключи windows-x86_64 и
//                      windows-x86_64-nsis; второй понимает плагин ≥ 2.10);
//   SHA256SUMS.txt   — установщик, .sig, latest.json;
//   release-notes.md — текст релиза из .github/release-template.md и CHANGELOG.md.
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { changelogSection } from "./bump-version.mjs";

/** Маркер между русской и английской частью заметок в latest.json (его ищет программа). */
export const NOTES_EN_MARKER = "--- EN ---";

/** Подраздел версии в CHANGELOG.md («### Что нового» / «### What's new») без заголовка. */
export function changelogPart(section, heading) {
  const lines = section.split("\n");
  const start = lines.findIndex((l) => l.trim().toLowerCase() === `### ${heading}`.toLowerCase());
  if (start < 0) return "";
  let end = lines.findIndex((l, i) => i > start && /^### /.test(l));
  if (end < 0) end = lines.length;
  return lines
    .slice(start + 1, end)
    .join("\n")
    .trim();
}

/** Markdown → простой текст для окна обновления: «•» вместо «-», без ссылок, кода и выделения. */
export function plainNotes(markdown) {
  return markdown
    .split("\n")
    .map((l) =>
      l
        .replace(/<[^>]*>/g, "")
        .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
        .replace(/`([^`]*)`/g, "$1")
        .replace(/(\*\*|__)(.+?)\1/g, "$2")
        .replace(/^\s*[-*+]\s+/, "• ")
        .trimEnd(),
    )
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

export function latestJson({ version, notesRu, notesEn, pubDate, url, signature }) {
  const notes = notesEn ? `${notesRu}\n\n${NOTES_EN_MARKER}\n\n${notesEn}` : notesRu;
  const platform = { signature, url };
  return {
    version,
    notes,
    pub_date: pubDate,
    platforms: { "windows-x86_64": platform, "windows-x86_64-nsis": platform },
  };
}

export function fillTemplate(template, values) {
  return template.replace(/\{\{([A-Z_0-9]+)\}\}/g, (m, k) => {
    if (!(k in values)) throw new Error(`в шаблоне неизвестная подстановка ${m}`);
    return values[k];
  });
}

const sha256 = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

function main() {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..");
  const arg = (name) => {
    const i = process.argv.indexOf(`--${name}`);
    if (i < 0 || !process.argv[i + 1]) throw new Error(`нужен --${name}`);
    return process.argv[i + 1];
  };
  const tag = arg("tag");
  const repo = arg("repo");
  const out = arg("out");

  const conf = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"));
  const version = conf.version;
  const versions = JSON.parse(
    readFileSync(join(root, "src-tauri", "binaries", "versions.json"), "utf8"),
  );
  const section = changelogSection(readFileSync(join(root, "CHANGELOG.md"), "utf8"), version);
  if (!section) throw new Error(`в CHANGELOG.md нет раздела ## [${version}]`);
  const ru = changelogPart(section, "Что нового");
  const en = changelogPart(section, "What's new");
  if (!ru) throw new Error(`в разделе ${version} CHANGELOG.md нет «### Что нового»`);

  const nsis = join(root, "src-tauri", "target", "release", "bundle", "nsis");
  const srcExe = join(nsis, `${conf.productName}_${version}_x64-setup.exe`);
  const installer = `Reels-Maker_${version}_x64-setup.exe`;
  mkdirSync(out, { recursive: true });
  copyFileSync(srcExe, join(out, installer));
  copyFileSync(`${srcExe}.sig`, join(out, `${installer}.sig`));
  const signature = readFileSync(`${srcExe}.sig`, "utf8").trim();
  if (!signature) throw new Error("пустая подпись .sig — сборка без TAURI_SIGNING_PRIVATE_KEY?");

  const url = `https://github.com/${repo}/releases/download/${tag}/${installer}`;
  const manifest = latestJson({
    version,
    notesRu: plainNotes(ru),
    notesEn: plainNotes(en),
    pubDate: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    url,
    signature,
  });
  writeFileSync(join(out, "latest.json"), JSON.stringify(manifest, null, 2) + "\n");

  const sums = [installer, `${installer}.sig`, "latest.json"]
    .map((f) => `${sha256(join(out, f))}  ${f}`)
    .join("\n");
  writeFileSync(join(out, "SHA256SUMS.txt"), sums + "\n");

  const size = statSync(join(out, installer)).size;
  const dryRun = /-ci\.\d+$/.test(tag);
  const notes = fillTemplate(readFileSync(join(root, ".github", "release-template.md"), "utf8"), {
    DRY_RUN: dryRun ? `> **Пробный прогон CI (${tag}) — не для установки, будет удалён.**\n\n` : "",
    VERSION: version,
    CHANGES_RU: ru,
    CHANGES_EN: en || "_See the Russian section above._",
    INSTALLER: installer,
    SIZE_MIB: (size / 1048576).toFixed(2).replace(".", ","),
    SIZE_MIB_EN: (size / 1048576).toFixed(2),
    SHA256: sha256(join(out, installer)),
    REPO: repo,
    DEPS_URL: versions.ffmpeg.mirror.sources.releaseUrl,
  });
  writeFileSync(join(out, "release-notes.md"), notes);
  console.log(
    `Файлы релиза ${tag} в ${out}: ${installer} (${size} байт), .sig, latest.json, SHA256SUMS.txt, release-notes.md`,
  );
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    main();
  } catch (e) {
    console.error(`release-assets: ${e.message}`);
    process.exit(1);
  }
}
