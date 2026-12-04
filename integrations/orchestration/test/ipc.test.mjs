import assert from 'node:assert/strict';
import test from 'node:test';
import { startAgentIpc, requestAgentMessage } from '../ipc.mjs';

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