import assert from "node:assert/strict";
import test from "node:test";

import { whisperKey } from "../ci-cache-key.mjs";

const versions = {
  whisper: { version: "v1.9.5", commit: "abc", build: { cmakeFlags: ["-DA=ON"] } },
  whisperVad: { file: "vad.bin", sha256: "1" },
  vulkanSdk: { version: "1.4.363.1" },
};
const patches = [["whisper.cpp-v1.9.5-x.patch", "diff"]];

test("ключ whisper содержит версии и меняется от всего, что влияет на сборку", () => {
  const k = whisperKey(versions, patches, "script", "14.44.35207");
  assert.match(
    k,
    /^whisper-v1\.9\.5-cfg-[0-9a-f]{16}-patches-[0-9a-f]{16}-script-[0-9a-f]{16}-msvc-14\.44\.35207-vk-1\.4\.363\.1$/,
  );
  assert.equal(whisperKey(versions, patches, "script", "14.44.35207"), k, "детерминирован");

  const flags = structuredClone(versions);
  flags.whisper.build.cmakeFlags.push("-DB=ON");
  assert.notEqual(whisperKey(flags, patches, "script", "14.44.35207"), k, "флаги");
  assert.notEqual(whisperKey(versions, [["p", "other"]], "script", "14.44.35207"), k, "патчи");
  assert.notEqual(whisperKey(versions, [], "script", "14.44.35207"), k, "нет патча");
  assert.notEqual(whisperKey(versions, patches, "script2", "14.44.35207"), k, "скрипт");
  assert.notEqual(whisperKey(versions, patches, "script", "14.45.1"), k, "MSVC");
  const vad = structuredClone(versions);
  vad.whisperVad.sha256 = "2";
  assert.notEqual(whisperKey(vad, patches, "script", "14.44.35207"), k, "модель VAD");
});
