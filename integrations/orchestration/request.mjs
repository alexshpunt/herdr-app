#!/usr/bin/env node
// machine.exec helper: request.mjs <terminal-id> <pid> <session> <hc-path> [app-address].
// Read requests from stdin; never interpolate user text into a shell/argv.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { randomUUID } from 'node:crypto';
import { realpathSync } from 'node:fs';
import { connect } from 'node:net';
import { pathToFileURL } from 'node:url';
import { HandoffTransportError, MESSAGE_LIMIT, isOwnershipReply, matchesOwnershipRecipient, requestAgentMessage } from './ipc.mjs';
import { rpcChildOf } from './rpc-owner.mjs';
import { STARTUP_IDLE_MS } from './pi-watchdog.mjs';

const execFileAsync = promisify(execFile);
let heartbeatTimer;
let heartbeatStage = 'starting';
function startHeartbeat() {
  const beat = () => process.stdout.write(`${JSON.stringify({ type: 'heartbeat', stage: heartbeatStage })}\n`);
  beat();
  heartbeatTimer = setInterval(beat, 1_500);
  heartbeatTimer.unref();
}

export function reachable(record, pid, session) {
  let label;
  try { label = JSON.parse(record?.labels?.['herdr.pi'] ?? 'null'); } catch { return null; }
  const previous = record?.exit_fallback_started?.previous_pid;
  if (Number.isSafeInteger(previous) && (label?.pid === previous || label?.rpcOwner === previous)) return null;
  return record?.state === 'live' && (record.pid === pid || record.foreground?.pid === pid || rpcChildOf(record, label, pid, session)) && label?.version === 1 && label.pid === pid && label.session === session
    && ['socket', 'token', 'node', 'request', 'hc'].every(key => typeof label[key] === 'string' && label[key]) ? label : null;
}

function stopViaBroker(record, identity) {
  let route;
  try { route = JSON.parse(record?.labels?.['herdr.rpc'] ?? 'null'); } catch { /* malformed route */ }
  if (route?.version !== 1 || route.owner !== record?.pid || route.pid !== identity.pid || route.session !== identity.session ||
      typeof route.socket !== 'string' || !/^\/tmp\/pi-rpc-preview-[a-zA-Z0-9]{6}\/s$/.test(route.socket)) {
    throw new Error('The active GUI v2 connection changed. Inspect the Pi pane again.');
  }
  return new Promise((resolve, reject) => {
    const socket = connect(route.socket);
    let response = '';
    socket.setEncoding('utf8');
    socket.setTimeout(8000, () => socket.destroy(new Error('Pi did not confirm the action; check the pane before retrying.')));
    socket.once('error', reject);
    socket.once('close', () => reject(new Error('The Pi RPC connection closed before confirmation.')));
    socket.once('connect', () => socket.write(JSON.stringify({ op: 'herdr-stop', rq: 1, owner: route.owner, session: identity.session }) + '\n'));
    socket.on('data', chunk => {
      response += chunk;
      if (response.length > 64 * 1024) return socket.destroy(new Error('Invalid Pi RPC reply.'));
      const end = response.indexOf('\n');
      if (end < 0) return;
      try {
        const packet = JSON.parse(response.slice(0, end));
        if (packet.type !== 'response' || packet.rq !== 1) throw new Error('Invalid Pi RPC reply.');
        if (packet.result?.error) throw new Error(packet.result.error);
        resolve(packet.result);
      } catch (error) { reject(error); }
      finally { socket.destroy(); }
    });
  });
}

export function handoffUnknown(error) {
  const reasonCode = error instanceof HandoffTransportError ? error.reasonCode : 'transport';
  return { outcome: 'unknown', stage: 'startup', reasonCode, ...(reasonCode === 'stalled' && { seconds: STARTUP_IDLE_MS / 1000 }) };
}

async function main([terminal, rawPid, session, hc = process.env.HC_BIN || 'hc', appAddress]) {
  const pid = Number(rawPid);
  if (!terminal || !Number.isSafeInteger(pid) || pid <= 0 || !session) throw new Error('A Pi message needs an exact terminal, PID and session');
  let input = '';
  process.stdin.setEncoding('utf8');
  for await (const chunk of process.stdin) { input += chunk; if (Buffer.byteLength(input) > MESSAGE_LIMIT - 1024) throw new Error('The Pi follow-up message is too large'); }
  let envelope;
  try { envelope = JSON.parse(input); } catch { throw new Error('Invalid Pi follow-up message'); }
  if (envelope.action === 'pane-rpc' && envelope.handoffStream === 1) startHeartbeat();
  const reading = envelope.action === 'inspect' || envelope.action === 'history';
  const renaming = envelope.action === 'rename';
  const handingOff = envelope.action === 'pane-rpc';
  const sendUnknown = error => process.stdout.write(`${JSON.stringify(handoffUnknown(error))}\n`);
  const stopping = envelope.action === 'rpc-stop';
  const followUp = envelope.action === 'rpc-send';
  const ownership = envelope.action === 'ownership-event';
  const paneSwitch = envelope.action === 'pane-switch-causes';
  if (envelope.action !== undefined && !reading && !renaming && !handingOff && !stopping && !followUp && !ownership && !paneSwitch) throw new Error('Unsupported Pi request action');
  if ((envelope.action === undefined || followUp) && (typeof envelope.message !== 'string' || !envelope.message.trim())) throw new Error('The Pi follow-up message is empty');
  // The target machine's clock governs the IPC deadline, including its identity checks.
  const localDeadline = Date.now() + 8_000;
  let record;
  heartbeatStage = 'identity';
  try { record = JSON.parse((await execFileAsync(hc, ['get', terminal, '--json'], { encoding: 'utf8', timeout: 5000, windowsHide: true })).stdout); }
  catch {
    if (handingOff && envelope.resultVersion === 3) { sendUnknown(new HandoffTransportError('unavailable')); return; }
    if (ownership) throw new Error('Cannot verify the ownership recipient Pi');
    throw new Error(renaming ? 'Cannot verify the target Pi; the session was not renamed' : 'Cannot verify the target Pi; no message was submitted');
  }
  const route = reachable(record, pid, session);
  if (ownership) {
    // The App's admission fence is an upper bound. Never extend it at the
    // target even if Core lookup took most of the local delivery budget.
    const deadline = Math.min(localDeadline, envelope.deadline);
    const refusal = !Number.isSafeInteger(envelope.deadline) || deadline <= Date.now()
      ? 'The ownership event deadline expired'
      : !route || route.ownershipEvents !== 1 || record.address !== terminal || !matchesOwnershipRecipient(envelope.event, appAddress, terminal, session)
        ? 'The ownership recipient or route changed; inspect it again'
        : undefined;
    if (refusal) {
      process.stdout.write(`${JSON.stringify({ state: 'refused', reason: refusal })}\n`);
      return;
    }
    const result = await requestAgentMessage(route, { op: 'ownership-event', event: envelope.event, pid, session, address: appAddress, deadline })
      .catch(() => { throw new Error('Pi did not confirm the ownership event'); });
    if (!isOwnershipReply(result)) throw new Error(result?.error || 'Pi did not confirm the ownership event');
    process.stdout.write(`${JSON.stringify(result)}\n`);
    return;
  }
  if (!route || (renaming && (record.address !== terminal || route.rename !== 1)) || (paneSwitch && record.address !== terminal)) {
    if (handingOff && envelope.resultVersion === 3) { sendUnknown(new HandoffTransportError('identity-lost')); return; }
    throw new Error(renaming ? 'The Pi identity or rename route changed; reopen Rename or reload Pi' : 'The Pi identity or message route changed; inspect the agent and reload Pi');
  }
  if (followUp && (!rpcChildOf(record, route, pid, session) || route.rpcSend !== 1)) {
    throw new Error('The active GUI v2 message route changed or does not support follow-ups. Inspect the pane and reload Pi.');
  }
  const identity = { pid, session };
  if (stopping) {
    const result = await stopViaBroker(record, identity);
    process.stdout.write(`${JSON.stringify(result)}\n`);
    return;
  }
  const request = handingOff ? { ...identity, action: 'pane-rpc', ...(envelope.resultVersion === 3 && { resultVersion: 3, attemptId: envelope.attemptId }) } : renaming ? { ...identity, action: 'rename', name: envelope.name, deadline: localDeadline }
    : reading ? { ...envelope, ...identity }
    : paneSwitch ? { ...identity, action: 'pane-switch-causes', proof: envelope.proof, ...(envelope.generation !== undefined && { generation: envelope.generation }) }
    : { ...identity, ...(followUp ? { action: 'rpc-send' } : {}), id: randomUUID(), message: envelope.message, ...(envelope.deadline === undefined ? {} : { deadline: envelope.deadline }) };
  let result;
  try { result = await requestAgentMessage(route, request, {
    handoffLiveness: handingOff && envelope.handoffLiveness === 1 && route.handoffLiveness === 1,
    onStage: stage => { heartbeatStage = stage; },
  }); }
  catch (error) {
    if (handingOff && envelope.resultVersion === 3) {
      sendUnknown(error);
      return;
    }
    throw new Error(renaming ? 'Pi did not confirm the rename; check the session name before retrying' : 'Pi message delivery was not confirmed; inspect the agent before resending');
  }
  const outcome = handingOff ? 'switching' : renaming ? 'renamed' : paneSwitch ? 'pane-switch-causes' : envelope.action === 'inspect' ? 'inspected' : reading ? 'history' : 'submitted';
  // A local transport failure is unknown, never a Pi refusal: the fence may have committed.
  if (handingOff && envelope.resultVersion === 3 && typeof result?.error === 'string') {
    process.stdout.write(`${JSON.stringify({ outcome: 'legacy-refused', reason: result.error })}\n`);
    return;
  }
  const typedHandoffError = handingOff && envelope.resultVersion === 3 && ['refused', 'failed', 'unknown'].includes(result?.outcome);
  if (result?.outcome !== outcome && !typedHandoffError) throw new Error(result?.error || 'The Pi session did not confirm the request');
  process.stdout.write(`${JSON.stringify(result)}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main(process.argv.slice(2)).catch(error => { console.error(error instanceof Error ? error.message : 'Pi message delivery failed'); process.exitCode = 1; })
    .finally(() => clearInterval(heartbeatTimer));
}
