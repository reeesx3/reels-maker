import assert from "node:assert/strict";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { changelogSection, checkVersions, readVersions, setVersion } from "../bump-version.mjs";
import { compare, formatList, listFiles, parseList } from "../installer-files.mjs";
import {
  changelogPart,
  fillTemplate,
  latestJson,
  NOTES_EN_MARKER,
  plainNotes,
} from "../release-assets.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

// Копия пяти файлов с версией во временной папке — скрипт правит её, а не репозиторий.
function versionFixture() {
  const dir = mkdtempSync(join(tmpdir(), "rm-version-"));
  mkdirSync(join(dir, "src-tauri"));
  for (const f of [
    "src-tauri/tauri.conf.json",
    "src-tauri/Cargo.toml",
    "src-tauri/Cargo.lock",
    "package.json",
    "package-lock.json",
  ]) {
    cpSync(join(root, f), join(dir, f));
  }
  return dir;
}

test("версия: в репозитории все пять мест совпадают", () => {
  const v = readVersions(root);
  assert.equal(new Set(Object.values(v)).size, 1, JSON.stringify(v));
  assert.deepEqual(checkVersions(v), []);
});

test("версия: setVersion пишет во все места и не трогает форматирование", () => {
  const dir = versionFixture();
  try {
    const before = readFileSync(join(dir, "src-tauri/tauri.conf.json"), "utf8");
    setVersion(dir, "0.12.3");
    const v = readVersions(dir);
    assert.deepEqual(new Set(Object.values(v)), new Set(["0.12.3"]));
    const after = readFileSync(join(dir, "src-tauri/tauri.conf.json"), "utf8");
    assert.equal(after.split("\n").length, before.split("\n").length, "строк столько же");
    assert.match(after, /"targets": \["nsis"\]/, "массив в одну строку остался");
    // Зависимость с таким же номером версии в Cargo.lock не задета.
    const lock = readFileSync(join(dir, "src-tauri/Cargo.lock"), "utf8");
    assert.match(lock, /name = "reels-maker"\nversion = "0\.12\.3"/);
    assert.throws(() => setVersion(dir, "1.0.0"), /0\.y\.z/);
    assert.throws(() => setVersion(dir, "0.12"), /0\.y\.z/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("версия: расхождение файлов и тег ≠ версии — ошибки", () => {
  const ok = { a: "0.11.0", b: "0.11.0" };
  const withMain = { "src-tauri/tauri.conf.json": "0.11.0", ...ok };
  assert.deepEqual(checkVersions(withMain, "v0.11.0"), []);
  assert.deepEqual(checkVersions(withMain, "v0.11.0-ci.1"), [], "пробный прогон");
  assert.equal(checkVersions(withMain, "v0.11.1").length, 1);
  assert.equal(checkVersions(withMain, "0.11.0").length, 1, "без v");
  assert.equal(checkVersions(withMain, "v0.11.0-beta").length, 1);
  const bad = { ...withMain, b: "0.10.0" };
  assert.match(checkVersions(bad).join(), /b: 0\.10\.0/);
  assert.match(checkVersions({ "src-tauri/tauri.conf.json": "1.2.3" }).join(), /не 0\.y\.z/);
});

const CHANGELOG = `# Изменения

## [0.11.1] — 2026-12-05

### Что нового

- Исправлено [что-то](https://x) **важное**.
- \`код\` и <b>html</b>.

### What's new

- Fixed something.

## [0.11.0] — 2026-12-01

### Что нового

- Первый.
`;

test("CHANGELOG: раздел версии и подразделы RU / EN", () => {
  const s = changelogSection(CHANGELOG, "0.11.1");
  assert.match(s, /^### Что нового/);
  assert.doesNotMatch(s, /Первый/);
  assert.equal(changelogSection(CHANGELOG, "0.11.0"), "### Что нового\n\n- Первый.");
  assert.equal(changelogSection(CHANGELOG, "0.1.1"), null);
  assert.equal(changelogSection(CHANGELOG, "0.11"), null);
  assert.equal(changelogPart(s, "What's new"), "- Fixed something.");
  assert.equal(changelogPart(changelogSection(CHANGELOG, "0.11.0"), "What's new"), "");
});

test("заметки: простой текст без разметки и HTML", () => {
  const ru = changelogPart(changelogSection(CHANGELOG, "0.11.1"), "Что нового");
  assert.equal(plainNotes(ru), "• Исправлено что-то важное.\n• код и html.");
  assert.equal(plainNotes("<script>alert(1)</script>- x"), "alert(1)- x");
});

test("latest.json: обе платформы, маркер EN, без EN — только RU", () => {
  const m = latestJson({
    version: "0.11.1",
    notesRu: "• Р",
    notesEn: "• E",
    pubDate: "2026-12-05T10:00:00Z",
    url: "https://github.com/o/r/releases/download/v0.11.1/Reels-Maker_0.11.1_x64-setup.exe",
    signature: "sig",
  });
  assert.deepEqual(Object.keys(m.platforms), ["windows-x86_64", "windows-x86_64-nsis"]);
  assert.equal(m.platforms["windows-x86_64-nsis"].signature, "sig");
  assert.equal(m.notes, `• Р\n\n${NOTES_EN_MARKER}\n\n• E`);
  assert.equal(latestJson({ ...m, notesRu: "• Р", notesEn: "" }).notes, "• Р");
});

test("шаблон релиза: все подстановки известны", () => {
  const tpl = readFileSync(join(root, ".github", "release-template.md"), "utf8");
  const keys = [...tpl.matchAll(/\{\{([A-Z_0-9]+)\}\}/g)].map((m) => m[1]);
  const values = Object.fromEntries(keys.map((k) => [k, "x"]));
  assert.doesNotMatch(fillTemplate(tpl, values), /\{\{/);
  assert.throws(() => fillTemplate("{{NOPE}}", {}), /NOPE/);
  // В CHANGELOG.md репозитория у текущей версии есть оба подраздела.
  const version = readVersions(root)["src-tauri/tauri.conf.json"];
  const section = changelogSection(readFileSync(join(root, "CHANGELOG.md"), "utf8"), version);
  assert.ok(section, `нет раздела ${version}`);
  assert.ok(changelogPart(section, "Что нового"));
  assert.ok(changelogPart(section, "What's new"));
});

test("список файлов установщика: совпадение, лишний, недостающий, другой размер", () => {
  const dir = mkdtempSync(join(tmpdir(), "rm-install-"));
  try {
    mkdirSync(join(dir, "bin", "ffmpeg"), { recursive: true });
    writeFileSync(join(dir, "reels-maker.exe"), "x".repeat(10));
    writeFileSync(join(dir, "uninstall.exe"), "u");
    writeFileSync(join(dir, "bin", "ffmpeg", "ffmpeg.exe"), "f".repeat(5));
    const files = listFiles(dir);
    assert.deepEqual(
      files.map(([p]) => p),
      ["bin/ffmpeg/ffmpeg.exe", "reels-maker.exe", "uninstall.exe"],
    );
    const ref = parseList(formatList(files));
    assert.deepEqual(ref, [
      ["bin/ffmpeg/ffmpeg.exe", 5],
      ["reels-maker.exe", "*"],
      ["uninstall.exe", "*"],
    ]);
    assert.deepEqual(compare(files, ref), []);

    writeFileSync(join(dir, "reels-maker.exe"), "x".repeat(99));
    assert.deepEqual(compare(listFiles(dir), ref), [], "размер exe — любой");
    writeFileSync(join(dir, "bin", "ffmpeg", "ffmpeg.exe"), "f".repeat(6));
    writeFileSync(join(dir, "extra.txt"), "");
    rmSync(join(dir, "uninstall.exe"));
    const errors = compare(listFiles(dir), ref);
    assert.equal(errors.length, 3, errors.join("; "));
    assert.ok(errors.some((e) => e.startsWith("другой размер: bin/ffmpeg/ffmpeg.exe")));
    assert.ok(errors.some((e) => e === "лишний файл: extra.txt"));
    assert.ok(errors.some((e) => e === "нет файла: uninstall.exe"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
