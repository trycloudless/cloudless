import {
  Headings,
  waitForHeading,
  navigateTo,
} from "../helpers/selectors";
import { assertLayoutFits } from "../helpers/layout";
import { TEST_ENCRYPTION_PASSWORD } from "../helpers/setup-wizard";
import assert from "node:assert/strict";

// Runs LAST in the grouped session — tests navigation, lock/unlock, sign out.

describe("Navigation", () => {
  before(async () => {
    // Dismiss any open modal left by a failed prior test (e.g. restore modal).
    // The modal backdrop closes on click; clicking it via JS avoids interactability
    // issues caused by the backdrop itself blocking the sidebar.
    await browser.execute(() => {
      const backdrop = document.querySelector<HTMLElement>(".fixed.inset-0");
      if (backdrop) backdrop.click();
    });
    await browser.pause(500);
    await navigateTo("Dashboard");
    await browser.pause(1000);
  });

  it("should navigate to Files", async () => {
    await navigateTo("Files");
    await waitForHeading(Headings.files);
  });

  it("should navigate to Backup", async () => {
    await navigateTo("Backup");
    await waitForHeading(Headings.backup);
  });

  it("should navigate to Settings", async () => {
    await navigateTo("Settings");
    await waitForHeading(Headings.settings);
  });

  it("lays out Settings at the default and minimum window size (VIS-1)", async () => {
    await assertLayoutFits("Settings");
  });

  it("should navigate back to Dashboard", async () => {
    await navigateTo("Dashboard");
    await waitForHeading(Headings.dashboard);
  });

  // UX-A11Y-06: the sidebar marks the current view with aria-current="page",
  // and only that one item.
  it("should mark the current view in the sidebar with aria-current", async () => {
    for (const view of ["Files", "Backup", "Settings", "Dashboard"] as const) {
      await navigateTo(view);
      await browser.waitUntil(
        async () => {
          const current = Array.from(await $$('aside nav[aria-label="Main"] [aria-current="page"]'));
          if (current.length !== 1) return false;
          return (await current[0].getText()).trim() === view;
        },
        { timeout: 10000, timeoutMsg: `aria-current="page" did not move to ${view}` }
      );
      const current = Array.from(await $$('aside nav[aria-label="Main"] [aria-current="page"]'));
      assert.equal(current.length, 1);
    }
  });

  it("should lock the app and show unlock encryption screen", async () => {
    const lockBtn = await $("//aside//button[.//span[text()='Lock']]");
    if (await lockBtn.isExisting()) {
      await lockBtn.click();
    }

    await waitForHeading(Headings.unlockEncryption);
    // VIS-1: the unlock card fits (checked before the password is typed).
    await assertLayoutFits("Unlock encryption");
  });

  it("should unlock with encryption password and return to main app", async () => {
    let passwordInput = await $('[data-testid="unlock-password-input"]');
    if (!(await passwordInput.isExisting())) {
      passwordInput = await $("#unlock-password");
    }
    await passwordInput.waitForDisplayed({ timeout: 30000 });
    await passwordInput.setValue(TEST_ENCRYPTION_PASSWORD);

    let unlockBtn = await $('[data-testid="unlock-submit-button"]');
    if (!(await unlockBtn.isExisting())) {
      unlockBtn = await $("button[type='submit']");
    }
    await unlockBtn.waitForClickable();
    await unlockBtn.click();

    // Unlock decryption can take 10-20 seconds. Wait for the main app's sidebar.
    // Only the sidebar counts: a changed heading alone also matched the setup
    // wizard, which hid a bug where Lock → Unlock reopened setup step 1.
    await browser.waitUntil(
      async () => {
        try {
          return await $("//aside").isExisting();
        } catch {
          return false;
        }
      },
      { timeout: 60000, timeoutMsg: "App did not return to main view after unlock" }
    );
    assert.equal(
      await $("h2=Set Encryption Password").isExisting(),
      false,
      "Unlock must not reopen the setup wizard"
    );
  });

  it("should sign out and return to login page", async () => {
    await browser.pause(1000);

    const signOutBtn = await $("//aside//button[.//span[text()='Sign Out']]");
    await signOutBtn.waitForClickable({ timeout: 10000 });
    await signOutBtn.click();

    // Sign out asks first (D8): confirm in the dialog.
    const confirm = await $('//*[@role="dialog"]//button[normalize-space()="Sign out"]');
    await confirm.waitForClickable({ timeout: 5000 });
    await assertLayoutFits("Sign out? dialog");
    await confirm.click();

    await waitForHeading(Headings.login, 10000);
  });
});
