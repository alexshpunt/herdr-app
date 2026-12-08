// Client of the Pierdr settings service: a Node program (`pierdr-settings-host`) that runs on the machine that owns
// the Pi and speaks JSON lines on stdio. The contract is docs/settings-service/contract-v1.md in the pierdr repository.
// No Herdr imports, so the logic runs under `bun test` as well as in the Settings window.

export const CONTRACT_VERSION = 1;
const HOST_NOT_INSTALLED = "PIERDR_SETTINGS_HOST_NOT_INSTALLED";
// Where Pierdr installs the host on a machine. A machine may override it with $PIERDR_SETTINGS_HOST.
// Resolve the entry point on the host machine, without requiring a POSIX shell on Windows.
export const HOST_COMMAND = ["node", "-e", [
  "const { resolve, join } = require('node:path');",
  "const file = resolve(process.env.PIERDR_SETTINGS_HOST || join(require('node:os').homedir(), '.pierdr', 'settings-host', 'bin', 'pierdr-settings-host.mjs'));",
  // Inspect the entry point itself: an import can fail because one of its dependencies is missing.
  `if (!require('node:fs').statSync(file, { throwIfNoEntry: false })) { console.error(${JSON.stringify(HOST_NOT_INSTALLED)}); process.exitCode = 1; }`,
  "else import(require('node:url').pathToFileURL(file).href).catch(error => { console.error(error.message); process.exitCode = 1; });",
].join(" ")];
// A request that gets no answer within this many milliseconds has an unknown outcome.
export const REQUEST_TIMEOUT_MS = 20000;

/** An error answered by the host, or one the client makes when the host cannot answer. */
export class HostError extends Error {
  constructor(code, message, { retryable = false, details } = {}) {
    super(message);
    this.name = "HostError";
    this.code = code;
    this.retryable = retryable;
    this.details = details;
  }
}

function missingHost(details) {
  return new HostError("HOST_NOT_INSTALLED", "The Pierdr settings service is not installed on this machine.", { details });
}

function unavailable(answered, details) {
  return new HostError("HOST_UNAVAILABLE", answered ? "The connection to the settings service was lost. Try again." : "The settings service could not start. Try again.",
    { retryable: true, details });
}

/**
 * One host process and the requests in flight to it. `open()` returns a Herdr `Stream`:
 * `{ onLine, onExit, write, kill }`, as `spawnStream` does. `disconnected` receives the first unexpected terminal error.
 */
export class HostClient {
  constructor(open, disconnected = (_error) => {}) {
    this.open = open;
    this.disconnected = disconnected;
    this.stream = null;
    this.nextId = 1;
    this.pending = new Map(); // id -> { resolve, reject, op, at }
    this.exited = null;
    this.answered = false;
    this.hello = null;
  }

  /** Starts the process and negotiates the contract version. Rejects with a HostError that says what is wrong. */
  async start() {
    try {
      this.stream = this.openStream();
      this.stream.onLine(line => this.line(line));
      this.stream.onExit(exit => this.exit(exit));
      this.hello = await this.send("hello", { versions: [CONTRACT_VERSION] });
      if (this.exited) throw this.exited;
    } catch (error) {
      this.close();
      throw error;
    }
    return this.hello;
  }

  openStream() {
    try {
      return this.open();
    } catch (error) {
      const details = { error: String(error?.message ?? error) };
      if (error?.code === "ENOENT" && error?.path === HOST_COMMAND[0]) throw missingHost(details);
      throw unavailable(false, details);
    }
  }

  /** Sends one request and resolves with its result; rejects with a HostError. `timeoutMs` lets a request that
   *  waits on purpose (`account.login.events` long-polls) outlive the default limit. */
  call(op, params, { timeoutMs } = {}) {
    return this.send(op, params, timeoutMs);
  }

  send(op, params, timeoutMs) {
    if (this.exited) return Promise.reject(this.exited);
    const id = this.nextId++;
    const request = { v: CONTRACT_VERSION, id, op, params };
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, op, at: Date.now(), limit: timeoutMs });
      try {
        this.stream.write(JSON.stringify(request));
      } catch (error) {
        const detail = String(error?.message ?? error);
        // The Core can close stdin before its startup failure arrives through onExit.
        if (!this.answered && detail === "this stream has ended") return;
        if (this.disconnect(unavailable(this.answered, { error: detail }))) this.kill();
      }
    });
  }

  line(text) {
    let message;
    try { message = JSON.parse(text); } catch { return; } // not ours: a stray line is not an answer
    const entry = this.pending.get(message?.id);
    if (!entry) return;
    this.pending.delete(message.id);
    this.answered = true;
    if (message.ok === true) entry.resolve(message.result);
    else {
      const error = message.error ?? {};
      entry.reject(new HostError(typeof error.code === "string" ? error.code : "INTERNAL", typeof error.message === "string" ? error.message : "The settings service refused the request.",
        { retryable: error.retryable === true, details: error.details }));
    }
  }

  exit(report) {
    if (this.exited) return;
    const { code, error } = report ?? {};
    const stderr = String(report?.stderr ?? "").trim();
    const details = { code, error: error ?? null, stderr: stderr.slice(-400) };
    // A shell-backed Core can report that it never found Node. Do not treat 127 or arbitrary stderr as proof.
    const nodeMissing = code === 127 && /(?:^|: )node: (?:command )?not found\r?$/m.test(stderr);
    const entryMissing = code === 1 && stderr.split(/\r?\n/).at(-1) === HOST_NOT_INSTALLED;
    this.disconnect(!this.answered && (entryMissing || nodeMissing) ? missingHost(details) : unavailable(this.answered, details));
  }

  disconnect(error) {
    if (!this.finish(error)) return false;
    this.disconnected(error);
    return true;
  }

  finish(error) {
    if (this.exited) return false;
    this.exited = error;
    for (const entry of this.pending.values()) entry.reject(error);
    this.pending.clear();
    return true;
  }

  /** Rejects every request older than `limit` ms; their outcome is unknown. Call from the window's timer. */
  sweep(now = Date.now(), limit = REQUEST_TIMEOUT_MS) {
    for (const [id, entry] of this.pending) {
      if (now - entry.at < (entry.limit ?? limit)) continue;
      this.pending.delete(id);
      entry.reject(new HostError("TIMEOUT", "The settings service did not answer; the outcome is unknown.", { retryable: true, details: { op: entry.op } }));
    }
  }

  get busy() { return this.pending.size > 0; }

  close() {
    if (this.finish(new HostError("HOST_CLOSED", "The settings service was closed."))) this.kill();
  }

  kill() {
    try { this.stream?.kill(); } catch { /* already ended */ }
  }
}
