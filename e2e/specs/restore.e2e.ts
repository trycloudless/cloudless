import assert from "node:assert/strict";
import {
  Headings,
  waitForHeading,
  waitForText,
  hasText,
  navigateTo,
  openBackupTab,
  Selectors,
  BACKUP_TAB_LABELS,
} from "../helpers/selectors";
import { appWindowSizes, assertLayoutFits, setViewportSize } from "../helpers/layout";
import { isFinishedAgo } from "../helpers/report-wording";

// Runs after files.e2e.ts — files have been backed up and are browsable.

describe("Restore", () => {
  describe("Restore a file from Files page", () => {
    before(async () => {
      await navigateTo("Files");
      await waitForHeading(Headings.files);
    });

    it("should select config and show backed up files", async () => {
      await waitForText("Default Backup");

      const configCard = await $('[data-testid="config-card"]');
      if (await configCard.isExisting()) {
        await configCard.click();
      } else {
        const btn = await $("//button[.//*[contains(text(),'Default Backup')]]");
        if (await btn.isExisting()) await btn.click();
      }
      await browser.pause(1000);

      // Wait for file list to appear — check body text for our test files
      await browser.waitUntil(
        async () => {
          const text = await $("body").getText();
          return text.includes("test-file-1");
        },
        { timeout: 15000, timeoutMsg: "Test files did not appear in file list" }
      );
    });

    it("should expand a file to show version details", async () => {
      const fileRow = await $('[data-testid="file-row"]');
      if (await fileRow.isExisting()) {
        await fileRow.click();
      } else {
        const row = await $("//*[contains(text(),'test-file-1')]");
        if (await row.isExisting()) await row.click();
      }
      await browser.pause(500);

      await browser.waitUntil(
        async () => (await hasText("v1")) || (await hasText("Verified")),
        { timeout: 15000, timeoutMsg: "Version details did not expand" }
      );
    });

    it("should click Restore on a file version and open the modal", async () => {
      // Restore button is opacity-0 until hover — use JS click
      let restoreBtn = await $('[data-testid="version-restore-button"]');
      if (!(await restoreBtn.isExisting())) {
        restoreBtn = await $("//button[contains(text(),'Restore')]");
      }
      if (await restoreBtn.isExisting()) {
        await browser.execute((el: HTMLElement) => el.click(), restoreBtn);
      }

      await browser.waitUntil(
        async () => (await hasText("Restore Files")) || (await hasText("Selected")),
        { timeout: 10000, timeoutMsg: "Restore modal did not appear" }
      );
    });

    it("should show destination options in the restore modal", async () => {
      const hasDestOpts =
        (await hasText("Original location")) ||
        (await hasText("Downloads folder")) ||
        (await hasText("Custom path"));
      expect(hasDestOpts).toBe(true);
      // VIS-1: the restore dialog fits the window and nothing spills out of it.
      await assertLayoutFits("Files: restore dialog for one version");
    });

    it("should default to Keep both when the restore modal opens", async () => {
      // D7a: restores never overwrite by default.
      const keepBoth = await $('input[name="overwrite"][value="keep_both"]');
      await keepBoth.waitForExist({ timeout: 5000 });
      assert.ok(await keepBoth.isSelected(), "Keep both must be the default conflict option");
    });

    it("should proceed to review and confirm restore", async () => {
      // Click "Review & Restore" — use JS click to bypass WebdriverIO's center-point
      // interactability check, which is flaky inside an animated modal backdrop.
      let reviewBtn = await $('[data-testid="review-restore-button"]');
      if (!(await reviewBtn.isExisting())) {
        reviewBtn = await $("button=Review & Restore");
      }
      await reviewBtn.waitForExist({ timeout: 15000 });
      await browser.execute((el: HTMLElement) => el.click(), reviewBtn);
      await browser.pause(1000);

      await waitForText("Confirm Restore", 10000);

      // Click "Confirm & Restore" — use JS click to bypass the modal backdrop's
      // center-point interactability check (same reason reviewBtn uses JS click above).
      let confirmBtn = await $('[data-testid="confirm-restore-button"]');
      if (!(await confirmBtn.isExisting())) {
        confirmBtn = await $("button=Confirm & Restore");
      }
      await confirmBtn.waitForExist({ timeout: 15000 });
      await browser.execute((el: HTMLElement) => el.click(), confirmBtn);

      // Wait for restore to complete — single small file should be fast.
      // The modal closes on success, so the "Confirm Restore" text disappears.
      await browser.waitUntil(
        async () => {
          const stillConfirming = await hasText("Confirm Restore");
          return !stillConfirming;
        },
        { timeout: 60000, timeoutMsg: "Restore did not complete within 60s" }
      );
    });

    it("says how long ago the restore finished (REP-1)", async () => {
      // The Files banner of a finished restore: "Finished just now" / "Finished 2 minutes ago".
      const ago = await $('[data-testid="restore-banner-finished-ago"]');
      await ago.waitForExist({ timeout: 30000, timeoutMsg: "Restore banner has no finished time" });
      const text = await ago.getText();
      assert.ok(isFinishedAgo(text), `unexpected finished text: "${text}"`);
    });

    it("does not keep the successful restore card on the Dashboard once Files showed it (REP-1)", async () => {
      // The result was shown on Files, so the Dashboard card is dismissed.
      await navigateTo("Dashboard");
      await waitForHeading(Headings.dashboard);
      await browser.pause(1000);
      assert.equal(await $('[data-testid="restore-finished-ago"]').isExisting(), false);
    });
  });

  describe("Restore Reports", () => {
    before(async () => {
      await navigateTo("Backup");
      await waitForHeading(Headings.backup, 20000);
    });

    it("should show the restore job on the Restore reports tab", async () => {
      await openBackupTab("Restore reports");
      // The restore above finished, so the list has at least its row.
      await $('[data-testid="restore-report-row"]').waitForExist({
        timeout: 20000,
        timeoutMsg: "Restore reports tab listed no restore",
      });
    });

    it("has one tab row: Backups, Backup reports, Restore reports, chips only on reports (UI-TABS-1)", async () => {
      // Exactly one tab row on the page, with the three tabs in order.
      assert.equal((await $$('[role="tablist"]')).length, 1, "Backup page must have one tab row");
      const labels = await Promise.all(
        Array.from(await $$(Selectors.backupTabs)).map(async (t) => (await t.getText()).trim())
      );
      assert.deepEqual(labels, [...BACKUP_TAB_LABELS]);

      // Backups: the folder cards, no report list, no chip row.
      await openBackupTab("Backups");
      await $('[data-testid="backup-run-now"]').waitForExist({
        timeout: 20000,
        timeoutMsg: "Backups tab showed no folder card",
      });
      assert.equal(await $(Selectors.reportStatusChips).isExisting(), false, "No chips on Backups");
      assert.equal(await $('[data-testid="backup-report-row"]').isExisting(), false);

      // Backup reports: the backup list with its one chip row.
      await openBackupTab("Backup reports");
      await $('[data-testid="backup-report-row"]').waitForExist({
        timeout: 20000,
        timeoutMsg: "Backup reports tab listed no backup",
      });
      assert.equal((await $$(Selectors.reportStatusChips)).length, 1, "One chip row on Backup reports");
      assert.equal(await $('[data-testid="restore-report-row"]').isExisting(), false);
      // Pick a chip here; the restore list must not inherit it.
      const backupChips = await $(Selectors.reportStatusChips);
      await (await backupChips.$("button=Completed")).click();
      await browser.waitUntil(
        async () => ((await (await backupChips.$("button=Completed")).getAttribute("class")) || "").includes("bg-primary "),
        { timeout: 5000, timeoutMsg: "Completed chip did not become active" }
      );

      // Restore reports: the restore list with its own chip row, on "All".
      await openBackupTab("Restore reports");
      await $('[data-testid="restore-report-row"]').waitForExist({
        timeout: 20000,
        timeoutMsg: "Restore reports tab listed no restore",
      });
      assert.equal(await $('[data-testid="backup-report-row"]').isExisting(), false);
      const restoreChips = await $$(Selectors.reportStatusChips);
      assert.equal(restoreChips.length, 1, "One chip row on Restore reports");
      const allChipClass = (await (await restoreChips[0].$("button=All")).getAttribute("class")) || "";
      assert.ok(allChipClass.includes("bg-primary "), "Restore reports must start on the All chip");

      // The panel names the selected tab for screen readers.
      const panel = await $('[role="tabpanel"]');
      assert.equal(await panel.getAttribute("aria-labelledby"), "backup-tab-restore-reports");
    });

    it("fits the three tabs on one line at the minimum window width (UI-TABS-1)", async () => {
      const minimum = appWindowSizes().find((s) => s.name === "minimum");
      assert.ok(minimum, "tauri.conf.json has no minimum window size");
      const original = await browser.execute(() => ({ w: window.innerWidth, h: window.innerHeight }));
      try {
        await setViewportSize(minimum.width, minimum.height);
        // Wait for layout to follow the resize before measuring.
        await browser.waitUntil(
          async () => (await browser.execute(() => window.innerWidth)) <= minimum.width,
          { timeout: 5000, timeoutMsg: "Window did not shrink to the minimum width" }
        );
        const fit = await browser.execute((sel: string) => {
          const row = document.querySelector<HTMLElement>(sel);
          if (!row) return null;
          const tabs = Array.from(row.querySelectorAll<HTMLElement>('[role="tab"]'));
          const tops = new Set(tabs.map((t) => Math.round(t.getBoundingClientRect().top)));
          return {
            rowScrolls: row.scrollWidth > row.clientWidth,
            oneLine: tops.size === 1,
            clipped: tabs.filter((t) => t.scrollWidth > t.clientWidth).map((t) => t.textContent),
            heights: tabs.map((t) => Math.round(t.getBoundingClientRect().height)),
          };
        }, Selectors.backupTablist);
        assert.ok(fit, "No Backup tab row");
        assert.equal(fit.rowScrolls, false, "Tab row scrolls sideways at the minimum width");
        assert.equal(fit.oneLine, true, "Tabs wrapped onto more than one line");
        assert.deepEqual(fit.clipped, [], "Tab labels are clipped");
        assert.equal(new Set(fit.heights).size, 1, `Tab heights differ (a label wrapped): ${fit.heights}`);
      } finally {
        await setViewportSize(original.w, original.h);
      }
      // The whole page still fits at both window sizes (VIS-1).
      await assertLayoutFits("Backup: Restore reports tab");
    });
  });
});
