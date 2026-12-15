/**
 * Backup reports say what happened, in plain words (REP-1).
 *
 * Three backups of one folder, in its own app session with its own account,
 * folder and External Folder storage:
 * 1. a few small files: a normal finished backup;
 * 2. the same folder plus an identical copy of one file: the copy is
 *    "Already stored" (every part reused), shown as "1 of 1 parts";
 * 3. the same folder plus enough large random files to run for a while,
 *    cancelled from its running report: the list and the report then say
 *    "Cancelled" in a neutral pill, with the plain sentence and no
 *    "Technical details".
 *
 * HIST-1 on the way: the folder card says "3 files protected" after backup 1,
 * report 2 says it backed up 1 new file and 3 others were already backed up,
 * the Files cell explains itself in a tooltip, and the stopped report says
 * how far it got.
 *
 * Checked on the way: the Saved cell is "-" or a bare percentage (never
 * "See report"), there is no Job column, the report says "Finished" (not
 * "Completed") with the compact date and the seconds only in the tooltip,
 * the folder card shows only "Running" and one link while its backup runs,
 * and the running report has the progress bar and the Cancel button.
 *
 * Part of the default suite; to run it alone (E2E_RECORD=1 for an MP4):
 *   E2E_SPEC=backup-reports ./run-functional-test.sh functional
 */

import { randomBytes } from "crypto";
import path from "path";
import { Headings, waitForHeading, navigateTo, openBackupTab, backupTab, hasText } from "../helpers/selectors";
import {
  makeTempDir,
  writeFiles,
  signUpWithLocalFolder,
  startBackupFromDashboard,
  waitForBackedUpFile,
} from "../helpers/account";
import {
  ALREADY_STORED_TITLE,
  CANCELLED_SUMMARY,
  COMPACT_DATE,
  DASHBOARD_CANCELLED_HEADLINE,
  DATE_WITH_SECONDS,
  REPORT_FILES_TITLE,
  isReusedCellValue,
  isSavedCellValue,
  isStoppedRunSentence,
  protectedCount,
} from "../helpers/report-wording";

const MIB = 1024 * 1024;
/** Large random files of backup 3: enough for it to run while the spec cancels it. */
const SLOW_FILES = 60;

const sourceDir = makeTempDir("cloudless-e2e-reports-src-");
const storageDir = makeTempDir("cloudless-e2e-reports-store-");
const folderName = path.basename(sourceDir);
/** Content of the file that gets an identical copy in backup 2. */
const SHARED_TEXT = "REP-1 shared content: this exact text is backed up twice.\n".repeat(200);

/** Opens Backup > Backup reports (the backup list). */
async function openReports(): Promise<void> {
  await navigateTo("Dashboard");
  await navigateTo("Backup");
  await waitForHeading(Headings.backup);
  await openBackupTab("Backup reports");
  await $('[data-testid="backup-report-row"]').waitForExist({
    timeout: 20000,
    timeoutMsg: "No backup report rows",
  });
}

/** Texts of every desktop list row's status pill, newest first. */
async function listStatuses(): Promise<string[]> {
  const pills = Array.from(await $$('[data-testid="backup-report-status"]'));
  return Promise.all(pills.map((p) => p.getText()));
}

/**
 * Re-opens the list until its newest row has `status` (the server marks the
 * job finished a moment after the files are listed).
 */
async function waitForNewestStatus(status: string): Promise<void> {
  await browser.waitUntil(
    async () => {
      try {
        await openReports();
        return (await listStatuses())[0] === status;
      } catch {
        return false;
      }
    },
    { timeout: 60000, interval: 2000, timeoutMsg: `Newest report never showed "${status}"` }
  );
}

/** The value under a KPI label of the open report ("Started", "Finished"). */
async function kpi(label: string): Promise<WebdriverIO.Element> {
  const el = await $(`//div[text()="${label}"]/following-sibling::div[1]`);
  await el.waitForExist({ timeout: 10000, timeoutMsg: `No "${label}" on the report` });
  return el;
}

/** The folder card's "N files protected" count, waiting until it shows `expected`. */
async function waitForProtectedCount(expected: number): Promise<void> {
  await navigateTo("Dashboard");
  await navigateTo("Backup");
  await waitForHeading(Headings.backup);
  const line = await $('[data-testid="backup-card-protected"]');
  await line.waitForExist({ timeout: 20000, timeoutMsg: "Folder card has no protected count" });
  await browser.waitUntil(async () => protectedCount(await line.getText()) === expected, {
    timeout: 20000,
    timeoutMsg: `Folder card never said ${expected} files protected`,
  });
}

/** Opens the newest report of the list. */
async function openNewestReport(): Promise<void> {
  const row = await $('[data-testid="backup-report-row"]');
  await row.waitForClickable({ timeout: 15000 });
  await row.click();
  await $('[data-testid="report-status-pill"]').waitForExist({
    timeout: 15000,
    timeoutMsg: "Backup report did not open",
  });
}

/** File names of the report's desktop file table, top to bottom. */
async function reportFileNames(): Promise<string[]> {
  return browser.execute(() =>
    Array.from(document.querySelectorAll("table"))
      .filter((t) => (t.querySelector("thead")?.textContent || "").includes("Reused"))
      .flatMap((t) => Array.from(t.querySelectorAll("tbody tr")))
      .map((tr) => (tr.querySelector("td div")?.textContent || "").trim())
  );
}

/** The sortable header of the report's file table named `label`. */
async function sortHeader(label: string): Promise<WebdriverIO.Element> {
  const header = await $(`//th[@data-testid="report-file-sort-header"][.//span[text()="${label}"]]`);
  await header.waitForExist({ timeout: 10000, timeoutMsg: `No sortable "${label}" header` });
  return header;
}

describe("Backup reports in plain words (REP-1)", () => {
  before(async () => {
    writeFiles(sourceDir, {
      "notes/shared.txt": SHARED_TEXT,
      "notes/a.txt": "first file\n",
      "notes/b.txt": "second file\n",
    });
    await signUpWithLocalFolder({
      name: "Reports Tester",
      sourceDir,
      storageDir,
      storageName: "Reports Storage",
    });
  });

  it("lists a finished backup with a bare Saved value and no Job column", async () => {
    await startBackupFromDashboard();
    await waitForBackedUpFile(folderName, "shared.txt");
    await waitForNewestStatus("Completed");

    const headers = await Promise.all(Array.from(await $$("thead th")).map((th) => th.getText()));
    expect(headers).toContain("Saved");
    expect(headers).not.toContain("Job");

    const saved = await Promise.all(
      Array.from(await $$('[data-testid="backup-report-saved"]')).map((c) => c.getText())
    );
    expect(saved.length).toBeGreaterThan(0);
    for (const value of saved) {
      expect(value).not.toContain("See report");
      expect(isSavedCellValue(value)).toBe(true);
    }
    expect(await listStatuses()).toContain("Completed");

    // HIST-1: a finished row's Files cell says what the number is.
    const files = await $('[data-testid="backup-report-files"]');
    expect(await files.getAttribute("title")).toBe(REPORT_FILES_TITLE);
    // HIST-1: the folder card counts the protected files.
    await waitForProtectedCount(3);
  });

  it("reports an identical copy as Already stored, with Finished and one date format", async () => {
    writeFiles(sourceDir, { "copy/shared-copy.txt": SHARED_TEXT });
    await startBackupFromDashboard();
    await waitForBackedUpFile(folderName, "shared-copy.txt");
    await waitForNewestStatus("Completed");
    await openNewestReport();

    // "Finished", never the old "Completed" label; compact date, seconds in the tooltip.
    expect(await (await $('//div[text()="Completed"]')).isExisting()).toBe(false);
    const started = await kpi("Started");
    const finished = await kpi("Finished");
    expect(await started.getText()).toMatch(COMPACT_DATE);
    expect(await finished.getText()).toMatch(COMPACT_DATE);
    expect(await started.getAttribute("title")).toMatch(DATE_WITH_SECONDS);
    expect(await finished.getAttribute("title")).toMatch(DATE_WITH_SECONDS);

    // The copy uploaded nothing new: "Already stored", explained in its tooltip.
    const already = await $('[data-testid="file-already-stored"]');
    await already.waitForExist({ timeout: 15000, timeoutMsg: "No Already stored cell" });
    expect(await already.getText()).toBe("Already stored");
    expect(await already.getAttribute("title")).toBe(ALREADY_STORED_TITLE);
    const body = await $("body").getText();
    expect(body).toContain("Reused");
    expect(body).toContain("1 of 1 parts");
    expect(body).not.toContain("Dedup ratio");
    expect(body).not.toMatch(/\b0\/0\b/);
    // Every Reused cell (last-but-one column of the desktop file table).
    const reused = await browser.execute(() =>
      Array.from(document.querySelectorAll("table"))
        .filter((t) => (t.querySelector("thead")?.textContent || "").includes("Reused"))
        .flatMap((t) => Array.from(t.querySelectorAll("tbody tr")))
        .map((tr) => {
          const cells = tr.querySelectorAll("td");
          return (cells[cells.length - 2]?.textContent || "").trim();
        })
    );
    expect(reused.length).toBeGreaterThan(0);
    for (const value of reused) expect(isReusedCellValue(value)).toBe(true);

    // HIST-1: this run handled the one new file; the other three were skipped.
    const history = await $('[data-testid="report-run-history"]');
    await history.waitForExist({ timeout: 15000, timeoutMsg: "No resumed-run sentence" });
    expect(await history.getText()).toBe(
      "This run backed up 1 new or changed file. 3 other files were already backed up and unchanged."
    );
    await waitForProtectedCount(4);
  });

  it("sorts the report's file table from its headers (POLISH-1)", async () => {
    // Report 1 (finished, three files; report 2 handled only the copy). It
    // opens sorted by file name A-Z.
    await openReports();
    const rows = await $$('[data-testid="backup-report-row"]');
    expect(rows.length).toBeGreaterThan(1);
    await rows[1].click();
    await $('[data-testid="report-status-pill"]').waitForExist({ timeout: 15000 });
    const fileHeader = await sortHeader("File");
    expect(await fileHeader.getAttribute("aria-sort")).toBe("ascending");
    expect(await (await sortHeader("Status")).getAttribute("aria-sort")).toBe("none");
    const before = await reportFileNames();
    expect(before.length).toBeGreaterThan(1);
    expect(before).toEqual(
      [...before].sort((a, b) => a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" }))
    );

    // A click (a real button) flips it to Z-A and says so.
    await (await fileHeader.$("button")).click();
    await browser.waitUntil(
      async () => (await (await sortHeader("File")).getAttribute("aria-sort")) === "descending",
      { timeout: 5000, timeoutMsg: "File header did not switch to descending" }
    );
    expect(await reportFileNames()).toEqual([...before].reverse());
    expect(await (await sortHeader("File")).getText()).toContain("\u25bc");

    // Keyboard reach: the header is a native, focusable <button>, so Enter and
    // Space activate it in the real app. The embedded WebDriver's synthetic
    // keys don't trigger a button's built-in activation, so the flip back is
    // done with a click.
    const button = await (await sortHeader("File")).$("button");
    const focusable = await browser.execute((el) => {
      const b = el as unknown as HTMLButtonElement;
      b.focus();
      return document.activeElement === b && b.tagName === "BUTTON" && b.type === "button";
    }, button);
    expect(focusable).toBe(true);
    await button.click();
    await browser.waitUntil(
      async () => (await (await sortHeader("File")).getAttribute("aria-sort")) === "ascending",
      { timeout: 5000, timeoutMsg: "File header did not switch back to ascending" }
    );
    expect(await reportFileNames()).toEqual(before);
  });

  it("cancels a running backup from its report and calls it Cancelled", async () => {
    const slow: Record<string, Uint8Array> = {};
    for (let i = 0; i < SLOW_FILES; i++) {
      slow[`big/random-${String(i).padStart(3, "0")}.bin`] = randomBytes(MIB);
    }
    writeFiles(sourceDir, slow);
    await startBackupFromDashboard();

    // Folder card while it runs: only "Running" (no "Active") and one link.
    await navigateTo("Backup");
    await waitForHeading(Headings.backup);
    const running = await $('[data-testid="backup-card-running"]');
    await running.waitForExist({ timeout: 30000, timeoutMsg: "Folder card did not show Running" });
    const card = await running.$("./ancestor::div[contains(@class,'rounded-2xl')][1]");
    const cardText = await card.getText();
    expect(cardText).not.toContain("Active");
    expect(cardText).not.toContain("See Backup reports");

    // Its one link opens the running report: progress bar, Cancel button,
    // and "Finished" still "In progress".
    await (await $('[data-testid="backup-card-view-report"]')).click();
    // UI-TABS-1: the card's deep link lands on the Backup reports tab.
    await browser.waitUntil(
      async () => (await (await backupTab("Backup reports")).getAttribute("aria-selected")) === "true",
      { timeout: 10000, timeoutMsg: "Card View report did not select the Backup reports tab" }
    );
    // The live strip re-renders as progress ticks, so query inside it with
    // fresh selectors instead of holding on to an element that can go stale.
    const strip = await $('[data-testid="report-live-progress"]');
    await strip.waitForExist({ timeout: 20000, timeoutMsg: "Running report has no progress bar" });
    expect(await $('[data-testid="report-live-progress"] [role="progressbar"]').isExisting()).toBe(true);
    expect(await (await kpi("Finished")).getText()).toBe("In progress");

    const cancel = await $('[data-testid="report-live-progress"] [data-testid="cancel-backup-button"]');
    await cancel.waitForClickable({ timeout: 10000 });
    await cancel.click();

    // The report turns into a neutral "Cancelled" with the plain sentence.
    const pill = await $('[data-testid="report-status-pill"]');
    await browser.waitUntil(async () => (await pill.getText()) === "Cancelled", {
      timeout: 60000,
      timeoutMsg: "Report did not say Cancelled after the cancel",
    });
    expect(await pill.getAttribute("class")).not.toContain("error");
    const note = await $('[data-testid="report-cancelled-note"]');
    await note.waitForExist({ timeout: 10000 });
    expect(await note.getText()).toBe(CANCELLED_SUMMARY);
    expect(await hasText("Technical details")).toBe(false);
    expect(await $('[data-testid="report-error-note"]').isExisting()).toBe(false);
    // HIST-1: the stopped report says how far it got.
    const stopped = await $('[data-testid="report-run-history"]');
    await stopped.waitForExist({ timeout: 10000, timeoutMsg: "No stopped-run sentence" });
    expect(isStoppedRunSentence(await stopped.getText())).toBe(true);

    // The list says "Cancelled" too (after its lazy check of failed rows),
    // with "-" in the Saved cell.
    await openReports();
    await browser.waitUntil(async () => (await listStatuses())[0] === "Cancelled", {
      timeout: 20000,
      timeoutMsg: "Reports list did not show the cancel as Cancelled",
    });
    const newestSaved = await $('[data-testid="backup-report-saved"]');
    expect(await newestSaved.getText()).toBe("-");
    const newestPill = await $('[data-testid="backup-report-status"]');
    expect(await newestPill.getAttribute("class")).not.toContain("error");

    // REP-2: the Dashboard calls it a cancel in a neutral style, not
    // "Your latest backup failed", and its recent jobs use the compact date.
    await navigateTo("Dashboard");
    await waitForHeading(Headings.dashboard);
    const cancelledBanner = await $('[data-testid="dashboard-backup-cancelled"]');
    await cancelledBanner.waitForExist({
      timeout: 20000,
      timeoutMsg: "Dashboard did not call the last backup cancelled",
    });
    expect(await cancelledBanner.getText()).toContain(DASHBOARD_CANCELLED_HEADLINE);
    const bannerClass = await cancelledBanner.getAttribute("class");
    expect(bannerClass).not.toContain("error");
    expect(bannerClass).not.toContain("warning");
    expect(await hasText("Your latest backup failed")).toBe(false);
    // UI-TABS-1: the banner's "View report" lands on the Backup reports tab.
    await (await cancelledBanner.$("button=View report")).click();
    await waitForHeading(Headings.backup);
    await $('[data-testid="backup-report-row"]').waitForExist({
      timeout: 20000,
      timeoutMsg: "Dashboard View report did not open the backup list",
    });
    expect(await (await backupTab("Backup reports")).getAttribute("aria-selected")).toBe("true");
    await navigateTo("Dashboard");
    await waitForHeading(Headings.dashboard);
    const recentDates = await $$('[data-testid="dashboard-recent-date"]');
    expect(recentDates.length).toBeGreaterThan(0);
    for (const d of recentDates) {
      expect(await d.getText()).toMatch(COMPACT_DATE);
      expect(await d.getAttribute("title")).toMatch(DATE_WITH_SECONDS);
    }
  });
});
