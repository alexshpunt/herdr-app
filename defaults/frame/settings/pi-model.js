// State of the "Pi extensions" pages: which Pi is edited, which extensions it offers, and each page's values.
// Everything the extensions know (schemas, defaults, validation, files) stays in the settings service; this module
// only keeps what the service last said and says plainly when a write did not happen. No Herdr imports: it runs
// under `bun test` and in the Settings window.
import { HostClient, HostError } from "./pi-host.js";
import { validateSchema } from "./schema.js";

// The schema rules moved to schema.js, which every source shares; the old names stay importable from here.
export { fitsSegmented, describeValue } from "./schema.js";

/**
 * What the shared schema renderer (schema-controls.js) asks of a source of settings pages: the Pi settings service
 * (`PiSettingsModel`) and the mods that declare settings (`ModSettingsModel`) both are one. A `page` is the source's
 * own object for one schema; the renderer only passes it back.
 *
 * @typedef {object} SettingsSource
 * @property {(page: object) => string[]} scopes the scopes a person can pick on the page (`["global"]` for most)
 * @property {(page: object, row: object) => { value: unknown, overridden: boolean, origin: string,
 *   fallback: { label: string, value: unknown }, error: string | null, pending: boolean }} rowState
 *   `pending` is optional: a synchronous source is never pending
 * @property {(page: object, rowId: string, value: unknown) => unknown} set may return a promise or nothing
 * @property {(page: object, rowId: string) => unknown} resetRow removes the page's own value of one row
 * @property {(page: object, sectionId: string) => unknown} resetSection
 * @property {(page: object) => boolean} anyOverridden
 * @property {(page: object, scope?: string) => { revision: string, values: object } | undefined} store
 * @property {(page: object, scope: string) => void} setScope
 */

/** What to tell the person when a request failed. The service never puts a setting value in an error message. */
export function errorText(error) {
  switch (error?.code) {
    case "STALE_REVISION": return "These settings changed somewhere else, so your change was not saved. The page now shows what is saved; try again.";
    case "LOCKED": return "Another program is saving these settings right now. Try again in a moment.";
    case "WRITE_FAILED": return "The settings file could not be written. The previous value is kept.";
    case "TARGET_UNTRUSTED": return "This project is not trusted in Pi, so its settings cannot be changed here.";
    case "SCOPE_UNAVAILABLE": return "This setting does not exist in that scope.";
    case "TIMEOUT": return "The settings service did not answer. The change may or may not be saved; the page shows what is saved now.";
    case "HOST_UNAVAILABLE": return "The settings service stopped. Reopen Settings to start it again.";
    case "PI_NOT_RUNNING": return "That Pi is no longer running. Choose another one.";
    case "TARGET_NOT_FOUND": return "That folder is not on this machine any more. Choose another one.";
    case "TARGET_AMBIGUOUS": return "That Pi did not say which settings folder it uses. Choose its machine and project instead.";
    case "UNSUPPORTED_VERSION": return "The settings service and this Herdr App speak different versions. Update Pierdr on that machine.";
    case "EXTENSION_NOT_FOUND": return "This extension is not installed or enabled for this Pi any more.";
    // The adapter's own reason, which never contains the value; a list names the item it refused.
    case "INVALID_VALUE": {
      const index = error.details?.index;
      // Adapters that already name the item ("item 1 is not …") are shown as they are.
      const named = /\bitem \d+\b/i.test(String(error.message));
      return `${Number.isInteger(index) && !named ? `Item ${index + 1}: ` : ""}${error.message}`;
    }
    default: return String(error?.message ?? error);
  }
}

// Failures after which a write may or may not have happened: read the store again before showing anything.
const UNKNOWN_OUTCOME = new Set(["TIMEOUT", "HOST_UNAVAILABLE", "HOST_CLOSED"]);
// Failures that mean the page is out of date.
const REREAD = new Set(["STALE_REVISION", "STORE_INVALID", "LOCKED", "WRITE_FAILED"]);

export class PiSettingsModel {
  /** @param {{ open: (machine: string | null) => import("./pi-host.js").HostClient["stream"], changed: () => void, now?: () => number }} options */
  constructor({ open, changed }) {
    this.open = open;
    this.changed = changed;
    this.reset();
    this.generation = 0;
  }

  reset() {
    this.client = null;
    this.choice = null; // the picker entry being edited
    this.phase = "idle"; // idle | connecting | ready | failed
    this.error = null; // { code, message } of the failed phase
    this.resolved = null; // target.resolve result
    this.extensions = []; // settings.list: extensions that publish settings
    this.problems = [];
    this.pages = new Map(); // extension id -> page
    this.chain = Promise.resolve();
  }

  get machine() { return this.choice?.machine ?? null; }

  /** The `target` of every request. */
  get target() { return this.choice?.request ?? {}; }

  /** Start editing a Pi: opens the host on its machine, resolves the target and lists its extensions. */
  async select(choice) {
    this.close();
    this.reset();
    const generation = ++this.generation;
    this.choice = choice;
    this.phase = "connecting";
    this.changed();
    const client = new HostClient(() => this.open(choice.machine));
    this.client = client;
    try {
      await client.start();
      const resolved = await client.call("target.resolve", { target: this.target });
      if (generation !== this.generation) return;
      this.resolved = resolved.target;
      const listing = await client.call("settings.list", { target: this.target });
      if (generation !== this.generation) return;
      this.extensions = listing.extensions.filter(extension => extension.enabled !== false);
      this.problems = listing.problems ?? [];
      this.phase = "ready";
    } catch (error) {
      if (generation !== this.generation) return;
      this.phase = "failed";
      this.error = { code: error?.code ?? "INTERNAL", message: error?.code === "HOST_NOT_INSTALLED" ? error.message : errorText(error), details: error?.details };
      client.close();
    }
    this.changed();
  }

  close() {
    this.generation++;
    this.client?.close();
    this.client = null;
  }

  sweep() { this.client?.sweep(); }

  page(extensionId) { return this.pages.get(extensionId); }

  /** Load (or load again) one extension's schema and values. Safe to call whenever the page is shown. */
  async load(extensionId) {
    if (this.phase !== "ready") return;
    let page = this.pages.get(extensionId);
    const fresh = !page;
    if (fresh) {
      // `source` and `key` are what the shared renderer reads: who answers for the page, and its name among all sources.
      // `drafts`: what was typed into a row the service refused, kept until the person edits it or presses Escape.
      // `reloads`: rows (or sections) a write changed that only take effect after a reload or restart of Pi.
      page = { id: extensionId, key: `pi:${extensionId}`, source: this, status: "loading", error: null, schema: null, scope: "global", stores: {}, rowErrors: {}, drafts: {}, refused: new Set(), pending: new Set(), reloads: new Map() };
      this.pages.set(extensionId, page);
    }
    this.changed();
    const generation = this.generation;
    try {
      if (!page.schema) {
        const described = await this.client.call("settings.describe", { target: this.target, extensionId });
        if (generation !== this.generation) return;
        const checked = validateSchema(described.schema);
        if (!checked.ok) throw Object.assign(new Error(`This extension published settings that Herdr cannot draw: ${checked.errors[0]}.`), { code: "SCHEMA_INVALID" });
        page.schema = described.schema;
        page.scope = "global";
      }
      await this.readAll(page);
      if (generation !== this.generation) return;
      page.status = "ready";
      page.error = null;
    } catch (error) {
      if (generation !== this.generation) return;
      if (error?.code === "EXTENSION_NOT_FOUND") { this.markGone(extensionId); this.changed(); return; }
      page.status = page.schema ? "stale" : "failed";
      page.error = errorText(error);
    }
    this.changed();
  }

  /** The service says the extension is not installed or enabled for this Pi any more: it leaves the list (so the
   *  navigation drops it), and its page says so instead of offering controls that cannot work. */
  markGone(extensionId) {
    this.extensions = this.extensions.filter(extension => extension.id !== extensionId);
    this.pages.delete(extensionId);
  }

  /** List the extensions again (the page list and the problems), as the window is looked at: a package installed or
   *  broken since Settings opened shows up without reopening. Quiet when nothing changed or the service is busy. */
  async relist() {
    if (this.phase !== "ready" || this.relisting || !this.client || this.client.exited) return;
    this.relisting = true;
    const generation = this.generation;
    try {
      const listing = await this.client.call("settings.list", { target: this.target });
      if (generation !== this.generation) return;
      const extensions = listing.extensions.filter(extension => extension.enabled !== false);
      const problems = listing.problems ?? [];
      if (JSON.stringify([extensions, problems]) !== JSON.stringify([this.extensions, this.problems])) {
        this.extensions = extensions;
        this.problems = problems;
        this.changed();
      }
    } catch {
      // The next look tries again; a listing that fails keeps what the page shows.
    } finally {
      this.relisting = false;
    }
  }

  /** The scopes a person can pick on this page: only what the extension offers and the target has. */
  scopes(page) {
    const offered = page.schema?.scopes ?? ["global"];
    return offered.filter(scope => scope === "global" || this.resolved?.scopes?.includes(scope));
  }

  projectWritable() { return this.resolved?.projectWritable === true; }

  /** Why the rows of a page cannot be changed now, or null. `unreadable`: no read of this scope ever worked, so
   *  there is nothing to change against. `untrusted`: the project is not trusted in Pi, so its settings may be read
   *  but never written. The window shows the rows as plain values and says why once, instead of failing after a click. */
  locked(page) {
    if (!this.store(page)) {
      return { kind: "unreadable", title: "Could not read these settings", body: "Nothing can be changed here until Reload reads them." };
    }
    if (page.scope === "project" && this.resolved?.projectWritable === false) {
      return { kind: "untrusted", title: "This project is not trusted in Pi", body: "Its settings are shown but cannot be changed here. Trust the project in Pi first." };
    }
    return null;
  }

  async readAll(page) {
    for (const scope of this.scopes(page)) {
      const read = await this.client.call("settings.read", { target: this.target, extensionId: page.id, scope });
      page.stores[scope] = { revision: read.revision, values: read.values };
    }
    // The stores read fine, so what earlier failures said about them is out of date. A value the extension refused is
    // still refused: its error and the typed text stay until the person edits it.
    for (const rowId of Object.keys(page.rowErrors)) {
      if (page.refused.has(rowId)) continue;
      delete page.rowErrors[rowId];
      delete page.drafts[rowId];
    }
  }

  /** After a write in one scope, read the others: their effective values may follow it (a global change shows through
   *  a project that has no value of its own). A scope that cannot be read keeps what it showed. */
  async readOthers(page, written) {
    for (const scope of this.scopes(page)) {
      if (scope === written) continue;
      try {
        const read = await this.client.call("settings.read", { target: this.target, extensionId: page.id, scope });
        page.stores[scope] = { revision: read.revision, values: read.values };
      } catch {
        // The next page load reads it again.
      }
    }
  }

  store(page, scope = page.scope) { return page.stores[scope]; }

  /** Run writes one after another: each one needs the revision the previous one produced. */
  enqueue(task) {
    const run = this.chain.then(task, task);
    this.chain = run.catch(() => {});
    return run;
  }

  setScope(page, scope) {
    if (!this.scopes(page).includes(scope)) return;
    page.scope = scope;
    // A refused value belongs to the scope it was typed in.
    page.drafts = {};
    page.rowErrors = {};
    page.refused.clear();
    this.changed();
  }

  /** Save one row. The value stays as it was until the service confirms; a failure is shown at the row. */
  set(page, rowId, value) {
    return this.write(page, rowId, "settings.set", { rowId, value });
  }

  /** Remove the scope's own value of one row, so it falls back to the default (or to the global value). */
  resetRow(page, rowId) {
    return this.write(page, rowId, "settings.reset", { rowId });
  }

  /** Reset every row of one schema section in the page's scope; the service does it in one step or says it did not. */
  resetSection(page, sectionId) {
    return this.write(page, `section:${sectionId}`, "settings.resetSection", { sectionId });
  }

  write(page, rowId, op, params) {
    const scope = page.scope;
    // A page that cannot be written says so at the row; nothing is sent.
    const lock = this.locked(page);
    if (lock) {
      page.rowErrors[rowId] = lock.body;
      this.changed();
      return Promise.resolve();
    }
    page.pending.add(rowId);
    delete page.rowErrors[rowId];
    this.changed();
    return this.enqueue(async () => {
      const generation = this.generation;
      try {
        const store = page.stores[scope];
        const result = await this.client.call(op, { target: this.target, extensionId: page.id, scope, expectedRevision: store.revision, ...params });
        if (generation !== this.generation) return;
        page.stores[scope] = { revision: result.revision, values: { ...store.values, ...result.values } };
        delete page.drafts[rowId];
        page.refused.delete(rowId);
        await this.readOthers(page, scope);
        // The service reports the level this write needs; an adapter may report "live" for a change that put the row
        // back to what the running Pi has, which ends that row's wait.
        if (result.reload && result.reload !== "live") page.reloads.set(rowId, { level: result.reload, label: this.writeLabel(page, rowId) });
        else page.reloads.delete(rowId);
      } catch (error) {
        if (generation !== this.generation) return;
        // Read again first: a read that works clears the errors of earlier failures, and this one is set after it.
        if (UNKNOWN_OUTCOME.has(error?.code) || REREAD.has(error?.code)) await this.refresh(page, error);
        if (generation !== this.generation) return;
        if (error?.code === "EXTENSION_NOT_FOUND") { this.markGone(page.id); return; }
        if (page.scope === scope) {
          page.rowErrors[rowId] = errorText(error);
          // A value the extension refused stays until it is edited; any other failure is about the state of the store
          // and ends with the next read that works.
          if (error?.code === "INVALID_VALUE") page.refused.add(rowId); else page.refused.delete(rowId);
          // What was typed stays in the field beside the reason, so it can be fixed instead of typed again.
          if (op === "settings.set") page.drafts[rowId] = { value: params.value };
        }
      } finally {
        page.pending.delete(rowId);
        this.changed();
      }
    });
  }

  /** What a write is called in the "apply after reload" line: the row's label, or the section's title. */
  writeLabel(page, rowId) {
    if (rowId.startsWith("section:")) return page.schema.sections.find(section => section.id === rowId.slice(8))?.title ?? rowId;
    for (const section of page.schema.sections) {
      const row = section.rows.find(candidate => candidate.id === rowId);
      if (row) return row.label;
    }
    return rowId;
  }

  /** The person edited a refused value or pressed Escape: the field shows what is saved again and the error goes. */
  discardDraft(page, rowId) {
    if (!(rowId in page.drafts) && !(rowId in page.rowErrors)) return;
    delete page.drafts[rowId];
    delete page.rowErrors[rowId];
    page.refused.delete(rowId);
    this.changed();
  }

  /** The rows of a page that still wait for a reload or restart of Pi, as one sentence (null when none). */
  reloadNotice(page) {
    const waiting = [...page.reloads.values()];
    const say = (items, text) => {
      const labels = [...new Set(items.map(item => item.label))];
      const shown = labels.length > 3 ? [...labels.slice(0, 3), `${labels.length - 3} more`] : labels;
      return labels.length ? `${text}: ${shown.join(", ")}.` : null;
    };
    return [say(waiting.filter(item => item.level === "restart"), "Restart Pi to apply"),
      say(waiting.filter(item => item.level !== "restart"), "Reload Pi (/reload) to apply")].filter(Boolean).join(" ") || null;
  }

  /** Read the stores again after a failure so the page shows what is really saved. */
  async refresh(page, cause) {
    if (!this.client || this.client.exited) return;
    try { await this.readAll(page); page.status = "ready"; }
    catch (error) { page.status = "stale"; page.error = errorText(cause ?? error); }
  }

  /** The effective view of one row in the page's scope. */
  rowState(page, row) {
    const store = this.store(page);
    const entry = store?.values?.[row.id];
    const global = page.stores.global?.values?.[row.id];
    return {
      value: entry ? entry.value : row.default,
      overridden: entry?.overridden === true,
      origin: entry?.origin ?? "default",
      // The line under the description: what the row falls back to when its own value is removed.
      fallback: page.scope === "project" ? { label: "Global", value: global ? global.value : row.default } : { label: "Default", value: row.default },
      error: page.rowErrors[row.id] ?? null,
      pending: page.pending.has(row.id),
      // What the adapter says about the row beyond its value ("Effective: off. Disabled in Global."), plain text.
      note: typeof entry?.note === "string" && entry.note.trim() !== "" ? entry.note : null,
      // What was typed into the row and refused: shown in the field until it is edited or Escape is pressed.
      draft: page.drafts[row.id],
      // The row cannot be changed now (see `locked`); `unreadable`: its value was never read, so none is shown.
      locked: this.locked(page) !== null,
      unreadable: !store,
    };
  }

  anyOverridden(page) {
    return Object.values(this.store(page)?.values ?? {}).some(entry => entry.overridden);
  }
}

export { HostError };
