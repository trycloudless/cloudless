/**
 * Unit tests for the report wording checks (report-wording.ts). Run with
 * `npm run test:unit`.
 */

import { test } from "node:test";
import assert from "node:assert/strict";

import {
  COMPACT_DATE,
  DATE_WITH_SECONDS,
  isFinishedAgo,
  isReusedCellValue,
  isSavedCellValue,
  isStoppedRunSentence,
  protectedCount,
} from "./report-wording";

test("the Saved cell is a dash or a bare percentage, never link text", () => {
  for (const ok of ["-", "0%", "11.4%", "100.0%", "75.0%"]) assert.ok(isSavedCellValue(ok), ok);
  for (const bad of ["See report", "25.0% saved", "No data stored", "", "In progress"]) {
    assert.ok(!isSavedCellValue(bad), bad);
  }
});

test("one compact date format, seconds only in the tooltip", () => {
  assert.match("Dec 14, 07:48 PM", COMPACT_DATE);
  assert.match("Dec 14, 19:48", COMPACT_DATE);
  assert.doesNotMatch("2026-12-14 07:48:12 PM", COMPACT_DATE);
  assert.match("2026-12-14 07:48:12 PM", DATE_WITH_SECONDS);
  assert.match("2026-12-14 19:48:12", DATE_WITH_SECONDS);
  assert.doesNotMatch("Dec 14, 07:48 PM", DATE_WITH_SECONDS);
});

test("a finished restore says how long ago", () => {
  assert.ok(isFinishedAgo("Finished just now"));
  assert.ok(isFinishedAgo("Finished 12 minutes ago"));
  assert.ok(isFinishedAgo("Finished 1 minute ago"));
  assert.ok(!isFinishedAgo("Finished"));
  assert.ok(!isFinishedAgo("Restore complete"));
});

test("the Reused cell reads as parts, not dedup jargon", () => {
  assert.ok(isReusedCellValue("1 of 1 parts"));
  assert.ok(isReusedCellValue("-"));
  assert.ok(!isReusedCellValue("0/0"));
  assert.ok(!isReusedCellValue("1/1"));
});

// HIST-1: the folder card count parses singular and plural, nothing else.
test("protectedCount reads the folder card line", () => {
  assert.equal(protectedCount("484 files protected"), 484);
  assert.equal(protectedCount("1 file protected"), 1);
  assert.equal(protectedCount("files protected"), null);
  assert.equal(protectedCount("Protected: 3"), null);
});

// HIST-1: both stopped-run sentences match; other text does not.
test("isStoppedRunSentence matches the stopped-run wording", () => {
  assert.equal(isStoppedRunSentence("Stopped after 170 files. The next run continues with the rest."), true);
  assert.equal(isStoppedRunSentence("Stopped after 1 file. The next run continues with the rest."), true);
  assert.equal(isStoppedRunSentence("Stopped before any file was backed up. The next run starts again."), true);
  assert.equal(isStoppedRunSentence("Stopped after -1 files."), false);
});
