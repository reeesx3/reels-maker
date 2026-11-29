// Версия программы. Источник — src-tauri/tauri.conf.json; ещё четыре места держатся с ним
// в согласии: src-tauri/Cargo.toml, src-tauri/Cargo.lock (пакет reels-maker), package.json и
// package-lock.json.
//
//   node scripts/bump-version.mjs 0.11.1          — записать версию во все места
//   node scripts/bump-version.mjs --check         — все места совпадают
//   node scripts/bump-version.mjs --check --tag v0.11.1
//                                                 — и тег совпадает с версией (CI, release.yml);
//                                                   тег пробного прогона v0.11.1-ci.N тоже годится
//
// До v1.0.0 версии — 0.y.z. Для новой версии в CHANGELOG.md должен быть раздел «## [0.11.1]».
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const VERSION_RE = /^0\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const DRY_RUN_RE = /-ci\.\d+$/;

const files = {
  tauri: "src-tauri/tauri.conf.json",
  cargoToml: "src-tauri/Cargo.toml",
  cargoLock: "src-tauri/Cargo.lock",
  packageJson: "package.json",
  packageLock: "package-lock.json",
};

const CARGO_TOML_RE = /^(\[package\][^[]*?\nversion = ")([^"]+)(")/m;
const CARGO_LOCK_RE = /(\[\[package\]\]\nname = "reels-maker"\nversion = ")([^"]+)(")/;

/** Версии во всех пяти местах: `{ "src-tauri/tauri.conf.json": "0.11.0", ... }`. */
export function readVersions(root) {
  const read = (f) => readFileSync(join(root, f), "utf8").replaceAll("\r\n", "\n");
  const lock = JSON.parse(read(files.packageLock));
  return {
    [files.tauri]: JSON.parse(read(files.tauri)).version,
    [files.cargoToml]: read(files.cargoToml).match(CARGO_TOML_RE)?.[2],
    [files.cargoLock]: read(files.cargoLock).match(CARGO_LOCK_RE)?.[2],
    [files.packageJson]: JSON.parse(read(files.packageJson)).version,
    [`${files.packageLock}`]: lock.version,
    [`${files.packageLock} (packages[""])`]: lock.packages?.[""]?.version,
  };
}

/** Ошибки согласованности: разные версии, не 0.y.z, тег ≠ версии. Пусто — всё в порядке. */
export function checkVersions(versions, tag) {
  const errors = [];
  const main = versions[files.tauri];
  for (const [file, v] of Object.entries(versions)) {
    if (v !== main)
      errors.push(`${file}: ${v ?? "версия не найдена"}, а в ${files.tauri} — ${main}`);
  }
  if (!VERSION_RE.test(main ?? "")) errors.push(`версия ${main} — не 0.y.z (до v1.0.0)`);
  if (tag !== undefined) {
    const bare = tag.replace(/^v/, "").replace(DRY_RUN_RE, "");
    if (!tag.startsWith("v") || bare !== main) {
      errors.push(
        `тег ${tag} не совпадает с версией ${main} (ожидается v${main} или v${main}-ci.N)`,
      );
    }
  }
  return errors;
}

/** Раздел CHANGELOG.md для версии (текст без заголовка) или null. */
export function changelogSection(changelog, version) {
  const lines = changelog.replaceAll("\r\n", "\n").split("\n");
  const head = new RegExp(`^## \\[${version.replaceAll(".", "\\.")}\\]`);
  const start = lines.findIndex((l) => head.test(l));
  if (start < 0) return null;
  let end = lines.findIndex((l, i) => i > start && /^## /.test(l));
  if (end < 0) end = lines.length;
  return lines
    .slice(start + 1, end)
    .join("\n")
    .trim();
}

export function setVersion(root, version) {
  if (!VERSION_RE.test(version)) throw new Error(`версия ${version} — не 0.y.z (до v1.0.0)`);
  const edit = (f, fn) => {
    const path = join(root, f);
    const before = readFileSync(path, "utf8");
    const after = fn(before);
    if (after === before && !before.includes(version)) throw new Error(`${f}: версия не найдена`);
    writeFileSync(path, after);
  };
  // Правка текста, а не JSON.stringify: форматирование файлов (Prettier) не меняется.
  // Верхний уровень — отступ 2; в package-lock.json первый "version" с отступом 6 — это
  // packages[""] (он идёт раньше node_modules/*).
  const top = /^( {2}"version": ")([^"]+)(")/m;
  const lockRoot = /^( {6}"version": ")([^"]+)(")/m;
  edit(files.tauri, (t) => t.replace(top, `$1${version}$3`));
  edit(files.packageJson, (t) => t.replace(top, `$1${version}$3`));
  edit(files.packageLock, (t) =>
    t.replace(top, `$1${version}$3`).replace(lockRoot, `$1${version}$3`),
  );
  edit(files.cargoToml, (t) => t.replace(CARGO_TOML_RE, `$1${version}$3`));
  edit(files.cargoLock, (t) => t.replace(CARGO_LOCK_RE, `$1${version}$3`));
}

function main() {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..");
  const args = process.argv.slice(2);
  const fail = (lines) => {
    console.error(lines.map((l) => `  ${l}`).join("\n"));
    process.exit(1);
  };
  if (args[0] === "--check") {
    const tagIdx = args.indexOf("--tag");
    const tag = tagIdx >= 0 ? args[tagIdx + 1] : undefined;
    const versions = readVersions(root);
    const errors = checkVersions(versions, tag);
    const version = versions[files.tauri];
    if (tag !== undefined) {
      const changelog = readFileSync(join(root, "CHANGELOG.md"), "utf8");
      if (!changelogSection(changelog, version))
        errors.push(`в CHANGELOG.md нет раздела ## [${version}]`);
    }
    if (errors.length) fail(["Версии не согласованы:", ...errors]);
    console.log(`Версия ${version}${tag ? `, тег ${tag}` : ""}: всё согласовано.`);
    return;
  }
  const version = args[0];
  if (!version)
    fail(["Использование: node scripts/bump-version.mjs <0.y.z> | --check [--tag v0.y.z]"]);
  const changelog = readFileSync(join(root, "CHANGELOG.md"), "utf8");
  if (!changelogSection(changelog, version)) {
    fail([`В CHANGELOG.md нет раздела ## [${version}] — сначала опишите изменения.`]);
  }
  setVersion(root, version);
  const errors = checkVersions(readVersions(root));
  if (errors.length) fail(errors);
  console.log(`Версия ${version} записана в ${Object.values(files).join(", ")}.`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
