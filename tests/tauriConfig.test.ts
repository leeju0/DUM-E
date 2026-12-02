import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

test("Tauri development startup does not require npm to be installed globally", () => {
  const config = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));

  assert.equal(config.build.beforeDevCommand, "sh scripts/frontend.sh dev");
});
