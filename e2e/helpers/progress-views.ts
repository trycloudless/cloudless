/**
 * Samples of the three places the desktop app shows backup progress, and the
 * checks the backup-progress-views spec runs on them.
 *
 * The three views (all read the shared `BackupProgress` signal while a backup
 * runs, and the server's job record after it ends):
 * - dashboard: the live progress card (the running backup's name, "X of N
 *   files done", the overall bar, "A of B processed", "C stored"), then the
 *   result panel ("All N files were backed up.") when the backup ends;
 * - list: the newest row of Backup > Backup reports (Files "done / total" while
 *   running, Stored, Saved). On the way to it the Backup > Backups tab shows
 *   the same live card, whose backup name is recorded with the list sample;
 * - detail: the report opened from that row (Total files, Files completed,
 *   Files failed, Stored, Original size, Storage saved).
 *
 * Everything here is pure (no WebDriver), so it is unit-tested in
 * progress-views.test.ts. The spec reads the DOM and passes the values in.
 */

/** Which of the three progress views a sample was read from. */
export type ProgressView = "dashboard" | "list" | "detail";

/** One reading of one view. Values the view does not show are null. */
export interface ViewSample {
  /** Order the samples were taken in (0, 1, 2, ...). */
  seq: number;
  /** Sampling round: one round reads dashboard, list, then detail. */
  round: number;
  view: ProgressView;
  /** Wall clock (ms since epoch) right after the view was read. */
  at: number;
  /** ms since the backup was started. */
  elapsedMs: number;
  /** "running": read while the backup ran; "final": read after it ended. */
  phase: "running" | "final";
  /** The view showed live progress (not the finished/server values). */
  live: boolean;
  /** Status label shown by the view (list and detail), e.g. "Running". */
  status: string | null;
  completed: number | null;
  total: number | null;
  failed: number | null;
  /** "C stored" (dashboard) or "Stored" (list, detail), as shown. */
  stored: string | null;
  /** `stored` parsed to bytes (rounded the same way the UI rounds). */
  storedBytes: number | null;
  /** B of "A of B processed" (dashboard) or "Original size" (detail), as shown. */
  totalSize: string | null;
  totalSizeBytes: number | null;
  /** "Saved" (list) or "Storage saved" (detail), as shown. */
  saved: string | null;
  /** A of "A of B processed" (dashboard only): source bytes worked through. */
  processed?: string | null;
  /** The overall bar's percentage (aria-valuenow), dashboard only. */
  barPct?: number | null;
  /**
   * The running backup's line on the live card: the dashboard card for
   * dashboard samples, the Backup > Backups card (read just before the list)
   * for list samples. Null when the card was not showing.
   */
  backupName?: string | null;
}

/**
 * One attempt to open a view and read its numbers. A view that never shows
 * them within the spec's timeout is recorded with `loaded: false` instead of
 * ending the run, so the other views keep being sampled.
 */
export interface ViewLoad {
  round: number;
  view: ProgressView;
  phase: "running" | "final";
  /** ms since the backup was started, when the view was opened. */
  elapsedMs: number;
  /** ms from opening the view until it showed its numbers (or gave up). */
  loadMs: number;
  loaded: boolean;
}

/** One broken invariant, with the samples that show it. */
export interface Violation {
  invariant: InvariantName;
  message: string;
  seqs: number[];
}

/** Names of the checks, used as keys in the report and in the spec's `it`s. */
export type InvariantName =
  | "totals-agree"
  | "completed-within-total"
  | "completed-never-decreases"
  | "stored-never-decreases"
  | "bar-never-decreases"
  | "card-names-backup"
  | "completed-rate-bounded"
  | "total-size-constant"
  | "final-views-agree"
  | "views-load";

/** Human-readable description of each check, for the markdown report. */
export const INVARIANT_DESCRIPTIONS: Record<InvariantName, string> = {
  "totals-agree": "Total files is the same in all three views, and equals the files in the folder",
  "completed-within-total": "completed + failed <= total in every sample",
  "completed-never-decreases": "Completed files never go down between samples (all three views, time order)",
  "stored-never-decreases":
    "Stored never goes down between samples (all three views, time order, finals included)",
  "bar-never-decreases": "The dashboard's overall progress bar never goes down while the backup runs",
  "card-names-backup":
    "The live card names the running backup, on the dashboard (every running sample) and on Backup > Backups (at least once)",
  "completed-rate-bounded":
    "Completed files of adjacent samples differ by no more than the files that can finish in the time between them",
  "total-size-constant": "The \"of B processed\" total / Original size is the same in every sample and equals the folder's size",
  "final-views-agree": "After the backup ends, all three views agree and the report equals the dashboard result",
  "views-load": "Every view shows its numbers within the view timeout of being opened, also while the backup runs",
};

/**
 * Formats bytes exactly like `shared_ui::utils::format_bytes` (1024-based,
 * one decimal up to MB, two for GB), so expected sizes compare as strings.
 */
export function formatBytes(bytes: number): string {
  const KB = 1024;
  const MB = KB * 1024;
  const GB = MB * 1024;
  if (bytes < KB) return `${bytes} B`;
  if (bytes < MB) return `${(bytes / KB).toFixed(1)} KB`;
  if (bytes < GB) return `${(bytes / MB).toFixed(1)} MB`;
  return `${(bytes / GB).toFixed(2)} GB`;
}

/**
 * Parses a size the UI printed with `format_bytes` ("40.8 MB") back to bytes.
 * Returns null for anything else ("Calculating...", empty). The result is as
 * precise as the label (one decimal), which keeps ordering: a larger value
 * never prints as a smaller label.
 */
export function parseBytes(label: string | null | undefined): number | null {
  if (!label) return null;
  const m = label.trim().match(/^(\d+(?:\.\d+)?)\s*(B|KB|MB|GB)$/);
  if (!m) return null;
  const factor = { B: 1, KB: 1024, MB: 1024 ** 2, GB: 1024 ** 3 }[m[2] as "B" | "KB" | "MB" | "GB"];
  return Math.round(parseFloat(m[1]) * factor);
}

/**
 * Parses the live card's "12 of 40 files done" (or "1 of 1 file done",
 * "12 of 40 files done, 2 failed") to {completed, total, failed}.
 */
export function parseDashboardCount(text: string): { completed: number; total: number; failed: number } | null {
  const m = text.match(/(\d+) of (\d+) files? done(?:, (\d+) failed)?/);
  return m ? { completed: Number(m[1]), total: Number(m[2]), failed: m[3] ? Number(m[3]) : 0 } : null;
}

const SIZE = String.raw`(\d+(?:\.\d+)? (?:B|KB|MB|GB))`;

/**
 * Parses the live card's "49.2 MB of 69.1 MB processed" and "40.8 MB stored".
 * Each value is null when not shown.
 */
export function parseDashboardStats(text: string): { processed: string | null; totalSize: string | null; stored: string | null } {
  const p = text.match(new RegExp(`${SIZE} of ${SIZE} processed`));
  return {
    processed: p?.[1] ?? null,
    totalSize: p?.[2] ?? null,
    stored: text.match(new RegExp(`${SIZE} stored(?!\\w)`))?.[1] ?? null,
  };
}

/**
 * Parses the Reports list's Files cell: "254 / 326" while the live backup
 * runs, "326" once it ended, "0 / ..." while it is still counting.
 */
export function parseListFiles(text: string | null | undefined): { completed: number | null; total: number | null } {
  if (text == null) return { completed: null, total: null };
  const t = text.trim();
  const m = t.match(/^(\d+) \/ (\d+|\.\.\.)$/);
  if (m) return { completed: Number(m[1]), total: m[2] === "..." ? null : Number(m[2]) };
  return { completed: null, total: parseCount(t) };
}

/** Parses the result panel's "All 40 files were backed up." to 40. */
export function parseDashboardOutcomeTotal(text: string): number | null {
  const m = text.match(/All (\d+) files were backed up\./);
  return m ? Number(m[1]) : null;
}

/** Parses an integer cell ("40"); null for anything else. */
export function parseCount(text: string | null | undefined): number | null {
  if (text == null) return null;
  const t = text.trim();
  return /^\d+$/.test(t) ? Number(t) : null;
}

/** Samples sorted by the time they were taken. */
function byTime(samples: ViewSample[]): ViewSample[] {
  return [...samples].sort((a, b) => a.at - b.at || a.seq - b.seq);
}

/**
 * totals-agree: every sample shows the same total file count, equal to the
 * number of files the spec put in the folder. A missing total (the view
 * couldn't be read) is a violation too: it would hide a disagreement.
 */
export function checkTotalsAgree(samples: ViewSample[], expectedFiles: number): Violation[] {
  const bad = samples.filter((s) => s.total !== expectedFiles);
  if (bad.length === 0) return [];
  return [
    {
      invariant: "totals-agree",
      message: `expected total ${expectedFiles} in every view; got ${bad
        .map((s) => `${s.view}#${s.seq}=${s.total}`)
        .join(", ")}`,
      seqs: bad.map((s) => s.seq),
    },
  ];
}

/** completed-within-total: completed + failed never exceeds total. */
export function checkCompletedWithinTotal(samples: ViewSample[]): Violation[] {
  const bad = samples.filter(
    (s) => s.completed != null && s.total != null && s.completed + (s.failed ?? 0) > s.total,
  );
  return bad.map((s) => ({
    invariant: "completed-within-total" as const,
    message: `${s.view}#${s.seq}: completed ${s.completed} + failed ${s.failed ?? 0} > total ${s.total}`,
    seqs: [s.seq],
  }));
}

/**
 * Generic "never goes down" check over the samples that have `value`, in time
 * order. Each drop is one violation naming the two samples.
 */
function checkNonDecreasing(
  samples: ViewSample[],
  invariant: InvariantName,
  value: (s: ViewSample) => number | null,
  show: (s: ViewSample) => string,
): Violation[] {
  const withValue = byTime(samples).filter((s) => value(s) != null);
  const out: Violation[] = [];
  for (let i = 1; i < withValue.length; i++) {
    const prev = withValue[i - 1];
    const next = withValue[i];
    if ((value(next) as number) < (value(prev) as number)) {
      out.push({
        invariant,
        message: `${prev.view}#${prev.seq} at ${(prev.elapsedMs / 1000).toFixed(1)}s showed ${show(prev)}, then ${next.view}#${next.seq} at ${(next.elapsedMs / 1000).toFixed(1)}s showed ${show(next)}`,
        seqs: [prev.seq, next.seq],
      });
    }
  }
  return out;
}

/** completed-never-decreases, over dashboard and detail (the list has no completed count). */
export function checkCompletedNeverDecreases(samples: ViewSample[]): Violation[] {
  return checkNonDecreasing(
    samples,
    "completed-never-decreases",
    (s) => s.completed,
    (s) => `${s.completed} completed`,
  );
}

/**
 * bar-never-decreases: the dashboard's overall bar (by source bytes
 * processed) never goes back, in time order.
 */
export function checkBarNeverDecreases(samples: ViewSample[]): Violation[] {
  return checkNonDecreasing(
    samples.filter((s) => s.view === "dashboard"),
    "bar-never-decreases",
    (s) => s.barPct ?? null,
    (s) => `bar ${s.barPct}%`,
  );
}

/**
 * card-names-backup: every running dashboard sample shows `expectedName` on
 * the live card; every Backup > Backups card reading shows it too, and there
 * is at least one such reading (or the check would pass on nothing).
 */
export function checkCardNamesBackup(samples: ViewSample[], expectedName: string): Violation[] {
  const out: Violation[] = [];
  const dashboard = samples.filter((s) => s.view === "dashboard" && s.phase === "running" && s.live);
  const backups = samples.filter((s) => s.view === "list" && s.backupName != null);
  const wrong = [...dashboard, ...backups].filter((s) => s.backupName !== expectedName);
  if (wrong.length) {
    out.push({
      invariant: "card-names-backup",
      message: `expected "${expectedName}"; got ${wrong.map((s) => `${s.view}#${s.seq}=${JSON.stringify(s.backupName ?? null)}`).join(", ")}`,
      seqs: wrong.map((s) => s.seq),
    });
  }
  if (backups.length === 0) {
    out.push({ invariant: "card-names-backup", message: "the Backup > Backups card was never read while the backup ran", seqs: [] });
  }
  return out;
}

/** stored-never-decreases, over all three views. */
export function checkStoredNeverDecreases(samples: ViewSample[]): Violation[] {
  return checkNonDecreasing(
    samples,
    "stored-never-decreases",
    (s) => s.storedBytes,
    (s) => `"${s.stored}"`,
  );
}

/**
 * Least time one file can take to back up, in ms.
 *
 * Every file the engine completes costs at least one API call to record the
 * file version, plus a chunk record when its content is new, each a
 * localhost round trip with a Postgres write. The engine backs files up one
 * after another, so files cannot finish faster than one per such cost. On a
 * debug build these 8 KiB files take about 13-20 ms each; 5 ms leaves a wide
 * margin for a faster machine.
 *
 * Why not a multiple of the average rate: the first run of this spec showed
 * small files finishing at 6.8x the run's average (the 32 MiB logs pull the
 * average down), so an average-based bound is not safe for a mixed folder.
 */
export const MIN_FILE_MS = 5;

/**
 * The largest number of files that can complete in `dtMs`: one per
 * `MIN_FILE_MS`, plus 2 files of slack for a file that finishes while a view
 * is being read.
 */
export function maxCompletedIn(dtMs: number): number {
  return Math.ceil(Math.max(dtMs, 0) / MIN_FILE_MS) + 2;
}

/**
 * completed-rate-bounded: between two adjacent samples with a completed count,
 * the count rises by at most `maxCompletedIn` of the time between them.
 */
export function checkCompletedRateBounded(samples: ViewSample[]): Violation[] {
  const withValue = byTime(samples).filter((s) => s.completed != null);
  const out: Violation[] = [];
  for (let i = 1; i < withValue.length; i++) {
    const prev = withValue[i - 1];
    const next = withValue[i];
    const delta = (next.completed as number) - (prev.completed as number);
    const bound = maxCompletedIn(next.at - prev.at);
    if (Math.abs(delta) > bound) {
      out.push({
        invariant: "completed-rate-bounded",
        message: `${prev.view}#${prev.seq} -> ${next.view}#${next.seq}: completed changed by ${delta} in ${next.at - prev.at} ms (bound ${bound})`,
        seqs: [prev.seq, next.seq],
      });
    }
  }
  return out;
}

/**
 * Fewest ms per completed file between adjacent samples, or null when no
 * sample pair shows progress. Reported so the margin of `MIN_FILE_MS` is
 * visible.
 */
export function fastestMsPerFile(samples: ViewSample[]): number | null {
  const withValue = byTime(samples).filter((s) => s.completed != null);
  let best: number | null = null;
  for (let i = 1; i < withValue.length; i++) {
    const dt = withValue[i].at - withValue[i - 1].at;
    const delta = (withValue[i].completed as number) - (withValue[i - 1].completed as number);
    if (delta > 0) best = best == null ? dt / delta : Math.min(best, dt / delta);
  }
  return best;
}

/**
 * views-load: every time a view was opened it showed its numbers within the
 * spec's timeout. A view stuck on its loading skeleton fails this, once per
 * attempt.
 */
export function checkViewsLoad(loads: ViewLoad[], timeoutMs: number): Violation[] {
  return loads
    .filter((l) => !l.loaded)
    .map((l) => ({
      invariant: "views-load" as const,
      message: `${l.view} (round ${l.round}, ${l.phase}) opened at ${(l.elapsedMs / 1000).toFixed(1)} s showed no numbers within ${(timeoutMs / 1000).toFixed(0)} s`,
      seqs: [],
    }));
}

/** Slowest load per view, as "view: n s" parts, for the report. */
export function slowestLoads(loads: ViewLoad[]): string {
  const views: ProgressView[] = ["dashboard", "list", "detail"];
  return views
    .map((v) => {
      const ms = loads.filter((l) => l.view === v).map((l) => l.loadMs);
      return ms.length ? `${v} ${(Math.max(...ms) / 1000).toFixed(1)} s` : `${v} -`;
    })
    .join(", ");
}

/**
 * total-size-constant: "Total size" (dashboard) and "Original size" (detail),
 * wherever shown, are the folder's size. Labels are compared as the UI
 * prints them.
 */
export function checkTotalSizeConstant(samples: ViewSample[], expectedBytes: number): Violation[] {
  const expected = formatBytes(expectedBytes);
  const bad = samples.filter((s) => s.totalSize != null && s.totalSize !== expected);
  if (bad.length === 0) return [];
  return [
    {
      invariant: "total-size-constant",
      message: `expected "${expected}"; got ${bad.map((s) => `${s.view}#${s.seq}="${s.totalSize}"`).join(", ")}`,
      seqs: bad.map((s) => s.seq),
    },
  ];
}

/**
 * final-views-agree: after the backup ends, the dashboard result, the list row
 * and the report all say every file was backed up, none failed, and the list
 * and report show the same Stored size.
 */
export function checkFinalViewsAgree(finals: ViewSample[], expectedFiles: number): Violation[] {
  const out: Violation[] = [];
  const add = (message: string, seqs: number[]) =>
    out.push({ invariant: "final-views-agree", message, seqs });
  const dash = finals.find((s) => s.view === "dashboard");
  const list = finals.find((s) => s.view === "list");
  const detail = finals.find((s) => s.view === "detail");
  if (!dash || !list || !detail) {
    add(`missing final sample(s): ${["dashboard", "list", "detail"].filter((v) => !finals.some((s) => s.view === v)).join(", ")}`, []);
    return out;
  }
  if (dash.total !== expectedFiles || dash.completed !== expectedFiles) {
    add(`dashboard result: ${dash.completed} of ${dash.total} files, expected all ${expectedFiles}`, [dash.seq]);
  }
  if (list.total !== dash.total) {
    add(`list Files ${list.total} != dashboard ${dash.total}`, [list.seq, dash.seq]);
  }
  if (detail.total !== dash.total || detail.completed !== dash.completed) {
    add(
      `report Total files ${detail.total} / Files completed ${detail.completed} != dashboard ${dash.total} / ${dash.completed}`,
      [detail.seq, dash.seq],
    );
  }
  if (detail.failed !== 0) {
    add(`report Files failed ${detail.failed}, expected 0`, [detail.seq]);
  }
  if (list.stored !== detail.stored) {
    add(`list Stored "${list.stored}" != report Stored "${detail.stored}"`, [list.seq, detail.seq]);
  }
  for (const s of [list, detail]) {
    if (s.status !== "Completed") add(`${s.view} status "${s.status}", expected "Completed"`, [s.seq]);
  }
  return out;
}

/** Inputs to `runAllChecks`. */
export interface CheckInput {
  samples: ViewSample[];
  expectedFiles: number;
  expectedBytes: number;
  /** From the click on Backup to the dashboard showing the result. */
  backupDurationMs: number;
  /** Every attempt to open a view; empty when not recorded. */
  loads?: ViewLoad[];
  /** How long a view may take to show its numbers. */
  viewTimeoutMs?: number;
  /** The line the live card must show for this backup (card-names-backup). */
  expectedName?: string;
}

/** Runs every check; the result has one (possibly empty) list per invariant. */
export function runAllChecks(input: CheckInput): Record<InvariantName, Violation[]> {
  const { samples, expectedFiles, expectedBytes, loads = [], viewTimeoutMs = 0, expectedName = "" } = input;
  const finals = samples.filter((s) => s.phase === "final");
  return {
    "totals-agree": checkTotalsAgree(samples, expectedFiles),
    "completed-within-total": checkCompletedWithinTotal(samples),
    "completed-never-decreases": checkCompletedNeverDecreases(samples),
    "stored-never-decreases": checkStoredNeverDecreases(samples),
    "bar-never-decreases": checkBarNeverDecreases(samples),
    "card-names-backup": checkCardNamesBackup(samples, expectedName),
    "completed-rate-bounded": checkCompletedRateBounded(samples),
    "total-size-constant": checkTotalSizeConstant(samples, expectedBytes),
    "final-views-agree": checkFinalViewsAgree(finals, expectedFiles),
    "views-load": checkViewsLoad(loads, viewTimeoutMs),
  };
}

/** "n.n ms" or "-" for `fastestMsPerFile`. */
function fmtMsPerFile(ms: number | null): string {
  return ms == null ? "-" : `${ms.toFixed(1)} ms`;
}

/** Percentage string, or "" when the denominator is missing or zero. */
function pct(num: number | null, den: number | null): string {
  if (num == null || den == null || den === 0) return "";
  return `${((num / den) * 100).toFixed(0)}%`;
}

/**
 * Markdown report: one table row per sample, then each invariant with PASS or
 * FAIL and the samples that broke it. "files %" is completed/total, "bar %"
 * is the dashboard bar (source bytes processed / total size) and "stored %"
 * is stored/total size: the last one is NOT progress (compression and
 * deduplication make it smaller), it is shown to make the bases visible.
 */
export function renderMarkdown(
  title: string,
  input: CheckInput,
  results: Record<InvariantName, Violation[]>,
  notes: string[] = [],
): string {
  const lines: string[] = [];
  lines.push(`# ${title}`, "");
  lines.push(
    `Folder: ${input.expectedFiles} files, ${formatBytes(input.expectedBytes)}. ` +
      `Backup took ${(input.backupDurationMs / 1000).toFixed(1)} s. ` +
      `Fastest completion between samples: ${fmtMsPerFile(fastestMsPerFile(input.samples))} per file (the rate bound assumes at least ${MIN_FILE_MS} ms). ` +
      `Slowest view load: ${slowestLoads(input.loads ?? [])}.`,
    "",
  );
  for (const n of notes) lines.push(`- ${n}`);
  if (notes.length) lines.push("");
  lines.push("## Invariants", "");
  lines.push("| Invariant | Result | Details |", "|---|---|---|");
  for (const [name, violations] of Object.entries(results) as [InvariantName, Violation[]][]) {
    const result = violations.length === 0 ? "PASS" : `FAIL (${violations.length})`;
    const details = violations.length === 0 ? INVARIANT_DESCRIPTIONS[name] : violations.slice(0, 5).map((v) => v.message).join("<br>");
    lines.push(`| ${name} | ${result} | ${details.replace(/\|/g, "\\|")} |`);
  }
  lines.push("", "## Samples", "");
  lines.push(
    "| # | round | t (s) | view | phase | status | completed | total | failed | processed | stored | total/original size | saved | files % | bar % | stored % | card name |",
    "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|",
  );
  const flagged = new Set(Object.values(results).flatMap((vs) => vs.flatMap((v) => v.seqs)));
  for (const s of byTime(input.samples)) {
    const cell = (v: unknown) => (v == null ? "" : String(v));
    lines.push(
      `| ${s.seq}${flagged.has(s.seq) ? " **!**" : ""} | ${s.round} | ${(s.elapsedMs / 1000).toFixed(1)} | ${s.view} | ${s.phase} | ${cell(s.status)} | ${cell(s.completed)} | ${cell(s.total)} | ${cell(s.failed)} | ${cell(s.processed)} | ${cell(s.stored)} | ${cell(s.totalSize)} | ${cell(s.saved)} | ${pct(s.completed, s.total)} | ${s.barPct == null ? "" : `${s.barPct}%`} | ${pct(s.storedBytes, s.totalSizeBytes)} | ${cell(s.backupName).replace(/\|/g, "\\|")} |`,
    );
  }
  lines.push("", "Rows marked **!** take part in a failed invariant.", "");
  return lines.join("\n");
}

/** Running time before the live card may show a time-left estimate (POLISH-1). */
export const ETA_MIN_ELAPSED_MS = 20000;

/** One reading of the live card's time-left line (`backup-progress-eta`). */
export interface EtaReading {
  /** Milliseconds since the spec clicked Backup (always >= the app's own run time). */
  elapsedMs: number;
  /** The line's text, or null when the card showed none. */
  text: string | null;
}

/**
 * What is wrong with a time-left line, or null when it reads well: it must
 * name a time ("less than a minute", "N min", "N hour(s)", "more than 24
 * hours") and a rate ending in "/s", and must never show NaN, Infinity,
 * undefined or a negative number.
 */
export function etaTextProblem(text: string): string | null {
  if (/nan|infinity|undefined/i.test(text)) return `not a number in "${text}"`;
  if (/-\s*\d/.test(text)) return `negative value in "${text}"`;
  if (!/(less than a minute|\d+ min|\d+ hours?|more than 24 hours) left/i.test(text)) return `no time left in "${text}"`;
  if (!/\/s\b/.test(text)) return `no rate in "${text}"`;
  return null;
}

/**
 * Problems of the time-left readings of one run: a line shown before
 * `ETA_MIN_ELAPSED_MS` (the spec's clock starts before the app's, so this
 * cannot fire on a correct app), and every badly formed line.
 */
export function etaProblems(readings: EtaReading[]): string[] {
  const out: string[] = [];
  for (const r of readings) {
    if (r.text == null) continue;
    if (r.elapsedMs < ETA_MIN_ELAPSED_MS) out.push(`shown at ${(r.elapsedMs / 1000).toFixed(1)} s: "${r.text}"`);
    const problem = etaTextProblem(r.text);
    if (problem) out.push(problem);
  }
  return out;
}
