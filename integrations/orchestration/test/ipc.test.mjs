import assert from 'node:assert/strict';
import test from 'node:test';
import { createConnection, createServer } from 'node:net';
import { once } from 'node:events';
import { spawn } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startAgentIpc, requestAgentMessage } from '../ipc.mjs';
import { HandoffTransportError } from '../ipc.mjs';
import { handoffUnknown } from '../request.mjs';

test('helper preserves known startup causes without leaking arbitrary error details', () => {
  for (const reasonCode of ['stalled', 'identity-lost', 'exited', 'unavailable', 'transport']) {
    assert.deepEqual(handoffUnknown(new HandoffTransportError(reasonCode)),
      { outcome: 'unknown', stage: 'startup', reasonCode, ...(reasonCode === 'stalled' && { seconds: 10 }) });
  }
  assert.deepEqual(handoffUnknown(new Error('secret socket token')),
    { outcome: 'unknown', stage: 'startup', reasonCode: 'transport' });
  assert.equal(handoffUnknown(new HandoffTransportError('secret token')).reasonCode, 'transport');
});
test('a hung initial sampler ends as an unknown unavailable startup', { skip: process.platform !== 'linux' && 'Linux/WSL-only process liveness' }, async () => {
  const stages = [];
  await assert.rejects(requestAgentMessage({ socket: 'unused', token: 'unused' },
    { action: 'pane-rpc', pid: 7, session: 'saved' },
    { handoffLiveness: true, sample: () => new Promise(() => {}), baselineTimeout: 20, onStage: stage => stages.push(stage) }),
  error => error instanceof HandoffTransportError && error.reasonCode === 'unavailable');
  assert.deepEqual(stages, ['sampling', 'waiting']);
});

test('stream helper sends heartbeat while the identity lookup is pending', async t => {
  const cwd = await mkdtemp(path.join(tmpdir(), 'herdr-handoff-heartbeat-'));
  t.after(() => rm(cwd, { force: true, recursive: true }));
  await writeFile(path.join(cwd, 'get'), 'setTimeout(() => process.stdout.write("{}"), 3200);\n');
  const cli = fileURLToPath(new URL('../request.mjs', import.meta.url));
  const child = spawn(process.execPath, [cli, 't1', '7', 'saved', process.execPath], { cwd });
  t.after(() => child.kill());
  const closed = once(child, 'close');
  let output = '', errors = '';
  child.stdout.on('data', chunk => { output += chunk; });
  child.stderr.on('data', chunk => { errors += chunk; });
  child.stdin.end(JSON.stringify({ action: 'pane-rpc', resultVersion: 3, handoffLiveness: 1, handoffStream: 1 }));
  assert.equal((await closed)[0], 0, errors);
  const frames = output.trim().split('\n').map(line => JSON.parse(line));
  assert.ok(frames.filter(frame => frame.type === 'heartbeat' && frame.stage === 'identity').length >= 2);
  assert.deepEqual(frames.at(-1), { outcome: 'unknown', stage: 'startup', reasonCode: 'identity-lost' });
});

test('helper enables long handoff only when both the App and the live Pi support it', { skip: process.platform !== 'linux' && 'Linux/WSL-only process liveness' }, async t => {
  const cwd = await mkdtemp(path.join(tmpdir(), 'herdr-handoff-capability-'));
  t.after(() => rm(cwd, { force: true, recursive: true }));
  const socket = path.join(cwd, 'socket');
  const requests = [];
  const ipc = createServer(client => {
    let input = '';
    client.setEncoding('utf8');
    client.on('data', chunk => {
      input += chunk;
      if (!input.includes('\n')) return;
      requests.push(JSON.parse(input));
      client.end('{"outcome":"switching"}\n');
    });
  });
  ipc.listen(socket);
  await once(ipc, 'listening');
  t.after(() => new Promise(resolve => ipc.close(resolve)));
  const cli = fileURLToPath(new URL('../request.mjs', import.meta.url));
  async function run(capability, optedIn) {
    const label = { version: 1, pid: process.pid, session: 'saved', socket, token: 'fixture',
      node: process.execPath, request: cli, hc: process.execPath, ...(capability && { handoffLiveness: 1 }) };
    const record = { address: 't1', pid: process.pid, state: 'live', labels: { 'herdr.pi': JSON.stringify(label) } };
    await writeFile(path.join(cwd, 'get'), `process.stdout.write(${JSON.stringify(JSON.stringify(record))});\n`);
    const child = spawn(process.execPath, [cli, 't1', String(process.pid), 'saved', process.execPath], { cwd });
    const closed = once(child, 'close');
    let stdout = '', stderr = '';
    child.stdout.on('data', chunk => { stdout += chunk; });
    child.stderr.on('data', chunk => { stderr += chunk; });
    child.stdin.end(JSON.stringify({ action: 'pane-rpc', resultVersion: 3, ...(optedIn && { handoffLiveness: 1 }) }));
    const [exit] = await closed;
    assert.equal(exit, 0, stderr);
    assert.deepEqual(JSON.parse(stdout), { outcome: 'switching' });
  }
  await run(false, true);
  await run(true, false);
  await run(true, true);
  assert.deepEqual(requests.map(request => request.handoffLiveness), [undefined, undefined, 1]);
});

test('helper reports a sanitized startup transport cause without claiming the switch failed', async t => {
  const cwd = await mkdtemp(path.join(tmpdir(), 'herdr-handoff-error-'));
  t.after(() => rm(cwd, { force: true, recursive: true }));
  const cli = fileURLToPath(new URL('../request.mjs', import.meta.url));
  const socket = path.join(cwd, 'absent-secret-socket');
  const label = { version: 1, pid: process.pid, session: 'saved', socket, token: 'fixture-secret-token',
    node: process.execPath, request: cli, hc: process.execPath, handoffLiveness: 1 };
  const record = { address: 't1', pid: process.pid, state: 'live', labels: { 'herdr.pi': JSON.stringify(label) } };
  await writeFile(path.join(cwd, 'get'), `process.stdout.write(${JSON.stringify(JSON.stringify(record))});\n`);
  const child = spawn(process.execPath, [cli, 't1', String(process.pid), 'saved', process.execPath], { cwd });
  let stdout = '', stderr = '';
  child.stdout.on('data', chunk => { stdout += chunk; });
  child.stderr.on('data', chunk => { stderr += chunk; });
  const closed = once(child, 'close');
  child.stdin.end(JSON.stringify({ action: 'pane-rpc', resultVersion: 3, handoffLiveness: 1 }));
  assert.equal((await closed)[0], 0, stderr);
  assert.deepEqual(JSON.parse(stdout), { outcome: 'unknown', stage: 'startup', reasonCode: 'transport' });
  assert.doesNotMatch(stdout + stderr, /fixture-secret-token|absent-secret-socket/u);
});

test('supervisor reports a target process exit, not a generic transport failure', { skip: process.platform !== 'linux' && 'Linux/WSL-only process liveness' }, async t => {
  const cwd = await mkdtemp(path.join(tmpdir(), 'herdr-handoff-exit-'));
  t.after(() => rm(cwd, { force: true, recursive: true }));
  const socket = path.join(cwd, 'socket');
  let connected;
  const accepted = new Promise(resolve => { connected = resolve; });
  const server = createServer(client => {
    client.on('error', () => {});
    // Drain the request so the socket can observe the client's EOF and close.
    client.resume();
    connected();
  });
  server.listen(socket);
  await once(server, 'listening');
  t.after(() => new Promise(resolve => server.close(resolve)));
  const pi = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)']);
  t.after(() => pi.kill());
  const piClosed = once(pi, 'close');
  const request = requestAgentMessage({ socket, token: 'test' }, { action: 'pane-rpc', pid: pi.pid, session: 'saved' }, { handoffLiveness: true });
  await accepted;
  pi.kill();
  await piClosed;
  await assert.rejects(request, error => error.reasonCode === 'exited');
});

test('Pi handoff unexpected errors have a fixed, sanitized unknown result', async t => {
  const ipc = await startAgentIpc({ pid: 7, session: 'saved', handoff: async () => { throw new Error('secret token socket'); } });
  t.after(() => ipc.stop());
  const reply = await requestAgentMessage(ipc, { action: 'pane-rpc', pid: 7, session: 'saved', resultVersion: 3 });
  assert.deepEqual(reply, { outcome: 'unknown', stage: 'handoff', reasonCode: 'internal' });
});

test('Pi handoff reports only a whitelisted failure phase without leaking errors or changing refusals', async t => {
  let phase, refused = false;
  const ipc = await startAgentIpc({
    pid: 7, session: 'saved',
    handoff: async (_disconnected, _attempt, setStage) => {
      setStage(phase);
      throw new Error('secret token socket');
    },
    handoffRefusalCode: () => refused ? 'dialog' : undefined,
  });
  t.after(() => ipc.stop());
  const request = () => requestAgentMessage(ipc, { action: 'pane-rpc', pid: 7, session: 'saved', resultVersion: 3 });
  for (phase of ['owner', 'readiness', 'fence-prepare', 'stereo-stage', 'fence-commit', 'cleanup', 'shutdown']) {
    assert.deepEqual(await request(), { outcome: 'unknown', stage: 'handoff', reasonCode: 'internal', handoffStage: phase });
  }
  phase = 'secret token socket';
  assert.deepEqual(await request(), { outcome: 'unknown', stage: 'handoff', reasonCode: 'internal' });
  phase = 'readiness'; refused = true;
  assert.deepEqual(await request(), { outcome: 'refused', code: 'dialog' });
});

test('opt-in handoff connection has no absolute duration limit', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  let entered, finish;
  const received = new Promise(resolve => { entered = resolve; });
  const pending = new Promise(resolve => { finish = resolve; });
  const ipc = await startAgentIpc({ pid: 7, session: 'saved', handoff: async () => { entered(); await pending; } });
  t.after(() => ipc.stop());
  const wire = createConnection(ipc.socket);
  await once(wire, 'connect');
  wire.write(JSON.stringify({ action: 'pane-rpc', pid: 7, session: 'saved', token: ipc.token, handoffLiveness: 1 }) + '\n');
  await received;
  t.mock.timers.tick(120_000);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(wire.destroyed, false);
  const data = once(wire, 'data');
  finish();
  assert.deepEqual(JSON.parse((await data)[0].toString()), { outcome: 'switching' });
  wire.destroy();
});

test('disconnect before the handoff fence is visible to the Pi handler', async t => {
  let entered, finish, committed = false;
  const received = new Promise(resolve => { entered = resolve; });
  const gate = new Promise(resolve => { finish = resolve; });
  const ipc = await startAgentIpc({ pid: 7, session: 'saved', handoff: async disconnected => {
    entered();
    await gate;
    if (!disconnected()) committed = true;
  } });
  t.after(() => ipc.stop());
  const wire = createConnection(ipc.socket);
  await once(wire, 'connect');
  wire.write(JSON.stringify({ action: 'pane-rpc', pid: 7, session: 'saved', token: ipc.token, handoffLiveness: 1 }) + '\n');
  await received;
  const closed = once(wire, 'close');
  wire.resume(); wire.end();
  await closed;
  finish();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(committed, false);
});

test('a lost handoff reply does not turn a committed effect into a safe refusal', async t => {
  let entered, finish, committed = false;
  const received = new Promise(resolve => { entered = resolve; });
  const gate = new Promise(resolve => { finish = resolve; });
  const ipc = await startAgentIpc({ pid: 7, session: 'saved', handoff: async () => {
    committed = true;
    entered();
    await gate;
  } });
  t.after(() => ipc.stop());
  const wire = createConnection(ipc.socket);
  await once(wire, 'connect');
  wire.write(JSON.stringify({ action: 'pane-rpc', pid: 7, session: 'saved', token: ipc.token, handoffLiveness: 1 }) + '\n');
  await received;
  const closed = once(wire, 'close');
  wire.resume(); wire.end();
  await closed;
  finish();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(committed, true);
});

test('authenticated inspection reads a blocked agent without submitting or using the message ledger', async () => {
  let submitted = 0, inspected = 0;
  const ipc = await startAgentIpc({ pid: 7, session: 'session', validate: async () => { throw new Error('blocked'); }, submit: () => submitted++, inspect: async () => { inspected++; return { busy: true, pendingQuestion: 'fixture-question' }; } });
  const request = { action: 'inspect', pid: 7, session: 'session' };
  try {
    assert.ok((await requestAgentMessage({ ...ipc, token: 'wrong' }, request)).error);
    assert.ok((await requestAgentMessage(ipc, { ...request, session: 'stale' })).error);
    assert.equal(inspected, 0);
    for (let i = 0; i < 2; i++) {
      const result = await requestAgentMessage(ipc, request);
      assert.equal(result.outcome, 'inspected');
      assert.equal(result.snapshot.pendingQuestion, 'fixture-question');
    }
    assert.equal(inspected, 2);
    assert.equal(submitted, 0);
  } finally { await ipc.stop(); }
});

test('history authenticates and validates read-only requests even while sending is blocked', async () => {
  const seen = [];
  const ipc = await startAgentIpc({ pid: 7, session: 'session', validate: async () => { throw new Error('blocked'); }, submit: () => assert.fail('history submitted a message'), history: params => { seen.push(params); return { items: [{ index: 2, text: 'fixture' }] }; } });
  const request = { action: 'history', pid: 7, session: 'session', before: 3, limit: 1 };
  try {
    assert.ok((await requestAgentMessage({ ...ipc, token: 'wrong' }, request)).error);
    assert.equal(seen.length, 0);
    const result = await requestAgentMessage(ipc, request);
    assert.equal(result.outcome, 'history');
    assert.equal(result.items[0].index, 2);
    assert.equal(seen[0].before, 3);
    for (const invalid of [{ query: 'x'.repeat(201) }, { query: 2 }, { before: -1 }, { before: 1.5 }, { limit: 0 }, { limit: 51 }, { caseSensitive: 'yes' }]) {
      assert.ok((await requestAgentMessage(ipc, { ...request, ...invalid })).error);
    }
    assert.equal(seen.length, 1);
  } finally { await ipc.stop(); }
});

test('pane-switch lookup requires the exact IPC token, PID and session', async () => {
  const seen = [];
  const ipc = await startAgentIpc({ pid: 7, session: 'session', paneSwitch: async (proof, generation) => {
    seen.push({ proof, generation });
    return { causes: [{ type: 'question' }] };
  } });
  const request = { action: 'pane-switch-causes', pid: 7, session: 'session', proof: 'attempt' };
  try {
    assert.ok((await requestAgentMessage({ ...ipc, token: 'wrong' }, request)).error);
    assert.ok((await requestAgentMessage(ipc, { ...request, pid: 8 })).error);
    assert.ok((await requestAgentMessage(ipc, { ...request, session: 'other' })).error);
    assert.deepEqual(seen, []);
    assert.deepEqual(await requestAgentMessage(ipc, request), { outcome: 'pane-switch-causes', causes: [{ type: 'question' }] });
    assert.deepEqual(seen, [{ proof: 'attempt', generation: undefined }]);
  } finally { await ipc.stop(); }
});

test('renaming confirms only the authenticated live session without submitting a message', async () => {
  const names = [];
  let live = true;
  const ipc = await startAgentIpc({ pid: 7, session: 'session',
    validate: async () => assert.fail('rename validated a message'),
    submit: () => assert.fail('rename submitted a message'),
    validateRename: async () => { if (!live) throw new Error('not live'); },
    rename: name => { names.push(name); return name; },
  });
  const request = { action: 'rename', pid: 7, session: 'session', name: 'Updated: café 🎉', deadline: Date.now() + 10_000 };
  try {
    assert.ok((await requestAgentMessage({ ...ipc, token: 'wrong' }, request)).error);
    for (const invalid of [{ pid: 8 }, { session: 'stale' }, { name: '' }, { name: 'x\ny' }, { name: '\x1b]0;title' }, { name: '😀'.repeat(129) }, { deadline: 0 }]) {
      assert.ok((await requestAgentMessage(ipc, { ...request, ...invalid })).error);
    }
    assert.deepEqual(names, []);
    assert.deepEqual(await requestAgentMessage(ipc, request), { outcome: 'renamed', name: request.name });
    live = false;
    assert.ok((await requestAgentMessage(ipc, { ...request, name: 'Wrong terminal' })).error);
    assert.deepEqual(names, [request.name]);
  } finally { await ipc.stop(); }
});

test('a late rename cannot mutate a Pi session after the request deadline', async () => {
  const ipc = await startAgentIpc({ pid: 7, session: 'session',
    validateRename: () => new Promise(resolve => setTimeout(resolve, 100)),
    rename: () => assert.fail('rename ran after the request deadline'),
  });
  try {
    const result = await requestAgentMessage(ipc, { action: 'rename', pid: 7, session: 'session', name: 'Too late', deadline: Date.now() + 50 });
    assert.match(result.error, /deadline/i);
  } finally { await ipc.stop(); }
});

test('native Pi IPC refuses stale identity and submits one exact followup', async () => {
  const submitted = [];
  const ipc = await startAgentIpc({ pid: 7, session: 'session', validate: async () => {}, submit: message => submitted.push(message) });
  const request = { id: 'one', pid: 7, session: 'session', message: 'A follow-up, not shell input' };
  try {
    assert.match((await requestAgentMessage({ ...ipc, token: 'wrong' }, request)).error, /identity/i);
    assert.match((await requestAgentMessage(ipc, { ...request, pid: 8 })).error, /identity/i);
    assert.match((await requestAgentMessage(ipc, { ...request, session: 'stale' })).error, /identity/i);
    assert.equal(submitted.length, 0);
    const results = await Promise.all([requestAgentMessage(ipc, request), requestAgentMessage(ipc, request)]);
    assert.ok(results.every(result => result.outcome === 'submitted'));
    assert.deepEqual(submitted, [request.message]);
    assert.match((await requestAgentMessage(ipc, { ...request, message: 'different' })).error, /different/i);
    assert.equal(submitted.length, 1);
  } finally { await ipc.stop(); }
});

test('RPC messages use only the authenticated follow-up queue and never fall back to steering', async t => {
  const submitted = [];
  let blocked = true;
  const handlers = { pid: 7, session: 'session',
    validate: async () => { if (blocked) throw new Error('answer the open question'); },
    submit: () => assert.fail('an RPC message must not steer'),
  };
  const ipc = await startAgentIpc({ ...handlers, submitFollowUp: message => submitted.push(message) });
  const legacy = await startAgentIpc(handlers);
  t.after(() => Promise.all([ipc.stop(), legacy.stop()]));
  const request = { action: 'rpc-send', id: 'one', pid: 7, session: 'session', message: '/literal\nsecond line', deadline: Date.now() + 10_000 };

  assert.match((await requestAgentMessage(legacy, request)).error, /reload/i);
  assert.match((await requestAgentMessage(ipc, { ...request, session: 'stale' })).error, /identity/i);
  assert.match((await requestAgentMessage(ipc, request)).error, /question/i);
  assert.deepEqual(submitted, []);

  blocked = false;
  assert.match((await requestAgentMessage(ipc, { ...request, id: 'late', deadline: 0 })).error, /deadline/i);
  const valid = { ...request, id: 'two' };
  const results = await Promise.all([requestAgentMessage(ipc, valid), requestAgentMessage(ipc, valid)]);
  assert.deepEqual(results, [{ outcome: 'submitted' }, { outcome: 'submitted' }]);
  assert.deepEqual(submitted, [request.message]);
});

test('an expired delivery deadline cannot submit, even when validation is delayed', async () => {
  let release, entered, submitted = 0;
  const gate = new Promise(resolve => { release = resolve; });
  const started = new Promise(resolve => { entered = resolve; });
  const ipc = await startAgentIpc({ pid: 7, session: 'session', validate: async () => { entered(); await gate; }, submit: () => { submitted++; } });
  try {
    const request = { id: 'expired', pid: 7, session: 'session', message: 'do not submit', deadline: Date.now() + 50 };
    const pending = requestAgentMessage(ipc, request);
    await started;
    await new Promise(resolve => setTimeout(resolve, Math.max(0, request.deadline - Date.now() + 10)));
    release();
    assert.match((await pending).error, /deadline expired/);
    assert.match((await requestAgentMessage(ipc, { ...request, id: 'invalid', deadline: 'tomorrow' })).error, /invalid message deadline/i);
    assert.equal(submitted, 0);
  } finally { release(); await ipc.stop(); }
});

test('native Pi IPC refuses an exited foreground or blocked question without typing', async () => {
  let state = 'blocked', submitted = 0;
  const ipc = await startAgentIpc({ pid: 7, session: 'session', validate: async () => { throw new Error(state); }, submit: () => { submitted += 1; } });
  try {
    const request = { id: 'blocked', pid: 7, session: 'session', message: 'Do not type this' };
    assert.match((await requestAgentMessage(ipc, request)).error, /blocked/);
    state = 'foreground exited';
    assert.match((await requestAgentMessage(ipc, { ...request, id: 'exited' })).error, /exited/);
    assert.equal(submitted, 0);
  } finally { await ipc.stop(); }
});

test('reload closes an old IPC route before an in-flight message can submit', async () => {
  let release, entered, submitted = 0;
  const gate = new Promise(resolve => { release = resolve; });
  const started = new Promise(resolve => { entered = resolve; });
  const ipc = await startAgentIpc({ pid: 7, session: 'session', validate: async () => { entered(); await gate; }, submit: () => { submitted += 1; } });
  const pending = requestAgentMessage(ipc, { id: 'in-flight', pid: 7, session: 'session', message: 'old session message' }).catch(error => error);
  await started;
  await ipc.stop();
  release();
  assert.ok(await pending instanceof Error);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(submitted, 0);
});

const recipient = { terminal: 'workstation/t1', session: 'session' };
const target = { terminal: 't2', session: 'helper', root: 't2' };
const ownershipEvent = (kind = 'probe') => ({
  version: 1, kind, recipient,
  ...(kind === 'probe' ? {} : { id: 'event-1', target, revision: 1 }),
  ...(kind === 'report' ? { report: { customType: 'replica', content: 'Result', details: {}, wake: true } } : {}),
});
const ownershipRequest = (event = ownershipEvent(), deadline = Date.now() + 8_000) => ({
  op: 'ownership-event', pid: 7, session: recipient.session, address: recipient.terminal, deadline, event,
});

test('ownership IPC authenticates the exact recipient before preparing a synchronous handoff', async t => {
  const events = [];
  let result = { state: 'ready' };
  const ipc = await startAgentIpc({ pid: 7, session: recipient.session, terminal: 't1',
    validate: () => assert.fail('ownership used the follow-up validator'),
    submit: () => assert.fail('ownership submitted a user message'),
    prepareOwnership: async event => () => { events.push(event); return result; },
  });
  t.after(() => ipc.stop());

  const request = ownershipRequest();
  assert.match((await requestAgentMessage({ ...ipc, token: 'wrong' }, request)).error, /identity/i);
  assert.match((await requestAgentMessage(ipc, { ...request, pid: 8 })).error, /identity/i);
  assert.match((await requestAgentMessage(ipc, { ...request, session: 'other' })).error, /identity/i);
  for (const invalid of [
    { ...request, address: 'another-core/t1' },
    { ...request, address: 't2', event: { ...ownershipEvent(), recipient: { ...recipient, terminal: 't2' } } },
    ownershipRequest({ ...ownershipEvent(), recipient: { ...recipient, session: 'other' } }),
    ownershipRequest({ ...ownershipEvent(), version: 2 }),
    ownershipRequest({ ...ownershipEvent('report'), target: { ...target, root: '' } }),
    ownershipRequest({ ...ownershipEvent('report'), revision: -1 }),
    ownershipRequest({ ...ownershipEvent('report'), report: { wake: 'true' } }),
  ]) assert.equal((await requestAgentMessage(ipc, invalid)).state, 'refused');
  assert.deepEqual(events, []);
  assert.deepEqual(await requestAgentMessage(ipc, request), { state: 'ready' });

  const report = ownershipEvent('report');
  for (const state of ['deferred', 'queued', 'persisted']) {
    result = { state };
    assert.deepEqual(await requestAgentMessage(ipc, ownershipRequest(report)), result);
  }
  const unstarted = { ...report, revision: 0, target: { ...target, session: null, pid: null } };
  assert.deepEqual(await requestAgentMessage(ipc, ownershipRequest(unstarted)), { state: 'persisted' });
  assert.deepEqual(events, [ownershipEvent(), report, report, report, unstarted]);
});

test('independent ownership events may reach only quiet recipients', async t => {
  const events = [];
  const ipc = await startAgentIpc({ pid: 7, session: recipient.session, terminal: 't1',
    prepareOwnership: async event => () => { events.push(event.kind); return { state: 'persisted' }; },
  });
  t.after(() => ipc.stop());

  for (const [kind, expected] of [['loss', 'persisted'], ['moved', 'persisted'], ['gain', 'refused']]) {
    const event = { ...ownershipEvent(kind), id: kind, requestId: 'root-drop', oldOwner: recipient, newOwner: null };
    assert.equal((await requestAgentMessage(ipc, ownershipRequest(event))).state, expected);
  }
  assert.deepEqual(events, ['loss', 'moved']);
});

test('ownership IPC cannot dispatch after validation if the client disconnected or its deadline elapsed', async t => {
  let entered, finishValidation, dispatched = 0;
  let enteredValidation, validation;
  const gate = () => {
    enteredValidation = new Promise(resolve => { entered = resolve; });
    validation = new Promise(resolve => { finishValidation = resolve; });
  };
  gate();
  const ipc = await startAgentIpc({ pid: 7, session: recipient.session, terminal: 't1',
    prepareOwnership: async () => {
      entered();
      await validation;
      return () => { dispatched++; return { state: 'persisted' }; };
    },
  });
  t.after(() => ipc.stop());

  // A FIN acknowledged by the server while validation is pending must fence handoff.
  const wire = createConnection(ipc.socket);
  await once(wire, 'connect');
  wire.write(JSON.stringify({ ...ownershipRequest(ownershipEvent('report')), token: ipc.token }) + '\n');
  await enteredValidation;
  wire.resume();
  const ended = once(wire, 'close');
  wire.end();
  await ended;
  finishValidation();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(dispatched, 0);

  gate();
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  const pending = requestAgentMessage(ipc, ownershipRequest(ownershipEvent('report'), now + 500));
  await enteredValidation;
  now += 500;
  finishValidation();
  assert.equal((await pending).state, 'refused');
  assert.equal(dispatched, 0);
});

test('pane handoff distinguishes a legacy IPC refusal from a lost reply', async t => {
  const cwd = await mkdtemp(path.join(tmpdir(), 'herdr-legacy-pane-'));
  t.after(() => rm(cwd, { force: true, recursive: true }));
  const cli = fileURLToPath(new URL('../request.mjs', import.meta.url));
  const socket = process.platform === 'win32' ? `\\\\.\\pipe\\herdr-${path.basename(cwd)}` : path.join(cwd, 'pi.sock');
  const label = { version: 1, pid: 7, session: 'saved', socket,
    token: 'fixture-token', node: process.execPath, request: path.join(cwd, 'published-203', 'request.mjs'), hc: process.execPath };
  const record = { address: 't1', pid: label.pid, state: 'live', labels: { 'herdr.pi': JSON.stringify(label) } };
  await writeFile(path.join(cwd, 'get'), `process.stdout.write(${JSON.stringify(JSON.stringify(record))});\n`);
  let reply = { error: 'fixture legacy refusal' };
  const ipc = createServer(client => {
    let line = '';
    client.setEncoding('utf8');
    client.on('data', chunk => {
      line += chunk;
      if (!line.includes('\n')) return;
      const request = JSON.parse(line);
      assert.equal(request.action, 'pane-rpc');
      assert.equal(request.resultVersion, 3);
      if (reply) client.end(JSON.stringify(reply) + '\n');
      else client.destroy();
    });
  });
  ipc.listen(socket);
  await once(ipc, 'listening');
  t.after(() => new Promise(resolve => ipc.close(resolve)));
  async function run() {
    const child = spawn(process.execPath, [cli, 't1', '7', 'saved', process.execPath], { cwd });
    const closed = once(child, 'close');
    let stdout = '';
    child.stdout.on('data', chunk => { stdout += chunk; });
    child.stderr.resume();
    child.stdin.end(JSON.stringify({ action: 'pane-rpc', resultVersion: 3 }));
    const [exit] = await closed;
    return { exit, stdout };
  }
  const refused = await run();
  assert.equal(refused.exit, 0);
  assert.deepEqual(JSON.parse(refused.stdout), { outcome: 'legacy-refused', reason: 'fixture legacy refusal' });
  reply = { outcome: 'failed' };
  assert.deepEqual(JSON.parse((await run()).stdout), reply);
  reply = { outcome: 'unknown', stage: 'handoff', reasonCode: 'internal' };
  assert.deepEqual(JSON.parse((await run()).stdout), reply);
  reply = null;
  const lost = await run();
  assert.equal(lost.exit, 0);
  assert.deepEqual(JSON.parse(lost.stdout), { outcome: 'unknown', stage: 'startup', reasonCode: 'transport' });
});

test('machine.exec helper preserves the exact App address and ownership reply across local IPC', async t => {
  const events = [];
  const ipc = await startAgentIpc({ pid: 7, session: recipient.session, terminal: 't1',
    prepareOwnership: async event => () => { events.push(event); return { state: 'queued' }; },
  });
  t.after(() => ipc.stop());

  const cwd = await mkdtemp(path.join(tmpdir(), 'herdr-ownership-request-'));
  t.after(() => rm(cwd, { force: true, recursive: true }));
  const cli = fileURLToPath(new URL('../request.mjs', import.meta.url));
  const label = { version: 1, pid: 7, session: recipient.session, ownershipEvents: 1,
    socket: ipc.socket, token: ipc.token, node: process.execPath, request: cli, hc: process.execPath };
  const record = { address: 't1', pid: 7, state: 'live', labels: { 'herdr.pi': JSON.stringify(label) } };
  // Node acts as hc: `node get t1 --json` executes the fixture named "get".
  await writeFile(path.join(cwd, 'get'), `process.stdout.write(${JSON.stringify(JSON.stringify(record))});\n`);
  async function run(appAddress, deadline = Date.now() + 9_000) {
    const child = spawn(process.execPath, [cli, 't1', '7', recipient.session, process.execPath, appAddress], { cwd });
    const closed = once(child, 'close');
    let stdout = '', stderr = '';
    child.stdout.on('data', chunk => { stdout += chunk; });
    child.stderr.on('data', chunk => { stderr += chunk; });
    child.stdin.end(JSON.stringify({ action: 'ownership-event', event: ownershipEvent('report'), deadline }));
    const [code] = await closed;
    assert.equal(code, 0, stderr);
    return JSON.parse(stdout);
  }
  assert.equal((await run('other-core/t1')).state, 'refused');
  assert.equal((await run(recipient.terminal, Date.now() - 1)).state, 'refused');
  assert.deepEqual(events, []);
  assert.deepEqual(await run(recipient.terminal), { state: 'queued' });
  assert.deepEqual(events, [ownershipEvent('report')]);
});