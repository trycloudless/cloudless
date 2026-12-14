/**
 * Picks the specs a run executes (E2E_SPEC in wdio.conf.ts). Kept out of
 * wdio.conf.ts so it is unit-tested (spec-select.test.ts).
 */

import path from "path";

/**
 * The spec list to run. Without `only`, the default suite. With `only` (a
 * comma-separated list of names, e.g. "backup-progress-views" or "backup"),
 * the groups of the default suite and the opt-in specs whose file name
 * contains one of them; a group runs whole, so specs that need an earlier one
 * in the same session still work.
 */
export function selectSpecs(
  defaults: (string | string[])[],
  optIn: string[],
  only: string | undefined,
): (string | string[])[] {
  if (!only) return defaults;
  const names = only.split(",").map((n) => n.trim()).filter(Boolean);
  const matches = (spec: string) => names.some((n) => path.basename(spec).includes(n));
  const picked = [...defaults, ...optIn].filter((g) => (Array.isArray(g) ? g.some(matches) : matches(g)));
  if (picked.length === 0) throw new Error(`E2E_SPEC=${only} matches no spec`);
  return picked;
}
