import assert from "node:assert/strict";
import path from "path";
import { rmSync } from "fs";
import { TEST_BACKUP_DIR } from "../helpers/setup-wizard";
import {
  folderCardTexts,
  logInAndUnlock,
  makeTempDir,
  settingsBackupsTabText,
  signOut,
  signUpWithLocalFolder,
  startBackupFromDashboard,
  waitForBackedUpFile,
  waitForMainApp,
  writeFiles,
} from "../helpers/account";

// Two accounts take turns on one computer (one app, one data dir). Each must
// see only its own folders and files after a switch, in both directions.
//
// A backs up the shared /tmp/cloudless-e2e-backup folder (created by the CI
// job); B backs up a folder this spec creates, with a file only B has. Each
// account gets its own storage folder.
//
// Not covered here: a per-account auto-backup schedule. The e2e server runs
// with LIMIT_SCHEDULED_BACKUPS=false, so the schedule switch is replaced by a
// limit note and can't be set. The per-account schedule store is covered by
// the unit tests in rust/tauri/src/account_state.rs.

const A_FILE = "test-file-1.txt";
const A_FOLDER = path.basename(TEST_BACKUP_DIR); // "cloudless-e2e-backup"
const B_FILE = "switch-b-only.txt";

describe("Switching accounts on one computer", function () {
  // Each step signs up or in (server-side password hashing) and waits for a
  // backup, which can exceed the default 120s per test on a cold CI runner.
  this.timeout(600000);

  const storageA = makeTempDir("cloudless-switch-storage-a-");
  const storageB = makeTempDir("cloudless-switch-storage-b-");
  const sourceB = makeTempDir("cloudless-switch-b-");
  const bFolder = path.basename(sourceB);
  let emailA = "";
  let emailB = "";

  before(() => {
    writeFiles(sourceB, { [B_FILE]: `Only account B has this file (${Date.now()})\n` });
  });

  after(() => {
    for (const dir of [storageA, storageB, sourceB]) {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("account A signs up and backs up its folder", async () => {
    ({ email: emailA } = await signUpWithLocalFolder({
      name: "Switch Test A",
      sourceDir: TEST_BACKUP_DIR,
      storageDir: storageA,
      storageName: "Switch Storage A",
    }));
    await startBackupFromDashboard();
    await waitForBackedUpFile(A_FOLDER, A_FILE);
  });

  it("A signs out and account B signs up and backs up its own folder", async () => {
    await signOut();
    ({ email: emailB } = await signUpWithLocalFolder({
      name: "Switch Test B",
      sourceDir: sourceB,
      storageDir: storageB,
      storageName: "Switch Storage B",
    }));
    assert.notEqual(emailA, emailB);
    await startBackupFromDashboard();
    await waitForBackedUpFile(bFolder, B_FILE);
  });

  it("B sees only B's folder and files", async () => {
    const cards = await folderCardTexts();
    assert.equal(cards.length, 1, `B must see exactly one folder, saw: ${JSON.stringify(cards)}`);
    assert.ok(cards[0].includes(bFolder), `B's card must be B's folder: ${cards[0]}`);

    const body = await $("body").getText();
    assert.ok(!body.includes(A_FOLDER), "A's folder must not appear in B's Files view");
    assert.ok(!body.includes(A_FILE), "A's files must not appear in B's Files view");

    const settings = await settingsBackupsTabText(bFolder);
    assert.ok(!settings.includes(A_FOLDER), "A's folder must not appear in B's settings");
    // The auto-backup section belongs to the signed-in account; on this server
    // it shows the limit note in place of the switch.
    await $('[data-testid="auto-backup-limit-note"]').waitForExist({
      timeout: 10000,
      timeoutMsg: "Auto-backup section not shown for B",
    });
  });

  it("switching back to A shows A's folder and files, not B's", async () => {
    await signOut();
    await logInAndUnlock(emailA);
    // A already registered this computer, so unlock goes straight to the app.
    await waitForMainApp();

    await waitForBackedUpFile(A_FOLDER, A_FILE, 60000);
    const body = await $("body").getText();
    assert.ok(!body.includes(B_FILE), "B's file must not appear in A's Files view");

    const cards = await folderCardTexts();
    assert.equal(cards.length, 1, `A must see exactly one folder, saw: ${JSON.stringify(cards)}`);
    assert.ok(cards[0].includes(A_FOLDER), `A's card must be A's folder: ${cards[0]}`);
    assert.ok(!cards[0].includes(bFolder));

    const settings = await settingsBackupsTabText(A_FOLDER);
    assert.ok(!settings.includes(bFolder), "B's folder must not appear in A's settings");
  });

  it("switching to B again still shows B's folder and file", async () => {
    await signOut();
    await logInAndUnlock(emailB);
    await waitForMainApp();
    await waitForBackedUpFile(bFolder, B_FILE, 60000);
    const cards = await folderCardTexts();
    assert.equal(cards.length, 1);
    assert.ok(cards[0].includes(bFolder));
  });
});
