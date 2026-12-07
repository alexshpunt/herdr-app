// State and wording of Settings → Account → Extension keys: the credentials that extensions keep for themselves (the
// Serper key and the Catbox hash of Web Search, later others), read and changed through the settings service's
// `account.extensions.*` operations. Everything an extension knows (where a key lives, which source wins, what can be
// checked) comes from its credentials adapter; this module keeps what the service last said, builds the words, and
// says plainly when a change did not happen. A secret passes through `submit` and is never stored, logged or shown.
// No Herdr imports: it runs under `bun test` and in the Settings window.

export const KEYS_PAGE = { id: "extensions", title: "Extension keys" };
export const KEYS_OPERATIONS = ["account.extensions.list", "account.extensions.begin", "account.extensions.submit", "account.extensions.remove"];

// Failures after which the change may or may not have been made: read the store again before saying anything.
const UNKNOWN_OUTCOME = new Set(["TIMEOUT", "HOST_UNAVAILABLE", "HOST_CLOSED"]);
// Failures that mean the page's picture of the credential is out of date.
const OUT_OF_DATE = new Set(["STALE_REVISION", "STORE_INVALID", "LOCKED", "WRITE_FAILED"]);

/** What to tell the person when a request failed. Never repeats a secret: the service puts none in an error. */
export function errorText(error, what = "save") {
  const details = error?.details ?? {};
  switch (error?.code) {
    case "INVALID_VALUE":
      if (details.reason === "required") return "Paste a key first.";
      if (details.reason === "format") return "That cannot be a key: it has a space in it. Paste only the key.";
      if (details.reason === "too-long") return "That is too long to be a key.";
      if (details.reason === "control-characters") return "That contains characters that cannot be part of a key.";
      return "That value cannot be used.";
    case "STALE_REVISION": return "This credential changed somewhere else, so nothing was saved. The page now shows what is saved; try again.";
    case "LOCKED": return "Another program is saving this file right now. Try again in a moment.";
    case "WRITE_FAILED": return `The file could not be written, so nothing was ${what === "remove" ? "removed" : "saved"}. The previous key is kept.`;
    case "STORE_INVALID": case "STORE_UNSAFE": return error.message;
    case "CREDENTIAL_REJECTED": return "The service rejected this key. The previous key is kept.";
    case "VALIDATION_UNAVAILABLE": return "The service could not be reached to check this key, so nothing was saved. Try again.";
    case "OPERATION_NOT_FOUND": return "This attempt expired. Try again.";
    case "TIMEOUT": return "The settings service did not answer. The change may or may not be saved; the page shows what is saved now.";
    case "HOST_UNAVAILABLE": case "HOST_CLOSED": return "The settings service stopped. Reopen Settings to start it again.";
    case "METHOD_UNAVAILABLE": return "That is not available for this credential.";
    case "CREDENTIAL_NOT_FOUND": case "EXTENSION_NOT_FOUND": return "That extension is not installed or enabled for this Pi any more.";
    case "EXTENSION_UNAVAILABLE": case "ADAPTER_INCOMPATIBLE": return error.message;
    default: return "The change was not made. Try again; if it keeps failing, reload the extension.";
  }
}

export const unknownOutcome = error => UNKNOWN_OUTCOME.has(error?.code);
export const outOfDate = error => OUT_OF_DATE.has(error?.code) || unknownOutcome(error);

/** Two letters for a credential's marker: the label's first letters, "BS" for "Brave Search", "S" for "Serper". */
export function monogram(label) {
  const words = String(label ?? "").match(/[\p{L}\p{N}]+/gu) ?? [];
  return words.slice(0, 2).map(word => word[0]).join("").toUpperCase() || "?";
}

const present = credential => (credential.state?.sources ?? []).filter(source => source.present);

/** The writable source that holds a removable key, if any. */
export const storedSource = credential => (credential.state?.sources ?? []).find(source => source.writable && source.present) ?? null;

/**
 * What the list says about one credential: `{ kind, label, mask, source }`.
 * kind: "saved" (a key this service can replace or remove is in use), "external" (an environment variable or a project
 * file supplies it), "idle" (a key is saved but nothing uses it), "none", "unavailable".
 */
export function statusOf(credential) {
  if (credential.unavailable) return { kind: "unavailable", label: "Unavailable", mask: null, source: null };
  if (credential.kind === "connections") return connectionsStatus(credential);
  const state = credential.state ?? {};
  const effective = (state.sources ?? []).find(source => source.active);
  if (state.configured && effective) {
    if (effective.writable) {
      return { kind: "saved", label: "Key saved", mask: effective.suffix ? `•••• ${effective.suffix}` : null, source: effective };
    }
    return { kind: "external", label: effective.kind === "environment" ? `From ${effective.label}` : "From the project file", mask: null, source: effective };
  }
  if (present(credential).length > 0) return { kind: "idle", label: "Saved, not in use", mask: null, source: null };
  return { kind: "none", label: "Not connected", mask: null, source: null };
}

/** How a connection that is not "connected" is called in a summary. */
const CONNECTION_STATES = { expired: "Sign-in expired", error: "Needs attention", "signed-out": "Signed out" };

/**
 * The summary of a `connections` credential (Linear's named connections): "Connected" for one working connection, "2
 * connections" for several that all work, "Not connected" for none. kind "connected" only when every connection works;
 * otherwise kind "attention" with `tone` "warn" (expired or signed out) or "error" (a connection in error), and the count
 * of those that need it ("2 connections, 1 needs attention").
 */
export function connectionsStatus(credential) {
  const list = credential.connections ?? [];
  if (list.length === 0) return { kind: "none", label: "Not connected", mask: null, source: null };
  const broken = list.filter(connection => connection.state !== "connected");
  if (broken.length === 0) return { kind: "connected", label: list.length === 1 ? "Connected" : `${list.length} connections`, mask: null, source: null };
  const tone = broken.some(connection => connection.state === "error" || !(connection.state in CONNECTION_STATES)) ? "error" : "warn";
  if (list.length === 1) return { kind: "attention", tone, label: CONNECTION_STATES[list[0].state] ?? "Needs attention", mask: null, source: null };
  const label = `${list.length} connections, ${broken.length} ${broken.length === 1 ? "needs" : "need"} attention`;
  return { kind: "attention", tone, label, working: broken.length < list.length, mask: null, source: null };
}

/** Whether a status counts as connected for the filter and for "Manage" instead of "Connect". */
export const isConnected = status => ["saved", "external", "idle", "connected", "attention"].includes(status.kind);

/** Every credential of every extension as list rows: a key, or Linear's named connections as one row. */
export function rowsOf(extensions) {
  return extensions.flatMap(extension => extension.credentials.map(credential => ({
    key: `${extension.id}:${credential.id}`,
    extensionId: extension.id,
    extensionTitle: extension.title,
    credential,
    status: statusOf(credential),
    note: extension.title,
  })));
}

export const FILTERS = [{ value: "all", label: "All connections" }, { value: "connected", label: "Connected" }, { value: "available", label: "Not connected" }];

/** The rows a search words and a status filter leave. A key supplied from outside still counts as connected. */
export function filterRows(rows, query, filter) {
  const words = String(query ?? "").toLowerCase().trim();
  return rows.filter(row => {
    const connected = row.status.kind === "saved" || row.status.kind === "external" || row.status.kind === "connected" || row.status.working === true;
    if (filter === "connected" && !connected) return false;
    if (filter === "available" && connected) return false;
    return `${row.credential.label} ${row.extensionTitle} ${row.credential.id} ${row.credential.description ?? ""}`.toLowerCase().includes(words);
  });
}

/** The first method that adds a key, which is the only one a "key" credential has. */
export const keyMethod = credential => credential.methods.find(method => method.adds === "replace") ?? credential.methods[0];

/** The environment variable that can supply this credential, for the form's "Environment fallback" line. */
export const environmentName = credential => (credential.state?.sources ?? []).find(source => source.kind === "environment")?.label ?? null;

/** One line per source for the manage sheet: where a key can come from, and whether it is set and in use. */
export function sourceLines(credential, place = "this computer") {
  return (credential.state?.sources ?? []).map(source => {
    const where = source.kind === "environment" ? `${source.label}${source.observedIn === "host-process" ? " (as the settings service sees it)" : ""}`
      : source.kind === "project-file" ? "The project's websearch.json" : "Saved on this machine";
    const bits = [];
    bits.push(source.present ? "Set" : "Not set");
    if (source.active) bits.push("in use");
    if (source.present && !source.writable) bits.push("read-only");
    if (source.suffix && source.present) bits.push(`ends in ${source.suffix}`);
    return { id: source.id, name: source.kind === "file" ? `${source.label}` : where, state: bits.join(" · "), detail: source.detail ?? null, active: source.active === true, set: source.present === true, place };
  });
}

/** What removing a key leaves, from the service's `effects`: shown after it was removed. */
export function removedText(credential, effects) {
  const base = `${credential.label} key removed.`;
  if (effects?.stillConfigured) {
    const names = (effects.remainingSources ?? []).map(id => ({ environment: "an environment variable", "project-file": "the project's file", "global-file": "a saved key" })[id] ?? id);
    return `${base} ${credential.label} is still configured through ${names.length ? names.join(" and ") : "another source"}.`;
  }
  return `${base} ${credential.label} is no longer configured.`;
}

/** What saving a key says: the key never leaves the machine, and "unverified" is not "rejected". */
export function savedText(credential, response) {
  const base = `${credential.label} key ${response.replaced ? "replaced" : "saved"}.`;
  return response.validation?.result === "verified" ? `${base} It was checked and accepted.` : `${base} It is not verified: it cannot be checked without a side effect.`;
}

export class KeysModel {
  /** @param {{ changed: () => void }} options */
  constructor({ changed }) {
    this.changed = changed;
    this.generation = 0;
    this.reset();
  }

  /** Forget everything about the previous host. */
  reset() {
    this.generation++;
    this.phase = "idle"; // idle | loading | ready | failed
    this.error = null;
    this.extensions = [];
    this.problems = [];
    this.flow = null; // the open sheet: { key, step, error, message }
    this.notice = null; // what the last completed change said
    this.pending = false; // a request that changes something is in flight
  }

  rows() { return rowsOf(this.extensions); }
  row(key) { return this.rows().find(row => row.key === key) ?? null; }

  /** Read the credentials from the service. `host` is `{ client, target }` of the chosen Pi. */
  async load(host) {
    const generation = this.generation;
    if (this.phase !== "ready") this.phase = "loading";
    this.changed();
    try {
      const listing = await host.client.call("account.extensions.list", { target: host.target });
      if (generation !== this.generation) return;
      this.extensions = listing.extensions;
      this.problems = listing.problems ?? [];
      this.phase = "ready";
      this.error = null;
    } catch (error) {
      if (generation !== this.generation) return;
      this.phase = this.extensions.length ? "ready" : "failed";
      this.error = { code: error?.code ?? "INTERNAL", message: errorText(error, "load") };
    }
    this.changed();
  }

  open(key) {
    const row = this.row(key);
    if (!row) return;
    this.notice = null;
    this.flow = { key, step: row.status.kind === "saved" || row.status.kind === "external" || row.status.kind === "idle" ? "manage" : "form", error: null };
    this.changed();
  }

  /** Move within the open sheet. */
  to(step) {
    if (!this.flow || this.pending) return;
    this.flow = { ...this.flow, step, error: null };
    this.changed();
  }

  close() {
    if (this.pending) return false; // a change in flight finishes first; its answer decides what is shown
    this.flow = null;
    this.changed();
    return true;
  }

  /**
   * Save a key: begin an operation at the revision the page last read, then submit the value. The service checks the
   * value, writes only after that, and a refused or failed save leaves the previous key as it was.
   * @param host `{ client, target }` @param {Record<string, string>} values field id → value
   * @returns {Promise<{ ok: boolean, error?: object }>}
   */
  async save(host, values) {
    const flow = this.flow;
    const row = flow && this.row(flow.key);
    if (!row || this.pending) return { ok: false };
    const method = keyMethod(row.credential);
    for (const field of method.fields) {
      if (field.required !== false && !String(values[field.id] ?? "").trim()) {
        const error = { code: "INVALID_VALUE", details: { reason: "required" } };
        this.flow = { ...flow, step: "form", error: errorText(error) };
        this.changed();
        return { ok: false, error };
      }
    }
    const generation = this.generation;
    this.pending = true;
    this.flow = { ...flow, step: "saving", error: null };
    this.changed();
    try {
      const begun = await host.client.call("account.extensions.begin", {
        target: host.target, extensionId: row.extensionId, credentialId: row.credential.id, methodId: method.id, expectedRevision: row.credential.revision,
      });
      const done = await host.client.call("account.extensions.submit", { target: host.target, operationId: begun.operationId, values });
      if (generation !== this.generation) return { ok: false };
      this.apply(row.extensionId, done.credential);
      this.pending = false;
      this.flow = null;
      this.notice = { kind: "done", text: savedText(row.credential, done) };
      this.changed();
      return { ok: true };
    } catch (error) {
      if (generation !== this.generation) return { ok: false };
      this.pending = false;
      this.flow = { ...flow, step: "form", error: errorText(error, "save") };
      this.changed();
      if (outOfDate(error)) await this.load(host);
      return { ok: false, error };
    }
  }

  /** Remove the stored key (only the stored one: an environment variable or a project file stays as it is). */
  async remove(host) {
    const flow = this.flow;
    const row = flow && this.row(flow.key);
    if (!row || this.pending) return { ok: false };
    const generation = this.generation;
    this.pending = true;
    this.flow = { ...flow, step: "removing", error: null };
    this.changed();
    try {
      const done = await host.client.call("account.extensions.remove", {
        target: host.target, extensionId: row.extensionId, credentialId: row.credential.id, expectedRevision: row.credential.revision,
      });
      if (generation !== this.generation) return { ok: false };
      this.apply(row.extensionId, done.credential);
      this.pending = false;
      this.flow = null;
      this.notice = { kind: "done", text: removedText(row.credential, done.effects) };
      this.changed();
      return { ok: true };
    } catch (error) {
      if (generation !== this.generation) return { ok: false };
      this.pending = false;
      this.flow = { ...flow, step: "remove", error: errorText(error, "remove") };
      this.changed();
      if (outOfDate(error)) await this.load(host);
      return { ok: false, error };
    }
  }

  /** Replace one credential with the service's fresh view of it. */
  apply(extensionId, credential) {
    this.extensions = this.extensions.map(extension => extension.id !== extensionId ? extension
      : { ...extension, credentials: extension.credentials.map(item => item.id === credential.id ? credential : item) });
  }
}
