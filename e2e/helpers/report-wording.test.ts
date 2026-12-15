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
