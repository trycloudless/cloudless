/**
 * What the backup and restore reports may say (REP-1), as pure checks the
 * specs share: the Saved cell, the one date format, the "Finished ... ago"
 * line of a finished restore. Unit-tested in report-wording.test.ts.
 */

/**
 * Compact date of the report pages and lists ("Dec 14, 07:48 PM", or
 * "Dec 14, 19:48" with the 24-hour clock). `compact_datetime_label` in
 * rust/leptos_ui/src/components/common.rs.
 */
export const COMPACT_DATE = /^[A-Z][a-z]{2} \d{2}, \d{2}:\d{2}( [AP]M)?$/;

/** The tooltip of a compact date carries the full date with seconds. */
export const DATE_WITH_SECONDS = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}( [AP]M)?$/;

/** The Saved cell of a backup report row: "-" or a bare percentage ("11.4%", "0%"). */
export function isSavedCellValue(text: string): boolean {
  return text === "-" || /^\d{1,3}(\.\d)?%$/.test(text);
}

/** "Finished just now", "Finished 12 minutes ago", "Finished 1 hour ago". */
export function isFinishedAgo(text: string): boolean {
  return /^Finished (just now|\d+ (minute|hour)s? ago|yesterday|\d+ days ago)$/.test(text);
}

/** The per-file "Reused" cell: "-" or "x of y parts". */
export function isReusedCellValue(text: string): boolean {
  return text === "-" || /^\d+ of \d+ parts$/.test(text);
}

/** The sentence on the report of a backup the user stopped. */
export const CANCELLED_SUMMARY =
  "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped.";

/** Tooltip of a completed file that was already in the backup. */
export const ALREADY_STORED_TITLE =
  "An identical copy was already in your backup, so nothing new was uploaded";

/** Tooltip of a finished run's Files cell in Backup > Backup reports (HIST-1). */
export const REPORT_FILES_TITLE =
  "Files this run handled. Files already backed up and unchanged are skipped.";

/** "484 files protected" / "1 file protected" on a folder card (HIST-1). */
export function protectedCount(text: string): number | null {
  const m = /^(\d+) files? protected$/.exec(text.trim());
  return m ? Number(m[1]) : null;
}

/** "Stopped after 170 files. ..." or "Stopped before any file ..." on a stopped run (HIST-1). */
export function isStoppedRunSentence(text: string): boolean {
  return (
    /^Stopped after \d+ files?\. The next run continues with the rest\.$/.test(text) ||
    text === "Stopped before any file was backed up. The next run starts again."
  );
}

/** Dashboard headline when the only failed latest backup was a cancel (REP-2). */
export const DASHBOARD_CANCELLED_HEADLINE =
  "Your last backup was cancelled. Run it again to finish the rest.";
