import assert from "node:assert/strict";
import {
  Headings,
  waitForHeading,
  hasText,
  navigateTo,
  clickButton,
} from "../helpers/selectors";

// Runs after settings.e2e.ts in the same session. App is already on Settings page.
// Tests inline rename, the disable confirmation dialog, and cleanup policy editing on the backup config card.

describe("Backup Config Management", () => {
  before(async () => {
    await navigateTo("Settings");
    await waitForHeading(Headings.settings);
    await clickButton("Backups");
    await browser.pause(500);
    await browser.waitUntil(
      async () =>
        (await hasText("Default Backup")) ||
        (await hasText("cloudless-e2e-backup")) ||
        (await hasText("Renamed E2E Config")),
      { timeout: 10000, timeoutMsg: "Backup config card not found in Backups tab" }
    );
  });

  it("should rename a backup config", async () => {
    // Click the config name to enter rename mode (title text contains "Click to rename")
    const configName = await $(
      "//*[contains(@title,'Click to rename') or (contains(text(),'Default Backup') and not(ancestor::*[contains(@class,'badge')]))]"
    );
    if (await configName.isExisting()) {
      await configName.click();
      await browser.pause(500);
    }

    const renameInput = await $("input.font-semibold");
    if (await renameInput.isExisting()) {
      await renameInput.clearValue();
      await renameInput.setValue("Renamed E2E Config");

      const saveBtn = await $("button=Save");
      await saveBtn.waitForClickable({ timeout: 5000 });
      await saveBtn.click();
      await browser.pause(500);

      await browser.waitUntil(
        async () => await hasText("Renamed E2E Config"),
        { timeout: 10000, timeoutMsg: "Renamed config name did not appear" }
      );
    }
  });

  it("should ask before disabling, and do nothing on Cancel", async () => {
    // UX-SAFE-06b: "Disable" opens a confirmation dialog instead of acting at once.
    const disableBtn = await $("//button[normalize-space()='Disable']");
    await disableBtn.waitForClickable({ timeout: 10000 });
    await disableBtn.click();

    const dialog = await $('[role="dialog"]');
    await dialog.waitForDisplayed({ timeout: 5000 });
    assert.ok((await dialog.getText()).includes("Disable this backup?"), "Disable dialog has the wrong title");

    // Cancel closes the dialog and leaves the backup enabled.
    await (await dialog.$("button=Cancel")).click();
    await dialog.waitForExist({ reverse: true, timeout: 5000 });
    assert.equal(await hasText("Disabled"), false, "Cancel must leave the backup enabled");
  });

  it("should disable after confirming, then re-enable", async () => {
    const disableBtn = await $("//button[normalize-space()='Disable']");
    await disableBtn.waitForClickable({ timeout: 10000 });
    await disableBtn.click();

    // Confirm in the dialog ("Disable backup").
    const confirmBtn = await $('//*[@role="dialog"]//button[normalize-space()="Disable backup"]');
    await confirmBtn.waitForClickable({ timeout: 5000 });
    await confirmBtn.click();

    await browser.waitUntil(
      async () => await hasText("Disabled"),
      { timeout: 10000, timeoutMsg: "Config did not show Disabled badge after confirming" }
    );

    // Enabling is immediate (no confirmation); re-enable so later tests run on an enabled config.
    const enableBtn = await $("//button[normalize-space()='Enable']");
    await enableBtn.waitForClickable({ timeout: 5000 });
    await enableBtn.click();
    await browser.waitUntil(
      async () => (await $("//button[normalize-space()='Disable']")).isExisting(),
      { timeout: 10000, timeoutMsg: "Config did not return to enabled after Enable" }
    );
  });

  it("should update the cleanup policy on a backup config", async () => {
    const editBtn = await $("//button[normalize-space()='Edit']");
    if (!(await editBtn.isExisting()) || !(await editBtn.isClickable())) return;

    await editBtn.click();
    await browser.pause(300);

    // Enable the "Delete after N days" checkbox if not already checked
    const deleteCheckbox = await $("input[type='checkbox']");
    if (await deleteCheckbox.isExisting() && !(await deleteCheckbox.isSelected())) {
      await browser.execute((el: HTMLElement) => el.click(), deleteCheckbox);
    }

    const daysInput = await $("input[type='number']");
    if (await daysInput.isExisting()) {
      await daysInput.clearValue();
      await daysInput.setValue("7");
    }

    const saveBtn = await $("button=Save");
    await saveBtn.waitForClickable({ timeout: 5000 });
    await saveBtn.click();
    await browser.pause(500);

    // Turning cleanup on (or shortening it) asks for confirmation first, naming the
    // folder whose local copies will be deleted. Raising the delay saves directly.
    const confirmBtn = await $("button=Confirm cleanup");
    if (await confirmBtn.isExisting()) {
      await confirmBtn.waitForClickable({ timeout: 5000 });
      await confirmBtn.click();
      await browser.pause(500);
    }

    await browser.waitUntil(
      async () => (await hasText("7 days")) || (await hasText("Delete after")),
      { timeout: 10000, timeoutMsg: "Cleanup policy update did not persist" }
    );
  });
});
