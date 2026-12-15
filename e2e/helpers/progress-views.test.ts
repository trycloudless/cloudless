/**
 * Unit tests for `progress-views.ts` (parsing what the three backup progress
 * views print, and the invariant checks of backup-progress-views.e2e.ts).
 * Run with `npm run test:unit`; no browser, no app.
 *
 * Each check is tested on a passing sample set and on the smallest sample set
 * that breaks it, so a check that silently never fires would be caught here.
 */

import { test } from "node:test";
import assert from "node:assert/strict";

import {
  ViewLoad,
  ViewSample,
  MIN_FILE_MS,
  ETA_MIN_ELAPSED_MS,
  checkBarNeverDecreases,
  etaProblems,
  etaTextProblem,
  checkCardNamesBackup,
  checkCompletedNeverDecreases,
  checkCompletedRateBounded,
  checkCompletedWithinTotal,
  checkFinalViewsAgree,
  checkStoredNeverDecreases,
  checkTotalSizeConstant,
  checkTotalsAgree,
  checkViewsLoad,
  fastestMsPerFile,
  formatBytes,
  maxCompletedIn,
  parseBytes,
  parseCount,
  parseDashboardCount,
  parseDashboardOutcomeTotal,
  parseDashboardStats,
  parseListFiles,
  renderMarkdown,
  runAllChecks,
  slowestLoads,
} from "./progress-views";

/** A sample with every value empty; tests fill in what they need. */
function sample(over: Partial<ViewSample>): ViewSample {
  return {
    seq: 0, round: 0, view: "dashboard", at: 0, elapsedMs: 0, phase: "running", live: true,
    status: null, completed: null, total: null, failed: null,
    stored: null, storedBytes: null, totalSize: null, totalSizeBytes: null, saved: null,
    ...over,
  };
}

test("formatBytes matches shared_ui::utils::format_bytes", () => {
  // Same thresholds and decimals as the Rust function.
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1023), "1023 B");
  assert.equal(formatBytes(1024), "1.0 KB");
  assert.equal(formatBytes(1536), "1.5 KB");
  assert.equal(formatBytes(40.8 * 1024 * 1024), "40.8 MB");
  assert.equal(formatBytes(2 * 1024 ** 3), "2.00 GB");
});

test("parseBytes reads UI sizes back and rejects placeholders", () => {
  assert.equal(parseBytes("512 B"), 512);
  assert.equal(parseBytes("1.5 KB"), 1536);
  assert.equal(parseBytes("40.8 MB"), Math.round(40.8 * 1024 * 1024));
  assert.equal(parseBytes("Calculating..."), null);
  assert.equal(parseBytes(""), null);
  assert.equal(parseBytes(null), null);
  // Round trip keeps order: a larger size never parses smaller.
  assert.ok((parseBytes(formatBytes(1048575)) as number) <= (parseBytes(formatBytes(1048576)) as number));
});

test("dashboard texts parse to counts", () => {
  // The live card's files line, with and without failures, and the singular.
  assert.deepEqual(parseDashboardCount("x\n12 of 40 files done\ny"), { completed: 12, total: 40, failed: 0 });
  assert.deepEqual(parseDashboardCount("12 of 40 files done, 2 failed"), { completed: 12, total: 40, failed: 2 });
  assert.deepEqual(parseDashboardCount("0 of 1 file done"), { completed: 0, total: 1, failed: 0 });
  // Before the folder is counted, and the old wording, are not counts.
  assert.equal(parseDashboardCount("Counting files..."), null);
  assert.equal(parseDashboardCount("Encrypting and uploading 12 of 40 files"), null);
  assert.equal(parseDashboardCount("Completed"), null);
  assert.equal(parseDashboardOutcomeTotal("Completed\nAll 244 files were backed up."), 244);
  assert.equal(parseDashboardOutcomeTotal("12 of 40 files done"), null);
  assert.equal(parseCount(" 40 "), 40);
  assert.equal(parseCount("See report"), null);
});

test("dashboard stats parse processed, total size and stored", () => {
  // The line the card prints, as one string or split over lines.
  assert.deepEqual(parseDashboardStats("49.2 MB of 69.1 MB processed | 40.8 MB stored"), {
    processed: "49.2 MB", totalSize: "69.1 MB", stored: "40.8 MB",
  });
  assert.deepEqual(parseDashboardStats("0 B of 1.0 KB processed\n0 B stored\nStored is the space used"), {
    processed: "0 B", totalSize: "1.0 KB", stored: "0 B",
  });
  // The explanation sentence ("Stored is ...") must not be read as a value.
  assert.deepEqual(parseDashboardStats("Stored is the space used in your storage so far"), {
    processed: null, totalSize: null, stored: null,
  });
});

test("list Files cell parses running and finished forms", () => {
  assert.deepEqual(parseListFiles("254 / 326"), { completed: 254, total: 326 });
  assert.deepEqual(parseListFiles("0 / ..."), { completed: 0, total: null });
  assert.deepEqual(parseListFiles(" 326 "), { completed: null, total: 326 });
  assert.deepEqual(parseListFiles("No source data"), { completed: null, total: null });
  assert.deepEqual(parseListFiles(null), { completed: null, total: null });
});

test("bar-never-decreases checks only the dashboard bar, in time order", () => {
  const ok = [
    sample({ seq: 0, at: 0, barPct: 10 }),
    sample({ seq: 1, at: 5, view: "list", barPct: 1 }), // not a dashboard: ignored
    sample({ seq: 2, at: 10, barPct: 10 }),
    sample({ seq: 3, at: 20 }), // no bar (result panel): ignored
    sample({ seq: 4, at: 30, barPct: 55 }),
  ];
  assert.deepEqual(checkBarNeverDecreases(ok), []);
  const bad = [sample({ seq: 0, at: 0, barPct: 40 }), sample({ seq: 1, at: 10, barPct: 39 })];
  const v = checkBarNeverDecreases(bad);
  assert.equal(v.length, 1);
  assert.deepEqual(v[0].seqs, [0, 1]);
});

test("card-names-backup needs the name on every live card reading", () => {
  const name = 'Backing up "Default Backup" from the src folder';
  const ok = [
    sample({ seq: 0, backupName: name }),
    sample({ seq: 1, phase: "final", live: false }), // result panel: no name needed
    sample({ seq: 2, view: "list", backupName: name }),
    sample({ seq: 3, view: "list", phase: "final", live: false }), // card gone: ignored
  ];
  assert.deepEqual(checkCardNamesBackup(ok, name), []);
  // The unnamed fallback on the dashboard, and a wrong name on Backups.
  const bad = [
    sample({ seq: 0, backupName: "Backup in progress" }),
    sample({ seq: 1, view: "list", backupName: "Backing up \"Other\"" }),
  ];
  const v = checkCardNamesBackup(bad, name);
  assert.equal(v.length, 1);
  assert.deepEqual(v[0].seqs, [0, 1]);
  // Never reading the Backups card is a failure, not a pass on nothing.
  const none = checkCardNamesBackup([sample({ seq: 0, backupName: name })], name);
  assert.equal(none.length, 1);
  assert.match(none[0].message, /never read/);
});

test("totals-agree passes when every view shows the folder's file count", () => {
  const s = [sample({ seq: 0, total: 10 }), sample({ seq: 1, view: "list", total: 10 })];
  assert.deepEqual(checkTotalsAgree(s, 10), []);
});

test("totals-agree fails on a different or missing total", () => {
  // The list showing completed instead of total, and a view that couldn't be read.
  const s = [sample({ seq: 0, total: 10 }), sample({ seq: 1, view: "list", total: 7 }), sample({ seq: 2, view: "detail" })];
  const v = checkTotalsAgree(s, 10);
  assert.equal(v.length, 1);
  assert.deepEqual(v[0].seqs, [1, 2]);
});

test("completed-within-total counts failed files too", () => {
  assert.deepEqual(checkCompletedWithinTotal([sample({ completed: 9, failed: 1, total: 10 })]), []);
  assert.equal(checkCompletedWithinTotal([sample({ completed: 10, failed: 1, total: 10 })]).length, 1);
});

test("completed-never-decreases follows time order across views", () => {
  const ok = [
    sample({ seq: 0, at: 0, completed: 1 }),
    sample({ seq: 1, at: 10, view: "list" }), // no completed: ignored
    sample({ seq: 2, at: 20, view: "detail", completed: 3 }),
  ];
  assert.deepEqual(checkCompletedNeverDecreases(ok), []);
  const bad = [sample({ seq: 0, at: 0, completed: 5 }), sample({ seq: 1, at: 10, view: "detail", completed: 4 })];
  const v = checkCompletedNeverDecreases(bad);
  assert.equal(v.length, 1);
  assert.deepEqual(v[0].seqs, [0, 1]);
});

test("stored-never-decreases catches a drop between any two views", () => {
  // The shape the spec guards against (the bug before the fix): the
  // dashboard counted a big file's plain bytes while it uploaded, then the
  // report showed less once it was compressed.
  const s = [
    sample({ seq: 0, at: 0, stored: "40.0 MB", storedBytes: parseBytes("40.0 MB") }),
    sample({ seq: 1, at: 10, view: "detail", stored: "12.0 MB", storedBytes: parseBytes("12.0 MB") }),
    sample({ seq: 2, at: 20, view: "list", stored: "13.0 MB", storedBytes: parseBytes("13.0 MB") }),
  ];
  const v = checkStoredNeverDecreases(s);
  assert.equal(v.length, 1);
  assert.deepEqual(v[0].seqs, [0, 1]);
  assert.match(v[0].message, /"40.0 MB".*"12.0 MB"/);
});

test("rate bound allows one file per MIN_FILE_MS plus 2", () => {
  // MIN_FILE_MS is 5: 500 ms may see up to 100 + 2 files complete.
  assert.equal(MIN_FILE_MS, 5);
  assert.equal(maxCompletedIn(500), 102);
  // No time between samples still allows the 2-file slack (a file that
  // finished while the view was being read).
  assert.equal(maxCompletedIn(0), 2);
  const ok = [sample({ seq: 0, at: 0, completed: 0 }), sample({ seq: 1, at: 500, completed: 102 })];
  assert.deepEqual(checkCompletedRateBounded(ok), []);
  // One file more than can finish in 500 ms is a violation naming both samples.
  const jump = [sample({ seq: 0, at: 0, completed: 0 }), sample({ seq: 1, at: 500, view: "detail", completed: 103 })];
  const v = checkCompletedRateBounded(jump);
  assert.equal(v.length, 1);
  assert.deepEqual(v[0].seqs, [0, 1]);
  // A view jumping backwards by more than the bound is caught as well.
  const back = [sample({ seq: 0, at: 0, completed: 200 }), sample({ seq: 1, at: 100, completed: 10 })];
  assert.equal(checkCompletedRateBounded(back).length, 1);
});

test("fastestMsPerFile reports the quickest completion between samples", () => {
  // Run 1 of the spec saw 27 small files finish in 520 ms: about 19.3 ms each.
  const s = [
    sample({ seq: 0, at: 0, completed: 0 }),
    sample({ seq: 1, at: 1000, completed: 1 }), // 1000 ms per file
    sample({ seq: 2, at: 1520, completed: 28 }), // 520 / 27 ms per file
  ];
  assert.ok(Math.abs((fastestMsPerFile(s) as number) - 520 / 27) < 1e-9);
  // No progress at all: nothing to report.
  assert.equal(fastestMsPerFile([sample({ completed: 3 }), sample({ seq: 1, at: 9, completed: 3 })]), null);
});

/** A view load with defaults; tests set what they need. */
function load(over: Partial<ViewLoad>): ViewLoad {
  return { round: 0, view: "list", phase: "running", elapsedMs: 0, loadMs: 100, loaded: true, ...over };
}

test("views-load fails once per view that never showed its numbers", () => {
  assert.deepEqual(checkViewsLoad([load({}), load({ view: "detail" })], 20000), []);
  // The shape seen in run 1: the Reports list stuck on its skeleton.
  const v = checkViewsLoad([load({}), load({ round: 7, elapsedMs: 11900, loadMs: 20000, loaded: false })], 20000);
  assert.equal(v.length, 1);
  assert.match(v[0].message, /list \(round 7, running\) opened at 11\.9 s showed no numbers within 20 s/);
  // Slowest load per view, for the report; a view never opened shows "-".
  assert.equal(slowestLoads([load({ loadMs: 300 }), load({ loadMs: 20000 }), load({ view: "dashboard", loadMs: 50 })]), "dashboard 0.1 s, list 20.0 s, detail -");
});

test("total-size-constant compares labels as the UI prints them", () => {
  const bytes = 69.1 * 1024 * 1024;
  assert.deepEqual(checkTotalSizeConstant([sample({ totalSize: "69.1 MB" }), sample({ view: "list" })], bytes), []);
  assert.equal(checkTotalSizeConstant([sample({ totalSize: "40.8 MB" })], bytes).length, 1);
});

/** Final samples of a backup of 10 files where every view agrees. */
function goodFinals(): ViewSample[] {
  return [
    sample({ seq: 10, phase: "final", completed: 10, total: 10 }),
    sample({ seq: 11, phase: "final", view: "list", status: "Completed", total: 10, stored: "1.0 MB" }),
    sample({ seq: 12, phase: "final", view: "detail", status: "Completed", total: 10, completed: 10, failed: 0, stored: "1.0 MB" }),
  ];
}

test("final-views-agree passes when the result, list and report match", () => {
  assert.deepEqual(checkFinalViewsAgree(goodFinals(), 10), []);
});

test("final-views-agree names each disagreement", () => {
  const f = goodFinals();
  f[1].stored = "1.1 MB"; // list and report Stored differ
  f[2].completed = 9; // report short of the dashboard result
  const msgs = checkFinalViewsAgree(f, 10).map((v) => v.message);
  assert.equal(msgs.length, 2);
  assert.ok(msgs.some((m) => m.includes("list Stored")));
  assert.ok(msgs.some((m) => m.includes("Files completed 9")));
  // A view that was never read is reported, not skipped.
  assert.match(checkFinalViewsAgree(f.slice(0, 2), 10)[0].message, /missing final sample\(s\): detail/);
});

test("runAllChecks and renderMarkdown report PASS and FAIL per invariant", () => {
  const samples = [
    sample({ seq: 0, at: 0, completed: 2, total: 10, stored: "2.0 MB", storedBytes: parseBytes("2.0 MB"), totalSize: "1.0 KB", totalSizeBytes: 1024 }),
    sample({ seq: 1, at: 1000, view: "detail", completed: 3, total: 10, failed: 0, stored: "1.0 MB", storedBytes: parseBytes("1.0 MB"), totalSize: "1.0 KB", totalSizeBytes: 1024 }),
    ...goodFinals(),
  ].map((s, i) => ({ ...s, at: i < 2 ? s.at : 2000 + i })); // finals after the running samples
  const loads = [load({ loadMs: 20000, loaded: false })];
  const input = { samples, expectedFiles: 10, expectedBytes: 1024, backupDurationMs: 10000, loads, viewTimeoutMs: 20000 };
  const results = runAllChecks(input);
  assert.equal(results["views-load"].length, 1);
  assert.equal(results["stored-never-decreases"].length, 1);
  assert.equal(results["totals-agree"].length, 0);
  const md = renderMarkdown("t", input, results, ["note"]);
  assert.match(md, /\| stored-never-decreases \| FAIL \(1\) \|/);
  assert.match(md, /\| totals-agree \| PASS \|/);
  // The samples in the failed check are flagged in the table.
  assert.match(md, /\| 0 \*\*!\*\* \|/);
});

test("etaTextProblem accepts the card's time-left lines", () => {
  for (const ok of [
    "About 3 min left · 1.2 MB/s",
    "Less than a minute left · 980.0 KB/s",
    "About 1 hour 15 min left · 2.0 MB/s",
    "About 5 hours left · 12 B/s",
    "More than 24 hours left · 1 B/s",
  ]) {
    assert.equal(etaTextProblem(ok), null, ok);
  }
});

test("etaTextProblem names NaN, Infinity, negatives and missing parts", () => {
  assert.match(etaTextProblem("About NaN min left · 1 MB/s") ?? "", /not a number/);
  assert.match(etaTextProblem("About Infinity min left · 1 MB/s") ?? "", /not a number/);
  assert.match(etaTextProblem("About -3 min left · 1 MB/s") ?? "", /negative/);
  assert.match(etaTextProblem("1 MB/s") ?? "", /no time left/);
  assert.match(etaTextProblem("About 3 min left") ?? "", /no rate/);
});

test("etaProblems flags a line shown in the first 20 s and ignores hidden readings", () => {
  const good = "About 3 min left · 1.2 MB/s";
  assert.deepEqual(etaProblems([{ elapsedMs: 1000, text: null }, { elapsedMs: 25000, text: good }]), []);
  assert.equal(etaProblems([{ elapsedMs: ETA_MIN_ELAPSED_MS - 1, text: good }]).length, 1);
  assert.equal(etaProblems([{ elapsedMs: 30000, text: "About NaN min left · x/s" }]).length, 1);
});
