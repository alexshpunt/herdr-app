// Opt-in real-Pi verification. Run only against an isolated App and Core.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFile, writeFile } from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';

const config = JSON.parse(await readFile(process.argv[2], 'utf8'));
assert.match(config.coreSession, /^test-/);
assert.ok(config.exe && config.hc && config.appHome && config.folder && config.trace && config.controller && config.results);
const env = { ...process.env, HC_SESSION: config.coreSession, HERDR_APP_HOME: config.appHome };
function call(exe, args, timeout = 105000) {
  const result = spawnSync(exe, args, { env, encoding: 'utf8', timeout });
  assert.equal(result.status, 0, `${exe}: ${result.stdout}\n${result.stderr}`);
  return JSON.parse(result.stdout);
}
const app = (name, args = {}) => call(config.exe, ['do', name, JSON.stringify(args)]);
const hc = (...args) => call(config.hc, [...args, '--json']);
const inspect = terminal => app('agent.inspect', { terminal, screen: false });
const target = ({ terminal, pid, session }) => ({ terminal, pid, session });
async function waitFor(probe, timeout = 60000) {
  const until = Date.now() + timeout;
  do { const value = await probe(); if (value) return value; await delay(250); } while (Date.now() < until);
  throw new Error('Sleep fixture did not reach the expected state');
}
async function trace() {
  return (await readFile(config.trace, 'utf8')).split('\n').slice(0, -1).filter(Boolean).map(JSON.parse);
}
const controller = inspect(config.controller);
assert.equal(controller.identityCurrent, true);
async function invoke(name, args, expectError = false) {
  const before = await trace(), offset = before.length;
  const seen = new Set(before.flatMap(entry => entry.context.messages.filter(message => message.role === 'toolResult').map(message => message.toolCallId)));
  assert.equal(app('agent.send', { ...target(controller), message: JSON.stringify({ name, arguments: args }) }).outcome, 'submitted');
  return waitFor(async () => {
    for (const entry of (await trace()).slice(offset)) {
      if (entry.pid !== controller.pid || entry.model !== 'controller') continue;
      const last = entry.context.messages.findLast(message => message.role === 'toolResult' && message.toolName === name && !seen.has(message.toolCallId));
      if (!last) continue;
      assert.equal(last.isError === true, expectError, JSON.stringify(last));
      if (name === 'write' && expectError && config.verifyIdeWakeError) {
        assert.equal(last.details?.metadata?.semanticAction?.error?.code, 'HERDR_WAKE_FAILED');
        assert.equal(last.details?.metadata?.semanticAction?.effect, 'not-applied');
      }
      if (name === 'agent' && last.details?.outcome) return last.details;
      const text = last.content.filter(part => part.type === 'text').map(part => part.text).join('\n');
      try { return JSON.parse(text); } catch { return text; }
    }
  });
}
const reports = [];
async function step(name, work) {
  const result = await work(); reports.push({ name, result });
  await writeFile(config.results, JSON.stringify({ revision: config.revision, reports }, null, 2));
  console.log(`PASS ${name}: ${JSON.stringify(result)}`);
}

await step('pending background shell holds sleep until it ends', async () => {
  await invoke('powershell', { command: 'Start-Sleep -Seconds 30', background: true });
  const id = controller.terminal.split('/').at(-1);
  await waitFor(() => app('agent.inspect', { terminal: controller.terminal }).inspection.busy === false && hc('get', id).hold === true);
  const attempted = spawnSync(config.hc, ['sleep', id, '--json'], { env, encoding: 'utf8', timeout: 15000 });
  assert.notEqual(attempted.status, 0, 'a terminal with pending work must not sleep');
  await waitFor(() => hc('get', id).hold === false);
  return { terminal: controller.terminal, held: true, cleared: true };
});

await step('a message wakes a sleeping Pi and is delivered exactly once', async () => {
  const created = await invoke('agent', { requestId: `sleep-${Date.now()}`, name: 'Sleep fixture', message: 'Initial fixture message', folder: config.folder, profile: 'feature', model: 'herdr-fixture/success', fallbackModel: null });
  assert.equal(created.outcome, 'started');
  const initial = await waitFor(() => { const agent = inspect(created.terminal); return agent.identityCurrent && agent.startup === 'started' && agent; });
  const id = initial.terminal.split('/').at(-1);
  await waitFor(() => hc('get', id).hold === false);
  hc('sleep', id);
  await waitFor(() => hc('get', id).state === 'asleep');
  const sleeping = app('agent.inspect', { terminal: initial.terminal });
  assert.equal(sleeping.state, 'asleep'); assert.equal(sleeping.exited, false);
  assert.ok(app('agent.list').agents.some(agent => agent.terminal === initial.terminal));
  const text = `Wake delivery ${Date.now()}`;
  await invoke('read', { path: `herdr:${initial.terminal}` });
  await invoke('write', { path: `herdr:${initial.terminal}`, content: text });
  const woke = await waitFor(() => { const agent = inspect(initial.terminal); return agent.identityCurrent && agent.pid !== initial.pid && agent; });
  assert.equal(woke.session, initial.session);
  await waitFor(async () => (await trace()).some(entry => entry.pid === woke.pid && JSON.stringify(entry.context.messages).includes(text)));
  const appearances = (await trace()).filter(entry => entry.pid === woke.pid && entry.model === 'success' && entry.context.messages.at(-1)?.role === 'user' && JSON.stringify(entry.context.messages.at(-1)).includes(text));
  assert.equal(appearances.length, 1);
  return { terminal: initial.terminal, oldPid: initial.pid, newPid: woke.pid, session: woke.session, deliveries: appearances.length };
});
await step('wake failure is reported without delivering a message', async () => {
  const created = await invoke('agent', { requestId: `wake-failure-${Date.now()}`, name: 'Wake failure fixture', message: 'Initial fixture message', folder: config.folder, profile: 'feature', model: 'herdr-fixture/success', fallbackModel: null });
  assert.equal(created.outcome, 'started');
  const initial = await waitFor(() => { const agent = inspect(created.terminal); return agent.identityCurrent && agent.startup === 'started' && agent; });
  const id = initial.terminal.split('/').at(-1);
  await waitFor(() => hc('get', id).hold === false);
  call(config.hc, ['keep', '--json', id, '--', 'C:\\herdr-lpt-2011-missing\\no-such-executable.exe']);
  hc('sleep', id);
  await waitFor(() => hc('get', id).state === 'asleep');
  const text = `Must not deliver ${Date.now()}`;
  const sent = spawnSync(config.exe, ['do', 'agent.send', JSON.stringify({ ...target(initial), message: text })], { env, encoding: 'utf8', timeout: 105000 });
  assert.notEqual(sent.status, 0, 'a failed wake must not report delivery');
  const error = JSON.parse(sent.stdout);
  assert.equal(error.code, 'HERDR_WAKE_FAILED');
  assert.equal(error.effect, 'message-not-sent');
  assert.match(error.error, /wake/i);
  if (config.verifyIdeWakeError) {
    await invoke('read', { path: `herdr:${initial.terminal}` });
    const reason = await invoke('write', { path: `herdr:${initial.terminal}`, content: text }, true);
    assert.match(String(reason), /wake/i);
  }
  assert.equal(app('agent.remove', target(initial)).outcome, 'removed');
  assert.ok(!(await trace()).some(entry => entry.model === 'success' && JSON.stringify(entry.context.messages).includes(text)));
  return { terminal: initial.terminal, code: error.code, effect: error.effect, delivered: false, removed: true };
});
console.log(`Sleep verification passed: ${reports.length} scenarios`);
