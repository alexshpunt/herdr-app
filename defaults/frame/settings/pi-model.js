// State of the "Pi extensions" pages: which Pi is edited, which extensions it offers, and each page's values.
// Everything the extensions know (schemas, defaults, validation, files) stays in the settings service; this module
// only keeps what the service last said and says plainly when a write did not happen. No Herdr imports: it runs
// under `bun test` and in the Settings window.
import { HostClient, HostError } from "./pi-host.js";
import { rowsInScope, sameList, validateSchema } from "./schema.js";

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
    case "HOST_UNAVAILABLE": return "The connection to the settings service was lost. Try again.";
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

/** @param {number | null | undefined} count */
export function projectOverrideCountText(count) {
  return count == null ? "Override count unavailable" : `${count} ${count === 1 ? "override" : "overrides"} found`;
}

/** Discovery only counts overrides the host can clean up. Other settings can remain on disk.
 * @param {{ overrideCount: number | null, error?: string }} entry
 */
export function projectRemovalSummary({ overrideCount: count, error }) {
  if (count == null) return error ?? "Could not count this project's overrides.";
  const known = count === 0 ? "The settings host found no overrides it can remove."
    : count === 1 ? "The settings host will remove 1 override it found."
    : `The settings host will remove ${count} overrides it found.`;
  return `${known} Overrides the host did not find may stay on disk.`;
}

// Failures after which a write may or may not have happened: read the store again before showing anything.
const UNKNOWN_OUTCOME = new Set(["TIMEOUT", "HOST_UNAVAILABLE", "HOST_CLOSED"]);
// Failures that mean the page is out of date.
const REREAD = new Set(["STALE_REVISION", "STORE_INVALID", "LOCKED", "WRITE_FAILED"]);
const RESET_PAGE_OP = "settings.resetPage";
const RELOAD_LEVELS = ["live", "reload", "restart"];

// Colons are not legal in row IDs, so a bulk reset cannot mask a row's pending state or error.
export const PAGE_RESET = ":page";

function scopedRows(page, scope) {
  return page.schema?.sections.flatMap(section => rowsInScope(section, scope)) ?? [];
}

function findRow(page, rowId) {
  for (const section of page.schema?.sections ?? []) {
    const row = section.rows.find(candidate => candidate.id === rowId);
    if (row) return row;
  }
  return null;
}

function resettable(row, entry, scope) {
  if (row.readOnly || entry?.overridden !== true) return false;
  const isDefault = row.type === "list" ? sameList(entry.value, row.default) : entry.value === row.default;
  return scope === "project" || !isDefault;
}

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
    this.relisting = false;
  }

  get machine() { return this.choice?.machine ?? null; }

  /** The Pi target passed to extension settings requests. */
  get target() { return this.choice?.request ?? {}; }

  /** Only additive operations require an explicit advertisement, so older hosts keep their core functionality. */
  supports(op) {
    const ops = this.client?.hello?.ops;
    return Array.isArray(ops) && ops.includes(op);
  }

  /** Browse the host's folders, starting from its home if no path is selected. */
  browseProjects(path) { return this.projectRequest("projects.browse", path === undefined ? {} : { path }); }

  /** The project registry is machine-wide and independent of the selected project target. */
  listProjects() { return this.projectRequest("projects.list", {}); }
  addProject(path) { return this.projectRequest("projects.add", { path }); }
  removeProject(path, expectedRevision) { return this.projectRequest("projects.remove", { path, expectedRevision }); }

  async projectRequest(op, params) {
    if (!this.supports(op)) throw new HostError("UNSUPPORTED_OP", "Update Pierdr on this machine to manage projects.");
    // Issue the request now, on this client. Changing machines closes it rather than replaying the request.
    return this.client.call(op, params);
  }

  /** Start editing a Pi: opens the host on its machine, resolves the target and lists its extensions. */
  async select(choice) {
    this.close();
    this.reset();
    const generation = ++this.generation;
    this.choice = choice;
    this.phase = "connecting";
    this.changed();
    const target = this.target;
    const client = new HostClient(() => this.open(choice.machine), error => {
      if (generation !== this.generation || this.phase !== "ready") return;
      const pendingWrite = [...this.pages.values()].some(page => page.pending.size > 0);
      this.connectionFailed(error, pendingWrite);
      for (const page of this.pages.values()) {
        page.status = "failed";
        page.error = this.error.message;
        page.feedback = null;
      }
      this.changed();
    });
    this.client = client;
    try {
      await client.start();
      if (generation !== this.generation) return;
      const resolved = await client.call("target.resolve", { target });
      if (generation !== this.generation) return;
      this.resolved = resolved.target;
      const listing = await client.call("settings.list", { target });
      if (generation !== this.generation) return;
      if (client.exited) throw client.exited;
      this.extensions = listing.extensions.filter(extension => extension.enabled !== false);
      this.problems = listing.problems ?? [];
      this.phase = "ready";
    } catch (error) {
      if (generation !== this.generation) return;
      this.connectionFailed(error);
      client.close();
    }
    this.changed();
  }

  connectionFailed(error, pendingWrite = false) {
    const code = error?.code ?? "INTERNAL";
    const message = ["HOST_NOT_INSTALLED", "HOST_UNAVAILABLE"].includes(code) ? error.message : errorText(error);
    this.phase = "failed";
    this.error = { code, message: pendingWrite ? `${message} Some changes may not have been saved.` : message, details: error?.details };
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
    const request = this.pageRequest(page);
    this.changed();
    try {
      if (!page.schema) {
        const described = await request.client.call("settings.describe", { target: request.target, extensionId });
        if (!request.current()) return;
        const checked = validateSchema(described.schema);
        if (!checked.ok) throw Object.assign(new Error(`This extension published settings that Herdr cannot draw: ${checked.errors[0]}.`), { code: "SCHEMA_INVALID" });
        page.schema = described.schema;
        page.scope = "global";
      }
      await this.readAll(page, request);
      if (!request.current()) return;
      page.status = "ready";
      page.error = null;
    } catch (error) {
      if (!request.current()) return;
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
      if (generation !== this.generation || this.phase !== "ready") return;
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
      if (generation === this.generation) this.relisting = false;
    }
  }

  /** The scopes a person can pick on this page: only what the extension offers and the target has. */
  scopes(page) {
    const offered = page.schema?.scopes ?? ["global"];
    return offered.filter(scope => scope === "global" || this.resolved?.scopes?.includes(scope));
  }

  projectWritable() { return this.resolved?.projectWritable === true; }

  /** Why the rows of a page cannot be changed now, or null. A project may be untrusted or use an adapter without
   *  declared project stores. The window shows readable rows as plain values and explains the restriction once. */
  locked(page) {
    if (!this.store(page)) {
      return { kind: "unreadable", title: "Could not read these settings", body: "Nothing can be changed here until Reload reads them." };
    }
    if (page.scope === "project" && this.resolved?.projectWritable === false) {
      return { kind: "untrusted", title: "This project is not trusted in Pi", body: "Its settings are shown but cannot be changed here. Trust the project in Pi first." };
    }
    if (page.scope === "project" && this.extensions.find(extension => extension.id === page.id)?.projectWritable === false) {
      return { kind: "project-read-only", title: "Project settings are read-only", body: "This extension does not declare its project settings files, so Herdr cannot change them here." };
    }
    return null;
  }

  /** Bind requests to the page and host that started them. Queued work from a previous selection must not write here. */
  pageRequest(page) {
    const { client, target } = this;
    return {
      client,
      target,
      current: () => this.phase === "ready" && client !== null && client === this.client && page === this.page(page.id),
    };
  }

  async readStores(page, request, scopes) {
    let firstError;
    for (const scope of scopes) {
      if (!request.current()) return;
      try {
        const read = await request.client.call("settings.read", { target: request.target, extensionId: page.id, scope });
        if (!request.current()) return;
        page.stores[scope] = { revision: read.revision, values: read.values };
      } catch (error) {
        firstError ??= error;
      }
    }
    if (firstError) throw firstError;
  }

  async readAll(page, request) {
    await this.readStores(page, request, this.scopes(page));
    if (!request.current()) return;
    // A clean read makes earlier store errors obsolete. An invalid draft still needs editing.
    for (const rowId of Object.keys(page.rowErrors)) {
      if (!page.refused.has(rowId)) this.discardSavedDraft(page, rowId);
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
    if (scope === page.scope || !this.scopes(page).includes(scope)) return;
    page.scope = scope;
    page.feedback = null;
    // A refused value belongs to the scope it was typed in.
    page.drafts = {};
    page.rowErrors = {};
    page.refused.clear();
    this.changed();
  }

  /** The last confirmed change in this page's visible scope, not an optimistic or partial write. */
  writeFeedback(page) {
    const feedback = page?.feedback;
    return feedback && feedback.scope === page.scope && !page.pending.size ? feedback : null;
  }

  /** Save one row. The value stays as it was until the service confirms; a failure is shown at the row. */
  set(page, rowId, value) {
    return this.write(page, rowId, "settings.set", { rowId, value });
  }

  /** Remove the scope's own value of one row, so it falls back to the default (or to the global value). */
  resetRow(page, rowId) {
    return this.write(page, rowId, "settings.reset", { rowId });
  }

  /** Reset every row of one schema section in the page's scope. */
  resetSection(page, sectionId) {
    return this.write(page, `section:${sectionId}`, "settings.resetSection", { sectionId });
  }

  /** Saved values that Reset would remove. A Project override still counts when it equals Global. */
  resettableRows(page) {
    if (this.locked(page)) return [];
    const { values } = this.store(page);
    return scopedRows(page, page.scope).filter(row => resettable(row, values[row.id], page.scope));
  }

  /** Reset the page once, against the saved revision that the person confirmed. */
  async resetPage(page, expectedRevision = this.store(page)?.revision) {
    const request = this.pageRequest(page);
    if (!request.current() || page.pending.has(PAGE_RESET)) return;
    const lock = this.locked(page);
    if (lock) return this.refuseWrite(page, PAGE_RESET, lock.body);
    if (!this.supports(RESET_PAGE_OP)) return this.refuseWrite(page, PAGE_RESET, "Update Pierdr on this machine to reset the extension.");
    if (!this.resettableRows(page).length && expectedRevision === this.store(page).revision) return;
    const { scope } = page;
    return this.enqueueWrite(page, request, PAGE_RESET, async () => {
      let failure;
      try {
        const result = await request.client.call(RESET_PAGE_OP, { target: request.target, extensionId: page.id, scope, expectedRevision });
        if (!request.current()) return;
        this.applyWrite(page, scope, result);
        this.recordResets(page, scope, Object.keys(result.values), result.reload);
        if (page.scope === scope) page.feedback = { kind: "reset-page", scope, label: page.schema.extension.title };
      } catch (error) {
        if (!request.current()) return;
        if (error?.code === "EXTENSION_NOT_FOUND") { this.markGone(page.id); return; }
        failure = error;
        if (error.details?.partial === true) this.recordResets(page, scope, error.details.reset);
      }
      const refreshed = await this.refresh(page, request);
      if (request.current() && page.scope === scope && failure) {
        page.rowErrors[PAGE_RESET] = this.resetError(page, failure, refreshed);
      }
    });
  }

  resetError(page, error, refreshed) {
    let message;
    if (error.details?.partial === true) {
      const completed = this.resetRows(page, error.details.reset);
      const failed = findRow(page, error.details.failedRow);
      const summary = completed.length === 1 ? `Reset: ${completed[0].label}.` : "Some settings were reset.";
      message = failed ? `${summary} Could not reset ${failed.label}.` : `${summary} The reset could not finish.`;
    } else if (!refreshed && error.code === "STALE_REVISION") {
      message = "These settings changed somewhere else, so nothing was reset.";
    } else if (!refreshed && UNKNOWN_OUTCOME.has(error.code)) {
      message = "Could not confirm which settings were reset.";
    } else {
      message = errorText(error);
    }
    return refreshed ? message : `${message} Reload to check the saved values.`;
  }

  resetRows(page, rowIds) {
    return Array.isArray(rowIds) ? rowIds.map(rowId => findRow(page, rowId)).filter(Boolean) : [];
  }

  recordResets(page, scope, rowIds, aggregateReload) {
    for (const row of this.resetRows(page, rowIds)) {
      if (page.scope === scope) this.discardSavedDraft(page, row.id);
      // A partial response names the completed rows but has no reload level. Use their declared levels.
      // A successful response may lower the declared levels when a write did not affect the running Pi.
      const level = Math.min(RELOAD_LEVELS.indexOf(row.reload ?? "live"), RELOAD_LEVELS.indexOf(aggregateReload ?? "restart"));
      this.recordReload(page, scope, row.id, RELOAD_LEVELS[level]);
    }
  }

  write(page, rowId, op, params) {
    const request = this.pageRequest(page);
    if (!request.current() || page.pending.has(PAGE_RESET)) return Promise.resolve();
    const { scope } = page;
    const lock = this.locked(page);
    if (lock) return this.refuseWrite(page, rowId, lock.body);

    const row = findRow(page, rowId);
    if (row?.readOnly) return this.refuseWrite(page, rowId, "This setting is read-only.");
    if (row && !scopedRows(page, scope).includes(row)) return this.refuseWrite(page, rowId, errorText({ code: "SCOPE_UNAVAILABLE" }));

    return this.enqueueWrite(page, request, rowId, async () => {
      try {
        const { revision } = this.store(page, scope);
        const result = await request.client.call(op, { target: request.target, extensionId: page.id, scope, expectedRevision: revision, ...params });
        if (!request.current()) return;
        this.applyWrite(page, scope, result);
        this.recordReload(page, scope, rowId, result.reload);
        if (page.scope === scope) {
          this.discardSavedDraft(page, rowId);
          if (row && op !== "settings.resetSection") page.feedback = { kind: op === "settings.set" ? "set" : "reset-row", scope, label: row.label };
        }
        try {
          await this.readStores(page, request, this.scopes(page).filter(candidate => candidate !== scope));
        } catch {
          // The next page load reads the other scope again.
        }
      } catch (error) {
        if (!request.current()) return;
        // A clean read clears errors from earlier writes, so set this error afterwards.
        if (UNKNOWN_OUTCOME.has(error?.code) || REREAD.has(error?.code)) await this.refresh(page, request, error);
        if (!request.current()) return;
        if (error?.code === "EXTENSION_NOT_FOUND") { this.markGone(page.id); return; }
        if (page.scope !== scope) return;
        page.rowErrors[rowId] = errorText(error);
        if (error?.code === "INVALID_VALUE") page.refused.add(rowId); else page.refused.delete(rowId);
        if (op === "settings.set") page.drafts[rowId] = { value: params.value };
      }
    });
  }

  enqueueWrite(page, request, rowId, write) {
    page.pending.add(rowId);
    delete page.rowErrors[rowId];
    this.changed();
    return this.enqueue(async () => {
      try {
        if (request.current()) {
          page.feedback = null;
          await write();
        }
      } finally {
        page.pending.delete(rowId);
        if (request.client === this.client) this.changed();
      }
    });
  }

  refuseWrite(page, rowId, error) {
    page.feedback = null;
    page.rowErrors[rowId] = error;
    this.changed();
    return Promise.resolve();
  }

  applyWrite(page, scope, result) {
    const { values } = this.store(page, scope);
    page.stores[scope] = { revision: result.revision, values: { ...values, ...result.values } };
  }

  recordReload(page, scope, rowId, level) {
    const key = `${scope}:${rowId}`;
    // A live write can put the row back to what the running Pi already uses.
    if (level && level !== "live") page.reloads.set(key, { level, label: this.writeLabel(page, rowId) });
    else page.reloads.delete(key);
  }

  /** What a write is called in the "apply after reload" line: the row's label, or the section's title. */
  writeLabel(page, rowId) {
    if (rowId.startsWith("section:")) return page.schema.sections.find(section => section.id === rowId.slice(8))?.title ?? rowId;
    return findRow(page, rowId)?.label ?? rowId;
  }

  discardSavedDraft(page, rowId) {
    delete page.drafts[rowId];
    delete page.rowErrors[rowId];
    page.refused.delete(rowId);
  }

  /** The person edited a refused value or pressed Escape: the field shows what is saved again and the error goes. */
  discardDraft(page, rowId) {
    if (!(rowId in page.drafts) && !(rowId in page.rowErrors)) return;
    this.discardSavedDraft(page, rowId);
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

  /** Read the stores again after a bulk reset or failed write so the page shows what is saved. */
  async refresh(page, request, cause) {
    try {
      await this.readAll(page, request);
      if (!request.current()) return false;
      page.status = "ready";
      page.error = null;
      return true;
    } catch (error) {
      if (!request.current()) return false;
      page.status = "stale";
      page.error = errorText(cause ?? error);
      return false;
    }
  }

  /** The effective view of one row in the page's scope, including the Global value of a Global-only row. */
  rowState(page, row) {
    const globalOnly = page.scope === "project" && row.scopes?.includes("global") && !row.scopes.includes("project");
    const scope = globalOnly ? "global" : page.scope;
    const store = this.store(page, scope);
    const entry = store?.values?.[row.id];
    const global = page.stores.global?.values?.[row.id];
    return {
      value: entry ? entry.value : row.default,
      overridden: !globalOnly && entry?.overridden === true,
      origin: entry?.origin ?? "default",
      // The line under the description: what the row falls back to when its own value is removed.
      fallback: scope === "project" ? { label: "Global", value: global ? global.value : row.default } : { label: "Default", value: row.default },
      error: page.rowErrors[row.id] ?? null,
      pending: !globalOnly && (page.pending.has(row.id) || page.pending.has(PAGE_RESET)),
      // What the adapter says about the row beyond its value ("Effective: off. Disabled in Global."), plain text.
      note: typeof entry?.note === "string" && entry.note.trim() !== "" ? entry.note : null,
      // What was typed into the row and refused: shown in the field until it is edited or Escape is pressed.
      draft: page.drafts[row.id],
      locked: globalOnly || this.locked(page) !== null,
      unreadable: !store,
      globalOnly: Boolean(globalOnly),
    };
  }

  anyOverridden(page) {
    return Object.values(this.store(page)?.values ?? {}).some(entry => entry.overridden);
  }
}

export { HostError };
