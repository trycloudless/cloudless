/// <reference path="./node_modules/webdriverio/build/@types/async.d.ts" />
import type { Options } from "@wdio/types";
import { spawn, ChildProcess } from "child_process";
import { mkdirSync, mkdtempSync, rmSync } from "fs";
import { tmpdir } from "os";
import path from "path";

// E2E_WEBDRIVER_PORT lets a second checkout run the suite without clashing
// with one already using the default port.
const WEBDRIVER_PORT = Number(process.env.E2E_WEBDRIVER_PORT || 4445);
const E2E_API_BASE_URL = process.env.E2E_API_BASE_URL || "http://localhost:9099";

// cargo build produces a plain binary (not a .app bundle) for debug builds
// E2E_APP_PATH runs another build of the app (for example an older one, to
// show that a check fails on it); the default is the debug build.
const appPath = process.env.E2E_APP_PATH || path.resolve(__dirname, "../rust/target/debug/cloudless");

// Shared state: each worker gets its own app process and data dir.
// These are managed in onWorkerStart/onWorkerEnd so each spec group
// gets a fresh Tauri app with clean in-memory state.
let appProcess: ChildProcess | undefined;
let testDataDir: string | undefined;

// One id per test run. Set here in the launcher, before any worker starts, so
// every worker inherits the same value (the replace-computer specs use it to
// name their handoff file and machine ids).
const E2E_RUN_ID = (process.env.E2E_RUN_ID ||= `${Date.now()}-${process.pid}`);

/**
 * Machine id to give the app for a worker's specs, or undefined for the real one.
 * The two replace-computer specs must look like two different computers, so each
 * gets its own id through CLOUDLESS_E2E_MACHINE_ID (read only by builds with the
 * `e2e` feature; see rust/tauri/src/machine_id.rs).
 */
function machineIdFor(specs: string[]): string | undefined {
  if (specs.some((s) => s.includes("replace-computer-a.e2e"))) {
    return `e2e-replace-${E2E_RUN_ID}-a`;
  }
  if (specs.some((s) => s.includes("replace-computer-b.e2e"))) {
    return `e2e-replace-${E2E_RUN_ID}-b`;
  }
  return undefined;
}

async function startApp(extraEnv: Record<string, string> = {}): Promise<void> {
  testDataDir = mkdtempSync(path.join(tmpdir(), "cloudless-e2e-"));

  appProcess = spawn(appPath, [], {
    stdio: ["ignore", "pipe", "pipe"],
    env: {
      ...process.env,
      TAURI_WEBDRIVER_PORT: String(WEBDRIVER_PORT),
      CLOUDLESS_DATA_DIR: testDataDir,
      API_BASE_URL: E2E_API_BASE_URL,
      ...extraEnv,
    },
  });

  appProcess.on("error", (err) => {
    console.error("Failed to start Tauri app:", err.message);
  });

  appProcess.stderr?.on("data", (data: Buffer) => {
    const msg = data.toString();
    if (msg.trim()) {
      console.error("[tauri stderr]", msg.trim());
    }
  });

  // Poll the embedded WebDriver /status endpoint until it's ready
  await new Promise<void>((resolve, reject) => {
    const timeout = setTimeout(() => {
      reject(
        new Error(
          `Embedded WebDriver on port ${WEBDRIVER_PORT} did not become ready within 30s`,
        ),
      );
    }, 30000);

    const poll = setInterval(async () => {
      try {
        const res = await fetch(
          `http://127.0.0.1:${WEBDRIVER_PORT}/status`,
        );
        if (res.ok) {
          clearInterval(poll);
          clearTimeout(timeout);
          resolve();
        }
      } catch {
        // not ready yet
      }
    }, 500);

    appProcess!.on("exit", (code) => {
      clearInterval(poll);
      clearTimeout(timeout);
      if (code !== null && code !== 0) {
        reject(new Error(`Tauri app exited with code ${code}`));
      }
    });
  });
}

function stopApp(): void {
  if (appProcess) {
    appProcess.kill();
    appProcess = undefined;
  }
  if (testDataDir) {
    rmSync(testDataDir, { recursive: true, force: true });
    testDataDir = undefined;
  }
}

export const config: Options.Testrunner = {
  runner: "local",
  // @ts-expect-error autoCompileOpts is not in the type def but is required by wdio
  autoCompileOpts: {
    tsNodeOpts: {
      project: "./tsconfig.json",
    },
  },
  specs: [
    // Auth form tests (each gets its own fresh app)
    "./specs/login.e2e.ts",
    "./specs/signup.e2e.ts",
    // S3 wizard + all post-setup tests share one app session
    [
      "./specs/signup-wizard.e2e.ts",
      "./specs/dashboard.e2e.ts",
      "./specs/backup.e2e.ts",
      "./specs/files.e2e.ts",
      "./specs/restore.e2e.ts",
      "./specs/settings.e2e.ts",
      "./specs/backup-config-management.e2e.ts",
      "./specs/a11y-modals.e2e.ts",
      "./specs/navigation.e2e.ts",
    ],
    // Local filesystem wizard — gets its own fresh app (no S3 credentials needed)
    "./specs/local-storage-wizard.e2e.ts",
    // Two accounts taking turns on one computer: its own fresh app
    "./specs/account-switch.e2e.ts",
    // Replacing a computer: two apps with their own data dirs and machine ids,
    // in this order (A hands its account to B through a file)
    "./specs/replace-computer-a.e2e.ts",
    "./specs/replace-computer-b.e2e.ts",
  ],
  maxInstances: 1,
  capabilities: [
    {
      browserName: "wry",
    },
  ],
  logLevel: "warn",
  waitforTimeout: 60000,
  // wdio 10 makes `$` throw StrictSelectorError when a selector matches more
  // than one element. The specs were written against wdio 9, where `$` returns
  // the first match (e.g. text selectors that also hit a heading or a toast).
  // Keep the wdio 9 behaviour; tightening individual selectors is a follow-up.
  strictSelectors: false,
  connectionRetryTimeout: 120000,
  connectionRetryCount: 3,
  hostname: "127.0.0.1",
  port: WEBDRIVER_PORT,
  path: "/",
  framework: "mocha",
  reporters: ["spec"],
  screenshotPath: "./screenshots/",
  mochaOpts: {
    ui: "bdd",
    timeout: 120000,
  },
  afterTest: async function (
    test: { title: string; fullTitle: string },
    _context: unknown,
    { error }: { error?: Error; passed: boolean },
  ) {
    const screenshotDir = path.resolve(__dirname, "screenshots");
    mkdirSync(screenshotDir, { recursive: true });
    const status = error ? "fail" : "pass";
    const safeName = (test.fullTitle || test.title || `test-${Date.now()}`)
      .replace(/[^a-z0-9]+/gi, "-")
      .toLowerCase();
    await browser.saveScreenshot(
      path.join(screenshotDir, `${status}-${safeName}.png`),
    );
  },
  // Start a fresh Tauri app for each worker (spec group).
  // This ensures each spec group gets clean in-memory state.
  onWorkerStart: async function (_cid: string, _caps: unknown, specs: string[]) {
    // Ensure any previous app is fully stopped and port is released
    stopApp();
    await new Promise((r) => setTimeout(r, 1000));
    const machineId = machineIdFor(specs);
    await startApp(machineId ? { CLOUDLESS_E2E_MACHINE_ID: machineId } : {});
  },
  onWorkerEnd: function () {
    stopApp();
  },
  // Wait for the Leptos reactive system to be fully initialized before running
  // any test.  The App component sets data-app-ready="true" on <body> inside a
  // one-shot Effect that fires after the first render cycle completes — at that
  // point the login page is mounted, reactive bindings are active, and all form
  // elements are interactable.
  //
  // This replaces the old approach of polling for button=Sign Up clickability,
  // which was unreliable: the button became clickable in the DOM before Leptos
  // finished initializing, causing stale-element races and intermittent failures.
  //
  // Allow up to 9 minutes (6 attempts × 90 s) for the cold-WASM JIT case on
  // slow machines.
  before: async function () {
    for (let attempt = 0; attempt < 6; attempt++) {
      await browser.url("tauri://localhost");
      const ready = await browser
        .waitUntil(
          async () => {
            try {
              // data-app-ready is set by App's one-shot Effect after first render.
              // isExisting() is a DOM-presence check — no timing gap between
              // "attribute set" and "element found".
              return await $("body[data-app-ready]").isExisting();
            } catch {
              return false;
            }
          },
          { timeout: 90000, interval: 200 },
        )
        .then(() => true)
        .catch(() => false);
      if (ready) {
        return;
      }
    }
    throw new Error(
      "App did not become ready (data-app-ready attribute never set) after 6 navigation attempts",
    );
  },
};
