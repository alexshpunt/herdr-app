// The rules of Settings → Account that need no window: which section names belong to it, which of its pages a settings
// service can serve, and which state the frame shows for the service (no Pi chosen yet, connecting, failed, too old,
// ready). No Herdr imports: it runs under `bun test` and in the Settings window.

export const ACCOUNT_SECTION = "account";
export const accountSection = id => `${ACCOUNT_SECTION}:${id}`;
export const isAccountSection = section => section === ACCOUNT_SECTION || String(section).startsWith(`${ACCOUNT_SECTION}:`);

/** The page a section names (`account:models` → "models"), or null for the bare "account". */
export const pageOfSection = section => (String(section).startsWith(`${ACCOUNT_SECTION}:`) ? String(section).slice(ACCOUNT_SECTION.length + 1) : null);

/**
 * What an Account page declares about itself (see account.js for the class a page is):
 * @typedef {object} AccountPageInfo
 * @property {string} id the page's name in section names: `account:<id>`
 * @property {string} title the tab's label
 * @property {string[]} [requires] the settings service operations the page calls; the page is offered only when the
 *   service lists all of them in `hello.ops`
 */

/** The operations of `page` that the service does not list. `hello` is the service's answer to `hello`. */
export function missingOperations(page, hello) {
  const ops = Array.isArray(hello?.ops) ? hello.ops : [];
  return (page.requires ?? []).filter(op => !ops.includes(op));
}

/**
 * The page to show for a section: the one it names; for the bare "account" the page shown last, else the first.
 * Only pages in `ids` count. Returns null when there is none.
 * @param {string[]} ids @param {string} section @param {string | null} [last]
 */
export function resolvePage(ids, section, last = null) {
  const named = pageOfSection(section);
  if (named !== null) return ids.includes(named) ? named : (ids[0] ?? null);
  return ids.includes(last) ? last : (ids[0] ?? null);
}

/**
 * What the frame shows for the settings service of the chosen Pi.
 * @param {{ choice: unknown, phase: string, client?: { exited?: unknown, hello?: unknown } | null }} model the Pi settings model
 * @returns {"no-target" | "connecting" | "failed" | "stopped" | "ready"}
 */
export function frameState(model) {
  if (!model?.choice) return "no-target";
  if (model.phase === "connecting" || model.phase === "idle") return "connecting";
  if (model.phase === "failed") return "failed";
  if (!model.client || model.client.exited) return "stopped";
  return "ready";
}

/** The pages the tab strip offers for a service that said `hello`: those whose operations it lists. */
export function offeredPages(pages, hello) {
  return pages.filter(page => missingOperations(page, hello).length === 0);
}
