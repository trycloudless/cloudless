/**
 * Backup progress: do the three progress views agree while a backup runs?
 *
 * The desktop app shows backup progress in three places, all reading the same
 * live `BackupProgress` (rust/leptos_ui/src/state.rs) while a backup runs:
 * - the live card (backup_progress_card.rs, on the Dashboard and on Backup >
 *   Backups): the running backup's name, "X of N files done", the overall bar
 *   (source bytes processed), "A of B processed", "C stored";
 * - Backup > Backup reports list (backup_view.rs, BackupJobsList): Files ("done /
 *   total" while running), Stored, Saved;
 * - the running report (backup_view.rs, BackupJobDetailView): Total files,
 *   Files completed, Files failed, Stored, Original size, Storage saved.
 *
 * This spec runs one backup long enough to sample (a few hundred files, some
 * large and compressible, some random) and cycles Dashboard -> Reports list ->
 * report detail while it runs, reading every number each view shows. It then
 * checks only invariants a correct UI must keep (helpers/progress-views.ts):
 * totals agree, completed <= total, completed, stored and the bar never go
 * down, the live card names the running backup, the completed count moves no
 * faster than files can finish, the total size is the folder's size, after
 * the backup the three views agree, and every view
 * shows its numbers within 20 s of being opened (a view that does not is
 * recorded and sampling goes on, so one stuck view does not hide the rest).
 *
 * Results go to e2e/_results_/backup-progress-views-<run>.json and .md (one
 * row per sample, PASS/FAIL per invariant). With E2E_RECORD=1 the sampling
 * test is also recorded to an MP4 (helpers/recorder.ts).
 *
 * Runs in its own app session with its own account, folder and External
 * Folder storage, so it does not depend on or disturb other specs. Part of
 * the default suite; to run it alone:
 *   E2E_SPEC=backup-progress-views ./run-functional-test.sh functional
 */

import { randomBytes } from "crypto";
import { mkdirSync, writeFileSync } from "fs";
import path from "path";
import assert from "node:assert/strict";
import { navigateTo, openBackupTab } from "../helpers/selectors";
import { makeTempDir, writeFiles, signUpWithLocalFolder, startBackupFromDashboard } from "../helpers/account";
import { RESULTS_DIR, recordingEnabled } from "../helpers/recorder";
import {
  ViewSample,
  ViewLoad,
  InvariantName,
  Violation,
  CheckInput,
  runAllChecks,
  renderMarkdown,
  parseBytes,
  parseCount,
  parseDashboardCount,
  parseDashboardOutcomeTotal,
  parseDashboardStats,
  parseListFiles,
  EtaReading,
  etaProblems,
} from "../helpers/progress-views";

// ── The folder to back up ─────────────────────────────────────────────────
// Sized so a debug build takes over 40 s (about 48 s on an M-series Mac), giving
// 30+ sampling rounds. The 1 MiB random files are the slow part (about 0.45 s each).
// E2E_PROGRESS_SCALE multiplies the file counts on a faster machine.
const SCALE = Math.max(1, Number(process.env.E2E_PROGRESS_SCALE || 1));
const SMALL_TEXT_FILES = 200 * SCALE; // 8 KiB each, compressible
const RANDOM_FILES = 80 * SCALE; // 1 MiB each, incompressible
const LARGE_TEXT_FILES = 4 * SCALE; // 32 MiB each (8 chunks), compressible
const KIB = 1024;
const MIB = 1024 * KIB;

/**
 * Text of `bytes` length whose every line is unique (so no chunk dedups
 * against another) but which compresses well, like logs or documents.
 */
function compressibleText(tag: string, bytes: number): string {
  const parts: string[] = [];
  let size = 0;
  for (let line = 0; size < bytes; line++) {
    const s = `${tag} line ${String(line).padStart(9, "0")} the quick brown fox jumps over the lazy dog\n`;
    parts.push(s);
    size += s.length;
  }
  return parts.join("").slice(0, bytes);
}

/** Builds the folder's files (relative path -> content). */
function buildFolder(): Record<string, string | Uint8Array> {
  const files: Record<string, string | Uint8Array> = {};
  for (let i = 0; i < SMALL_TEXT_FILES; i++) {
    files[`notes/note-${String(i).padStart(4, "0")}.txt`] = compressibleText(`note-${i}`, 8 * KIB);
  }
  for (let i = 0; i < RANDOM_FILES; i++) {
    files[`photos/img-${String(i).padStart(3, "0")}.bin`] = randomBytes(MIB);
  }
  for (let i = 0; i < LARGE_TEXT_FILES; i++) {
    files[`logs/big-${i}.log`] = compressibleText(`big-${i}`, 32 * MIB);
  }
  return files;
}

// ── Reading the three views ───────────────────────────────────────────────

/** How long one view may take to show its numbers. */
const VIEW_TIMEOUT = 20000;
/** Longest the backup may run before the spec gives up. */
const BACKUP_TIMEOUT = 10 * 60 * 1000;

/**
 * How long a freshly opened live card may show its generic "Backup in
 * progress" line while it loads the backup's name (one config list call).
 */
const NAME_SETTLE_MS = 3000;

/** The card's line before it knows the backup's name. */
const UNNAMED_CARD = "Backup in progress";

/**
 * `pageSnapshot`, but when the live card is still unnamed it re-reads for up
 * to `NAME_SETTLE_MS`, so a name that loads a moment after the page opens is
 * not reported as missing. A card that stays unnamed is still returned (and
 * fails card-names-backup).
 */
async function snapshotWithName(): Promise<{ text: string; barPct: number | null; name: string | null }> {
  const start = Date.now();
  for (;;) {
    const snap = await pageSnapshot();
    if (snap.name !== UNNAMED_CARD || Date.now() - start >= NAME_SETTLE_MS) return snap;
    await browser.pause(100);
  }
}

/**
 * The page text plus the live card's bar value and backup name, read in one
 * call so they belong to the same moment. Bar and name are null when no live
 * card shows.
 */
async function pageSnapshot(): Promise<{ text: string; barPct: number | null; name: string | null }> {
  return browser.execute(() => {
    const card = document.querySelector('[data-testid="backup-progress-card"]');
    const bar = card?.querySelector('[role="progressbar"][aria-label="Backup progress"]');
    const now = bar?.getAttribute("aria-valuenow");
    const name = card?.querySelector('[data-testid="backup-progress-name"]') as HTMLElement | null | undefined;
    return {
      text: document.body.innerText,
      barPct: now == null ? null : Number(now),
      name: name ? name.innerText.trim() : null,
    };
  });
}

/** What a view showed, and how long it took to show it. `value` is null when it timed out. */
interface Polled<T> {
  value: T | null;
  loadMs: number;
}

/**
 * Calls `read` every 100 ms until it returns a value or `VIEW_TIMEOUT`
 * passes. A timeout returns `value: null` instead of throwing, so a view
 * stuck on its loading skeleton is recorded (the views-load invariant) and
 * the other views keep being sampled.
 */
async function pollView<T>(read: () => Promise<T | null>): Promise<Polled<T>> {
  const start = Date.now();
  for (;;) {
    const value = await read();
    if (value != null) return { value, loadMs: Date.now() - start };
    if (Date.now() - start >= VIEW_TIMEOUT) return { value: null, loadMs: Date.now() - start };
    await browser.pause(100);
  }
}

/** Dashboard progress card or result panel, read in one DOM snapshot. */
interface DashboardReading {
  running: boolean;
  finished: boolean;
  completed: number | null;
  total: number | null;
  failed: number | null;
  processed: string | null;
  stored: string | null;
  totalSize: string | null;
  barPct: number | null;
  name: string | null;
  text: string;
}

/** Parses a dashboard snapshot into a `DashboardReading`. */
function readDashboardText(snap: { text: string; barPct: number | null; name: string | null }): DashboardReading {
  const { text } = snap;
  const count = parseDashboardCount(text);
  const outcomeTotal = parseDashboardOutcomeTotal(text);
  const stats = parseDashboardStats(text);
  return {
    running: count != null,
    finished: count == null && outcomeTotal != null,
    completed: count ? count.completed : outcomeTotal,
    total: count ? count.total : outcomeTotal,
    failed: count ? count.failed : null,
    processed: stats.processed,
    stored: stats.stored,
    totalSize: stats.totalSize,
    barPct: snap.barPct,
    name: snap.name,
    text,
  };
}

/**
 * Opens the Dashboard and reads it once the progress card or result panel
 * shows. `value` is null if neither showed within `VIEW_TIMEOUT`.
 */
/** The live card's time-left line (POLISH-1), or null when it shows none. */
async function readEta(): Promise<string | null> {
  return browser.execute(() => {
    const el = document.querySelector('[data-testid="backup-progress-eta"]') as HTMLElement | null;
    return el ? el.innerText.trim() : null;
  });
}

async function readDashboard(): Promise<Polled<DashboardReading>> {
  await navigateTo("Dashboard");
  return pollView(async () => {
    const reading = readDashboardText(await snapshotWithName());
    return reading.running || reading.finished ? reading : null;
  });
}

/** Cells of the newest Reports row: status, backup, started, files, stored, saved, ... */
async function readListRow(): Promise<string[] | null> {
  return browser.execute(() => {
    const btn = document.querySelector('tr [data-testid="backup-report-row"]');
    const tr = btn?.closest("tr");
    if (!tr) return null;
    return Array.from(tr.querySelectorAll("td")).map((td) => (td as HTMLElement).innerText.trim());
  });
}

/** What the Reports list read: the newest row, and the Backups tab card's name. */
interface ListReading {
  cells: string[];
  /** Backup name on the Backup > Backups live card, null when it did not show. */
  backupsCardName: string | null;
}

/**
 * Opens Backup (the Backups tab shows first: its live card's backup name is
 * read if the card is there), then Backup reports (the list, not a report) and reads
 * the newest row. `value` is null if no row showed within `VIEW_TIMEOUT`.
 */
async function readList(): Promise<Polled<ListReading>> {
  await navigateTo("Backup");
  const backupsCardName = (await snapshotWithName()).name;
  await openBackupTab("Backup reports");
  // If the Backup reports tab kept an open report, go back to the list.
  const back = await $("button*=Back to reports");
  if (await back.isExisting()) await back.click();
  return pollView(async () => {
    const cells = await readListRow();
    return cells != null && cells.length >= 6 ? { cells, backupsCardName } : null;
  });
}

/** Labels of the report's KPI cells, read as label -> value. */
const DETAIL_LABELS = ["Total files", "Files completed", "Files failed", "Stored", "Original size", "Storage saved"];

/** Report KPIs and the status shown under its title, read in one DOM snapshot. */
async function readDetailCells(): Promise<Record<string, string | null> | null> {
  return browser.execute((labels: string[]) => {
    const divs = Array.from(document.querySelectorAll("div"));
    const out: Record<string, string | null> = {};
    for (const label of labels) {
      const el = divs.find((d) => d.childElementCount === 0 && d.textContent?.trim() === label);
      if (!el) return null;
      out[label] = (el.nextElementSibling as HTMLElement | null)?.innerText.trim() ?? null;
    }
    // "Backup report • <status>" under the title (the job id is in Advanced details).
    const marker = Array.from(document.querySelectorAll("span")).find((s) => s.textContent?.trim() === "Backup report");
    out.status = (marker?.parentElement?.children[2] as HTMLElement | undefined)?.innerText.trim() ?? null;
    return out;
  }, DETAIL_LABELS);
}

/**
 * From the Reports list (already showing its rows), opens the newest report
 * and reads its KPIs. `value` is null if they did not show within
 * `VIEW_TIMEOUT`.
 */
async function readDetail(): Promise<Polled<Record<string, string | null>>> {
  const row = await $('tr [data-testid="backup-report-row"]');
  await row.click();
  return pollView(readDetailCells);
}

// ── The spec ──────────────────────────────────────────────────────────────

describe("Backup progress views agree (dashboard, reports list, report)", () => {
  const runId = process.env.E2E_RUN_ID || String(Date.now());
  const sourceDir = makeTempDir("cloudless-e2e-progress-src-");
  // The setup wizard names the first backup "Default Backup"; the live card
  // names it with its folder's own name (never the full path).
  const expectedName = `Backing up "Default Backup" from the ${path.basename(sourceDir)} folder`;
  const storageDir = makeTempDir("cloudless-e2e-progress-store-");
  const samples: ViewSample[] = [];
  const loads: ViewLoad[] = [];
  let expectedFiles = 0;
  let expectedBytes = 0;
  let backupDurationMs = 0;
  let results: Record<InvariantName, Violation[]> | undefined;
  const notes: string[] = [];
  /** Time-left lines of the live card, read on the dashboard each round. */
  const etaReadings: EtaReading[] = [];

  before(async () => {
    const files = buildFolder();
    writeFiles(sourceDir, files);
    expectedFiles = Object.keys(files).length;
    expectedBytes = Object.values(files).reduce((n, c) => n + (typeof c === "string" ? Buffer.byteLength(c) : c.length), 0);
    await signUpWithLocalFolder({
      name: "Progress Views User",
      sourceDir,
      storageDir,
      storageName: "Progress Views Storage",
    });
  });

  it("samples all three views while one long backup runs", async function () {
    this.timeout(BACKUP_TIMEOUT + 120000);
    let seq = 0;
    let t0 = 0;
    const add = (s: Omit<ViewSample, "seq" | "at" | "elapsedMs">): void => {
      const at = Date.now();
      samples.push({ ...s, seq: seq++, at, elapsedMs: at - t0 });
    };
    const roundTimes: number[] = [];
    let finishedSeen = false;
    const noteLoad = (round: number, view: ViewLoad["view"], phase: ViewLoad["phase"], p: Polled<unknown>): void => {
      loads.push({ round, view, phase, elapsedMs: Date.now() - p.loadMs - t0, loadMs: p.loadMs, loaded: p.value != null });
    };
    /** Records a dashboard reading: files done of total, processed, stored, bar, name. */
    const addDashboard = (round: number, phase: ViewSample["phase"], d: DashboardReading): void =>
      add({
        round, view: "dashboard", phase, live: d.running, status: null,
        completed: d.completed, total: d.total, failed: d.failed,
        stored: d.stored, storedBytes: parseBytes(d.stored),
        totalSize: d.totalSize, totalSizeBytes: parseBytes(d.totalSize), saved: null,
        processed: d.processed, barPct: d.barPct, backupName: d.name,
      });
    /** Records a Reports row (status, Files, Stored, Saved) and the Backups card's name. */
    const addList = (round: number, phase: ViewSample["phase"], l: ListReading): void => {
      const row = l.cells;
      const files = parseListFiles(row[3]);
      add({
        round, view: "list", phase, live: row[0] === "Running", status: row[0],
        completed: files.completed, total: files.total, failed: null,
        stored: row[4], storedBytes: parseBytes(row[4]),
        totalSize: null, totalSizeBytes: null, saved: row[5],
        backupName: l.backupsCardName,
      });
    };
    /** Records the report's KPIs. */
    const addDetail = (round: number, phase: ViewSample["phase"], k: Record<string, string | null>): void =>
      add({
        round, view: "detail", phase, live: k.status === "Running", status: k.status,
        completed: parseCount(k["Files completed"]), total: parseCount(k["Total files"]),
        failed: parseCount(k["Files failed"]),
        stored: k.Stored, storedBytes: parseBytes(k.Stored),
        totalSize: k["Original size"], totalSizeBytes: parseBytes(k["Original size"]),
        saved: k["Storage saved"],
      });

    try {
      t0 = Date.now();
      await startBackupFromDashboard();

      // Sampling starts once the engine has counted the folder (CandidatesFound):
      // before that every view shows 0 files, which says nothing.
      await browser.waitUntil(
        async () => {
          const d = readDashboardText(await pageSnapshot());
          return (d.running && (d.total ?? 0) > 0) || d.finished;
        },
        { timeout: 120000, interval: 100, timeoutMsg: "Backup did not count its files within 120 s" },
      );
      // POLISH-1: the start of the run, where no time-left line may show yet.
      etaReadings.push({ elapsedMs: Date.now() - t0, text: await readEta() });

      // Each round reads dashboard, list, then the running report. A view
      // that does not load is recorded (views-load) and the round goes on.
      let finished = false;
      for (let round = 0; !finished; round++) {
        if (Date.now() - t0 > BACKUP_TIMEOUT) throw new Error(`Backup still running after ${BACKUP_TIMEOUT / 1000} s`);
        const roundStart = Date.now();

        const dash = await readDashboard();
        noteLoad(round, "dashboard", "running", dash);
        const d = dash.value;
        if (d?.finished) {
          finished = true;
          finishedSeen = true;
          backupDurationMs = Date.now() - t0;
          break;
        }
        if (d) {
          addDashboard(round, "running", d);
          etaReadings.push({ elapsedMs: Date.now() - t0, text: await readEta() });
        }

        const list = await readList();
        noteLoad(round, "list", "running", list);
        if (list.value) {
          addList(round, "running", list.value);
          const detail = await readDetail();
          noteLoad(round, "detail", "running", detail);
          if (detail.value) addDetail(round, "running", detail.value);
        }
        roundTimes.push(Date.now() - roundStart);
      }

      // ── After the backup: one more reading of each view ─────────────
      const round = roundTimes.length;
      const dash = await readDashboard();
      noteLoad(round, "dashboard", "final", dash);
      if (dash.value) addDashboard(round, "final", dash.value);
      // The list reloads from the server each time it opens; reopen it until
      // it shows the job's final status (at most 60 s), then read the report.
      const listDeadline = Date.now() + 60000;
      let row: ListReading | null = null;
      for (;;) {
        const list = await readList();
        noteLoad(round, "list", "final", list);
        row = list.value;
        if ((row && row.cells[0] !== "Running") || Date.now() > listDeadline) break;
        await browser.pause(1000);
      }
      if (row) {
        addList(round, "final", row);
        if (row.cells[0] !== "Running") {
          const detail = await readDetail();
          noteLoad(round, "detail", "final", detail);
          if (detail.value) addDetail(round, "final", detail.value);
        }
      }
    } finally {
      // Always write what was collected, also when sampling stopped early.
      if (backupDurationMs === 0) backupDurationMs = Date.now() - t0;
      const shownEta = etaReadings.filter((r) => r.text != null);
      notes.push(
        `Time left: ${etaReadings.length} readings, ${shownEta.length} with a line` +
          (shownEta.length ? `, first at ${(shownEta[0].elapsedMs / 1000).toFixed(1)} s ("${shownEta[0].text}")` : "") +
          ".",
      );
      const avgRound = roundTimes.length ? roundTimes.reduce((a, b) => a + b, 0) / roundTimes.length : 0;
      notes.push(
        `Recording: ${recordingEnabled() ? "on (E2E_RECORD=1)" : "off"}.`,
        `${roundTimes.length} sampling rounds while running, ${(avgRound / 1000).toFixed(1)} s per round on average.`,
        finishedSeen
          ? `Backup duration is measured from the Backup click to the first dashboard reading that showed the result, so it is up to one round long.`
          : `Sampling stopped before the dashboard showed the result; the duration is only how long sampling ran.`,
      );
      const input: CheckInput = { samples, expectedFiles, expectedBytes, backupDurationMs, loads, viewTimeoutMs: VIEW_TIMEOUT, expectedName };
      results = runAllChecks(input);
      mkdirSync(RESULTS_DIR, { recursive: true });
      const base = path.join(RESULTS_DIR, `backup-progress-views-${runId}`);
      writeFileSync(`${base}.json`, JSON.stringify({ runId, recording: recordingEnabled(), expectedFiles, expectedBytes, backupDurationMs, roundTimes, samples, loads, results }, null, 2));
      writeFileSync(`${base}.md`, renderMarkdown(`Backup progress views, run ${runId}`, input, results, notes));
      console.log(`[backup-progress-views] wrote ${base}.json and ${base}.md`);
    }

    // The sampling itself must have seen the backup running in every view,
    // or the checks below would pass on nothing.
    const running = samples.filter((s) => s.phase === "running");
    assert.ok(running.filter((s) => s.view === "dashboard").length >= 3, "fewer than 3 dashboard readings while the backup ran");
    assert.ok(running.filter((s) => s.view === "detail" && s.live).length >= 2, "fewer than 2 live report readings while the backup ran");
  });

  // POLISH-1: the time-left line is hidden at the start of the run and never
  // shows NaN, Infinity or a negative value.
  it("time left: hidden at the start, never NaN, Infinity or negative", () => {
    assert.ok(etaReadings.length > 0, "sampling did not run");
    assert.ok(
      etaReadings.some((r) => r.elapsedMs < 20000),
      "no reading in the first 20 s, so 'hidden at the start' was not checked",
    );
    assert.deepEqual(etaProblems(etaReadings), []);
  });

  // One test per invariant, so each reports on its own (see helpers/progress-views.ts).
  const invariants: InvariantName[] = [
    "totals-agree",
    "completed-within-total",
    "completed-never-decreases",
    "stored-never-decreases",
    "bar-never-decreases",
    "card-names-backup",
    "completed-rate-bounded",
    "total-size-constant",
    "final-views-agree",
    "views-load",
  ];
  for (const name of invariants) {
    it(`invariant: ${name}`, () => {
      assert.ok(results, "sampling did not run");
      const violations = results[name];
      assert.deepEqual(violations.map((v) => v.message), [], `${name} broken ${violations.length} time(s)`);
    });
  }
});
