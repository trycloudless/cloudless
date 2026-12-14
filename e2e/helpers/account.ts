/**
 * Flows shared by specs that sign in and out of several accounts or computers
 * within one app session (account-switch), or hand an account from one
 * computer to another (replace-computer-a, replace-computer-b).
 */

import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import path from "path";
import {
  Selectors,
  Headings,
  fillField,
  fillReadonlyField,
  submitForm,
  waitForHeading,
  clickButton,
  navigateTo,
  acceptPendingPoliciesIfShown,
  completeRecoveryKeyStep,
  uniqueEmail,
} from "./selectors";
import { finishFirstBackupStepLater, TEST_PASSWORD, TEST_ENCRYPTION_PASSWORD } from "./setup-wizard";

/** Selector of a Files-view folder card. */
export const ConfigCard = '[data-testid="config-card"]';

/**
 * Creates a fresh temp directory named `<prefix>XXXXXX` and returns its path.
 * Specs that need their own backup folder or storage use this instead of the
 * shared /tmp/cloudless-e2e-* directories, so they don't see other specs' data.
 */
export function makeTempDir(prefix: string): string {
  return mkdtempSync(path.join(tmpdir(), prefix));
}

/** Writes `files` (relative path → text or bytes) under `dir`, creating subfolders. */
export function writeFiles(dir: string, files: Record<string, string | Uint8Array>): void {
  for (const [rel, content] of Object.entries(files)) {
    const full = path.join(dir, rel);
    mkdirSync(path.dirname(full), { recursive: true });
    writeFileSync(full, content);
  }
}

/**
 * From the login page: signs up a new account and runs the setup wizard with an
 * External Folder storage at `storageDir` and the backup folder `sourceDir`.
 * Ends on the Dashboard. Returns the account's email (password and encryption
 * password are TEST_PASSWORD and TEST_ENCRYPTION_PASSWORD).
 */
export async function signUpWithLocalFolder(opts: {
  name: string;
  sourceDir: string;
  storageDir: string;
  storageName: string;
}): Promise<{ email: string }> {
  const email = uniqueEmail();

  await waitForHeading(Headings.login, 60000);
  const signUpBtn = await $(Selectors.signUpToggle);
  await signUpBtn.waitForClickable({ timeout: 60000 });
  await signUpBtn.click();
  await fillField(Selectors.nameInput, opts.name);
  await fillField(Selectors.emailInput, email);
  await fillField(Selectors.passwordInput, TEST_PASSWORD);
  await submitForm();

  // Seeded policies may need accepting first; signup does two Argon2 hashes.
  await acceptPendingPoliciesIfShown(120000);
  await fillField(Selectors.encryptionPassword, TEST_ENCRYPTION_PASSWORD);
  await fillField(Selectors.encryptionConfirm, TEST_ENCRYPTION_PASSWORD);
  await submitForm();
  await completeRecoveryKeyStep();

  await waitForHeading(Headings.registerDevice);
  await browser.waitUntil(
    async () => {
      const value = await (await $(Selectors.deviceName)).getValue();
      return typeof value === "string" && value.length > 0;
    },
    { timeout: 10000, timeoutMsg: "Device name was not auto-filled within 10s" }
  );
  await submitForm();

  await waitForHeading(Headings.configureStorage);
  await clickButton("External Folder");
  await fillField("#local-storage-name", opts.storageName);
  await fillField("#local-root-path", opts.storageDir);
  await submitForm();

  await waitForHeading(Headings.configureBackup);
  await fillReadonlyField(Selectors.sourceDirectory, opts.sourceDir);
  await submitForm();
  await finishFirstBackupStepLater();
  await waitForHeading(Headings.dashboard, 30000);
  return { email };
}

/** Starts a backup from the Dashboard's quick action. */
export async function startBackupFromDashboard(): Promise<void> {
  await navigateTo("Dashboard");
  await waitForHeading(Headings.dashboard);
  const btn = await $('[data-testid="quick-backup-button"]');
  await btn.waitForClickable({ timeout: 30000 });
  await btn.click();
}

/**
 * Opens Files and selects the folder card whose text contains `folderText`
 * (e.g. the unique name of the backup folder).
 */
export async function openFolderInFiles(folderText: string): Promise<void> {
  await navigateTo("Dashboard");
  await navigateTo("Files");
  await waitForHeading(Headings.files);
  const card = await $(`//*[@data-testid="config-card"][contains(., "${folderText}")]`);
  await card.waitForExist({ timeout: 20000, timeoutMsg: `No folder card for "${folderText}"` });
  await card.click();
  await browser.pause(1000);
}

/**
 * Waits until `fileName` is listed in the Files view for the folder whose card
 * contains `folderText`. Re-opens the view while waiting, so a backup that is
 * still running is picked up once it finishes. This is the completion check for
 * backups in these specs: it doesn't depend on progress text left over from an
 * earlier session.
 */
export async function waitForBackedUpFile(
  folderText: string,
  fileName: string,
  timeout = 120000
): Promise<void> {
  await browser.waitUntil(
    async () => {
      try {
        await openFolderInFiles(folderText);
        return (await $("body").getText()).includes(fileName);
      } catch {
        return false;
      }
    },
    { timeout, interval: 3000, timeoutMsg: `"${fileName}" was not listed under "${folderText}"` }
  );
}

/** Texts of every folder card in the Files view. */
export async function folderCardTexts(): Promise<string[]> {
  await navigateTo("Dashboard");
  await navigateTo("Files");
  await waitForHeading(Headings.files);
  await $(ConfigCard).waitForExist({ timeout: 20000, timeoutMsg: "No folder cards in Files" });
  const cards = Array.from(await $$(ConfigCard));
  return Promise.all(cards.map((c) => c.getText()));
}

/** Signs out from the sidebar, confirms, and waits for the login page. */
export async function signOut(): Promise<void> {
  const signOutBtn = await $("//aside//button[.//span[text()='Sign Out']]");
  await signOutBtn.waitForClickable({ timeout: 10000 });
  await signOutBtn.click();
  const confirm = await $('//*[@role="dialog"]//button[normalize-space()="Sign out"]');
  await confirm.waitForClickable({ timeout: 5000 });
  await confirm.click();
  await waitForHeading(Headings.login, 30000);
}

/**
 * From the login page: logs in as `email` and enters the encryption password.
 * Stops right after unlock is submitted, because what follows depends on the
 * computer (main app, or the "replace a computer" step).
 */
export async function logInAndUnlock(email: string): Promise<void> {
  await waitForHeading(Headings.login, 60000);
  await fillField(Selectors.emailInput, email);
  await fillField(Selectors.passwordInput, TEST_PASSWORD);
  await submitForm();

  await waitForHeading(Headings.unlockEncryption, 120000);
  const input = await $('[data-testid="unlock-password-input"]');
  await input.waitForDisplayed({ timeout: 30000 });
  await input.setValue(TEST_ENCRYPTION_PASSWORD);
  const unlockBtn = await $('[data-testid="unlock-submit-button"]');
  await unlockBtn.waitForClickable();
  await unlockBtn.click();
}

/** Waits for the main app (its sidebar) after sign-in or unlock. */
export async function waitForMainApp(timeout = 120000): Promise<void> {
  await browser.waitUntil(
    async () => {
      try {
        return await $("//aside").isExisting();
      } catch {
        return false;
      }
    },
    { timeout, timeoutMsg: "Main app did not appear" }
  );
}

/** Text of the Settings → Backups tab once it lists at least one folder. */
export async function settingsBackupsTabText(expectedFolderText: string): Promise<string> {
  await navigateTo("Settings");
  await waitForHeading(Headings.settings);
  await clickButton("Backups");
  let text = "";
  await browser.waitUntil(
    async () => {
      text = await $("body").getText();
      return text.includes(expectedFolderText);
    },
    { timeout: 20000, timeoutMsg: `Settings → Backups did not list "${expectedFolderText}"` }
  );
  return text;
}

/**
 * What the replace-computer specs pass from computer A's app session to computer
 * B's. The two run as separate wdio workers (separate apps, data dirs and machine
 * ids), so this goes through a file.
 */
export interface ReplaceHandoff {
  email: string;
  sourceDir: string;
  storageDir: string;
  fileName: string;
  content: string;
}

/**
 * Path of the handoff file for this test run. `E2E_RUN_ID` is set once by
 * wdio.conf.ts in the launcher and inherited by every worker, so both specs of
 * one run agree on it and two runs never read each other's file.
 */
export function replaceHandoffPath(): string {
  const runId = process.env.E2E_RUN_ID;
  if (!runId) {
    throw new Error("E2E_RUN_ID is not set; run the specs through wdio.conf.ts");
  }
  return path.join(tmpdir(), `cloudless-e2e-replace-${runId}.json`);
}

/** Writes computer A's handoff for computer B (see `replaceHandoffPath`). */
export function writeReplaceHandoff(handoff: ReplaceHandoff): void {
  writeFileSync(replaceHandoffPath(), JSON.stringify(handoff));
}

/**
 * Reads computer A's handoff. Fails with a clear message when A's spec did not
 * get far enough to write it.
 */
export function readReplaceHandoff(): ReplaceHandoff {
  const file = replaceHandoffPath();
  if (!existsSync(file)) {
    throw new Error(`${file} is missing: replace-computer-a.e2e.ts must pass first`);
  }
  return JSON.parse(readFileSync(file, "utf8")) as ReplaceHandoff;
}

/**
 * Text of the first displayed element matching `selector` (an error box,
 * `role="alert"`), or undefined when none is shown. Never throws: a lookup that
 * races a re-render just counts as "nothing shown yet".
 */
export async function visibleAlertText(selector: string): Promise<string | undefined> {
  try {
    for (const el of Array.from(await $$(selector))) {
      if (await el.isDisplayed()) {
        const text = (await el.getText()).trim();
        if (text) return text;
      }
    }
  } catch {
    // Element went stale mid-read; the next poll looks again.
  }
  return undefined;
}

/**
 * Error box of the unlock form: the form that holds the encryption password
 * field. Scoped to that form so an error toast elsewhere on the page doesn't
 * count.
 */
export const UNLOCK_ERROR_ALERT =
  '//form[.//*[@data-testid="unlock-password-input"]]//*[@role="alert"]';

/**
 * After `logInAndUnlock`: waits for `selector` (for example the device step) and
 * returns it. If the unlock screen shows an error instead ("Couldn't check this
 * computer", a wrong password, ...), fails at once with that text rather than
 * waiting out `timeout` for a screen that can no longer appear.
 */
export async function waitForAfterUnlock(
  selector: string,
  timeoutMsg: string,
  timeout = 120000
): Promise<WebdriverIO.Element> {
  let unlockError: string | undefined;
  await browser.waitUntil(
    async () => {
      try {
        if (await $(selector).isExisting()) return true;
      } catch {
        // Re-rendering; look again.
      }
      unlockError = await visibleAlertText(UNLOCK_ERROR_ALERT);
      return unlockError !== undefined;
    },
    { timeout, interval: 500, timeoutMsg }
  );
  if (unlockError !== undefined) {
    throw new Error(`${timeoutMsg}: the unlock screen shows "${unlockError}"`);
  }
  return $(selector);
}

/**
 * Waits for the main app after a device step, accepting updated policies if the
 * policy gate shows up on the way. With `failOnAlert` (a selector of error boxes
 * on the step or its dialog), fails at once with the error text when one shows,
 * for example "Couldn't replace the computer".
 */
export async function waitForMainAppAcceptingPolicies(
  timeout = 120000,
  failOnAlert?: string
): Promise<void> {
  let stepError: string | undefined;
  await browser.waitUntil(
    async () => {
      try {
        if (await $("//aside").isExisting()) {
          return true;
        }
        if (failOnAlert) {
          stepError = await visibleAlertText(failOnAlert);
          if (stepError !== undefined) return true;
        }
        const accept = await $("button=I Accept");
        if ((await accept.isExisting()) && (await accept.isClickable())) {
          await accept.click();
        }
        return false;
      } catch {
        return false;
      }
    },
    { timeout, interval: 500, timeoutMsg: "Main app did not appear after the device step" }
  );
  if (stepError !== undefined) {
    throw new Error(`Main app did not appear after the device step: "${stepError}"`);
  }
}
