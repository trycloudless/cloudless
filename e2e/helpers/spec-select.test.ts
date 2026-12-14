/**
 * Unit tests for `selectSpecs` (E2E_SPEC in wdio.conf.ts). Run with
 * `npm run test:unit`.
 */

import { test } from "node:test";
import assert from "node:assert/strict";

import { selectSpecs } from "./spec-select";

const defaults = ["./specs/login.e2e.ts", ["./specs/signup-wizard.e2e.ts", "./specs/backup.e2e.ts"], "./specs/local-storage-wizard.e2e.ts"];
const optIn = ["./specs/backup-progress-views.e2e.ts"];

test("without E2E_SPEC the default suite runs and opt-in specs do not", () => {
  assert.deepEqual(selectSpecs(defaults, optIn, undefined), defaults);
  assert.deepEqual(selectSpecs(defaults, optIn, ""), defaults);
});

test("E2E_SPEC picks an opt-in spec by name", () => {
  assert.deepEqual(selectSpecs(defaults, optIn, "backup-progress-views"), optIn);
});

test("a spec inside a group runs with its whole group", () => {
  // backup.e2e.ts needs signup-wizard.e2e.ts earlier in the same app session.
  assert.deepEqual(selectSpecs(defaults, optIn, "backup.e2e"), [defaults[1]]);
});

test("several names, and a name that matches nothing", () => {
  assert.deepEqual(selectSpecs(defaults, optIn, "login, local-storage"), [defaults[0], defaults[2]]);
  assert.throws(() => selectSpecs(defaults, optIn, "nope"), /matches no spec/);
});
