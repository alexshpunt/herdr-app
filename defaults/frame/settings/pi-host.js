// Client of the Pierdr settings service: a Node program (`pierdr-settings-host`) that runs on the machine that owns
// the Pi and speaks JSON lines on stdio. The contract is docs/settings-service/contract-v1.md in the pierdr repository.
// No Herdr imports, so the logic runs under `bun test` as well as in the Settings window.

export const CONTRACT_VERSION = 1;
// Where Pierdr installs the host on a machine. A machine may override it with $PIERDR_SETTINGS_HOST.
// Resolve the entry point on the host machine, without requiring a POSIX shell on Windows.
export const HOST_COMMAND = ["node", "-e", [
  "const { resolve, join } = require('node:path');",
  "const file = resolve(process.env.PIERDR_SETTINGS_HOST || join(process.env.HOME || require('node:os').homedir(), '.pierdr', 'settings-host', 'bin', 'pierdr-settings-host.mjs'));",
  "import(require('node:url').pathToFileURL(file).href).catch(error => { console.error(error.message); process.exitCode = 1; });",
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

/**
 * One host process and the requests in flight to it. `open()` returns a Herdr `Stream`:
 * `{ onLine, onExit, write, kill }`, as `spawnStream` does.
 */
export class HostClient {
  constructor(open) {
    this.open = open;
    this.stream = null;
    this.nextId = 1;
    this.pending = new Map(); // id -> { resolve, reject, op, at }
    this.exited = null;
    this.hello = null;
  }

  /** Starts the process and negotiates the contract version. Rejects with a HostError that says what is wrong. */
  async start() {
    this.stream = this.open();
    this.stream.onLine(line => this.line(line));
    this.stream.onExit(exit => this.exit(exit));
    try {
      this.hello = await this.send("hello", { versions: [CONTRACT_VERSION] });
    } catch (error) {
      this.close();
      throw error;
    }
    return this.hello;
  }

  /** Sends one request and resolves with its result; rejects with a HostError. `timeoutMs` lets a request that
   *  waits on purpose (`account.login.events` long-polls) outlive the default limit. */
  call(op, params, { timeoutMs } = {}) {
    return this.send(op, params, timeoutMs);
  }

  send(op, params, timeoutMs) {
    if (this.exited) return Promise.reject(this.exitedError());
    const id = this.nextId++;
    const request = { v: CONTRACT_VERSION, id, op, params };
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, op, at: Date.now(), written: false, limit: timeoutMs });
      try {
        this.stream.write(JSON.stringify(request));
        this.pending.get(id).written = true;
      } catch (error) {
        this.pending.delete(id);
        reject(new HostError("HOST_UNAVAILABLE", `The settings service could not be written to: ${String(error?.message ?? error)}`));
      }
    });
  }

  line(text) {
    let message;
    try { message = JSON.parse(text); } catch { return; } // not ours: a stray line is not an answer
    const entry = this.pending.get(message?.id);
    if (!entry) return;
    this.pending.delete(message.id);
    if (message.ok === true) entry.resolve(message.result);
    else {
      const error = message.error ?? {};
      entry.reject(new HostError(typeof error.code === "string" ? error.code : "INTERNAL", typeof error.message === "string" ? error.message : "The settings service refused the request.",
        { retryable: error.retryable === true, details: error.details }));
    }
  }

  exit(exit) {
    this.exited = exit ?? { code: null, stderr: "", killed: false };
    const error = this.exitedError();
    for (const entry of this.pending.values()) entry.reject(error);
    this.pending.clear();
  }

  exitedError() {
    const exit = this.exited;
    if (exit.killed) return new HostError("HOST_CLOSED", "The settings service was closed.");
    // `node` or the host file missing: the shell says so on stderr and exits 127 or 1 before any answer.
    // A program that could not even start (`exit.error`, no exit code, nothing ever answered) is missing too: a machine
    // without `sh` or `node` reports it that way.
    const neverStarted = Boolean(exit.error) && (exit.code == null) && !this.hello;
    const missing = exit.code === 127 || neverStarted || /not found|No such file|Cannot find module/i.test(exit.stderr ?? "");
    return new HostError(missing ? "HOST_NOT_INSTALLED" : "HOST_UNAVAILABLE",
      missing ? "The Pierdr settings service is not installed on this machine." : `The settings service stopped${exit.error ? `: ${exit.error}` : ""}.`,
      { details: { stderr: String(exit.stderr ?? "").slice(-400), code: exit.code, error: exit.error ?? null } });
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
    this.exited ??= { code: null, signal: null, stderr: "", killed: true };
    for (const entry of this.pending.values()) entry.reject(new HostError("HOST_CLOSED", "The settings service was closed."));
    this.pending.clear();
    try { this.stream?.kill(); } catch { /* already ended */ }
  }
}
