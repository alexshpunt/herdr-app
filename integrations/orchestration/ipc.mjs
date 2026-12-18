// Local Pi IPC, following the Herdr Plannotator pipe transport. Messages reach
// Pi's API, never terminal input which could otherwise race into a shell.
import net from 'node:net';
import { validateHistoryParams } from './inspect.mjs';
import { randomBytes } from 'node:crypto';
import { chmod, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { STARTUP_IDLE_MS, sampleLinuxProcess, supervisePiHandoff } from './pi-watchdog.mjs';

export const MESSAGE_LIMIT = 256 * 1024;
const timeout = 10000;
const handoffStages = new Set(['owner', 'readiness', 'fence-prepare', 'stereo-stage', 'fence-commit', 'cleanup', 'shutdown']);

const localTerminal = address => typeof address === 'string' && /^(?:[^/\s]+\/)?t[A-Za-z0-9]+$/u.test(address)
  ? address.slice(address.lastIndexOf('/') + 1) : undefined;
const nonempty = value => typeof value === 'string' && !!value.trim();
const identity = value => !!localTerminal(value?.terminal) && nonempty(value?.session);

export function matchesOwnershipRecipient(event, address, terminal, session) {
  return !!terminal && localTerminal(address) === terminal && event?.recipient?.terminal === address && event.recipient.session === session;
}

function validOwnershipEvent(event) {
  if (event?.version !== 1) return false;
  if (event.kind === 'probe') return true;
  const target = event.target;
  // A launch that failed before publishing a Pi has a terminal but no Pi
  // identity. App's report gate verifies this case before forwarding it.
  const unstarted = event.kind === 'report' && event.revision === 0 && target?.session == null && target?.pid == null;
  if (!nonempty(event.id) || !(identity(target) || (unstarted && localTerminal(target?.terminal))) || !localTerminal(target?.root)
      || !Number.isSafeInteger(event.revision) || event.revision < 0
      || (target.pid != null && (!Number.isSafeInteger(target.pid) || target.pid < 1))) return false;
  if (['gain', 'loss', 'moved'].includes(event.kind)) {
    const newOwner = identity(event.newOwner) || (event.kind !== 'gain' && event.newOwner === null);
    return nonempty(event.requestId) && newOwner && (event.oldOwner === null || identity(event.oldOwner));
  }
  if (event.kind === 'baseline') return true;
  return event.kind === 'report' && nonempty(event.report?.customType) && typeof event.report.content === 'string'
    && typeof event.report.wake === 'boolean' && event.report.details && typeof event.report.details === 'object' && !Array.isArray(event.report.details);
}

export const isOwnershipReply = reply => ['ready', 'observed', 'persisted', 'queued', 'deferred', 'refused'].includes(reply?.state);

/** @typedef {{kind: string, newOwner?: {terminal: string, session: string} | null, report?: {wake: boolean}}} OwnershipEvent */
/** @typedef {(event: OwnershipEvent) => Promise<(cancelled: () => boolean) => unknown>} PrepareOwnership */
export async function startAgentIpc({ pid, session, terminal = '', validate, submit, submitFollowUp = /** @type {((message: string) => void) | undefined} */ (undefined), inspect, history, validateRename, rename, handoff, paneSwitch = /** @type {((proof: string, generation: string | undefined, cancelled: () => boolean) => Promise<any>) | undefined} */ (undefined), handoffRefusalCode = /** @type {(error: unknown) => string | undefined} */ (() => undefined), prepareOwnership = /** @type {PrepareOwnership | undefined} */ (undefined), report = (_error) => {} }) {
  const token = randomBytes(32).toString('hex');
  const directory = process.platform === 'win32' ? undefined : await mkdtemp(path.join(tmpdir(), 'herdr-agent-'));
  const socket = directory ? path.join(directory, 'agent.sock') : `\\\\.\\pipe\\herdr-agent-${pid}-${token}`;
  const clients = new Set(), ledger = new Map();
  let stopped = false;
  const server = net.createServer(client => {
    clients.add(client); client.on('close', () => clients.delete(client));
    client.on('error', () => {});
    client.setTimeout(timeout, () => client.destroy()); client.setEncoding('utf8');
    let input = '', processing = false;
    client.on('data', async chunk => {
      if (processing) return;
      input += chunk;
      if (Buffer.byteLength(input) > MESSAGE_LIMIT) { client.destroy(); return; }
      const newline = input.indexOf('\n');
      if (newline === -1) return;
      processing = true; client.pause();
      const send = result => { if (!client.destroyed) client.end(`${JSON.stringify(result)}\n`, () => client.destroy()); };
      let request;
      try { request = JSON.parse(input.slice(0, newline)); }
      catch { send({ error: 'Invalid Pi message request' }); return; }
      if (request?.token !== token || request.pid !== pid || request.session !== session) {
        send({ error: 'The Pi message identity changed; inspect the agent again' }); return;
      }
      if (request.op === 'ownership-event') {
        // Resume reads so that the server observes a disconnect during Core validation.
        client.resume();
        const { address, deadline, event } = request;
        const cancelled = () => stopped || client.destroyed || client.readableEnded || Date.now() >= deadline;
        const refused = reason => send({ state: 'refused', reason });
        if (!prepareOwnership || !matchesOwnershipRecipient(event, address, terminal, session) || !validOwnershipEvent(event)) {
          refused('The ownership recipient or event is invalid');
          return;
        }
        if (!Number.isSafeInteger(deadline) || cancelled()) {
          refused('The ownership event deadline expired');
          return;
        }
        let finish;
        try { finish = await prepareOwnership(event); }
        catch { refused('Core could not verify the live ownership recipient'); return; }
        if (cancelled()) { refused('The ownership event expired before delivery'); return; }
        try {
          // No await after the fence. The receiver decides whether anything was
          // persisted; a queue admission is not a durable delivery receipt.
          const reply = finish(cancelled);
          if (!isOwnershipReply(reply)) throw new Error('Invalid ownership event reply');
          send(reply);
        } catch { send({ error: 'Pi did not confirm the ownership event' }); }
        return;
      }
      if (request.op !== undefined) { send({ error: 'Unsupported Pi request operation' }); return; }
      if (request.action === 'pane-switch-causes') {
        client.resume();
        const cancelled = () => stopped || client.destroyed || client.readableEnded;
        try {
          const result = await paneSwitch?.(request.proof, request.generation, cancelled);
          send({ outcome: 'pane-switch-causes', ...(result ?? {}) });
        } catch { send({ outcome: 'pane-switch-causes' }); }
        return;
      }
      if (request.action === 'pane-rpc') {
        if (request.handoffLiveness === 1) client.setTimeout(0);
        // Keep reading EOF even while the message handler is running. Additional
        // bytes are ignored by the processing guard above.
        client.resume();
        if (!handoff || stopped) {
          send(request.resultVersion === 3 ? { outcome: 'refused', code: 'unavailable' } : { error: 'Pi handoff is unavailable; reload Pi' });
          return;
        }
        let handoffStage;
        try {
          const attempt = typeof request.attemptId === 'string' && /^[a-z0-9-]{1,64}$/.test(request.attemptId) ? request.attemptId : undefined;
          await handoff(() => stopped || client.destroyed || client.readableEnded, attempt, stage => {
            handoffStage = handoffStages.has(stage) ? stage : undefined;
          });
          send({ outcome: 'switching' });
        } catch (error) {
          if (request.resultVersion === 3) {
            const code = handoffRefusalCode(error);
            send(code ? { outcome: 'refused', code } : { outcome: 'unknown', stage: 'handoff', reasonCode: 'internal', ...(handoffStage && { handoffStage }) });
          } else {
            send({ error: error instanceof Error ? error.message : String(error) });
          }
        }
        return;
      }
      if (request.action === 'rename') {
        const name = typeof request.name === 'string' ? request.name.trim() : '';
        if (!name || name.length > 256 || /[\p{Cc}\u2028\u2029]/u.test(name)) {
          send({ error: 'Use a single-line Pi session name of at most 256 characters' });
          return;
        }
        try {
          if (!rename || !validateRename || stopped) throw new Error('Pi rename is unavailable; reload this Pi');
          await validateRename();
          if (stopped) throw new Error('The Pi session changed during rename; reopen Rename');
          // Do not defer the mutation past the last owner/session/deadline check.
          if (!Number.isSafeInteger(request.deadline) || Date.now() >= request.deadline) throw new Error('The rename deadline expired; the session was not renamed');
          send({ outcome: 'renamed', name: rename(name) });
        } catch (error) { send({ error: error instanceof Error ? error.message : String(error) }); }
        return;
      }
      if (request.action === 'inspect' || request.action === 'history') {
        try {
          const readingHistory = request.action === 'history';
          const read = readingHistory ? history : inspect;
          if (!read || stopped) throw new Error('Pi inspection is unavailable; reload Pi');
          const result = await (readingHistory ? read(validateHistoryParams(request)) : read({ assignment: request.assignment === true }));
          if (stopped) throw new Error('Pi reloaded during inspection; inspect again');
          send(readingHistory ? { outcome: 'history', ...result } : { outcome: 'inspected', snapshot: result });
        } catch (error) { send({ error: error instanceof Error ? error.message : String(error) }); }
        return;
      }
      const followUp = request.action === 'rpc-send';
      if (request.action !== undefined && !followUp) { send({ error: 'Unsupported Pi request action' }); return; }
      const submitMessage = followUp ? submitFollowUp : submit;
      if (!submitMessage) { send({ error: 'GUI v2 messaging is unavailable; reload this Pi with the updated Herdr integration' }); return; }
      if (typeof request.id !== 'string' || !request.id || request.id.length > 128 || typeof request.message !== 'string' || !request.message.trim()) {
        send({ error: 'A message request needs an ID and non-empty text' }); return;
      }
      if ((followUp || request.deadline !== undefined) && !Number.isFinite(request.deadline)) {
        send({ error: 'Invalid message deadline; no message was submitted' }); return;
      }
      for (const [id, entry] of ledger) if (entry.done && entry.expires < Date.now()) ledger.delete(id);
      let entry = ledger.get(request.id);
      if (entry && (entry.message !== request.message || entry.followUp !== followUp)) { send({ error: 'This message ID already contains a different request' }); return; }
      if (!entry) {
        if (ledger.size >= 256) { send({ error: 'The Pi message queue is full; no message was submitted' }); return; }
        entry = { message: request.message, followUp, expires: Date.now() + 120000, done: false };
        // Claim before awaiting validation; concurrent identical requests share
        // the same result instead of submitting the follow-up a second time.
        ledger.set(request.id, entry);
        entry.result = Promise.resolve().then(async () => {
          await validate();
          if (stopped) throw new Error('The Pi message route changed during reload; inspect the agent');
          if (request.deadline !== undefined && Date.now() >= request.deadline) throw new Error('The message deadline expired; no message was submitted');
          // submit is synchronous: Pi queues the follow-up in its own event
          // loop. Do not wait for the next model response before acknowledging.
          submitMessage(request.message);
          return { outcome: 'submitted' };
        }).catch(error => ({ error: error instanceof Error ? error.message : String(error) })).finally(() => { entry.done = true; });
      }
      send(await entry.result);
    });
  });
  server.maxConnections = 32;
  try {
    await new Promise((resolve, reject) => { server.once('error', reject); server.listen(socket, () => { server.removeListener('error', reject); resolve(); }); });
    if (directory) await chmod(socket, 0o600);
  } catch (error) { server.close(); if (directory) await rm(directory, { recursive: true, force: true }); throw error; }
  server.on('error', report);
  return { socket, token,
    async stop() {
      if (stopped) return;
      stopped = true;
      for (const client of clients) client.destroy();
      await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
      if (directory) await rm(directory, { recursive: true, force: true });
    },
  };
}

/** A known local handoff failure; never expose raw socket or process data. */
export class HandoffTransportError extends Error {
  constructor(reasonCode) {
    super('Pi handoff startup was not confirmed');
    this.reasonCode = ['stalled', 'identity-lost', 'exited', 'unavailable', 'transport'].includes(reasonCode) ? reasonCode : 'transport';
  }
}

const handoffReason = state => ({ idle: 'stalled', reused: 'identity-lost', exited: 'exited', unavailable: 'unavailable' }[state] ?? 'transport');
export async function requestAgentMessage({ socket, token }, request, { handoffLiveness = false, onStage = () => {}, sample = sampleLinuxProcess, baselineTimeout = STARTUP_IDLE_MS } = {}) {
  // Only opt-in Linux handoffs have a process identity we can supervise.
  // Older peers and Windows retain their existing idle timeout.
  let baseline;
  if (handoffLiveness && request.action === 'pane-rpc' && process.platform === 'linux') {
    onStage('sampling');
    let timer;
    try {
      baseline = await Promise.race([
        sample(request.pid),
        new Promise(resolve => { timer = setTimeout(() => resolve({ state: 'unavailable' }), baselineTimeout); }),
      ]);
    } catch { baseline = { state: 'unavailable' }; }
    finally { clearTimeout(timer); }
  }
  onStage('waiting');
  if (baseline && baseline.state !== 'live') throw new HandoffTransportError(handoffReason(baseline.state));
  const monitored = baseline?.state === 'live';
  const { handoffLiveness: _ignored, ...withoutLiveness } = request;
  const packet = monitored ? { ...withoutLiveness, handoffLiveness: 1 } : withoutLiveness;
  return new Promise((resolve, reject) => {
    const client = net.createConnection(socket);
    let input = '', watchdog;
    const unconfirmed = () => new Error('The Pi did not confirm the message; do not resend it automatically');
    client.setEncoding('utf8');
    if (monitored) {
      watchdog = supervisePiHandoff({ baseline, now: () => performance.now(),
        sample: () => sample(request.pid), onTimeout: reason => client.destroy(new HandoffTransportError(handoffReason(reason))) });
    } else client.setTimeout(timeout, () => client.destroy(unconfirmed()));
    client.once('close', () => { watchdog?.stop(); reject(unconfirmed()); });
    client.on('error', reject);
    client.on('connect', () => client.write(`${JSON.stringify({ ...packet, token })}\n`));
    client.on('data', chunk => { input += chunk; if (Buffer.byteLength(input) > MESSAGE_LIMIT) client.destroy(new Error('The Pi message confirmation is too large')); });
    client.on('end', () => {
      try { resolve(JSON.parse(input)); }
      catch { reject(new Error('The Pi returned no message confirmation; do not resend it automatically')); }
      finally { client.destroy(); }
    });
  });
}
