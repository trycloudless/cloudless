import assert from "node:assert/strict";
import {
  Selectors,
  Headings,
  waitForHeading,
  hasText,
  navigateTo,
  clickButton,
  fillField,
} from "../helpers/selectors";
import { assertLayoutFits } from "../helpers/layout";
import { COMPACT_DATE, DATE_WITH_SECONDS } from "../helpers/report-wording";

// Runs after files.e2e.ts in the same session.

/**
 * Close any open modal dialog by clicking the X close button (SVG icon).
 */
async function closeModal(): Promise<void> {
  // The X close button is the small button with an SVG in the modal header.
  // It has class containing "rounded-lg" and "text-text-secondary".
  const closeBtn = await $("button=Cancel");
  if (await closeBtn.isExisting() && await closeBtn.isClickable()) {
    await closeBtn.click();
    await browser.pause(500);
    return;
  }
  // Fallback: find the close X button (SVG with cross lines)
  const xBtn = await $("//div[contains(@class,'fixed')]//button[.//svg[.//line]]");
  if (await xBtn.isExisting() && await xBtn.isClickable()) {
    await xBtn.click();
    await browser.pause(500);
  }
}

/** Multipliers for the units `format_bytes` (shared_ui) produces. */
const BYTE_UNITS: Record<string, number> = { B: 1, KB: 1024, MB: 1024 ** 2, GB: 1024 ** 3 };

/**
 * Parses a size as rendered by `format_bytes` ("512 B", "64.1 KB", "1.25 GB")
 * into bytes. Returns null for anything else ("--", empty, unknown unit), so a
 * missing or malformed value fails the caller instead of passing silently.
 */
function parseFormattedBytes(text: string): number | null {
  const m = text.trim().match(/^(\d+(?:\.\d+)?)\s*(B|KB|MB|GB)$/);
  if (!m) return null;
  return parseFloat(m[1]) * BYTE_UNITS[m[2]];
}

/**
 * Reads the value of one Security-tab metric row: the span that directly
 * follows the span whose text is exactly `label`. Fails if the row is missing
 * or its value is not a byte size.
 */
async function metricBytes(label: string): Promise<number> {
  const value = await $(
    `//span[normalize-space()='${label}']/following-sibling::span[1]`
  );
  await value.waitForExist({
    timeout: 10000,
    timeoutMsg: `Metric row "${label}" not found`,
  });
  const text = await value.getText();
  const bytes = parseFormattedBytes(text);
  assert.notEqual(bytes, null, `${label} value is not a byte size: "${text}"`);
  return bytes as number;
}

describe("Settings", () => {
  before(async () => {
    await navigateTo("Settings");
    await waitForHeading(Headings.settings);
  });

  // ── Backups Tab ─────────────────────────────────────────────────

  describe("Backups Tab", () => {
    before(async () => {
      await clickButton("Backups");
      await browser.pause(500);
    });

    it("should display auto-backup settings", async () => {
      await browser.waitUntil(
        async () => (await hasText("automatic")) || (await hasText("Auto")),
        { timeout: 10000, timeoutMsg: "Auto-backup settings not found" }
      );
    });

    it("should explain that scheduled backups are not included, without a plan name", async () => {
      // LIMIT_SCHEDULED_BACKUPS=false on the e2e server: the switch is replaced
      // by the generic limit note, and no upgrade button since the server sends
      // no upgrade URL.
      const note = await $('[data-testid="auto-backup-limit-note"]');
      await note.waitForExist({ timeout: 10000, timeoutMsg: "Auto-backup limit note not found" });
      const text = await note.getText();
      expect(text.toLowerCase()).not.toContain("free");
      expect(await $('[data-testid="limit-upgrade"]').isExisting()).toBe(false);
    });

    it("should display backup config section", async () => {
      await browser.waitUntil(
        async () =>
          (await hasText("Default Backup")) || (await hasText("cloudless-e2e-backup")),
        { timeout: 10000, timeoutMsg: "Backup config not found" }
      );
    });

    // VIS-1: the tab, once loaded, fits inside its cards at the default and
    // minimum window size.
    it("lays out the Backups tab at the default and minimum window size", async () => {
      await assertLayoutFits("Settings: Backups tab");
    });
  });

  // ── Storage Tab ─────────────────────────────────────────────────

  describe("Storage Tab", () => {
    before(async () => {
      await clickButton("Storage");
      await browser.pause(500);
    });

    it("should display the current device", async () => {
      await browser.waitUntil(
        async () => (await hasText("This Device")) || (await hasText("device")),
        { timeout: 10000, timeoutMsg: "Device info not found" }
      );
    });

    it("should display the storage we configured", async () => {
      await browser.waitUntil(
        async () =>
          (await hasText("E2E Test Storage")) ||
          (await hasText("Local Filesystem")) ||
          (await hasText("AWS")),
        { timeout: 10000, timeoutMsg: "Storage configuration not found" }
      );
    });

    it("shows when a storage was added as a date, with the full time in the tooltip (REP-2)", async () => {
      const created = await $('[data-testid="storage-created-date"]');
      await created.waitForExist({ timeout: 10000, timeoutMsg: "Storage has no Added date" });
      assert.match(await created.getText(), /^\d{4}-\d{2}-\d{2}$/);
      assert.match((await created.getAttribute("title")) ?? "", DATE_WITH_SECONDS);
    });

    // VIS-1: the tab, once loaded, fits inside its cards at the default and
    // minimum window size.
    it("lays out the Storage tab at the default and minimum window size", async () => {
      await assertLayoutFits("Settings: Storage tab");
    });
  });

  // ── Security Tab ────────────────────────────────────────────────

  describe("Security Tab", () => {
    before(async () => {
      await clickButton("Security");
      await browser.pause(500);
    });

    it("should display encryption info section", async () => {
      await browser.waitUntil(
        async () => (await hasText("AES-256-GCM")) || (await hasText("Encryption")),
        { timeout: 10000, timeoutMsg: "Encryption info not found" }
      );
    });

    it("should show non-zero byte metrics when files have been backed up", async () => {
      // After a successful backup, all three dashboard counters (Encrypted files,
      // Original data, Storage used) must be non-zero and internally consistent.
      // A mismatch like "71 files / 0 B / 0 B" indicates the backend query draws
      // from different sources with different scopes.
      await browser.waitUntil(
        async () =>
          (await hasText("Encrypted files")) ||
          (await hasText("Original data")) ||
          (await hasText("Storage used")),
        { timeout: 10000, timeoutMsg: "Security metrics section not found" }
      );

      // Both size metrics must show a real value — "0 B" for either means the
      // consistency invariant is violated. Read each metric's own value cell
      // (the span next to its label) rather than searching the whole page
      // text: a page-wide regex once matched a runner hostname ending in
      // "...0B" while both metrics showed 64.1 KB.
      for (const label of ["Original data", "Storage used"]) {
        const bytes = await metricBytes(label);
        assert.ok(bytes > 0, `${label} must be non-zero, got ${bytes} bytes`);
      }
    });

    it("should mask device IDs (not show full UUIDs in primary view)", async () => {
      const bodyText = await $("body").getText();
      // Storage tab should not expose raw full UUIDs in the primary view.
      // Masked format is "xxxxxxxx-…-xxxxx" — the ellipsis character signals masking.
      const hasMasked = bodyText.includes("…") || bodyText.includes("…");
      // If device info is loaded, the ID must be masked.
      if (bodyText.includes("This Device") || bodyText.includes("Registered")) {
        expect(hasMasked).toBe(true);
      }
    });

    it("should offer Replace (not Show) for the wizard-created recovery key", async () => {
      // The wizard created and confirmed a recovery key, so Settings offers Replace.
      // There is no way to show an existing key again.
      const btn = await $(Selectors.replaceRecoveryKeyButton);
      await btn.waitForExist({ timeout: 10000 });
      expect(await btn.isDisplayed()).toBe(true);
      expect(await (await $(Selectors.createRecoveryKeyButton)).isExisting()).toBe(false);
      expect(await (await $("button=Show Recovery Key")).isExisting()).toBe(false);
    });

    it("should display the Change Password button", async () => {
      const btn = await $(Selectors.changePasswordButton);
      expect(await btn.isExisting()).toBe(true);
    });

    it("should ask before replacing the recovery key, and cancel keeps it", async () => {
      await (await $(Selectors.replaceRecoveryKeyButton)).click();

      // Confirmation dialog first; nothing has been generated yet.
      await browser.waitUntil(
        async () => await hasText("Replace recovery key?"),
        { timeout: 10000, timeoutMsg: "Replace confirmation did not appear" }
      );
      const dialog = await $('[role="dialog"]');
      expect(await dialog.getAttribute("aria-modal")).toBe("true");
      await assertLayoutFits("Settings: Replace recovery key? dialog");
      await clickButton("Cancel");

      // Still offered Replace: the existing key was not touched.
      const btn = await $(Selectors.replaceRecoveryKeyButton);
      await btn.waitForExist({ timeout: 10000 });
    });

    it("should show a new key but store nothing until it is retyped", async () => {
      await (await $(Selectors.replaceRecoveryKeyButton)).click();
      await clickButton("Continue");

      // The new key is displayed with copy and download.
      const keyEl = await $(Selectors.recoveryKeyValue);
      await keyEl.waitForDisplayed({ timeout: 15000, timeoutMsg: "New recovery key was not shown" });
      expect((await keyEl.getText()).trim().startsWith("CLRK-")).toBe(true);
      expect(await (await $("button=Download .txt")).isExisting()).toBe(true);

      // Continue stays disabled until both acknowledgements are ticked.
      const continueBtn = await $(Selectors.recoveryContinueButton);
      expect(await continueBtn.getAttribute("disabled")).not.toBeNull();
      await (await $(Selectors.recoveryAckCannotRecover)).click();
      expect(await continueBtn.getAttribute("disabled")).not.toBeNull();
      await (await $(Selectors.recoveryAckCannotReset)).click();
      expect(await continueBtn.getAttribute("disabled")).toBeNull();
      await continueBtn.click();

      // A wrong key is rejected inline and nothing is stored.
      await fillField(Selectors.recoveryConfirmInput, "CLRK-WRONG-KEY");
      await clickButton("Confirm and save");
      await browser.waitUntil(
        async () => await hasText("does not match"),
        { timeout: 10000, timeoutMsg: "Mismatch error was not shown" }
      );

      // Escape closes the dialog and drops the pending key; the old key still works.
      await browser.keys("Escape");
      await browser.waitUntil(
        async () => !(await (await $('[role="dialog"]')).isExisting()),
        { timeout: 10000, timeoutMsg: "Recovery key dialog did not close on Escape" }
      );
      await (await $(Selectors.replaceRecoveryKeyButton)).waitForExist({ timeout: 10000 });
    });

    it("should open and close change password dialog", async () => {
      const btn = await $(Selectors.changePasswordButton);
      await btn.click();

      // Should show password change form
      await browser.waitUntil(
        async () => (await hasText("Current Password")) || (await hasText("New Password")),
        { timeout: 10000, timeoutMsg: "Change password dialog did not appear" }
      );
      await assertLayoutFits("Settings: Change password dialog");

      await closeModal();
    });

    it("should display the Account section", async () => {
      await browser.waitUntil(
        async () => await hasText("Account"),
        { timeout: 10000, timeoutMsg: "Account section not found in Security tab" }
      );
    });

    it("should not show a plan row when the server sends no plan", async () => {
      // The e2e server runs with LIMITS_MODE=fixed and no plan display, so the
      // app must not invent a plan row, price or upgrade button.
      await browser.pause(1000);
      const b = await $("body").getText();
      for (const word of ["$", "€", "£"]) {
        expect(b.includes(word)).toBe(false);
      }
      expect(await $('[data-testid="plan-row"]').isExisting()).toBe(false);
      expect(await $('[data-testid="plan-upgrade"]').isExisting()).toBe(false);
      expect(await $('[data-testid="plan-manage"]').isExisting()).toBe(false);
    });

    // REC-6: "Recovery without CloudLess" card.
    it("shows the Recovery without CloudLess card, on by default for a new account", async () => {
      const card = await $('[data-testid="recovery-export-card"]');
      await card.waitForExist({ timeout: 10000 });
      const sw = await card.$('[data-testid="recovery-export-switch"]');
      await sw.waitForExist({ timeout: 10000 });
      expect(await sw.getAttribute("aria-checked")).toBe("true");
      // This account went through setup, so the upgrade notice never shows.
      expect(await $('[data-testid="recovery-notice"]').isExisting()).toBe(false);
    });

    it("lists each storage by name with a known status badge", async () => {
      const row = await $('[data-testid="recovery-export-row"]');
      await row.waitForExist({ timeout: 15000 });
      const text = await row.getText();
      // A storage is named, never shown as a bare id.
      expect(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i.test(text)).toBe(false);
      const badge = await (await row.$('[data-testid="recovery-export-badge"]')).getText();
      const known = ["Ready", "Out of date", "Failed", "Needs a recovery key", "Not supported", "Off", "Not written yet"];
      expect(known).toContain(badge);
    });

    it("explains removal before deleting anything, and Cancel keeps the files", async () => {
      const row = await $('[data-testid="recovery-export-row"]');
      await (await row.$("button=Remove recovery data from storage")).click();
      const body = await $('[data-testid="recovery-remove-body"]');
      await body.waitForExist({ timeout: 10000 });
      const text = await body.getText();
      expect(text).toContain("Your backups are not touched");
      expect(text).toContain("turn it off first");
      expect(await hasText("Turn off and remove")).toBe(true);
      await assertLayoutFits("Settings: Remove recovery data? dialog");
      await clickButton("Cancel");
      await body.waitForExist({ timeout: 10000, reverse: true });
    });

    it("opens the Learn more guide in the app", async () => {
      const card = await $('[data-testid="recovery-export-card"]');
      await (await card.$("button=Learn more")).click();
      const guide = await $('[data-testid="recovery-guide"]');
      await guide.waitForExist({ timeout: 10000 });
      await assertLayoutFits("Settings: Recovery without CloudLess guide");
      await clickButton("Close");
      await guide.waitForExist({ timeout: 10000, reverse: true });
    });

    // VIS-1: the tab, once loaded, fits inside its cards at the default and
    // minimum window size.
    it("lays out the Security tab at the default and minimum window size", async () => {
      await assertLayoutFits("Settings: Security tab");
    });
  });

  // ── Retention Tab ────────────────────────────────────────────────

  describe("Retention Tab", () => {
    before(async () => {
      await clickButton("Retention");
      await browser.pause(500);
    });

    it("should display retention settings", async () => {
      await browser.waitUntil(
        async () => (await hasText("Retention")) || (await hasText("retention")) || (await hasText("days")),
        { timeout: 10000, timeoutMsg: "Retention settings not found" }
      );
    });

    it("should display garbage collection section", async () => {
      await browser.waitUntil(
        async () =>
          (await hasText("Garbage Collection")) || (await hasText("Run Garbage Collection")),
        { timeout: 10000, timeoutMsg: "GC section not found" }
      );
    });

    // UX-SAFE-12 / N8: cleanup asks first, and Cancel runs nothing.
    it("should ask before running cleanup, and Cancel runs nothing", async () => {
      const gcBtn = await $(Selectors.runGcButton);
      await gcBtn.waitForClickable({ timeout: 10000 });
      await gcBtn.click();

      const dialog = await $('[role="dialog"]');
      await dialog.waitForDisplayed({ timeout: 5000 });
      assert.match(await dialog.getText(), /permanently deletes Bin items/);
      // Both sizes: the dialog is opened from the `.glass` Garbage Collection
      // card, which used to trap the fixed overlay at 960x600 (VIS-1).
      await assertLayoutFits("Settings: Run cleanup? dialog");

      const cancel = await $('//*[@role="dialog"]//button[normalize-space()="Cancel"]');
      await cancel.click();
      await dialog.waitForExist({ timeout: 5000, reverse: true });

      // No cleanup ran: no result and no progress appear.
      await browser.pause(2000);
      assert.equal(await hasText("Garbage collection complete"), false);
      assert.equal(await hasText("Running Garbage Collection"), false);
    });

    it("should run garbage collection", async () => {
      const gcBtn = await $(Selectors.runGcButton);
      if (await gcBtn.isExisting() && await gcBtn.isClickable()) {
        await gcBtn.click();
        // Confirm in the dialog (UX-SAFE-12).
        const confirm = await $(
          '//*[@role="dialog"]//button[normalize-space()="Delete permanently"]'
        );
        await confirm.waitForClickable({ timeout: 5000 });
        await confirm.click();

        // Wait for this run's own outcome: the success panel or an error. Generic
        // words such as "deleted" or "freed" also appear in the retention hint and
        // in GC History rows, so matching them let this test pass while the run was
        // still going, and the next test then saw a "Running" history row.
        await browser.waitUntil(
          async () =>
            (await hasText("Garbage collection complete")) ||
            (await hasText("Couldn't run cleanup")),
          { timeout: 90000, timeoutMsg: "GC did not finish" }
        );
        assert.equal(
          await hasText("Couldn't run cleanup"),
          false,
          "Garbage collection reported an error"
        );
      }
    });

    it("should not show plain 'Loading...' text in GC History after load", async () => {
      // Navigate away and back to trigger a fresh load.
      await navigateTo("Dashboard");
      await browser.pause(300);
      await navigateTo("Settings");
      await waitForHeading(Headings.settings);
      await clickButton("Retention");

      // Give the async load time to finish, then assert the raw loading
      // placeholder is gone. Either run rows or the empty-state message must
      // be present — never the plain "Loading..." string.
      await browser.waitUntil(
        async () =>
          (await hasText("Completed")) ||
          (await hasText("Failed")) ||
          (await hasText("No garbage collection")),
        { timeout: 15000, timeoutMsg: "GC History did not finish loading" }
      );

      const bodyText = await $("body").getText();
      // The plain "Loading..." placeholder must never survive past the load phase.
      expect(bodyText).not.toContain("Loading...");
    });

    it("dates cleanup runs in the compact style with seconds in the tooltip (REP-2)", async () => {
      const dates = await $$('[data-testid="cleanup-run-date"]');
      // The run above puts a row in the history; that test skips the run only
      // when the button is not there, and then the history is empty.
      if (dates.length === 0) {
        assert.ok(await hasText("No garbage collection"), "GC History shows rows without dates");
        return;
      }
      for (const d of dates) {
        assert.match(await d.getText(), COMPACT_DATE);
        assert.match((await d.getAttribute("title")) ?? "", DATE_WITH_SECONDS);
      }
    });

    // VIS-1: the tab, once loaded, fits inside its cards at the default and
    // minimum window size.
    it("lays out the Retention tab at the default and minimum window size", async () => {
      await assertLayoutFits("Settings: Retention tab");
    });
  });

  // ── Preferences Tab ─────────────────────────────────────────────

  describe("Preferences Tab", () => {
    before(async () => {
      await clickButton("Preferences");
      await browser.pause(500);
    });

    it("should display theme options", async () => {
      await browser.waitUntil(
        async () =>
          (await hasText("Theme")) || (await hasText("Dark")) || (await hasText("Light")),
        { timeout: 10000, timeoutMsg: "Preferences content not found" }
      );
    });

    // VIS-1: the tab, once loaded, fits inside its cards at the default and
    // minimum window size.
    it("lays out the Preferences tab at the default and minimum window size", async () => {
      await assertLayoutFits("Settings: Preferences tab");
    });

  });
});
