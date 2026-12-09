import assert from "node:assert/strict";
import path from "path";
import { existsSync, readFileSync, rmSync } from "fs";
import { fillField, hasText, waitForText } from "../helpers/selectors";
import {
  ReplaceHandoff,
  logInAndUnlock,
  makeTempDir,
  openFolderInFiles,
  readReplaceHandoff,
  replaceHandoffPath,
  waitForAfterUnlock,
  waitForBackedUpFile,
  waitForMainAppAcceptingPolicies,
} from "../helpers/account";

// Replacing a computer, part 2 of 2: computer B.
//
// Runs after replace-computer-a.e2e.ts as a separate app with its own data dir
// and the machine id `e2e-replace-<run>-b`, so the server sees a computer the
// account doesn't know. The e2e server allows one computer per account
// (LIMIT_MAX_DEVICES=1), so after sign-in the only way on is to replace A.
// B then restores A's file to a new folder and the bytes are compared on disk.

describe("Replacing a computer: computer B", function () {
  // Sign-in hashes the password on the server; the restore may be slow on a
  // cold CI runner.
  this.timeout(600000);

  let handoff: ReplaceHandoff | undefined;
  let restoreDir: string | undefined;

  /** The handoff read in `before`; fails loudly if it is missing. */
  function given(): ReplaceHandoff {
    if (!handoff) throw new Error("No handoff from computer A");
    return handoff;
  }

  before(() => {
    handoff = readReplaceHandoff();
    restoreDir = makeTempDir("cloudless-replace-restore-");
  });

  // Removes the folders both specs created (A leaves its source and storage for
  // B to restore from) and the handoff file.
  after(() => {
    const dirs = [restoreDir, handoff?.sourceDir, handoff?.storageDir];
    for (const dir of dirs) {
      if (dir) rmSync(dir, { recursive: true, force: true });
    }
    rmSync(replaceHandoffPath(), { force: true });
  });

  it("asks which computer this one replaces after sign-in", async () => {
    await logInAndUnlock(given().email);
    // Fails at once with the unlock screen's error text if device resolution
    // fails there (it used to: an unknown machine id was a 500, fixed in #48).
    const step = await waitForAfterUnlock(
      '[data-testid="device-step-replace"]',
      "The replace-a-computer step did not appear for a new computer at the limit"
    );
    assert.ok(
      (await step.getText()).includes("Replace a computer"),
      "at the one-computer limit the step offers only replacing"
    );
    assert.equal(
      await $('[data-testid="device-step-new"]').isExisting(),
      false,
      "no 'Set up as a new computer' at the limit"
    );
    const cards = Array.from(await $$('[data-testid="device-card"]'));
    assert.equal(cards.length, 1, "computer A is the only computer to replace");
  });

  it("replaces computer A and opens the app", async () => {
    // The name is filled from the hostname; fill it in if that failed.
    const name = await $("#device-step-name");
    await name.waitForExist({ timeout: 10000 });
    if (!String(await name.getValue()).trim()) {
      await fillField("#device-step-name", "Replace B");
    }
    const pick = await $('[data-testid="replace-computer-pick"]');
    await pick.waitForClickable({ timeout: 20000 });
    await pick.click();

    // JS click: the confirm button sits in an animated modal.
    const confirm = await $('[data-testid="replace-computer-confirm"]');
    await confirm.waitForExist({ timeout: 10000 });
    await browser.execute((el: HTMLElement) => el.click(), confirm);

    // An error on the step or in the replace dialog (for example the replace
    // cooldown) fails at once with its text.
    await waitForMainAppAcceptingPolicies(
      120000,
      '[data-testid="device-step-replace"] [role="alert"], [role="dialog"] [role="alert"]'
    );
  });

  it("lists computer A's folder and file in Files", async () => {
    const h = given();
    await waitForBackedUpFile(path.basename(h.sourceDir), h.fileName);
  });

  it("restores A's file to a new folder with the same bytes", async () => {
    const h = given();
    const target = restoreDir;
    if (!target) throw new Error("No restore folder");

    await openFolderInFiles(path.basename(h.sourceDir));
    const row = await $(`//*[@data-testid="file-row"][contains(., "${h.fileName}")]`);
    await row.waitForExist({ timeout: 20000 });
    await row.click();

    // The version's Restore button only shows on hover: JS click.
    const restoreBtn = await $('[data-testid="version-restore-button"]');
    await restoreBtn.waitForExist({ timeout: 15000 });
    await browser.execute((el: HTMLElement) => el.click(), restoreBtn);

    // Another computer's folder has no "Original location"; use a custom folder.
    const custom = await $('input[name="destination"][value="custom"]');
    await custom.waitForExist({ timeout: 10000 });
    await browser.execute((el: HTMLElement) => el.click(), custom);
    await fillField('input[aria-label="Custom restore path"]', target);

    const review = await $('[data-testid="review-restore-button"]');
    await review.waitForExist({ timeout: 15000 });
    await browser.execute((el: HTMLElement) => el.click(), review);
    await waitForText("Confirm Restore", 10000);
    const confirm = await $('[data-testid="confirm-restore-button"]');
    await confirm.waitForExist({ timeout: 15000 });
    await browser.execute((el: HTMLElement) => el.click(), confirm);

    // A custom destination gets the file's path relative to the backed-up folder.
    const restored = path.join(target, h.fileName);
    await browser.waitUntil(
      async () => existsSync(restored) && !(await hasText("Confirm Restore")),
      { timeout: 120000, interval: 1000, timeoutMsg: `${restored} was not restored` }
    );
    assert.equal(readFileSync(restored, "utf8"), h.content, "restored bytes match A's file");
  });
});
