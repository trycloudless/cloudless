/**
 * Layout assertion for the e2e specs (VIS-1).
 *
 * `assertLayoutFits(screen)` resizes the app window to each size the desktop
 * window can have (the default and the minimum from tauri.conf.json, or as
 * close below them as the screen allows; see `window-fit.ts`), and at each
 * size checks, in the page itself, that:
 *
 *   1. the page has no horizontal overflow (wider than the window). The body
 *      has `overflow-x: hidden`, so such content would be cut off rather than
 *      scrollable;
 *   2. every dialog fits inside the window;
 *   3. nothing visible extends outside the card or dialog it sits in, and no
 *      card or dialog that clips its content (overflow hidden/auto) has content
 *      wider than itself (cut off, or a sideways scrollbar inside the card).
 *
 * A "card" is any rounded box with a border or background that is at least
 * 160x80 px (the setup/login cards, settings panels, dashboard tiles), plus
 * anything with `role="dialog"`/`role="alertdialog"`, an open `<dialog>`, or
 * an explicit `data-layout-container` attribute.
 *
 * Things deliberately not reported:
 *   - content inside a scroll area or a `truncate`/`overflow-hidden` element
 *     that is itself inside the card (scrolling and ellipsis are intended);
 *   - `position: fixed` elements (toasts, overlays) against the card they are
 *     declared in, since they are positioned against the window;
 *   - invisible things (display none, visibility hidden, opacity 0, 1px
 *     screen-reader-only text, and the body of a closed `<details>`, which
 *     WebKit still lays out but does not paint).
 *
 * No screenshots or pixel comparison: geometry only, so it needs nothing
 * beyond the embedded WebDriver.
 */

import { readFileSync } from "fs";
import path from "path";

import { FitResult, Viewport, WindowDriver, fitViewport } from "./window-fit";

/** A window size, in CSS pixels of the web view (= Tauri logical inner size). */
export interface WindowSize {
  name: string;
  width: number;
  height: number;
}

/** One layout fault found in the page. */
export interface LayoutFault {
  /** "page-overflow" | "dialog-outside-window" | "outside-container" | "container-overflow" */
  kind: string;
  /** Short CSS-like path of the offending element (or the page). */
  element: string;
  /** Short CSS-like path of the card/dialog it escaped, if any. */
  container?: string;
  /** Up to 60 characters of the element's text, to find it on screen. */
  text?: string;
  /** How many CSS pixels it sticks out on each side (only non-zero sides). */
  overflow: Record<string, number>;
}

/**
 * The default and minimum window sizes, read from tauri.conf.json so the
 * check follows the app config instead of a copy of it. Tauri's
 * `width`/`height` and `minWidth`/`minHeight` are logical inner sizes, which
 * are the web view's CSS viewport. `E2E_TAURI_CONF` may name another copy of
 * the file, for runs where the helpers are copied out of this repo.
 */
export function appWindowSizes(): WindowSize[] {
  const confPath =
    process.env.E2E_TAURI_CONF || path.resolve(__dirname, "../../rust/tauri/tauri.conf.json");
  const conf = JSON.parse(readFileSync(confPath, "utf8"));
  const win = conf?.app?.windows?.[0];
  if (!win?.width || !win?.height || !win?.minWidth || !win?.minHeight) {
    throw new Error(`tauri.conf.json at ${confPath} has no window width/height/minWidth/minHeight`);
  }
  return [
    { name: "default", width: win.width, height: win.height },
    { name: "minimum", width: win.minWidth, height: win.minHeight },
  ];
}

/** Reads the page viewport. */
async function readViewport(): Promise<Viewport> {
  return browser.execute(() => ({
    width: window.innerWidth,
    height: window.innerHeight,
    dpr: window.devicePixelRatio || 1,
  }));
}

/**
 * The embedded WebDriver as a `WindowDriver`. Rects are physical outer
 * sizes; on Xvfb the plugin reports them as 0x0, which `fitViewport`
 * recognises and works around.
 */
const webdriverWindow: WindowDriver = {
  viewport: readViewport,
  async windowRect() {
    const r = await browser.getWindowRect();
    return { width: r.width, height: r.height };
  },
  async setWindowSize(size) {
    await browser.setWindowRect(null, null, size.width, size.height);
  },
  async settle(before) {
    // Wait for the viewport to move, then for it to hold still (some window
    // managers resize in steps). A window that never moves is fine here:
    // fitViewport notices and stops.
    await browser
      .waitUntil(
        async () => {
          const now = await readViewport();
          return now.width !== before.width || now.height !== before.height;
        },
        { timeout: 3000, interval: 100 },
      )
      .catch(() => undefined);
    let last = await readViewport();
    for (let i = 0; i < 10; i++) {
      await browser.pause(100);
      const now = await readViewport();
      if (now.width === last.width && now.height === last.height) return;
      last = now;
    }
  },
};

/**
 * Resize the app window so the web view is `width` x `height` CSS px, or
 * the largest size below that the screen allows. Returns what was reached;
 * throws if the window ends up larger than asked (see `fitViewport`).
 */
export async function setViewportSize(width: number, height: number): Promise<FitResult> {
  return fitViewport(webdriverWindow, { width, height });
}

/**
 * Collect layout faults in the current page. Runs inside the web view, so it
 * must be self-contained (no imports, no closures over Node values).
 */
function collectLayoutFaults(): LayoutFault[] {
  const TOL = 1; // sub-pixel rounding
  const MAX_FAULTS = 25;
  const faults: LayoutFault[] = [];
  const vw = document.documentElement.clientWidth;
  const vh = document.documentElement.clientHeight;

  // Short path like "div.glass.bg-surface > ol" (at most 3 levels, 3 classes each).
  const describe = (el: Element | null): string => {
    const parts: string[] = [];
    let cur: Element | null = el;
    while (cur && parts.length < 3 && cur !== document.body) {
      let part = cur.tagName.toLowerCase();
      if (cur.id) part += `#${cur.id}`;
      const role = cur.getAttribute("role");
      if (role) part += `[role=${role}]`;
      const label = cur.getAttribute("aria-label");
      if (label) part += `[aria-label="${label.slice(0, 30)}"]`;
      const cls = (cur.getAttribute("class") || "").split(/\s+/).filter(Boolean).slice(0, 3);
      if (cls.length) part += "." + cls.join(".");
      parts.unshift(part);
      cur = cur.parentElement;
    }
    return parts.join(" > ");
  };

  const textOf = (el: Element): string =>
    (el.textContent || "").replace(/\s+/g, " ").trim().slice(0, 60);

  const sidesOut = (r: DOMRect, c: DOMRect): Record<string, number> => {
    const out: Record<string, number> = {};
    if (r.left < c.left - TOL) out.left = Math.round(c.left - r.left);
    if (r.right > c.right + TOL) out.right = Math.round(r.right - c.right);
    if (r.top < c.top - TOL) out.top = Math.round(c.top - r.top);
    if (r.bottom > c.bottom + TOL) out.bottom = Math.round(r.bottom - c.bottom);
    return out;
  };

  const isVisible = (el: Element): boolean => {
    const s = getComputedStyle(el);
    if (s.display === "none" || s.visibility === "hidden" || s.visibility === "collapse") return false;
    if (parseFloat(s.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 1 && r.height > 1;
  };

  // False for the hidden body of a closed <details>: WebKit gives that content
  // real boxes (through content-visibility) but never paints it.
  const isPainted = (el: Element): boolean => {
    const closed = el.parentElement?.closest("details:not([open])");
    if (closed && !el.closest("summary")) return false;
    const cv = (el as Element & { checkVisibility?: () => boolean }).checkVisibility;
    return typeof cv !== "function" || cv.call(el);
  };

  // True if the element is painted and no ancestor up to the root is
  // display:none / opacity 0.
  const isRendered = (el: Element): boolean => {
    if (!isPainted(el)) return false;
    for (let cur: Element | null = el; cur; cur = cur.parentElement) {
      const s = getComputedStyle(cur);
      if (s.display === "none" || parseFloat(s.opacity) === 0) return false;
    }
    return true;
  };

  const clips = (el: Element): boolean => {
    const s = getComputedStyle(el);
    return s.overflowX !== "visible" || s.overflowY !== "visible";
  };

  const isContainer = (el: Element): boolean => {
    if (el.hasAttribute("data-layout-container")) return true;
    const role = el.getAttribute("role");
    if (role === "dialog" || role === "alertdialog") return true;
    if (el.tagName === "DIALOG" && (el as HTMLDialogElement).open) return true;
    const s = getComputedStyle(el);
    const radius = parseFloat(s.borderTopLeftRadius) || 0;
    if (radius < 8) return false;
    const hasBorder = (parseFloat(s.borderTopWidth) || 0) > 0;
    const bg = s.backgroundColor;
    const hasBg = !!bg && bg !== "transparent" && !/rgba\([^)]*,\s*0\)$/.test(bg);
    if (!hasBorder && !hasBg) return false;
    const r = el.getBoundingClientRect();
    return r.width >= 160 && r.height >= 80;
  };

  const push = (f: LayoutFault) => {
    if (faults.length < MAX_FAULTS) faults.push(f);
  };

  // 1. Horizontal page overflow.
  const pageWidth = Math.max(document.documentElement.scrollWidth, document.body.scrollWidth);
  if (pageWidth > vw + TOL) {
    push({ kind: "page-overflow", element: "page", overflow: { right: pageWidth - vw } });
  }

  // Nearest card/dialog that `el` is judged against, or null when `el` is
  // inside a scroll/truncate area, a fixed element, or no card at all.
  // Returning the container even when it clips lets rule 3 below report it
  // once via scrollWidth instead of once per child.
  const containerOf = (el: Element): Element | null => {
    for (let cur = el.parentElement; cur && cur !== document.body; cur = cur.parentElement) {
      if (isContainer(cur)) return clips(cur) ? null : cur;
      if (clips(cur)) return null;
      if (getComputedStyle(cur).position === "fixed") return null;
    }
    return null;
  };

  const all = Array.from(document.body.querySelectorAll("*"));
  const containers = all.filter((el) => isVisible(el) && isRendered(el) && isContainer(el));

  // 2. Dialogs must fit in the window.
  for (const c of containers) {
    const role = c.getAttribute("role");
    if (role === "dialog" || role === "alertdialog" || c.tagName === "DIALOG") {
      const out = sidesOut(c.getBoundingClientRect(), new DOMRect(0, 0, vw, vh));
      if (Object.keys(out).length) {
        push({ kind: "dialog-outside-window", element: describe(c), text: textOf(c), overflow: out });
      }
    }
  }

  // 3. Clipping cards/dialogs whose content is wider than they are.
  for (const c of containers) {
    if (clips(c) && c.scrollWidth > c.clientWidth + TOL) {
      push({
        kind: "container-overflow",
        element: describe(c),
        text: textOf(c),
        overflow: { right: c.scrollWidth - c.clientWidth },
      });
    }
  }

  // 4. Visible elements and text sticking out of their card/dialog.
  const reported = new Set<Element>();
  for (const el of all) {
    if (getComputedStyle(el).position === "fixed") continue;
    if (!isVisible(el) || !isPainted(el)) continue;
    const c = containerOf(el);
    if (!c || !isRendered(c)) continue;
    const out = sidesOut(el.getBoundingClientRect(), c.getBoundingClientRect());
    if (Object.keys(out).length) {
      // Report the outermost escaping element only, not each of its children.
      let parentReported = false;
      for (let p = el.parentElement; p && p !== c; p = p.parentElement) {
        if (reported.has(p)) parentReported = true;
      }
      reported.add(el);
      if (!parentReported) {
        push({ kind: "outside-container", element: describe(el), container: describe(c), text: textOf(el), overflow: out });
      }
    }
  }

  // Text that overflows a fixed-width box without growing it.
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const parent = node.parentElement;
    if (!parent || !(node.textContent || "").trim()) continue;
    if (!isVisible(parent) || !isPainted(parent) || reported.has(parent)) continue;
    const c = isContainer(parent) ? (clips(parent) ? null : parent) : containerOf(parent);
    if (!c || !isRendered(c)) continue;
    // Skip text whose own element clips it (truncate / overflow hidden).
    if (parent !== c && clips(parent)) continue;
    const range = document.createRange();
    range.selectNodeContents(node);
    const out = sidesOut(range.getBoundingClientRect(), c.getBoundingClientRect());
    if (Object.keys(out).length) {
      reported.add(parent);
      push({ kind: "outside-container", element: describe(parent) + " (text)", container: describe(c), text: textOf(parent), overflow: out });
    }
  }

  return faults;
}

/** Human-readable list of faults for an assertion message. */
export function formatLayoutFaults(faults: LayoutFault[]): string {
  return faults
    .map((f) => {
      const out = Object.entries(f.overflow).map(([k, v]) => `${k} ${v}px`).join(", ");
      const where = f.container ? ` outside ${f.container}` : "";
      const text = f.text ? ` "${f.text}"` : "";
      return `  - ${f.kind}: ${f.element}${text}${where} (${out})`;
    })
    .join("\n");
}

/** Faults in the page at its current size (no resizing). */
export async function findLayoutFaults(): Promise<LayoutFault[]> {
  return browser.execute(collectLayoutFaults);
}

/**
 * Assert that `screen` lays out cleanly at the default and the minimum window
 * size (see the file comment for what "cleanly" means).
 *
 * Each size is tested at the largest viewport up to it that the screen
 * allows; when that is smaller than the target the size actually tested is
 * logged and named in any failure, rather than failing because the CI screen
 * is small. If two targets end up at the same viewport it is checked once.
 * Afterwards the window goes back to the size it had before the call, even
 * when the check fails, so later steps run at the size they always ran at;
 * a failed restore is reported but never hides the original failure.
 */
export async function assertLayoutFits(screen: string, sizes: WindowSize[] = appWindowSizes()): Promise<void> {
  const problems: string[] = [];
  const tested = new Set<string>();
  const original = await readViewport();
  let failure: unknown = null;
  try {
    for (const size of sizes) {
      const fit = await setViewportSize(size.width, size.height);
      const at = `${fit.actual.width}x${fit.actual.height}`;
      const label = fit.limited
        ? `${size.name} window ${size.width}x${size.height} (tested at ${at}, the largest the screen allows)`
        : `${size.name} window ${at}`;
      if (fit.limited) {
        console.log(`[layout] "${screen}": ${label}`);
      }
      if (tested.has(at)) {
        console.log(`[layout] "${screen}": ${size.name} size already checked at ${at}`);
        continue;
      }
      tested.add(at);
      // Let layout, transitions and resize observers settle.
      await browser.pause(300);
      const faults = await findLayoutFaults();
      if (faults.length) {
        problems.push(`at ${label}:\n${formatLayoutFaults(faults)}`);
      }
    }
  } catch (e) {
    failure = e;
  }
  try {
    await setViewportSize(original.width, original.height);
  } catch (e) {
    if (failure) {
      console.warn(`[layout] could not restore the window to ${original.width}x${original.height}: ${e}`);
    } else {
      failure = e;
    }
  }
  if (failure) {
    throw failure;
  }
  if (problems.length) {
    throw new Error(`Layout faults on "${screen}" ${problems.join("\n")}`);
  }
}
