import { execFile, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import { access } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { createConnection } from 'node:net';
import { homedir, release } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { AsyncLocalStorage } from 'node:async_hooks';
import { fileURLToPath } from 'node:url';
import { RecoveryJournal, receiptName } from './recovery.mjs';
import { PROMPT_FLAG } from './workflow-prompt.mjs';

// Bind requests to this loaded module graph, not the current on-disk Pi label.
const moduleDirectory = path.dirname(fileURLToPath(import.meta.url));
const revision = path.basename(moduleDirectory);
const extensionRevision = path.basename(path.dirname(moduleDirectory)) === 'herdr-orchestration-revisions' && /^[a-f0-9]{64}$/u.test(revision) ? revision : undefined;
// Pi normally clamps unsupported thinking and may fuzzy-resolve model ids.
// A workflow must either launch its saved selection exactly or fail startup.
export function workflowSelectionError(requestedModel, requestedThinking, model, thinking) {
  if (requestedModel && (!model || `${model.provider}/${model.id}` !== requestedModel)) {
    return `Workflow model ${requestedModel} is unavailable on this machine (Pi selected ${model ? `${model.provider}/${model.id}` : 'no model'}). Choose an installed provider/model or configure a startup fallback.`;
  }
  if (requestedThinking && requestedThinking !== thinking) {
    return `Workflow thinking ${requestedThinking} is unavailable for ${requestedModel ?? `${model?.provider}/${model?.id}`} on this machine (Pi supports ${thinking} for this selection). Choose another level or configure a startup fallback.`;
  }
}
const execute = promisify(execFile);
// The first delete may wait for the core to import its legacy document store.
const DELETE_TIMEOUT_MS = 90000;
const wsl = process.platform === 'linux' && /microsoft/i.test(release());
// Keep imports native; Pi's TypeScript loader otherwise caches dependencies on /reload.
export function importFresh(url) { return import(url); }
export async function runJson(command, args, options = {}) {
  const { stdout } = await execute(command, args, { timeout: 15000, maxBuffer: 4 * 1024 * 1024, windowsHide: true, ...options });
  let value;
  try { value = JSON.parse(stdout); }
  catch { throw new Error(`${path.basename(command)} returned a non-JSON result; inspect the running app before retrying a mutation`); }
  if (value?.error) throw new Error(typeof value.error === 'string' ? value.error : JSON.stringify(value.error));
  return value;
}
export async function resolveApp() {
  if (process.env.HERDR_APP_BIN) return process.env.HERDR_APP_BIN;
  if (process.platform === 'win32') return path.join(process.env.LOCALAPPDATA || path.join(homedir(), 'AppData', 'Local'), 'Programs', 'herdr-app', 'herdr-app.exe');
  if (wsl) {
    const absolute = '/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe';
    const powershell = process.env.HERDR_WINDOWS_POWERSHELL || await access(absolute).then(() => absolute, () => 'powershell.exe');
    const { stdout } = await execute(powershell, ['-NoProfile', '-NonInteractive', '-Command', '[Environment]::GetFolderPath("LocalApplicationData")'], { timeout: 10000, windowsHide: true });
    return (await execute('wslpath', ['-u', path.win32.join(stdout.trim(), 'Programs', 'herdr-app', 'herdr-app.exe')], { timeout: 5000 })).stdout.trim();
  }
  return 'herdr-app';
}

// The unframed core API is JSON-RPC over one hc connection. Metadata calls do
// not need framed terminal streams, a local App executable or an SSH tunnel.
// Direct Pi launches do not load a shell profile; include hc's standard install paths.
export function resolveHc({ env = process.env, home = homedir(), platform = process.platform } = {}) {
  if (env.HC_BIN) return env.HC_BIN;
  const paths = platform === 'win32' ? path.win32 : path.posix;
  const name = platform === 'win32' ? 'hc.exe' : 'hc';
  const directories = [...(env.PATH || '').split(platform === 'win32' ? ';' : ':'), paths.join(home, '.local', 'bin'), ...(platform === 'win32' ? [paths.join(env.LOCALAPPDATA || paths.join(home, 'AppData', 'Local'), 'Programs', 'herdr-core')] : [])];
  return directories.filter(Boolean).map(directory => paths.join(directory, name)).find(file => existsSync(file)) || 'hc';
}
export class CoreRpc {
  constructor({ terminalSocket, helloTimeout } = {}) {
    this.next = 0; this.pending = new Map(); this.buffer = ''; this.closed = false;
    const socket = terminalSocket ? createConnection(terminalSocket) : undefined;
    const child = socket ? undefined : spawn(resolveHc(), ['connect'], { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true });
    const output = socket ?? child.stdout;
    this.input = socket ?? child.stdin;
    this.stop = socket ? () => socket.destroy() : () => child.kill();
    const fail = () => {
      if (this.closed) return;
      this.closed = true;
      for (const { reject, timer } of this.pending.values()) { clearTimeout(timer); reject(new Error('Core connection closed; the request effect is unknown. Inspect Herdr before retrying.')); }
      this.pending.clear();
      this.onClosed?.();
    };
    this.fail = fail;
    if (socket) {
      socket.on('error', fail);
      socket.on('close', fail);
      socket.on('end', fail);
    } else {
      child.on('error', fail);
      child.on('close', fail);
      child.stdin.on('error', fail);
      child.stderr.resume();
    }
    output.setEncoding('utf8');
    output.on('data', chunk => {
      this.buffer += chunk;
      if (Buffer.byteLength(this.buffer) > 4 * 1024 * 1024) { this.close(); fail(); return; }
      let newline;
      while ((newline = this.buffer.indexOf('\n')) >= 0) {
        const line = this.buffer.slice(0, newline); this.buffer = this.buffer.slice(newline + 1);
        let reply;
        try { reply = JSON.parse(line); } catch { this.close(); fail(); return; }
        if (reply.method) this.notification?.(reply);
        const pending = this.pending.get(reply.id);
        if (!pending) continue;
        this.pending.delete(reply.id); clearTimeout(pending.timer);
        if (reply.error) pending.reject(Object.assign(new Error(reply.error.message || 'Core request failed'), { code: reply.error.data?.kind ?? reply.error.code }));
        else pending.resolve(reply.result);
      }
    });
    this.ready = this.rawCall('hello', {}, helloTimeout);
    // A caller can release a failed connection without awaiting its handshake.
    this.ready.catch(() => {});
  }
  rawCall(method, params, timeout = 15000) {
    if (this.closed) return Promise.reject(new Error('Core connection is closed; request not sent'));
    const id = this.next++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error('Core request timed out; its effect is unknown. Inspect Herdr before retrying.')); }, timeout);
      this.pending.set(id, { resolve, reject, timer });
      this.input.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }
  async call(method, params, timeout) { await this.ready; return this.rawCall(method, params, timeout); }
  watchDocuments(name) {
    if (this.documentWatch?.name === name && !this.documentWatch.closed()) return this.documentWatch;
    this.documentWatch?.close();
    const connection = new CoreRpc();
    const waiters = new Set();
    const state = { sequence: 0, reset: 0, version: undefined };
    const notify = () => { for (const waiter of waiters) waiter(); };
    connection.onClosed = notify;
    connection.notification = ({ method, params }) => {
      if (method === 'missed') {
        state.reset = ++state.sequence;
        notify();
      }
      if (method === 'event' && params?.type === 'doc' && !params.machine && params.data?.name === name) {
        state.sequence++;
        state.version = params.data.version;
        notify();
      }
    };
    let subscribed = false;
    connection.call('events.subscribe', { docs: [name] }, 2000).then(() => { subscribed = true; }, () => connection.close());
    return this.documentWatch = {
      name, close: () => connection.close(), closed: () => connection.closed,
      active: () => subscribed && !connection.closed,
      cursor: () => state.sequence,
      wait: (cursor, version, ms) => new Promise(resolve => {
        const wake = () => {
          if (state.reset > cursor || (state.sequence > cursor && state.version !== version) || connection.closed) finish();
        };
        const finish = () => { clearTimeout(timer); waiters.delete(wake); resolve(); };
        const timer = setTimeout(finish, ms);
        waiters.add(wake);
        wake();
      }),
    };
  }
  close() {
    this.documentWatch?.close();
    this.fail();
    this.stop();
  }
}

const validRoute = route => route?.version === 1 && typeof route.app === 'string' && route.app && typeof route.epoch === 'string' && route.epoch && /^[a-z0-9][a-z0-9_.-]{0,31}$/.test(route.mailbox);
const document = (value, epoch) => value?.version === 1 && value.epoch === epoch && value.requests && typeof value.requests === 'object' && !Array.isArray(value.requests) ? value : { version: 1, epoch, requests: {} };
const conflict = error => error.code === 'conflict';
// Core documents have a byte limit, not a request-count limit. Leave room
// for App to replace each wire with a compact result/refusal.
const MAILBOX_BYTES = 900000;
const MIN_ENTRY_BYTES = 512;
const RPC_GRACE_MS = 120000;
const encodedBytes = value => Buffer.byteLength(JSON.stringify(value));
function fitsMailbox(value) {
  return encodedBytes(value) + Object.values(value.requests).reduce((reserve, entry) =>
    reserve + (entry.state === 'done' ? 0 : Math.max(0, MIN_ENTRY_BYTES - encodedBytes(entry))), 0) <= MAILBOX_BYTES;
}

function readOnlyRequest(wire) {
  return wire.ls === true
    // A snapshot only writes an inert file. It cannot launch Pi and is not
    // evidence of an admitted agent launch in the recovery journal.
    || ['workflow.get', 'workflow.snapshot', 'machine.list', 'agent.list', 'agent.inspect', 'agent.descendants', 'agent.history', 'agent.parked'].includes(wire.do)
    || (wire.do === 'agent.ownership.rpc' && ['terminal.get', 'terminal.identity', 'doc.get'].includes(wire.args?.method));
}

// Only admission is serialized here. One source's queue never prevents
// another source from submitting, and acknowledgements can free byte space.
const admissions = new Map();
function admit(mailbox, deadline, expired, submit) {
  const prior = admissions.get(mailbox) ?? Promise.resolve();
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(expired()), Math.max(1, deadline - Date.now()));
    const next = prior.then(async () => {
      clearTimeout(timer);
      try {
        if (Date.now() >= deadline) throw expired();
        resolve(await submit());
      } catch (error) { reject(error); }
    }).finally(() => {
      if (admissions.get(mailbox) === next) admissions.delete(mailbox);
    });
    admissions.set(mailbox, next);
  });
}

export async function requestViaMailbox(core, route, identity, wire, { timeout = 15000, pollMs = 250, prepareReceipt, onAdmitted } = {}) {
  if (!validRoute(route)) throw new Error('The initiating Herdr App route is missing or invalid. Update Herdr and reload this Pi.');
  const id = randomUUID(), expires = Date.now() + Math.min(timeout, 120000);
  const expired = () => Object.assign(new Error('The Herdr App could not submit this request before its deadline. This request was not submitted. Wait for the App to respond, then retry.'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'deadline' });
  await admit(route.mailbox, expires, expired, async () => {
    const request = { pid: identity.pid, session: identity.session, expires, state: 'ready', wire, extensionRevision,
      ...(identity.processToken ? { processToken: identity.processToken } : {}) };
    const largestRequest = { ...request, sequence: Number.MAX_SAFE_INTEGER, ...(prepareReceipt ? { receipt: receiptName(id) } : {}) };
    if (!fitsMailbox({ version: 1, epoch: route.epoch, requests: { [id]: largestRequest } })) {
      throw Object.assign(new Error('This Herdr request exceeds the single-document size limit. Shorten its input before retrying.'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'size' });
    }
    const receipt = prepareReceipt ? await prepareReceipt(id) : undefined;
    if (receipt) request.receipt = receipt;
    while (Date.now() < expires) {
      const current = await core.call('doc.get', { name: route.mailbox });
      const value = structuredClone(document(current.value, route.epoch));
      for (const [key, entry] of Object.entries(value.requests)) {
        if (entry.expires + RPC_GRACE_MS < Date.now()) delete value.requests[key];
      }
      value.requests[id] = { ...request, sequence: current.version + 1 };
      if (Date.now() >= expires) break;
      if (fitsMailbox(value)) {
        try {
          await core.call('doc.set', { name: route.mailbox, version: current.version, value });
          return;
        } catch (error) {
          if (!conflict(error)) throw error;
        }
      }
      await delay(Math.max(1, Math.min(pollMs, expires - Date.now())));
    }
    throw expired();
  });
  onAdmitted?.();
  const watch = core.watchDocuments?.(route.mailbox);
  // The cursor closes the gap between fetching a version and waiting for
  // the next document event. The request never waits for subscription setup.
  await core.call('terminal.label', {
    terminal: identity.terminal, labels: { 'herdr.app.request': id },
    ...((await core.ready)?.features?.includes('terminal_label_return_record') ? { return_record: false } : {}),
  });
  let withdrawalConflicts = 0;
  while (true) {
    const watching = watch?.active();
    const cursor = watching ? watch.cursor() : 0;
    const current = await core.call('doc.get', { name: route.mailbox });
    if (current.value?.epoch !== route.epoch) throw new Error('The App restarted or its route changed; this request effect is unknown. Inspect it before retrying.');
    const result = current.value.requests?.[id];
    if (!result) throw new Error('The App request receipt is unavailable; its effect is unknown. Inspect Herdr before retrying.');
    if (result.state === 'done') {
      // Acknowledge only the observed result. Retry explicit CAS conflicts with
      // a fresh document, preserving every other caller's in-flight request.
      // An unknown write is not retried and cannot invalidate this result.
      let snapshot = current;
      for (let attempt = 0; attempt < 8; attempt++) {
        try {
          const value = structuredClone(snapshot.value); delete value.requests[id];
          await core.call('doc.set', { name: route.mailbox, version: snapshot.version, value });
          break;
        } catch (error) {
          if (!conflict(error) || attempt === 7) break;
          try { snapshot = await core.call('doc.get', { name: route.mailbox }); }
          catch { break; }
          if (snapshot.value?.epoch !== route.epoch || snapshot.value.requests?.[id]?.state !== 'done') break;
        }
      }
      if (result.result?.error) {
        const error = new Error(typeof result.result.error === 'string' ? result.result.error : JSON.stringify(result.result.error));
        if (result.result.code === 'HERDR_RECEIPT_REFUSED' && result.result.effect === 'not-applied') Object.assign(error, { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'storage', refusedRequestId: id });
        if (result.result.code === 'HERDR_DEADLINE_BEFORE_DISPATCH' && result.result.effect === 'not-applied') Object.assign(error, { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'deadline', notDispatched: true });
        if (result.result.code === 'HERDR_GUEST_UNDETERMINED' && result.result.effect === 'not-applied') Object.assign(error, { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'refused', refusal: { code: result.result.code, data: result.result.data ?? {} }, notDispatched: true });
        // A park or restore the App refused changed nothing: report it as a refusal with its cause.
        if (typeof result.result.code === 'string' && result.result.code.startsWith('HERDR_PARK_') && result.result.effect === 'not-applied') {
          Object.assign(error, { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'refused', refusal: { code: result.result.code, data: result.result.data ?? {} }, notDispatched: true });
        }
        if (wire.do === 'agent.send' && result.result.code === 'HERDR_WAKE_FAILED' && result.result.effect === 'message-not-sent') Object.assign(error, { code: 'HERDR_WAKE_FAILED', effect: 'message-not-sent' });
        throw error;
      }
      return result.result;
    }
    if (Date.now() >= expires) {
      // Only a confirmed CAS can prove the App did not claim a ready request.
      if (result.state !== 'ready' || withdrawalConflicts >= 8) break;
      const value = structuredClone(current.value);
      delete value.requests[id];
      try { await core.call('doc.set', { name: route.mailbox, version: current.version, value }); }
      catch (error) {
        if (!conflict(error)) throw error;
        withdrawalConflicts++;
        continue;
      }
      throw Object.assign(new Error('The Herdr App did not start this request before its deadline. This request was not run. Wait for the App to respond, then retry.'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'deadline', notDispatched: true });
    }
    if (watching) {
      // Old peers may not forward document events. Re-read eventually even
      // when the event stream is open and quiet.
      await watch.wait(cursor, current.version, Math.max(1, Math.min(2000, expires - Date.now())));
    } else {
      await delay(Math.max(1, Math.min(pollMs, expires - Date.now())));
    }
  }
  throw new Error('The App did not confirm this request before its deadline; its effect is unknown. Inspect Herdr before retrying.');
}
function ownsForeground(terminal, pid) {
  return terminal?.pid === pid || terminal?.foreground?.pid === pid;
}

function isBrokerChild(terminal, pid) {
  return process.platform === 'linux' && pid === process.pid && terminal?.state === 'live' && terminal.keep === true
    && terminal.address === process.env.HC_TERMINAL_ID && terminal.pid === process.ppid
    && String(process.ppid) === process.env.PI_HERDR_RPC_OWNER;
}

// Publication happens before the broker announces its current RPC route.
// The mailbox needs the stronger proof below before it can act for that Pi.
export function ownsTerminal(terminal, pid, rpc = false) {
  return rpc ? isBrokerChild(terminal, pid) : ownsForeground(terminal, pid);
}

function publishedRpcChild(terminal, pid, session) {
  const labels = terminal.labels;
  if (labels?.['herdr.view'] !== 'gui-v2' || labels['herdr.rpc.transition']) return false;
  try {
    const route = JSON.parse(labels['herdr.rpc']);
    const pi = JSON.parse(labels['herdr.pi']);
    return route?.version === 1 && route.owner === terminal.pid && route.pid === pid && route.session === session
      && typeof route.socket === 'string' && /^\/tmp\/pi-rpc-preview-[a-zA-Z0-9]{6}\/s$/.test(route.socket)
      && pi?.version === 1 && pi.inspect === 1 && pi.rpcOwner === terminal.pid && pi.pid === pid && pi.session === session;
  } catch { return false; }
}

export class AppClient {
  /** @param {{ recoveryRoot?: string, coreFactory?: () => CoreRpc, rpc?: boolean }} [options] */
  constructor(bindPlacement, pid, session, options = {}) {
    const { recoveryRoot, coreFactory, rpc = false } = options;
    this.bindPlacement = bindPlacement; this.pid = pid; this.session = session; this.hc = resolveHc();
    this.rpc = rpc;
    this.coreFactory = coreFactory ?? (() => new CoreRpc());
    this.reuseCore = !coreFactory;
    this.tracking = new AsyncLocalStorage();
    this.journal = recoveryRoot ? new RecoveryJournal(recoveryRoot, session) : undefined;
  }
  withCore() {
    if (!this.reuseCore) return this.coreFactory();
    if (!this.core || this.core.closed) this.core = this.coreFactory();
    clearTimeout(this.idleCore);
    this.coreUsers = (this.coreUsers ?? 0) + 1;
    return this.core;
  }
  releaseCore(core) {
    if (!this.reuseCore) { core.close(); return; }
    if (--this.coreUsers === 0) {
      this.idleCore = setTimeout(() => this.close(), 30000);
      this.idleCore.unref();
    }
  }
  close() {
    clearTimeout(this.idleCore);
    this.core?.close();
    this.core = undefined;
  }
  async tracked(operation, toolCallId, run) {
    if (!this.journal) throw new Error('Recovery is unavailable');
    let id;
    try { id = await this.journal.begin(operation, toolCallId); }
    catch (error) { throw Object.assign(new Error(`Cannot record the request before submission: ${error.message}`), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'storage' }); }
    const tracker = { id, operation, admittedMutation: 0 };
    return this.tracking.run(tracker, async () => {
      let result;
      try {
        result = await run();
        await this.journal.complete(id, result);
      } catch (error) {
        const safe = error?.code === 'HERDR_NOT_SUBMITTED' && !tracker.admittedMutation;
        // A completed direct send receipt can confirm that wake failed before
        // delivery; it does not claim that the wake had no lifecycle effect.
        const wakeFailed = operation === 'agent.send' && tracker.admittedMutation === 1 && error?.code === 'HERDR_WAKE_FAILED' && error.effect === 'message-not-sent';
        const failure = { code: wakeFailed ? 'HERDR_WAKE_FAILED' : safe ? 'HERDR_NOT_SUBMITTED' : 'HERDR_OUTCOME_UNKNOWN', effect: wakeFailed ? 'message-not-sent' : safe ? 'not-applied' : 'unknown', ...(safe && error.reason ? { reason: error.reason } : {}), ...(safe && error.refusal ? { refusal: error.refusal } : {}), message: error?.message ?? String(error), requestId: id };
        try {
          await this.journal.fail(id, failure);
          const saved = (await this.journal.list()).find(item => item.id === id);
          if (safe || wakeFailed) failure.revision = saved?.revision;
          else if (saved?.state === 'result') this.journal.created.delete(id);
        } catch (journalError) { failure.message += `; recovery journal update failed: ${journalError.message}`; }
        finally { this.journal.active.delete(id); }
        throw Object.assign(new Error(failure.message), failure);
      }
      try {
        const entry = (await this.journal.list()).find(item => item.id === id);
        if (!entry || entry.state !== 'result') throw new Error('Recorded recovery result is unavailable');
        return { id, revision: entry.revision, result };
      } catch (error) {
        this.journal.created.delete(id);
        throw Object.assign(new Error(`Result was recorded but could not be delivered: ${error.message}`), { code: 'HERDR_OUTCOME_UNKNOWN', effect: 'unknown', requestId: id });
      }
    });
  }
  async resolveReceipts(requests, existingCore) {
    const core = existingCore ?? this.coreFactory();
    try {
      return await Promise.all(requests.map(async request => {
        if (request.refused) return { id: request.id, state: 'done', result: { code: 'HERDR_RECEIPT_REFUSED', effect: 'not-applied', error: 'App refused an unverifiable receipt' } };
        const response = await core.call('doc.get', { name: request.receipt });
        const value = response.value;
        if (!value || value.id !== request.id || value.session !== this.session) return { id: request.id, state: 'unknown' };
        return { id: request.id, state: value.state, ...(value.state === 'done' ? { result: value.result } : {}) };
      }));
    } finally { if (!existingCore) core.close(); }
  }
  async recoveryList() {
    await this.owner();
    let core;
    try { return await this.journal.list(requests => this.resolveReceipts(requests, core ??= this.coreFactory())); }
    finally { core?.close(); }
  }
  async recoveryAck(input) {
    await this.owner();
    await this.journal.ack(input, requests => this.resolveReceipts(requests));
    const requests = await this.journal.cleanupPending();
    if (!requests.length) return { cleanupPending: [] };
    const core = this.coreFactory(), cleanupPending = [];
    try {
      const supportsDelete = (await core.ready)?.methods?.includes('doc.delete');
      for (const request of requests) {
        try {
          const current = await core.call('doc.get', { name: request.receipt });
          if (current.value != null && (current.value.id !== request.id || current.value.session !== this.session)) {
            throw new Error('Receipt identity changed');
          }
          if (supportsDelete && current.version !== 0) {
            await core.call('doc.delete', { name: request.receipt, version: current.version }, DELETE_TIMEOUT_MS);
          } else if (current.value != null) {
            await core.call('doc.set', { name: request.receipt, version: current.version, value: null });
          }
          await this.journal.cleanupComplete(request.id);
        } catch (error) { cleanupPending.push({ id: request.id, error: error.message }); }
      }
    } finally { core.close(); }
    return { cleanupPending };
  }
  async app(args, options = {}, verifiedOwner) {
    const core = this.withCore();
    try {
      const { terminal: owner, processToken } = verifiedOwner ?? await this.requestOwner(core);
      let route;
      try { route = JSON.parse(owner.labels?.['herdr.app'] ?? 'null'); } catch { /* Report an invalid route below. */ }
      if (!validRoute(route)) throw new Error('The initiating Herdr App route is missing or invalid. Update Herdr and reload this Pi.');
      const wire = args[0] === 'ls' ? { ls: true } : { do: args[1], args: JSON.parse(args[2] ?? '{}') };
      if (wire.do === 'agent.ownership.report') {
        // Only a validated route without a current capability permits the
        // old Pi delivery path. A rolled-back App can carry over stale fields.
        if (route.ownershipReports === undefined || route.ownershipEpoch !== route.epoch) return { state: 'unsupported' };
        if (route.ownershipReports !== 1) throw new Error('Unrecognized Herdr ownership report capability; update Herdr.');
      }
      const tracker = this.tracking.getStore();
      const readOnly = readOnlyRequest(wire);
      const capture = tracker && (!readOnly || wire.do === tracker.operation);
      if (capture && route.receipts !== 1) throw Object.assign(new Error('Update Herdr App before using durable recovery.'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'app-version' });
      const prepareReceipt = capture ? async id => {
        const receipt = receiptName(id);
        await this.journal.addRequest(tracker.id, { id, receipt, wire });
        try { await core.call('doc.set', { name: receipt, version: 0, value: { version: 1, id, pid: this.pid, session: this.session, state: 'pending' } }); }
        catch (error) { throw Object.assign(new Error(`Cannot prepare durable App receipt: ${error.message}`), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied', reason: 'storage' }); }
        return receipt;
      } : undefined;
      try {
        return await requestViaMailbox(core, route, { pid: this.pid, session: this.session, terminal: process.env.HC_TERMINAL_ID, processToken }, wire, { ...options, prepareReceipt, onAdmitted: () => { if (tracker && !readOnly) tracker.admittedMutation++; } });
      } catch (error) {
        if (tracker && error?.refusedRequestId) await this.journal.preserveReceipt(tracker.id, error.refusedRequestId);
        if (tracker && !readOnly && (error?.refusedRequestId || error?.notDispatched)) tracker.admittedMutation--;
        throw error;
      }
    } finally { this.releaseCore(core); }
  }
  async command(name, args = {}) {
    const launch = ['space.new', 'tab.new', 'pane.split', 'terminal.open', 'workflow.snapshot'].includes(name);
    // Sending can include a sleeping Pi's wake and startup as well as delivery.
    // Restoring starts a Pi and waits for it to publish its session, like a launch.
    return this.app(['do', name, JSON.stringify(args)], { timeout: launch || name === 'agent.restore' ? 100000 : name === 'agent.send' ? 70000 : name.startsWith('agent.') ? 35000 : 15000 });
  }
  async ownershipReport({ id, target, revision, report }) {
    const input = { id, target, revision, report, claimant: { pid: this.pid, session: this.session } };
    // Watchers may outlive the tracked call that created them. These private
    // reports carry their own stable event IDs rather than a tool receipt.
    return this.tracking.exit(() => this.app(['do', 'agent.ownership.report', JSON.stringify(input)], { timeout: 35000 }));
  }
  async terminal(existingCore, extraFields = []) {
    if (!process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET) throw new Error('Run this Pi in a Herdr App terminal; HC terminal identity is missing');
    const core = existingCore ?? this.withCore();
    try {
      const fields = ['address', 'state', 'pid', 'foreground', 'labels', 'status', ...extraFields];
      return await core.call('terminal.get', {
        terminal: process.env.HC_TERMINAL_ID, caller: process.env.HC_TERMINAL_ID,
        ...((await core.ready)?.features?.includes('terminal_get_fields') ? { fields } : {}),
      });
    } finally {
      if (!existingCore) this.releaseCore(core);
    }
  }
  async localOwner(core, fields = []) {
    const terminal = await this.terminal(core, this.rpc && !fields.includes('keep') ? ['keep', ...fields] : fields);
    if (!ownsTerminal(terminal, this.pid, this.rpc)) throw new Error('This Pi does not own its Herdr terminal');
    return terminal;
  }
  async requestOwner(core) {
    if (!this.rpc) return { terminal: await this.owner(core) };
    const terminal = await this.localOwner(core);
    if (!publishedRpcChild(terminal, this.pid, this.session)) throw new Error('This Pi no longer owns the active GUI v2 session');
    const params = { terminal: terminal.address, pid: this.pid };
    // A holder token identifies this process instance even if the numeric PID
    // is reused. The App checks it again on the initiating terminal's Core.
    const { token } = await core.call('terminal.process', params);
    if (typeof token !== 'string' || !/^[0-9a-f]{32}$/.test(token)
      || (await core.call('terminal.process', { ...params, token })).in_front !== true) {
      throw new Error('Core could not verify the live GUI v2 Pi on its terminal');
    }
    return { terminal, processToken: token };
  }
  async owner(existingCore) {
    if (!this.rpc) return this.localOwner(existingCore);
    const core = existingCore ?? this.withCore();
    try { return (await this.requestOwner(core)).terminal; }
    finally { if (!existingCore) this.releaseCore(core); }
  }
  async context() {
    const core = this.withCore();
    try {
      const owner = await this.requestOwner(core);
      return this.bindPlacement(await this.app(['ls'], {}, owner), owner.terminal, this.pid, this.session);
    } finally { this.releaseCore(core); }
  }
  async publish(label) { return this.writeLabels({ 'herdr.pi': JSON.stringify(label) }, label); }
  async labels(labels) { return this.writeLabels(labels); }
  async writeLabels(labels, pi) {
    const core = this.withCore();
    try {
      const supported = pi && (await core.ready)?.features?.includes('exit_fallback');
      const owner = await this.localOwner(core, supported ? ['keep', 'exit_fallback'] : []);
      // A foreground Pi can replace herdr.pi. Only the kept root (or its
      // verified direct RPC child) can change the identity retained on exit.
      const root = this.rpc ? pi?.rpcOwner : this.pid;
      if (supported && owner.state === 'live' && owner.keep === true && owner.pid === root
        && owner.exit_fallback?.env_policy === 'login' && pi.pid === this.pid && pi.session === this.session) {
        labels['herdr.retained-pi'] = JSON.stringify({ version: 1, pid: root, session: this.session });
      }
      return await core.call('terminal.label', {
        terminal: process.env.HC_TERMINAL_ID, labels,
        ...((await core.ready)?.features?.includes('terminal_label_return_record') ? { return_record: false } : {}),
      });
    } finally { this.releaseCore(core); }
  }
  async workflowSnapshot(profile, machine) { return this.command('workflow.snapshot', { profile, machine }); }
  async ownershipCall(kind, input) {
    const origin = await this.context();
    const core = { call: async (method, params) => {
      const reply = await this.app(['do', 'agent.ownership.rpc', JSON.stringify({ method, params })]);
      if (reply?.failure) throw Object.assign(new Error(reply.failure.message), { code: reply.failure.kind });
      return reply?.value;
    } };
    const url = new URL('./ownership.mjs', import.meta.url);
    url.search = new URL(import.meta.url).search;
    const module = await importFresh(url.href);
    const caller = { terminal: origin.terminal, session: this.session };
    if (kind === 'ownership') return module.ownership(core, { action: input.action, terminal: input.terminal, expected: input.expected, revision: input.revision, caller });
    if (kind === 'locate') return module.helperLocate(core, { terminal: input.terminal, session: input.session, caller });
    return module.teleportOwnership(core, { action: kind, operationId: input.operationId, token: input.token, caller, pid: this.pid });
  }
  async ownership(input) { return this.ownershipCall('ownership', input); }
  async helperLocate(input) { return this.ownershipCall('locate', input); }
  async teleportOwnership(action, input) { return this.ownershipCall(action, input); }
  async inspect(terminal, lines = 40, screen) { return this.command('agent.inspect', { terminal, lines, screen }); }
  // Request a separate space; the App can place helpers without a pane instead.
  // A startup fallback may request a tab in its primary's space.
  async launch(input) {
    const depth = input.depth ? ['--herdr-depth', String(input.depth)] : [];
    const prompt = input.promptRef === undefined ? [] : [`--${PROMPT_FLAG}`, input.promptRef];
    const common = { folder: input.folder, argv: ['pi', '--model', input.model, '--thinking', input.thinking, '--herdr-workflow-model', input.model, '--herdr-workflow-thinking', input.thinking, ...depth, ...prompt, ...(input.guest === true ? ['--herdr-guest'] : [])], task: input.message, focus: false,
      // `askUser: false` asks for a headless helper. The App also marks a helper of a headless caller, whatever this says.
      ...(input.depth ? { helper: 'subagent', ...(typeof input.askUser === 'boolean' ? { askUser: input.askUser } : {}), ...(typeof input.guest === 'boolean' ? { guest: input.guest } : {}) } : {}) };
    if (input.space) {
      const result = await this.command('tab.new', { ...common, space: input.space, name: input.name });
      // A paneless helper has no tab or space, even when requested as a fallback tab.
      return result.tab ? { ...result, space: result.space || input.space } : result;
    }
    const origin = await this.context();
    return this.command('space.new', { ...common, name: input.name, tab: input.name, machine: input.machine ?? origin.machine ?? '' });
  }
  // A replica opens its prepared session copy on the caller's machine.
  // The bridge launches only Pi, never an arbitrary argv.
  async replicate(input = {}) {
    for (const key of ['name', 'session', 'folder', 'model', 'task']) {
      if (typeof input[key] !== 'string' || !input[key].trim()) throw new Error(`agent.replicate needs a non-empty ${key}`);
    }
    const absolute = /^(\/|[A-Za-z]:[\\/]|\\\\)/;
    if (!absolute.test(input.folder)) throw new Error('agent.replicate needs an absolute folder');
    if (!absolute.test(input.session) || !input.session.endsWith('.jsonl')) throw new Error('agent.replicate needs an absolute .jsonl session file');
    if (input.thinking !== undefined && !['off', 'minimal', 'low', 'medium', 'high', 'xhigh'].includes(input.thinking)) throw new Error('agent.replicate got an unknown thinking level');
    if (input.depth !== undefined && !(Number.isSafeInteger(input.depth) && input.depth > 0)) throw new Error('agent.replicate got an invalid depth');
    const origin = await this.context();
    const argv = ['pi', '--session', input.session, '--model', input.model, ...(input.thinking ? ['--thinking', input.thinking] : []),
      ...(input.depth ? ['--herdr-depth', String(input.depth)] : []), '--herdr-guest'];
    return this.command('space.new', { machine: origin.machine ?? '', name: input.name, tab: input.name, folder: input.folder, argv, task: input.task, focus: false, helper: 'replica' });
  }
}
