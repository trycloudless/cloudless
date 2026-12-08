/**
 * Unit tests for `window-fit.ts`, run with `npm run test:unit` (node's own
 * test runner through ts-node; no browser, no app).
 *
 * Each test drives a fake window that behaves like one of the platforms the
 * layout check has met: a normal desktop, a macOS CI runner whose small
 * screen capped the window at 1280x645, Xvfb on Linux where the WebDriver
 * reports the window rect as 0x0 (which once produced a -320 x -200
 * request), a 2x display, and a window manager that rounds sizes.
 */

import { test } from "node:test";
import assert from "node:assert/strict";

import {
  CssSize,
  PhysicalSize,
  Viewport,
  WindowDriver,
  assertValidTarget,
  fitViewport,
  nextRequest,
  rectIsUsable,
} from "./window-fit";

/** How the fake window behaves. All sizes in CSS px unless said otherwise. */
interface FakeOptions {
  /** Starting viewport. */
  start: CssSize;
  /** Display scale. */
  dpr?: number;
  /** Title bar and borders, in physical px. */
  chrome?: PhysicalSize;
  /** Largest viewport the screen leaves room for. */
  screenMax?: CssSize;
  /** Smallest viewport the window allows. */
  windowMin?: CssSize;
  /** Report the window rect as 0x0, like the WebDriver on Xvfb. */
  rectUnknown?: boolean;
  /** Round the inner physical size down to a multiple of this (window manager steps). */
  roundTo?: number;
  /** Ignore resize requests entirely. */
  frozen?: boolean;
}

/**
 * A fake window following tauri-plugin-webdriver's set_window_rect: the
 * requested outer size minus the chrome (saturating at 0) becomes the inner
 * physical size, which the screen and window limits then clamp.
 */
class FakeWindow implements WindowDriver {
  vp: CssSize;
  readonly dpr: number;
  readonly chrome: PhysicalSize;
  readonly requests: PhysicalSize[] = [];

  constructor(private readonly o: FakeOptions) {
    this.vp = { ...o.start };
    this.dpr = o.dpr ?? 1;
    this.chrome = o.chrome ?? { width: 0, height: 28 };
  }

  async viewport(): Promise<Viewport> {
    return { ...this.vp, dpr: this.dpr };
  }

  async windowRect(): Promise<PhysicalSize> {
    if (this.o.rectUnknown) {
      return { width: 0, height: 0 };
    }
    return {
      width: this.vp.width * this.dpr + this.chrome.width,
      height: this.vp.height * this.dpr + this.chrome.height,
    };
  }

  async setWindowSize(size: PhysicalSize): Promise<void> {
    // The real plugin takes u32 sizes; anything else fails to deserialize.
    assert.ok(Number.isInteger(size.width) && size.width > 0, `invalid width requested: ${size.width}`);
    assert.ok(Number.isInteger(size.height) && size.height > 0, `invalid height requested: ${size.height}`);
    this.requests.push(size);
    if (this.o.frozen) return;
    const step = this.o.roundTo ?? 1;
    const axis = (outer: number, chrome: number, min: number, max: number): number => {
      const inner = Math.floor(Math.max(0, outer - chrome) / step) * step;
      return Math.min(max, Math.max(min, Math.floor(inner / this.dpr)));
    };
    const min = this.o.windowMin ?? { width: 1, height: 1 };
    const max = this.o.screenMax ?? { width: 100000, height: 100000 };
    this.vp = {
      width: axis(size.width, this.chrome.width, min.width, max.width),
      height: axis(size.height, this.chrome.height, min.height, max.height),
    };
  }

  async settle(): Promise<void> {}
}

const DEFAULT = { width: 1280, height: 800 };
const MINIMUM = { width: 960, height: 600 };

test("a normal desktop window reaches both sizes exactly in one request each", async () => {
  const win = new FakeWindow({ start: DEFAULT });
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, MINIMUM);
  assert.equal(min.limited, false);
  assert.equal(min.requests.length, 1);
  const def = await fitViewport(win, DEFAULT);
  assert.deepEqual(def.actual, DEFAULT);
});

test("already at the target: no resize request at all", async () => {
  const win = new FakeWindow({ start: DEFAULT });
  const r = await fitViewport(win, DEFAULT);
  assert.equal(r.requests.length, 0);
  assert.equal(r.limited, false);
});

test("macOS-like small screen: default is capped at 1280x645 and reported, minimum still exact", async () => {
  // The CI runner's screen leaves room for a 645 px tall viewport only.
  const win = new FakeWindow({ start: { width: 1280, height: 645 }, screenMax: { width: 1440, height: 645 } });
  const def = await fitViewport(win, DEFAULT);
  // Not an error: the check runs at the largest size that fits and says so.
  assert.deepEqual(def.actual, { width: 1280, height: 645 });
  assert.equal(def.limited, true);
  // The app's minimum size fits on that screen, so it must be tested exactly.
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, MINIMUM);
  assert.equal(min.limited, false);
});

test("Linux/Xvfb: a 0x0 window rect never produces a negative request", async () => {
  // This is the CI failure: rect 0x0, viewport 1280x800, target 960x600 gave
  // 0 + (960 - 1280) = -320 and 0 + (600 - 800) = -200.
  const win = new FakeWindow({ start: DEFAULT, rectUnknown: true, chrome: { width: 0, height: 0 } });
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, MINIMUM);
  for (const r of win.requests) {
    assert.ok(r.width > 0 && r.height > 0, `non-positive request ${r.width}x${r.height}`);
  }
  const def = await fitViewport(win, DEFAULT);
  assert.deepEqual(def.actual, DEFAULT);
});

test("unknown rect with window chrome: corrects from the previous request instead of the 0x0 rect", async () => {
  // Rect unknown but the window does have a 28 px title bar: the first
  // request (viewport-based) comes out 28 px short, the second fixes it.
  const win = new FakeWindow({ start: DEFAULT, rectUnknown: true, chrome: { width: 0, height: 28 } });
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, MINIMUM);
  assert.equal(min.requests.length, 2);
});

test("2x display: requests are in physical pixels", async () => {
  const win = new FakeWindow({ start: DEFAULT, dpr: 2, chrome: { width: 0, height: 56 } });
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, MINIMUM);
  assert.deepEqual(min.requests[0], { width: 1920, height: 1256 });
});

test("a nonsense devicePixelRatio is read as 1", () => {
  // Viewport says dpr 0; computing with 0 would request the current size again.
  const req = nextRequest(MINIMUM, { ...DEFAULT, dpr: 0 }, { width: 1280, height: 828 }, null);
  assert.deepEqual(req, { width: 960, height: 628 });
});

test("a window manager that rounds sizes is corrected by a follow-up request or accepted below the target", async () => {
  // Inner size snaps to multiples of 8 px: 600 is a multiple, 645 is not.
  const win = new FakeWindow({ start: DEFAULT, roundTo: 8 });
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, MINIMUM);
  const odd = await fitViewport(win, { width: 1003, height: 645 });
  // 1003 and 645 cannot be hit; the result is the closest size not above them.
  assert.ok(odd.actual.width <= 1003 && odd.actual.height <= 645);
  assert.ok(odd.actual.width >= 1003 - 8 && odd.actual.height >= 645 - 8);
});

test("a screen smaller than the app's minimum: tests at what fits and flags it", async () => {
  const win = new FakeWindow({ start: { width: 800, height: 500 }, screenMax: { width: 800, height: 500 } });
  const min = await fitViewport(win, MINIMUM);
  assert.deepEqual(min.actual, { width: 800, height: 500 });
  assert.equal(min.limited, true);
});

test("a window that will not shrink fails: the check would run at the wrong size", async () => {
  const win = new FakeWindow({ start: DEFAULT, frozen: true });
  await assert.rejects(fitViewport(win, MINIMUM), /Could not shrink the window to 960x600 CSS px \(got 1280x800\)/);
  // It gave up after the first request had no effect instead of looping.
  assert.equal(win.requests.length, 1);
});

test("a window held above the target by its own minimum size fails", async () => {
  const win = new FakeWindow({ start: DEFAULT, windowMin: { width: 1000, height: 700 } });
  await assert.rejects(fitViewport(win, MINIMUM), /Could not shrink/);
});

test("an empty viewport is an error, not a pass", async () => {
  const win = new FakeWindow({ start: { width: 0, height: 0 }, frozen: true });
  await assert.rejects(fitViewport(win, MINIMUM), /empty viewport/);
});

test("invalid targets are rejected before anything is sent", async () => {
  const win = new FakeWindow({ start: DEFAULT });
  for (const t of [
    { width: -320, height: 600 },
    { width: 960, height: 0 },
    { width: 960.5, height: 600 },
    { width: Number.NaN, height: 600 },
  ]) {
    assert.throws(() => assertValidTarget(t), /Invalid window target/);
    await assert.rejects(fitViewport(win, t), /Invalid window target/);
  }
  assert.equal(win.requests.length, 0);
});

test("rectIsUsable rejects 0x0 and rects smaller than their own viewport", () => {
  const vp = { ...DEFAULT, dpr: 1 };
  assert.equal(rectIsUsable({ width: 1280, height: 828 }, vp), true);
  assert.equal(rectIsUsable({ width: 0, height: 0 }, vp), false);
  assert.equal(rectIsUsable({ width: 640, height: 400 }, vp), false);
  assert.equal(rectIsUsable({ width: Number.NaN, height: 828 }, vp), false);
});

test("nextRequest never goes below 1 even from a tiny base", () => {
  const req = nextRequest({ width: 1, height: 1 }, { width: 5000, height: 5000, dpr: 1 }, { width: 0, height: 0 }, {
    width: 2,
    height: 2,
  });
  assert.deepEqual(req, { width: 1, height: 1 });
});
