/**
 * Unit tests for `app-log.ts`, run with `npm run test:unit` (no browser, no app).
 * They pin the log path the harness expects (it must match
 * `rust/tauri/src/logging.rs`) and the three states of the check.
 */

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import path from "path";

import { appLogPath, appLogProblem, waitForAppLog } from "./app-log";

// The path is <data dir>/logs/CloudLess.log, including for dirs with spaces.
test("appLogPath is logs/CloudLess.log under the data dir", () => {
  assert.equal(appLogPath("/tmp/e2e"), path.join("/tmp/e2e", "logs", "CloudLess.log"));
  assert.equal(
    appLogPath("/tmp/with space"),
    path.join("/tmp/with space", "logs", "CloudLess.log"),
  );
});

// Missing file, empty file and a file with content give three answers.
test("appLogProblem reports missing, empty and fine", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "app-log-test-"));
  try {
    assert.match(appLogProblem(dir) ?? "", /not found/);
    mkdirSync(path.join(dir, "logs"));
    writeFileSync(appLogPath(dir), "");
    assert.match(appLogProblem(dir) ?? "", /empty/);
    writeFileSync(appLogPath(dir), "[INFO] started\n");
    assert.equal(appLogProblem(dir), null);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// waitForAppLog gives up with the problem message when the file never appears.
test("waitForAppLog throws when the log never appears", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "app-log-test-"));
  try {
    await assert.rejects(waitForAppLog(dir, 50, 10), /not found/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
