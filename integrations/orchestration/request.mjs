#!/usr/bin/env node
// machine.exec helper: request.mjs <terminal-id> <pid> <session> <hc-path>.
// Read requests from stdin; never interpolate user text into a shell/argv.
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { realpathSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { MESSAGE_LIMIT, requestAgentMessage } from './ipc.mjs';

export function reachable(record, pid, session) {
  let label;
  try { label = JSON.parse(record?.labels?.['herdr.pi'] ?? 'null'); } catch { return null; }
  return record?.state === 'live' && (record.pid === pid || record.foreground?.pid === pid) && label?.version === 1 && label.pid === pid && label.session === session
    && ['socket', 'token', 'node', 'request', 'hc'].every(key => typeof label[key] === 'string' && label[key]) ? label : null;
}

async function main([terminal, rawPid, session, hc = process.env.HC_BIN || 'hc']) {
  const pid = Number(rawPid);
  if (!terminal || !Number.isSafeInteger(pid) || pid <= 0 || !session) throw new Error('A Pi message needs an exact terminal, PID and session');
  let input = '';
  process.stdin.setEncoding('utf8');
  for await (const chunk of process.stdin) { input += chunk; if (Buffer.byteLength(input) > MESSAGE_LIMIT - 1024) throw new Error('The Pi follow-up message is too large'); }
  let envelope;
  try { envelope = JSON.parse(input); } catch { throw new Error('Invalid Pi follow-up message'); }
  const reading = envelope.action === 'inspect' || envelope.action === 'history';
  const renaming = envelope.action === 'rename';
  if (envelope.action !== undefined && !reading && !renaming) throw new Error('Unsupported Pi request action');
  if (!reading && !renaming && (typeof envelope.message !== 'string' || !envelope.message.trim())) throw new Error('The Pi follow-up message is empty');
  // The target machine's clock governs the IPC deadline, including its identity checks.
  const renameDeadline = Date.now() + 8_000;
  let record;
  try { record = JSON.parse(execFileSync(hc, ['get', terminal, '--json'], { encoding: 'utf8', timeout: 5000, windowsHide: true })); }
  catch { throw new Error(renaming ? 'Cannot verify the target Pi; the session was not renamed' : 'Cannot verify the target Pi; no message was submitted'); }
  const route = reachable(record, pid, session);
  if (!route || (renaming && (record.address !== terminal || route.rename !== 1))) {
    throw new Error(renaming ? 'The Pi identity or rename route changed; reopen Rename or reload Pi' : 'The Pi identity or message route changed; inspect the agent and reload Pi');
  }
  const identity = { pid, session };
  const request = renaming ? { ...identity, action: 'rename', name: envelope.name, deadline: renameDeadline }
    : reading ? { ...envelope, ...identity }
    : { ...identity, id: randomUUID(), message: envelope.message, ...(envelope.deadline === undefined ? {} : { deadline: envelope.deadline }) };
  let result;
  try { result = await requestAgentMessage(route, request); }
  catch { throw new Error(renaming ? 'Pi did not confirm the rename; check the session name before retrying' : 'Pi message delivery was not confirmed; inspect the agent before resending'); }
  const outcome = renaming ? 'renamed' : envelope.action === 'inspect' ? 'inspected' : reading ? 'history' : 'submitted';
  if (result?.outcome !== outcome) throw new Error(result?.error || 'The Pi session did not confirm the request');
  process.stdout.write(`${JSON.stringify(result)}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main(process.argv.slice(2)).catch(error => { console.error(error instanceof Error ? error.message : 'Pi message delivery failed'); process.exitCode = 1; });
}
