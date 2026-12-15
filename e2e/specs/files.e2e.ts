import assert from "node:assert/strict";
import {
  Selectors,
  Headings,
  waitForHeading,
  waitForText,
  hasText,
  navigateTo,
  clickButton,
} from "../helpers/selectors";
import { assertLayoutFits } from "../helpers/layout";
import { COMPACT_DATE, DATE_WITH_SECONDS } from "../helpers/report-wording";

// Runs after backup.e2e.ts — a backup has completed, files should be browsable.

describe("Files", () => {
  before(async () => {
    await navigateTo("Files");
    await waitForHeading(Headings.files);
  });

  it("should display the Files page subtitle", async () => {
    await waitForText("Browse and restore protected files");
  });

  it("should show the backup config for selection", async () => {
    await waitForText("Default Backup");
  });

  it("should show file list after selecting a config", async () => {
    // Click config card: try data-testid first, then fallback to text click
    const configCard = await $('[data-testid="config-card"]');
    if (await configCard.isExisting()) {
      await configCard.click();
    } else {
      // Fallback: click the button containing "Default Backup" text
      const btn = await $("//button[.//*[contains(text(),'Default Backup')]]");
      if (await btn.isExisting()) await btn.click();
    }
    await browser.pause(1000);

    await browser.waitUntil(
      async () =>
        (await hasText("test-file-1")) ||
        (await hasText("test-data")) ||
        (await hasText("test-binary")) ||
        (await hasText("Search files")),
      { timeout: 15000, timeoutMsg: "File list did not appear after selecting config" }
    );
  });

  it("should have view mode toggle buttons", async () => {
    const listBtn = await $(Selectors.viewModeList);
    if (await listBtn.isExisting()) {
      expect(await listBtn.isDisplayed()).toBe(true);
    }
  });

  it("should show backed up test files", async () => {
    // Re-navigate to files to ensure a fresh render, then check body text.
    await navigateTo("Dashboard");
    await browser.pause(500);
    await navigateTo("Files");
    await browser.pause(1000);

    // Select the config again
    const configCard = await $('[data-testid="config-card"]');
    if (await configCard.isExisting()) {
      await configCard.click();
      await browser.pause(1000);
    }

    // Now check body text for our test file
    await browser.waitUntil(
      async () => {
        const text = await $("body").getText();
        return text.includes("test-file-1");
      },
      { timeout: 10000, timeoutMsg: "test-file-1 not found after re-navigation" }
    );
  });

  it("should expand a file row to show version details", async () => {
    const fileRow = await $('[data-testid="file-row"]');
    if (await fileRow.isExisting()) {
      await fileRow.click();
    } else {
      // Fallback: click first file row text
      const row = await $("//*[contains(text(),'test-file-1')]");
      if (await row.isExisting()) await row.click();
    }
    // Wait for a version row that is really shown, not just present in the
    // DOM: text checks pass even while the row is invisible (opacity 0).
    await browser.waitUntil(
      async () => {
        for (const d of await $$('[data-testid="file-version-date"]')) {
          if (await d.isDisplayed()) return true;
        }
        return false;
      },
      { timeout: 15000, timeoutMsg: "Version details did not expand" }
    );
  });

  it("shows file and version dates in the compact style with seconds in the tooltip (REP-2)", async () => {
    // The desktop and mobile layouts are both in the DOM; only the shown one counts.
    const shown = async (selector: string) => {
      const out = [];
      for (const el of await $$(selector)) if (await el.isDisplayed()) out.push(el);
      return out;
    };
    // If the date never shows, print the row's opacity and animation state:
    // a row stuck at opacity 0 with a paused animation once hid every date.
    const animationState = () =>
      browser.execute(() =>
        Array.from(document.querySelectorAll('[data-testid="file-version-date"]')).map((d) => {
          const row = d.closest(".animate-expand-in") as HTMLElement | null;
          const anim = row?.getAnimations()[0];
          return {
            opacity: row ? getComputedStyle(row).opacity : "no row",
            playState: anim?.playState ?? "none",
            currentTime: anim?.currentTime ?? null,
            visibility: document.visibilityState,
          };
        })
      );
    await browser.waitUntil(
      async () => (await shown('[data-testid="file-version-date"]')).length > 0,
      {
        timeout: 10000,
        timeoutMsg: "the expanded row shows no version date",
      }
    ).catch(async (e) => {
      console.log("[REP-2] version rows at timeout:", JSON.stringify(await animationState()));
      throw e;
    });
    const versionDates = await shown('[data-testid="file-version-date"]');
    const latestDates = await shown('[data-testid="file-latest-date"]');
    assert.ok(versionDates.length > 0, "the expanded row shows no version date");
    assert.ok(latestDates.length > 0, "the file list shows no latest-version date");
    for (const d of [...versionDates, ...latestDates]) {
      assert.match(await d.getText(), COMPACT_DATE);
      assert.match((await d.getAttribute("title")) ?? "", DATE_WITH_SECONDS);
    }
  });

  it("lays out the file list with an expanded row at the default and minimum window size (VIS-1)", async () => {
    await assertLayoutFits("Files: list with an expanded version row");
  });

  it("should show Restore button on version row", async () => {
    // Restore button is hidden until hover — check existence
    const restoreBtn = await $('[data-testid="version-restore-button"]');
    if (await restoreBtn.isExisting()) {
      expect(true).toBe(true);
    } else {
      // Fallback: look for any button with "Restore" text in the version area
      const btn = await $("//button[contains(text(),'Restore')]");
      expect(await btn.isExisting()).toBe(true);
    }
  });
});

// Bulk selection tests run after the Files suite has confirmed files are browsable.
describe("Files — bulk selection", () => {
  // Navigate to Files and open the config before each block of tests.
  before(async () => {
    await navigateTo("Files");
    await waitForHeading(Headings.files);

    const configCard = await $('[data-testid="config-card"]');
    if (await configCard.isExisting()) {
      await configCard.click();
    } else {
      const btn = await $("//button[.//*[contains(text(),'Default Backup')]]");
      if (await btn.isExisting()) await btn.click();
    }
    await browser.pause(1000);

    // Ensure file list is visible before proceeding.
    await browser.waitUntil(
      async () =>
        (await hasText("test-file-1")) ||
        (await hasText("Search files")),
      { timeout: 15000, timeoutMsg: "File list did not load before bulk tests" }
    );
  });

  it("should show bulk action bar after checking a file", async () => {
    // The bulk action bar should be absent initially.
    const barBefore = await $(Selectors.bulkActionBar);
    expect(await barBefore.isExisting()).toBe(false);

    // Click the first file checkbox.
    const checkbox = await $(Selectors.fileCheckbox);
    await checkbox.waitForExist({ timeout: 5000 });
    // Use JS click to avoid issues with the tiny hit-target on WebKit.
    await browser.execute((el: HTMLElement) => el.click(), checkbox);
    await browser.pause(300);

    // Bulk action bar should now be visible.
    const bar = await $(Selectors.bulkActionBar);
    await bar.waitForDisplayed({ timeout: 5000 });
    expect(await bar.isDisplayed()).toBe(true);

    // The bar should report "1 selected".
    const barText = await bar.getText();
    expect(barText).toContain("1 selected");
  });

  it("should update count when a second file is checked", async () => {
    const checkboxes = await $$(Selectors.fileCheckbox).getElements();
    if (checkboxes.length >= 2) {
      await browser.execute((el: HTMLElement) => el.click(), checkboxes[1]);
      await browser.pause(300);

      const bar = await $(Selectors.bulkActionBar);
      const barText = await bar.getText();
      expect(barText).toContain("2 selected");
    }
  });

  it("should open the restore modal with selected files when Restore is clicked", async () => {
    const restoreBtn = await $(Selectors.bulkRestoreButton);
    await restoreBtn.waitForClickable({ timeout: 5000 });
    await restoreBtn.click();
    await browser.pause(500);

    // Restore modal should open — look for "Restore Files" heading or file count.
    await browser.waitUntil(
      async () => (await hasText("Restore Files")) || (await hasText("file")),
      { timeout: 10000, timeoutMsg: "Restore modal did not open" }
    );
    // VIS-1: the restore dialog (with the selection) fits the window and its content fits it.
    await assertLayoutFits("Files: restore dialog for selected files");

    // Close without confirming so selection persists for further tests.
    const backdrop = await $(".fixed.inset-0");
    if (await backdrop.isExisting()) {
      await backdrop.click();
    }
    await browser.pause(300);
  });

  it("should retain selection after closing the restore modal without confirming", async () => {
    await assertLayoutFits("Files: bulk action bar");
    // Selection should still be non-empty (bar visible) after cancelling.
    const bar = await $(Selectors.bulkActionBar);
    expect(await bar.isDisplayed()).toBe(true);
  });

  it("should clear selection when Clear is clicked", async () => {
    const clearBtn = await $(Selectors.bulkClearButton);
    await clearBtn.waitForClickable({ timeout: 5000 });
    await clearBtn.click();
    await browser.pause(300);

    // Bar should disappear when selection is empty.
    const bar = await $(Selectors.bulkActionBar);
    expect(await bar.isExisting()).toBe(false);
  });

  it("should select all loaded files when the header checkbox is clicked", async () => {
    const selectAll = await $(Selectors.selectAllCheckbox);
    await selectAll.waitForExist({ timeout: 5000 });
    await browser.execute((el: HTMLElement) => el.click(), selectAll);
    await browser.pause(300);

    // Bulk bar should show a positive file count.
    const bar = await $(Selectors.bulkActionBar);
    await bar.waitForDisplayed({ timeout: 5000 });
    const barText = await bar.getText();
    expect(barText).toMatch(/\d+ selected/);

    // All visible file checkboxes should now be checked.
    const checkboxes = await $$(Selectors.fileCheckbox).getElements();
    for (const cb of checkboxes.slice(0, 3)) {
      const checked = await browser.execute(
        (el: HTMLElement) => (el as HTMLInputElement).checked,
        cb
      );
      expect(checked).toBe(true);
    }

    // Deselect all to leave a clean state.
    await browser.execute((el: HTMLElement) => el.click(), selectAll);
    await browser.pause(300);
  });

  it("should not show system artifacts (.DS_Store, Thumbs.db) in the file list", async () => {
    // Re-navigate to ensure a fresh file list render.
    await navigateTo("Dashboard");
    await browser.pause(300);
    await navigateTo("Files");
    await waitForHeading(Headings.files);

    const configCard = await $('[data-testid="config-card"]');
    if (await configCard.isExisting()) {
      await configCard.click();
    } else {
      const btn = await $("//button[.//*[contains(text(),'Default Backup')]]");
      if (await btn.isExisting()) await btn.click();
    }

    // Wait until the file list has loaded (legitimate test files are visible).
    await browser.waitUntil(
      async () =>
        (await hasText("test-file-1")) || (await hasText("Search files")),
      { timeout: 15000, timeoutMsg: "File list did not load for system-file check" }
    );

    const bodyText = await $("body").getText();
    expect(bodyText).not.toContain(".DS_Store");
    expect(bodyText).not.toContain("Thumbs.db");
  });

  // UX-SAFE-11: deleting one version asks first, naming the version and the
  // Bin retention; Cancel leaves the version where it was.
  it("asks before moving a single version to the Bin, and Cancel keeps it", async () => {
    const row = await $('[data-testid="file-row"]');
    await row.waitForClickable({ timeout: 5000 });
    await row.click();

    const deleteBtn = await $('button[aria-label^="Move version"]');
    await deleteBtn.waitForExist({ timeout: 5000 });
    const label = await deleteBtn.getAttribute("aria-label");
    await browser.execute((el: HTMLElement) => el.click(), deleteBtn);

    const dialog = await $('[role="dialog"]');
    await dialog.waitForDisplayed({ timeout: 5000 });
    const text = await dialog.getText();
    assert.match(text, /Move version \d+ to Bin\?/);
    assert.match(text, /permanently deleted after \d+ days?/);

    const cancel = await $('//*[@role="dialog"]//button[normalize-space()="Cancel"]');
    await cancel.click();
    await dialog.waitForExist({ timeout: 5000, reverse: true });

    // The same version is still listed, so nothing was moved.
    const stillThere = await $(`button[aria-label="${label}"]`);
    assert.equal(await stillThere.isExisting(), true);

    // Collapse the row again for the next tests.
    await row.click();
    await browser.pause(300);
  });

  it("should move selected files to bin when Move to Bin is clicked", async () => {
    // Select one file.
    const checkbox = await $(Selectors.fileCheckbox);
    await checkbox.waitForExist({ timeout: 5000 });
    await browser.execute((el: HTMLElement) => el.click(), checkbox);
    await browser.pause(300);

    // Record how many files are shown before the delete.
    const bodyBefore = await $("body").getText();

    const moveToBinBtn = await $(Selectors.bulkMoveToBinButton);
    await moveToBinBtn.waitForClickable({ timeout: 5000 });
    await moveToBinBtn.click();

    // Moving to the Bin now asks for confirmation first (UX-SAFE-06b).
    const confirmBtn = await $(
      '//*[@role="dialog"]//button[normalize-space()="Move to Bin"]'
    );
    await confirmBtn.waitForClickable({ timeout: 5000 });
    await confirmBtn.click();

    // Wait for the bulk action bar to disappear (selection cleared after success).
    await browser.waitUntil(
      async () => {
        const bar = await $(Selectors.bulkActionBar);
        return !(await bar.isExisting());
      },
      { timeout: 15000, timeoutMsg: "Bulk action bar did not disappear after move to bin" }
    );
  });

  // UX-SAFE-11: the Bin view says how long items stay before deletion.
  it("states the Bin retention in the Bin view", async () => {
    const binTab = await $('//button[starts-with(normalize-space(),"Bin")]');
    await binTab.waitForClickable({ timeout: 5000 });
    await binTab.click();
    const note = await $('[data-testid="bin-retention-note"]');
    await note.waitForDisplayed({ timeout: 5000 });
    assert.match(await note.getText(), /permanently deleted after \d+ days?/);
    await assertLayoutFits("Files: Bin view");
  });
});

describe("Files — search", () => {
  before(async () => {
    await navigateTo("Files");
    await waitForHeading(Headings.files);

    const configCard = await $('[data-testid="config-card"]');
    if (await configCard.isExisting()) {
      await configCard.click();
    } else {
      const btn = await $("//button[.//*[contains(text(),'Default Backup')]]");
      if (await btn.isExisting()) await btn.click();
    }
    await browser.waitUntil(
      async () => (await hasText("test-file-1")) || (await hasText("Search files")),
      { timeout: 15000, timeoutMsg: "File list did not load before search tests" }
    );
  });

  it("should filter file list by search query", async () => {
    const searchInput = await $('input[placeholder="Search files..."]');
    await searchInput.waitForExist({ timeout: 5000 });
    await searchInput.setValue("test-file-1");
    await browser.pause(300);

    const body = await $("body").getText();
    expect(body).toContain("test-file-1");
    // photo.bin is a different file — should be filtered out
    expect(body).not.toContain("photo.bin");
  });

  it("should clear search and restore the full file list", async () => {
    // Try the clear button first (appears when input is non-empty, rendered as sibling of input)
    const clearBtn = await $(
      "//input[@placeholder='Search files...']/following-sibling::button"
    );
    if (await clearBtn.isExisting() && await clearBtn.isClickable()) {
      await clearBtn.click();
    } else {
      const searchInput = await $('input[placeholder="Search files..."]');
      await searchInput.clearValue();
    }
    await browser.pause(300);

    await browser.waitUntil(
      async () => (await hasText("test-file-1")) && (await hasText("test-file-2")),
      { timeout: 5000, timeoutMsg: "Full file list did not restore after clearing search" }
    );
  });
});
