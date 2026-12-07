// State of Settings → Account → Linear: the named Linear connections of the chosen Pi's machine, and the flows that add
// and remove one. Everything Linear knows (the connection files, the identity check, the sign-in, what a removal does at
// Linear) stays in the Linear extension's credentials adapter behind the settings service (`account.extensions.*`, see
// docs/settings-service/account-extensions.md in the pierdr repository). This module keeps what the service last said and
// says plainly what did and did not happen. It never keeps a secret: a key or a callback address is read from its field,
// sent, and cleared by the page. No Herdr imports: it runs under `bun test` and in the Settings window.
import { HostError } from "./pi-host.js";

export const LINEAR_EXTENSION = "pi-agent-linear";
export const CONNECTIONS = "connections";
/** The service operations the page calls. */
export const LINEAR_OPERATIONS = [
  "account.extensions.list", "account.extensions.begin", "account.extensions.submit", "account.extensions.cancel", "account.extensions.remove",
];
// A browser sign-in lives 10 minutes in the service; the request that waits for it may take as long.
const SIGN_IN_WAIT_MS = 10 * 60_000 + 20_000;

const METHOD_LABELS = {
  "api-key": "Personal API key",
  "mcp-oauth": "Signed in with Linear",
  "user-oauth": "Signed in with Linear",
  "app-oauth": "Linear app identity",
  "oauth-token": "OAuth token",
};
const STATE_LABELS = {
  connected: { label: "Connected", tone: "good" },
  expired: { label: "Expired", tone: "warn" },
  error: { label: "Needs attention", tone: "error" },
  "signed-out": { label: "Signed out", tone: "dim" },
};
// What a connection can do, in the words of someone who uses Linear through Pi (the service reports these as booleans).
const CAPABILITIES = [
  ["native", "Reads and writes through Linear's API"],
  ["mcp", "Uses Linear's MCP tools"],
  ["storage", "Uploads and downloads files"],
  ["refresh", "Renews its own access"],
  ["revoke", "Can be revoked at Linear"],
];

/** What `account.extensions.list` says about Linear's connections: `ready` with the credential, or why there is none. */
export function connectionsOf(listing) {
  const extension = (listing?.extensions ?? []).find(item => item.id === LINEAR_EXTENSION);
  const credential = extension?.credentials?.find(item => item.id === CONNECTIONS);
  if (!credential) {
    const broken = (listing?.problems ?? []).find(item => /linear/i.test(String(item.package)));
    return broken ? { status: "broken", problem: { code: broken.code, message: broken.message } } : { status: "missing" };
  }
  if (credential.unavailable) return { status: "unavailable", problem: credential.unavailable, credential };
  return { status: "ready", credential };
}

/** One connection as the page shows it. */
export function describeConnection(row) {
  const identity = row.identity;
  const workspace = identity?.workspace;
  const state = STATE_LABELS[row.state] ?? STATE_LABELS.error;
  const capabilities = row.capabilities ?? {};
  return {
    id: row.connectionId,
    name: row.name,
    isDefault: row.default === true,
    state: row.state,
    stateLabel: state.label,
    tone: state.tone,
    person: identity ? [identity.name, identity.email].filter(Boolean).join(" · ") : null,
    workspace: workspace ? (workspace.name && workspace.slug ? `${workspace.name} (${workspace.slug})` : workspace.name ?? workspace.slug ?? null) : null,
    method: METHOD_LABELS[row.method] ?? "Linear connection",
    scopes: Array.isArray(row.scopes) ? row.scopes : [],
    capabilities: CAPABILITIES.map(([key, label]) => ({ key, label, on: capabilities[key] === true })),
    canRevoke: capabilities.revoke === true,
  };
}

/** The second line of a list row: who it is and what it is. */
export function summaryLine(connection) {
  return [connection.person, connection.workspace, connection.method].filter(Boolean).join(" · ");
}

/** What to tell the person when a request failed. Service messages never carry a secret; these add what to do next. */
export function errorText(error, context = "add") {
  const reason = error?.details?.reason;
  switch (error?.code) {
    case "CREDENTIAL_REJECTED":
      if (reason === "denied") return "Linear did not authorize the sign-in. Nothing was saved.";
      if (reason === "expired") return "The sign-in took too long and expired. Nothing was saved; start again.";
      if (reason === "mismatch") return "That address does not belong to this sign-in. Copy the whole address from the browser's address bar, or start again.";
      if (reason === "exchange-failed") return "Linear did not complete the sign-in. Nothing was saved; start again.";
      return "Linear rejected this key. Check that you copied all of it; nothing was saved.";
    case "VALIDATION_UNAVAILABLE": return "Linear could not be reached to check it. Nothing was saved; try again.";
    case "NAME_EXISTS": return "That name is used by a connection, or by a sign-in that is still open (it expires after 10 minutes). Choose another name, or leave it empty.";
    case "STALE_REVISION": return "The connections changed while you were working. The list is up to date now; try again.";
    case "STORE_UNSAFE": return "Linear's connection files on this machine are readable by other users, so nothing was changed. Make the folder private first.";
    case "STORE_INVALID": return "Linear's connection files on this machine cannot be read, so nothing was changed.";
    case "LOCKED": return "Another program is changing the connections. Try again in a moment.";
    case "CANCELLED": return "The sign-in was cancelled.";
    case "CONNECTION_NOT_FOUND": return "That connection no longer exists. The list is up to date now.";
    case "OPERATION_NOT_FOUND": return "This sign-in is no longer open. Start again.";
    case "METHOD_UNAVAILABLE": return context === "remove" ? "This connection cannot be revoked at Linear; it can only be removed here." : "This way of signing in is not available on this machine.";
    case "EXTENSION_UNAVAILABLE": return "Linear's command line is not installed on this machine.";
    case "EXTENSION_NOT_FOUND": return "The Linear extension is not installed on this machine.";
    case "INVALID_VALUE":
      if (error?.details?.fieldId === "callbackUrl") return "Paste the whole address the browser went to after you signed in; it starts with http.";
      if (error?.details?.fieldId === "name") return "That name cannot be used. Use up to 120 characters without line breaks.";
      return "That key cannot be right: it has spaces, line breaks or is empty. Paste it again.";
    case "TIMEOUT": return "The settings service did not answer. Nothing may have been saved; the list shows what is saved now.";
    case "HOST_UNAVAILABLE": case "HOST_CLOSED": return "The settings service stopped. Reopen Settings to start it again.";
    case "PI_NOT_RUNNING": return "That Pi is no longer running. Choose another one.";
    default: return String(error?.message ?? error);
  }
}

// Failures after which the stored connections may have changed (or not): read them again before showing anything.
const REREAD = new Set(["STALE_REVISION", "CONNECTION_NOT_FOUND", "TIMEOUT", "STORE_INVALID", "LOCKED"]);

/** The sentence that follows a removal: what happened at Linear, to the default and to running sessions. */
export function removalNotice(name, result, mode) {
  const parts = [`Removed “${name}” from this machine.`];
  if (mode === "revoke") {
    if (result.remote === "revoked") parts.push("Linear revoked its access.");
    else if (result.remote === "failed") parts.push("Linear refused to revoke the access, so it may still be active. Revoke it in Linear's settings.");
    else parts.push("Linear did not answer, so the access may still be active. Check it in Linear's settings.");
  } else parts.push("Access at Linear is not revoked.");
  if (result.effects?.defaultCleared) parts.push("It was the default for new sessions; there is no default now.");
  if (result.effects?.otherSessionsMayLoseAccess) parts.push("A session that selected it stops working until it selects another connection; none is switched for it.");
  return { tone: mode === "revoke" && result.remote !== "revoked" ? "warn" : "ok", text: parts.join(" ") };
}

export class LinearModel {
  /** @param {{ host: () => ({ client: import("./pi-host.js").HostClient, target: object } | null), changed: () => void, now?: () => number }} options */
  constructor({ host, changed, now = Date.now }) {
    this.host = host;
    this.changed = changed;
    this.now = now;
    this.reset();
    this.generation = 0;
  }

  reset() {
    this.phase = "idle"; // idle | loading | ready | missing | broken | unavailable | failed
    this.problem = null; // { code, message }
    this.credential = null; // the connections slot as the service last said it
    this.flow = null; // null | { kind: "add" | "manage" | "remove", ... }
    this.notice = null; // { tone: "ok" | "warn" | "error", text }
  }

  /** Forget everything about the old host (another Pi was chosen, or the service restarted). */
  forget() {
    this.generation++;
    this.reset();
  }

  get connections() { return (this.credential?.connections ?? []).map(describeConnection); }

  connection(id) { return this.connections.find(item => item.id === id) ?? null; }

  get revision() { return this.credential?.revision; }

  call(op, params, options) {
    const host = this.host();
    if (!host) return Promise.reject(new HostError("HOST_UNAVAILABLE", "The settings service is not running."));
    return host.client.call(op, { target: host.target, ...params }, options);
  }

  // Loading -------------------------------------------------------------------------------------------------------------

  /** Read the connections. `quiet` keeps what is on screen while it reads (after a failure, to resynchronize). */
  async load({ quiet = false } = {}) {
    if (!this.host()) return;
    const generation = this.generation;
    if (!quiet) { this.phase = "loading"; this.problem = null; }
    this.changed();
    try {
      const found = connectionsOf(await this.call("account.extensions.list", {}));
      if (generation !== this.generation) return;
      this.phase = found.status;
      this.problem = found.problem ?? null;
      this.credential = found.credential ?? null;
    } catch (error) {
      if (generation !== this.generation) return;
      this.phase = "failed";
      this.problem = { code: error?.code ?? "INTERNAL", message: errorText(error) };
    }
    this.changed();
  }

  get busy() { return Boolean(this.flow?.busy || this.flow?.pasting); }

  dismissNotice() { this.notice = null; this.changed(); }

  /** Close whatever sheet is open. A sign-in that waits is cancelled at the service first. */
  closeFlow() {
    const flow = this.flow;
    if (!flow || flow.busy) return;
    if (flow.kind === "add" && flow.step === "waiting") this.cancelSignIn(flow);
    this.flow = null;
    this.changed();
  }

  cancelSignIn(flow) {
    if (flow.operationId) this.call("account.extensions.cancel", { operationId: flow.operationId }).catch(() => { /* the operation ends by itself at its expiry */ });
  }

  // Adding --------------------------------------------------------------------------------------------------------------

  openAdd() { this.notice = null; this.flow = { kind: "add", step: "choose", busy: false, error: null }; this.changed(); }

  chooseMethod(method) {
    if (this.flow?.kind !== "add") return;
    this.flow = { kind: "add", step: method === "key" ? "key" : "browser", busy: false, error: null };
    this.changed();
  }

  /** Back to the choice of how to sign in (from the key form or the browser start; not while something runs). */
  backToChoice() {
    if (this.flow?.kind !== "add" || this.flow.busy || this.flow.step === "waiting") return;
    this.openAdd();
  }

  async startOperation(methodId, values) {
    const begun = await this.call("account.extensions.begin", { extensionId: LINEAR_EXTENSION, credentialId: CONNECTIONS, methodId, expectedRevision: this.revision, ...(values ? { values } : {}) });
    return begun;
  }

  /** Add a personal key. Resolves when the service has answered; the flow then holds the error, or is closed. */
  async submitKey({ name, key }) {
    const flow = this.flow;
    if (flow?.kind !== "add" || flow.step !== "key" || flow.busy) return;
    if (!String(key ?? "").trim()) { flow.error = "Paste the key first."; this.changed(); return; }
    flow.busy = true;
    flow.error = null;
    this.changed();
    try {
      const begun = await this.startOperation("personal-key");
      const done = await this.call("account.extensions.submit", { operationId: begun.operationId, values: { key, ...(name?.trim() ? { name: name.trim() } : {}) } });
      if (this.flow === flow) this.added(done);
    } catch (error) {
      await this.failedAdd(flow, error);
    }
  }

  /** Start the browser sign-in. Resolves with the address to open (null when it failed; the flow holds the error). */
  async startBrowser({ name }) {
    const flow = this.flow;
    if (flow?.kind !== "add" || flow.step !== "browser" || flow.busy) return null;
    flow.busy = true;
    flow.error = null;
    this.changed();
    try {
      const begun = await this.startOperation("browser", name?.trim() ? { name: name.trim() } : undefined);
      if (this.flow !== flow) { this.call("account.extensions.cancel", { operationId: begun.operationId }).catch(() => {}); return null; }
      const authorization = begun.authorization;
      const waiting = {
        kind: "add", step: "waiting", busy: false, pasting: false, error: null, operationId: begun.operationId,
        url: authorization.url, automatic: authorization.automatic !== false, startedAt: this.now(), name: name?.trim() || null,
      };
      this.flow = waiting;
      this.changed();
      if (waiting.automatic) this.awaitReturn(waiting);
      return waiting.url;
    } catch (error) {
      await this.failedAdd(flow, error);
      return null;
    }
  }

  /** The submit that answers when the browser returns to the listener on the Pi's machine. */
  awaitReturn(flow) {
    this.call("account.extensions.submit", { operationId: flow.operationId, values: {} }, { timeoutMs: SIGN_IN_WAIT_MS })
      .then(done => { if (this.flow === flow) this.added(done); })
      .catch(error => { if (this.flow === flow && !flow.pasting && error?.code !== "CANCELLED") this.failedAdd(flow, error, true); });
  }

  /** The person pasted the address their browser went to (a browser on another device cannot reach the listener). */
  async pasteCallback(callbackUrl) {
    const flow = this.flow;
    if (flow?.kind !== "add" || flow.step !== "waiting" || flow.pasting) return;
    if (!String(callbackUrl ?? "").trim()) { flow.error = "Paste the address from the browser first."; this.changed(); return; }
    flow.pasting = true;
    flow.error = null;
    this.changed();
    try {
      const done = await this.call("account.extensions.submit", { operationId: flow.operationId, values: { callbackUrl } });
      if (this.flow === flow) this.added(done);
    } catch (error) {
      if (this.flow !== flow) return;
      flow.pasting = false;
      // Without the waiting listener the sign-in is consumed by a failed paste; with it, it goes on waiting.
      if (flow.automatic && error?.code !== "OPERATION_NOT_FOUND") { flow.error = errorText(error, "paste"); this.changed(); }
      else await this.failedAdd(flow, error, true);
    }
  }

  added(done) {
    this.credential = done.credential;
    const row = this.connection(done.connectionId);
    this.flow = null;
    this.notice = { tone: "ok", text: row ? `Added “${row.name}”.${row.person ? ` Signed in as ${row.person}${row.workspace ? ` in ${row.workspace}` : ""}.` : ""}` : "Added the connection." };
    this.changed();
  }

  async failedAdd(flow, error, signedIn = false) {
    if (this.flow !== flow) return;
    const text = errorText(error, "add");
    if (signedIn) {
      // A sign-in that failed has nothing to retry in place: show why, and offer a fresh start.
      this.flow = { kind: "add", step: "failed", method: "browser", busy: false, error: text };
    } else {
      flow.busy = false;
      flow.error = text;
    }
    this.changed();
    if (REREAD.has(error?.code)) await this.load({ quiet: true });
  }

  /** Start over from the failure screen. */
  tryAgain() { this.chooseMethod(this.flow?.method ?? "browser"); }

  // Managing and removing -----------------------------------------------------------------------------------------------

  openManage(id) { if (this.connection(id)) { this.notice = null; this.flow = { kind: "manage", id }; this.changed(); } }

  askRemove(id) {
    const connection = this.connection(id);
    if (!connection) return;
    this.flow = { kind: "remove", id, mode: "forget", busy: false, error: null };
    this.changed();
  }

  setRemoveMode(mode) {
    const flow = this.flow;
    if (flow?.kind !== "remove" || flow.busy) return;
    flow.mode = mode === "revoke" && this.connection(flow.id)?.canRevoke ? "revoke" : "forget";
    this.changed();
  }

  async confirmRemove() {
    const flow = this.flow;
    if (flow?.kind !== "remove" || flow.busy) return;
    const connection = this.connection(flow.id);
    if (!connection) return;
    flow.busy = true;
    flow.error = null;
    this.changed();
    try {
      const result = await this.call("account.extensions.remove", { extensionId: LINEAR_EXTENSION, credentialId: CONNECTIONS, connectionId: flow.id, mode: flow.mode, expectedRevision: this.revision });
      if (this.flow !== flow) return;
      this.credential = result.credential;
      this.flow = null;
      this.notice = removalNotice(connection.name, result, flow.mode);
      this.changed();
    } catch (error) {
      if (this.flow !== flow) return;
      flow.busy = false;
      flow.error = errorText(error, "remove");
      this.changed();
      if (REREAD.has(error?.code)) {
        await this.load({ quiet: true });
        if (this.flow === flow && !this.connection(flow.id)) { this.flow = null; this.notice = { tone: "warn", text: `“${connection.name}” is no longer on this machine.` }; this.changed(); }
      }
    }
  }
}
