// State of Account → Model providers: the provider list, its search and filter, and the one sign-in or sign-out that
// the sheet shows. Pi does everything that matters (listing, signing in, storing and removing credentials); the
// settings service forwards it (docs/settings-service/account-providers.md in the pierdr repository). This module keeps
// what the service last said and says plainly what did not happen.
//
// Secrets: the only place a typed key or authorization code enters is `respond(requestId, value)`. It goes into one
// request and is dropped: it is never stored on the model, in an event, in a message or in a log. No Herdr imports:
// it runs under `bun test` and in the Settings window.
import { HostError } from "./pi-host.js";

export const OPERATIONS = ["account.providers.list", "account.login.start", "account.login.events", "account.login.respond", "account.login.cancel", "account.logout"];

export const FEATURED = ["openai-codex", "anthropic", "github-copilot", "openai"]; // the mockup's "Common providers"
export const FILTERS = [
  { value: "all", label: "All" },
  { value: "connected", label: "Connected" },
  { value: "available", label: "Not connected" },
];

const POLL_WAIT_MS = 20_000; // how long one `account.login.events` call may wait for news (the host allows 25 000)
const POLL_TIMEOUT_MS = 40_000; // the client gives up on a poll after this long
const POLL_RETRY_MS = 1_000; // before asking again after a poll failed in a way that may pass
const DEVICE_GRACE_MS = 3_000; // after a device code's expiry, give the provider this long to say so itself

// Monograms the mockup uses where the first letters read badly.
const MARKS = { openai: "OA", "openai-codex": "CX", openrouter: "OR", "github-copilot": "GH", "llama.cpp": "L", "amazon-bedrock": "AB" };

/** Letters for a provider with no logo: two initials. */
export function monogram(provider) {
  if (MARKS[provider.id]) return MARKS[provider.id];
  const words = String(provider.name ?? provider.id).match(/[\p{L}\p{N}]+/gu) ?? [String(provider.id)];
  return words.slice(0, 2).map(word => word[0]).join("").toUpperCase();
}

const TYPE_LABEL = { oauth: "Sign-in", api_key: "API key" };

/** The line under a provider's name: what its methods are. */
export function methodSummary(provider) {
  const methods = provider.methods ?? [];
  if (methods.length === 0) return "No sign-in method";
  const names = [];
  if (methods.some(method => method.type === "oauth")) names.push("sign-in");
  if (methods.some(method => method.type === "api_key")) names.push("API key");
  const text = names.join(" or ");
  const oauth = methods.find(method => method.type === "oauth");
  return (oauth && methods.length === 1 && oauth.name ? oauth.name : text[0].toUpperCase() + text.slice(1)) + (provider.origin === "extension" ? " · from an extension" : "");
}

/**
 * What a provider's status says, for the row and the manage sheet.
 * `kind`: "none" | "stored-key" | "stored-signin" | "outside" (configured, but not by a credential Herdr can remove)
 */
export function statusView(provider) {
  const status = provider.status ?? { configured: false, source: "none" };
  if (!status.configured) return { kind: "none", label: "Not connected", good: false, unverified: false, note: "No credential is configured for this provider." };
  switch (status.source) {
    case "stored":
      if (status.storedType === "oauth") {
        return { kind: "stored-signin", label: "Connected", good: true, unverified: false,
          note: "Signed in with the provider. Pi keeps this connection on this machine and refreshes it itself." };
      }
      return { kind: "stored-key", label: "Key saved", good: true, unverified: true,
        note: "The API key is stored by Pi on this machine and can't be shown again. Pi doesn't check it with the provider, so it is unverified: it may be wrong or revoked." };
    case "environment":
      return { kind: "outside", label: status.label ? `From ${status.label}` : "From the environment", good: false, unverified: true,
        note: `The key comes from ${status.label ? `the environment variable ${status.label}` : "an environment variable"} of Pi's process. Manage it outside Pi. A stored credential, if you add one, takes priority; removing it brings this one back.` };
    case "runtime":
      return { kind: "outside", label: "From the command line", good: false, unverified: true, note: "A key given when Pi was started provides this credential. It is not stored." };
    case "fallback":
      return { kind: "outside", label: "From Pi's fallback", good: false, unverified: true, note: "Pi's own fallback provides this credential. Manage it outside Pi." };
    case "models_json_key":
      return { kind: "outside", label: "From models.json", good: false, unverified: true, note: "The model configuration (models.json) provides this key. Removing a stored credential leaves models.json unchanged." };
    case "models_json_command":
      return { kind: "outside", label: "From models.json", good: false, unverified: true, note: "A command in the model configuration (models.json) provides this key. Removing a stored credential leaves models.json unchanged." };
    default:
      return { kind: "outside", label: "Configured", good: false, unverified: true, note: "Configured outside Herdr." };
  }
}

/** What to tell the person when a request failed. The service never puts a credential in an error message. */
export function errorText(error) {
  switch (error?.code) {
    case "PI_SDK_UNAVAILABLE": return "Pi was not found on this machine, so its providers can't be listed or signed in to. Install Pi there, then try again.";
    case "LOGIN_IN_PROGRESS": return "A sign-in for this provider is already running (another Settings window or Pi). Wait for it to end, or cancel it there.";
    case "PROVIDER_NOT_FOUND": return "Pi no longer knows this provider. Reload the list.";
    case "AUTH_METHOD_UNSUPPORTED": return "This provider has no such sign-in method.";
    case "OPERATION_NOT_FOUND": return "This sign-in was forgotten by the settings service (it may have been idle too long). Start it again.";
    case "PROMPT_NOT_PENDING": return "That question is no longer waiting for an answer.";
    case "WRITE_FAILED": return "Pi could not change its credential file. Nothing was changed.";
    case "TARGET_NOT_FOUND": return "That agent folder is not on this machine any more. Choose another Pi.";
    case "TIMEOUT": return "The settings service did not answer. The outcome is unknown; reload the list to see what is saved.";
    case "HOST_UNAVAILABLE":
    case "HOST_CLOSED": return "The settings service stopped. Try again.";
    case "UNSUPPORTED_VERSION": return "The settings service and this Herdr App speak different versions. Update Pierdr on that machine.";
    default: return String(error?.message ?? error ?? "The settings service refused the request.");
  }
}

/**
 * What the sheet shows of a sign-in, from the events the host sent. Pure: events and the awaiting list in, a view out.
 * @param {object[]} events @param {{ requestId: string, promptType: string }[]} awaiting
 */
export function deriveView(events, awaiting = []) {
  const view = { authUrl: null, device: null, info: [], progress: null, prompts: [] };
  const prompts = new Map();
  for (const event of events) {
    switch (event.kind) {
      case "auth_url": view.authUrl = { url: event.url, instructions: event.instructions ?? null }; break;
      case "device_code": view.device = event; break;
      case "info": view.info.push({ message: event.message, links: event.links ?? [] }); break;
      case "progress": view.progress = event.message; break;
      case "prompt": prompts.set(event.requestId, event); break;
      case "prompt_closed": prompts.delete(event.requestId); break;
      default:
    }
  }
  view.prompts = awaiting.filter(item => prompts.has(item.requestId)).map(item => prompts.get(item.requestId));
  return view;
}

/** Providers that match the search and the filter, grouped like the mockup: common ones first when nothing narrows. */
export function visibleProviders(providers, { search = "", filter = "all" } = {}) {
  const query = search.toLowerCase().trim();
  const shown = providers.filter(provider => {
    const configured = provider.status?.configured === true;
    if (filter === "connected" && !configured) return false;
    if (filter === "available" && configured) return false;
    return `${provider.name} ${provider.id}`.toLowerCase().includes(query);
  });
  const ranked = shown.toSorted((a, b) => a.name.localeCompare(b.name));
  const total = shown.length;
  if (query || filter !== "all") return { total, groups: ranked.length ? [{ title: "Model providers", providers: ranked }] : [] };
  const featured = FEATURED.map(id => shown.find(provider => provider.id === id)).filter(Boolean);
  const rest = ranked.filter(provider => !FEATURED.includes(provider.id));
  return { total, groups: [
    ...(featured.length ? [{ title: "Common providers", providers: featured }] : []),
    ...(rest.length ? [{ title: featured.length ? "All other providers" : "Model providers", providers: rest }] : []),
  ] };
}

export class ProviderModel {
  /**
   * @param {{ host: () => ({ client: import("./pi-host.js").HostClient, target: object } | null), changed: () => void, now?: () => number }} options
   *   `host` answers with the settings service of the chosen Pi, or null while there is none.
   */
  constructor({ host, changed, now = Date.now }) {
    this.host = host;
    this.changed = changed;
    this.now = now;
    this.resetAll();
  }

  resetAll() {
    this.generation = (this.generation ?? 0) + 1;
    this.status = "idle"; // idle | loading | ready | failed
    this.error = null;
    this.providers = [];
    this.warnings = [];
    this.piVersion = null;
    this.search = "";
    this.filter = "all";
    this.flow = null;
    this.notice = null; // { text, at }: the last thing that happened, shown for a few seconds
    this.client = null;
  }

  /** The Pi or its settings service changed: forget the old one's list and sign-in (the old host cancels its own). */
  hostChanged() {
    this.dropFlow();
    this.resetAll();
    this.changed();
  }

  get visible() { return visibleProviders(this.providers, { search: this.search, filter: this.filter }); }

  provider(id) { return this.providers.find(provider => provider.id === id) ?? null; }

  say(text) { this.notice = { text, at: this.now() }; }

  /** The notice, while it is fresh. */
  currentNotice(limitMs = 6000) {
    return this.notice && this.now() - this.notice.at < limitMs ? this.notice.text : null;
  }

  // The list ---------------------------------------------------------------

  /** Read the providers (again). `refresh` also makes the service re-read Pi's configuration and extensions. */
  async load({ refresh = false } = {}) {
    const host = this.host();
    if (!host) return;
    const generation = this.generation;
    this.client = host.client;
    if (this.status !== "ready") this.status = "loading";
    this.error = null;
    this.changed();
    try {
      const result = await host.client.call("account.providers.list", { target: host.target, refresh });
      if (generation !== this.generation) return;
      this.providers = result.providers ?? [];
      this.warnings = result.warnings ?? [];
      this.piVersion = result.pi?.version ?? null;
      this.status = "ready";
    } catch (error) {
      if (generation !== this.generation) return;
      this.error = { code: error?.code ?? "INTERNAL", text: errorText(error) };
      this.status = this.providers.length ? "ready" : "failed";
      if (this.providers.length) this.say(`Could not refresh the list: ${this.error.text}`);
    }
    this.changed();
  }

  setSearch(text) {
    this.search = text;
    this.changed();
  }

  setFilter(value) {
    this.filter = FILTERS.some(filter => filter.value === value) ? value : "all";
    this.changed();
  }

  // The sheet --------------------------------------------------------------

  /** Open the sheet for a provider: manage it when it has a credential, else choose how to connect. */
  open(providerId, opener = null) {
    const provider = this.provider(providerId);
    if (!provider || this.flow) return;
    const status = statusView(provider);
    const mode = status.kind === "none" ? "connect" : "manage";
    this.flow = { providerId, opener, mode, method: null, error: null, busy: false, operation: null, removing: false };
    if (mode === "connect") this.afterConnectChoice();
    this.changed();
  }

  /** The methods a person can start for a provider. */
  methods(provider) { return provider?.methods ?? []; }

  /** With one usable method, go straight to it; with several, let the person choose. */
  afterConnectChoice() {
    const flow = this.flow;
    const usable = this.methods(this.provider(flow.providerId)).filter(method => method.canLogin);
    flow.mode = usable.length === 1 && this.methods(this.provider(flow.providerId)).length === 1 ? "signin" : "methods";
    if (flow.mode === "signin") this.begin(usable[0]);
  }

  /** From "manage": choose the method for a new credential. */
  change() {
    if (!this.flow) return;
    this.flow.error = null;
    this.afterConnectChoice();
    this.changed();
  }

  /** From "manage": ask whether to remove the stored credential. */
  askRemove() {
    if (!this.flow) return;
    this.flow.mode = "remove";
    this.flow.error = null;
    this.changed();
  }

  /** Back one step: from methods or remove to manage (or close, when nothing was configured). */
  back() {
    const flow = this.flow;
    if (!flow) return;
    const provider = this.provider(flow.providerId);
    if (flow.mode === "signin") this.cancelOperation();
    flow.operation = null;
    flow.error = null;
    flow.mode = provider && statusView(provider).kind !== "none" ? "manage" : "methods";
    this.changed();
  }

  /** Close the sheet. A running sign-in is cancelled; nothing typed is kept. Returns the opener's id for focus. */
  close() {
    const flow = this.flow;
    if (!flow) return null;
    this.dropFlow();
    this.changed();
    return flow.opener;
  }

  dropFlow() {
    const flow = this.flow;
    if (!flow) return;
    this.cancelOperation();
    this.lastOpener = flow.opener ?? null; // the page gives the keyboard back to it when the sheet is gone
    this.flow = null;
  }

  // Signing in -------------------------------------------------------------

  /** Start signing in with one of the provider's methods (`{ type: "oauth" | "api_key", name, canLogin }`). */
  async begin(method) {
    const flow = this.flow;
    const host = this.host();
    if (!flow || !host) return;
    if (!method?.canLogin) return;
    this.cancelOperation();
    flow.mode = "signin";
    flow.method = method;
    flow.error = null;
    flow.operation = { id: null, authType: method.type, state: "starting", events: [], awaiting: [], after: 0, outcome: null, startedAt: this.now(), expired: false };
    this.changed();
    const operation = flow.operation;
    try {
      const started = await host.client.call("account.login.start", { target: host.target, providerId: flow.providerId, authType: method.type });
      if (this.flow !== flow || flow.operation !== operation) {
        // The sheet moved on while the request was in flight: do not leave a sign-in running that nobody sees.
        host.client.call("account.login.cancel", { operationId: started.operationId }).catch(() => {});
        return;
      }
      operation.id = started.operationId;
      operation.state = started.state ?? "running";
    } catch (error) {
      if (this.flow !== flow || flow.operation !== operation) return;
      // Stay on the sign-in step with no operation: the sheet shows the error with "Try again" and "Back".
      flow.operation = null;
      flow.error = errorText(error);
      this.changed();
      return;
    }
    this.changed();
    this.poll(flow, operation, host.client);
  }

  /** Long-poll the host for what the sign-in did, until it ends or the sheet moves on. */
  async poll(flow, operation, client) {
    while (this.flow === flow && flow.operation === operation && operation.state === "running") {
      let snapshot;
      try {
        snapshot = await client.call("account.login.events", { operationId: operation.id, after: operation.after, waitMs: POLL_WAIT_MS }, { timeoutMs: POLL_TIMEOUT_MS });
      } catch (error) {
        if (this.flow !== flow || flow.operation !== operation) return;
        if (error?.code === "TIMEOUT") { await sleep(POLL_RETRY_MS); continue; } // a poll that got no answer says nothing about the sign-in
        operation.state = "failed";
        operation.outcome = { state: "failed", code: "SERVICE", message: errorText(error) };
        this.changed();
        return;
      }
      if (this.flow !== flow || flow.operation !== operation) return;
      operation.events.push(...snapshot.events);
      if (operation.events.length > 400) operation.events.splice(0, operation.events.length - 400);
      operation.after = snapshot.nextSeq;
      operation.awaiting = snapshot.awaiting ?? [];
      operation.state = snapshot.state;
      operation.outcome = snapshot.outcome ?? null;
      this.changed();
    }
    if (this.flow === flow && flow.operation === operation && operation.state === "succeeded") await this.succeeded(flow, operation);
  }

  /** The sign-in worked: show the new status, which Pi (not this window) decided. */
  async succeeded(flow, operation) {
    const name = this.provider(flow.providerId)?.name ?? flow.providerId;
    const warning = operation.outcome?.warning === "MODEL_LIST_NOT_REFRESHED";
    this.dropFlow();
    this.say(`${name}: connected.${warning ? " Pi saved it but could not refresh its own model list; reopen Pi's model picker." : ""}`);
    this.changed();
    await this.load();
  }

  /**
   * Answer a prompt of the running sign-in. `value` is the only place a secret enters; it is sent and dropped.
   * Select prompts pass the option's id.
   */
  async respond(requestId, value) {
    const flow = this.flow;
    const operation = flow?.operation;
    const host = this.host();
    if (!operation?.id || !host) return;
    flow.error = null;
    // The prompt is answered as far as the window is concerned: take it off the screen at once.
    operation.awaiting = operation.awaiting.filter(item => item.requestId !== requestId);
    this.changed();
    try {
      await host.client.call("account.login.respond", { operationId: operation.id, requestId, value });
    } catch (error) {
      if (this.flow !== flow || flow.operation !== operation) return;
      flow.error = errorText(error);
      this.changed();
    }
  }

  /** Cancel the running sign-in, if any; a failure to cancel changes nothing the person can act on. */
  cancelOperation() {
    const flow = this.flow;
    const operation = flow?.operation;
    const host = this.host();
    if (!operation) return;
    const running = operation.state === "running" || operation.state === "starting";
    if (operation.id && running && host) host.client.call("account.login.cancel", { operationId: operation.id }).catch(() => {});
    if (running) {
      operation.state = "cancelled";
      operation.outcome ??= { state: "cancelled", reason: "user" };
    }
  }

  /** The window's timer: a device code that has expired ends the sign-in on this side too. */
  tick() {
    const flow = this.flow;
    const operation = flow?.operation;
    if (!operation || operation.state !== "running") return false;
    const device = deriveView(operation.events, operation.awaiting).device;
    const expiresAt = device?.expiresAt ? Date.parse(device.expiresAt) : NaN;
    if (Number.isFinite(expiresAt) && this.now() > expiresAt + DEVICE_GRACE_MS) {
      this.cancelOperation();
      operation.expired = true;
      this.changed();
      return true;
    }
    return false;
  }

  /** What the sheet shows of the sign-in: "starting", "waiting", "asking", "succeeded", "failed", "cancelled", "expired". */
  phase() {
    const operation = this.flow?.operation;
    if (!operation) return null;
    if (operation.expired) return "expired";
    if (operation.state === "starting") return "starting";
    if (operation.state === "succeeded") return "succeeded";
    if (operation.state === "failed") return "failed";
    if (operation.state === "cancelled") return "cancelled";
    return deriveView(operation.events, operation.awaiting).prompts.length > 0 ? "asking" : "waiting";
  }

  view() {
    const operation = this.flow?.operation;
    return operation ? deriveView(operation.events, operation.awaiting) : null;
  }

  // Signing out ------------------------------------------------------------

  /** Remove the stored credential through Pi. The result says what is left (an environment key may show again). */
  async remove() {
    const flow = this.flow;
    const host = this.host();
    if (!flow || !host || flow.busy) return;
    flow.busy = true;
    flow.error = null;
    this.changed();
    try {
      const result = await host.client.call("account.logout", { target: host.target, providerId: flow.providerId });
      if (this.flow !== flow) return;
      const index = this.providers.findIndex(provider => provider.id === flow.providerId);
      if (index >= 0 && result.provider) this.providers[index] = result.provider;
      const left = result.provider ? statusView(result.provider) : null;
      const name = result.provider?.name ?? flow.providerId;
      this.dropFlow();
      this.say(`${name}: ${result.removed ? "the stored credential was removed" : "there was no stored credential"}${left?.kind === "outside" ? `; ${left.label.toLowerCase()} is used now` : ""}.`
        + `${result.warning === "MODEL_LIST_NOT_REFRESHED" ? " Pi could not refresh its own model list; reopen its model picker." : ""}`);
    } catch (error) {
      if (this.flow !== flow) return;
      flow.busy = false;
      flow.error = errorText(error);
    }
    this.changed();
  }
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

export { HostError };
