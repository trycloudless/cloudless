import assert from "node:assert/strict";
import {
  Headings,
  waitForHeading,
  hasText,
  navigateTo,
  clickButton,
  waitForDialog,
  waitForNoDialog,
  dialogAccessibleName,
  focusIsInsideDialog,
  focusAndActivate,
  isFocused,
} from "../helpers/selectors";
import { assertLayoutFits } from "../helpers/layout";

// UX-A11Y-01: dialogs are built on shared_ui `Modal`, so every one of them must
// behave the same for keyboard and screen-reader users:
//   - role="dialog" with an accessible name (aria-labelledby → its title),
//   - focus moves into the dialog when it opens and stays there on Tab,
//   - Escape closes it and focus returns to the button that opened it.
// Runs after backup-config-management.e2e.ts in the same session (Settings →
// Backups, config enabled). It uses the "Disable this backup?" dialog and
// cancels it, so it changes no data.

describe("Accessible dialogs", () => {
  before(async () => {
    await navigateTo("Settings");
    await waitForHeading(Headings.settings);
    await clickButton("Backups");
    await browser.waitUntil(
      async () => (await $("//button[normalize-space()='Disable']")).isExisting(),
      { timeout: 10000, timeoutMsg: "No enabled backup config with a Disable button" }
    );
  });

  it("opens with role=dialog, a name, and focus inside", async () => {
    const opener = await $("//button[normalize-space()='Disable']");
    await focusAndActivate(opener);

    await waitForDialog();
    assert.equal(await dialogAccessibleName(), "Disable this backup?");
    await browser.waitUntil(focusIsInsideDialog, {
      timeout: 5000,
      timeoutMsg: "Focus did not move into the dialog when it opened",
    });
    // VIS-1: the confirmation dialog fits the window and its buttons fit in it.
    await assertLayoutFits("Settings: Disable this backup? dialog");
  });

  it("keeps focus inside the dialog on Tab and Shift+Tab", async () => {
    // More presses than the dialog has controls, so a missing trap would escape.
    for (let i = 0; i < 6; i++) {
      await browser.keys(["Tab"]);
      assert.ok(await focusIsInsideDialog(), `Focus left the dialog after Tab ${i + 1}`);
    }
    for (let i = 0; i < 6; i++) {
      await browser.keys(["Shift", "Tab"]);
      assert.ok(await focusIsInsideDialog(), `Focus left the dialog after Shift+Tab ${i + 1}`);
    }
    // Release Shift so later key presses are not shifted.
    await browser.keys(["Shift"]);
  });

  it("closes on Escape, changes nothing, and returns focus to the opener", async () => {
    await browser.keys(["Escape"]);
    await waitForNoDialog();

    // Escape is Cancel: the backup is still enabled.
    assert.equal(await hasText("Disabled"), false, "Escape must leave the backup enabled");

    const opener = await $("//button[normalize-space()='Disable']");
    await browser.waitUntil(async () => isFocused(opener), {
      timeout: 5000,
      timeoutMsg: "Focus did not return to the Disable button after Escape",
    });
  });
});
