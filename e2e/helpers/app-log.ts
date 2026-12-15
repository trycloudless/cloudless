/**
 * Where the app under test writes its log, and a check that it went there.
 *
 * The e2e build keeps the production app identifier, so without
 * `CLOUDLESS_DATA_DIR` its log would go to the installed app's platform log
 * folder. With the variable set (the harness always sets it) the app logs to
 * `<data dir>/logs/CloudLess.log` instead (see `rust/tauri/src/logging.rs`).
 * The harness checks that file after start so a regression fails loudly.
 */

import { existsSync, statSync } from "fs";
import path from "path";

/** The app log file inside a test data directory. */
export function appLogPath(dataDir: string): string {
  return path.join(dataDir, "logs", "CloudLess.log");
}

/**
 * Checks that the app log in `dataDir` exists and is not empty.
 * Returns `null` when it is fine, otherwise a message that says what is wrong.
 */
export function appLogProblem(dataDir: string): string | null {
  const file = appLogPath(dataDir);
  if (!existsSync(file)) {
    return `App log not found at ${file}: with CLOUDLESS_DATA_DIR set the app must log under the data dir, not the installed app's log folder`;
  }
  if (statSync(file).size === 0) {
    return `App log at ${file} is empty: the app did not write its log under the data dir`;
  }
  return null;
}

/**
 * Polls [`appLogProblem`] until it is fine or `timeoutMs` passes, then throws
 * with the last problem. The first lines are written while the app starts, so a
 * short wait is enough.
 */
export async function waitForAppLog(
  dataDir: string,
  timeoutMs = 20000,
  intervalMs = 250,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let problem = appLogProblem(dataDir);
  while (problem !== null && Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, intervalMs));
    problem = appLogProblem(dataDir);
  }
  if (problem !== null) {
    throw new Error(problem);
  }
}
