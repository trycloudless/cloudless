/**
 * Window sizing for the layout check (VIS-1), kept free of WebdriverIO so it
 * can be unit tested with fake windows (`window-fit.test.ts`).
 *
 * The layout check wants the web view at an exact CSS size (the app's
 * default and minimum window size), but CI screens are not always big
 * enough, and window metrics are not always trustworthy:
 *
 *   - a small screen caps the window (a macOS runner gave 1280x645 for a
 *     1280x800 request);
 *   - with no window manager (Xvfb on Linux) the embedded WebDriver reports
 *     the window rect as 0x0, so "current rect + difference" turned into a
 *     negative size request (-320 x -200);
 *   - window managers may round sizes, and the display scale may be 2.
 *
 * `fitViewport` therefore never sends a size below 1, falls back to the
 * viewport itself when the window rect is unusable, stops once the window
 * stops changing, and accepts a result smaller than the target (the screen
 * is the limit) while rejecting one larger than the target (resizing does
 * not work, so the check would run at the wrong size).
 */

/** A size in CSS pixels of the web view. */
export interface CssSize {
  width: number;
  height: number;
}

/** What the page reports about its viewport. */
export interface Viewport extends CssSize {
  /** `window.devicePixelRatio`; anything not a positive number is read as 1. */
  dpr: number;
}

/** A WebDriver window rect size: physical pixels, title bar included. */
export interface PhysicalSize {
  width: number;
  height: number;
}

/** The few window operations `fitViewport` needs; WebdriverIO in e2e, fakes in unit tests. */
export interface WindowDriver {
  /** Current viewport of the page. */
  viewport(): Promise<Viewport>;
  /** Current outer window size. May be 0x0 or nonsense when the platform cannot tell. */
  windowRect(): Promise<PhysicalSize>;
  /** Ask for a new outer window size. Only ever called with positive integers. */
  setWindowSize(size: PhysicalSize): Promise<void>;
  /** Wait until the viewport has moved away from `before` and settled, or give up quietly. */
  settle(before: Viewport): Promise<void>;
}

/** Outcome of one `fitViewport` call. */
export interface FitResult {
  target: CssSize;
  /** The viewport size actually reached, which the check then runs at. */
  actual: CssSize;
  /** True when `actual` is smaller than `target` on some axis (the screen did not allow more). */
  limited: boolean;
  /** Every outer size requested, for diagnostics and tests. */
  requests: PhysicalSize[];
}

/** Attempts per target: one to get close, more to correct window manager rounding. */
const MAX_ATTEMPTS = 4;

/** Throws unless `size` is a positive integer size; a target like that is a caller bug. */
export function assertValidTarget(size: CssSize): void {
  for (const v of [size.width, size.height]) {
    if (!Number.isInteger(v) || v <= 0) {
      throw new Error(`Invalid window target ${size.width}x${size.height}: sizes must be positive integers`);
    }
  }
}

/** The display scale to compute with: a positive finite number, else 1. */
function scaleOf(vp: Viewport): number {
  return Number.isFinite(vp.dpr) && vp.dpr > 0 ? vp.dpr : 1;
}

/**
 * Whether a reported window rect can be used as the base for a resize: both
 * sides positive and no smaller than the viewport it contains (the chrome
 * cannot be negative). A 0x0 rect (Xvfb) or a rect smaller than its own
 * viewport fails this.
 */
export function rectIsUsable(rect: PhysicalSize, vp: Viewport): boolean {
  const dpr = scaleOf(vp);
  return (
    Number.isFinite(rect.width) &&
    Number.isFinite(rect.height) &&
    rect.width > 0 &&
    rect.height > 0 &&
    rect.width >= Math.floor(vp.width * dpr) &&
    rect.height >= Math.floor(vp.height * dpr)
  );
}

/**
 * The outer size to request so the viewport becomes `target`: the current
 * outer size plus the missing CSS pixels times the display scale. When the
 * rect is unusable the base is the previous request, or failing that the
 * viewport itself (right when there is no window chrome, as on Xvfb). The
 * result is clamped to at least 1 so an invalid size is never sent.
 */
export function nextRequest(
  target: CssSize,
  vp: Viewport,
  rect: PhysicalSize,
  previous: PhysicalSize | null,
): PhysicalSize {
  const dpr = scaleOf(vp);
  const base = rectIsUsable(rect, vp)
    ? rect
    : previous ?? { width: Math.round(vp.width * dpr), height: Math.round(vp.height * dpr) };
  return {
    width: Math.max(1, Math.round(base.width + (target.width - vp.width) * dpr)),
    height: Math.max(1, Math.round(base.height + (target.height - vp.height) * dpr)),
  };
}

/** True when both sizes are the same. */
function sameSize(a: CssSize, b: CssSize): boolean {
  return a.width === b.width && a.height === b.height;
}

/**
 * Resize the window so the viewport is `target`, or as close below it as
 * the screen allows. Returns the size reached. Throws if the viewport is
 * unreadable or ends up larger than `target` on either axis.
 */
export async function fitViewport(driver: WindowDriver, target: CssSize): Promise<FitResult> {
  assertValidTarget(target);
  const requests: PhysicalSize[] = [];
  let vp = await driver.viewport();
  for (let attempt = 0; attempt < MAX_ATTEMPTS && !sameSize(vp, target); attempt++) {
    const rect = await driver.windowRect();
    const request = nextRequest(target, vp, rect, requests[requests.length - 1] ?? null);
    const prev = requests[requests.length - 1];
    if (prev && sameSize(prev, request)) {
      // Asking again for what was just refused will not change anything.
      break;
    }
    requests.push(request);
    await driver.setWindowSize(request);
    await driver.settle(vp);
    const after = await driver.viewport();
    const unchanged = sameSize(after, vp);
    vp = after;
    if (unchanged) {
      // The window did not move at all (screen or window manager limit).
      break;
    }
  }
  if (!(vp.width > 0 && vp.height > 0)) {
    throw new Error(`The web view reports an empty viewport (${vp.width}x${vp.height}); cannot check layout`);
  }
  if (vp.width > target.width || vp.height > target.height) {
    throw new Error(
      `Could not shrink the window to ${target.width}x${target.height} CSS px (got ${vp.width}x${vp.height}); ` +
        `a check at a larger size would prove nothing`,
    );
  }
  const actual = { width: vp.width, height: vp.height };
  return { target, actual, limited: !sameSize(actual, target), requests };
}
