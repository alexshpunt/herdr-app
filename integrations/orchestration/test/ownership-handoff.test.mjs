import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import test from 'node:test';
import { ownership, teleportOwnership, helperLocate } from '../ownership.mjs';

const owner = { terminal: 'home/t1', session: 'owner' };
const root = 'home/t9', destination = 'remote/t8', session = 'helper';
const expected = { pid: 22, session };
function fixture() {
  const docs = new Map(), records = new Map();
  const pi = JSON.stringify({ version: 1, ...expected });
  records.set(root, { state: 'live', pid: 22, labels: { 'herdr.pi': pi, 'herdr.helper-owner': JSON.stringify(owner) } });
  records.set(destination, { state: 'live', pid: 22, labels: { 'herdr.pi': pi } });
  let conflictHook;
  return { records, conflictOnce(fn) { conflictHook = fn; }, async call(method, args) {
    if (method === 'terminal.get') {
      if (!records.has(args.terminal)) throw Error('missing');
      return structuredClone(records.get(args.terminal));
    }
    const key = `${args.on}/${args.name}`, current = docs.get(key) ?? { version: 0, value: null };
    if (method === 'doc.get') return structuredClone(current);
    if (method === 'doc.set') {
      if (conflictHook) { const hook = conflictHook; conflictHook = undefined; await hook(); throw Object.assign(Error('conflict'), { code: 'conflict' }); }
      if (current.version !== args.version) throw Object.assign(Error('conflict'), { code: 'conflict' });
      const next = { version: current.version + 1, value: structuredClone(args.value) }; docs.set(key, next); return { version: next.version };
    }
    throw Error('unexpected method');
  } };
}
const hop = (core, action, terminal, operationId, token) => teleportOwnership(core, { action, operationId, token, caller: { terminal, session }, pid: 22 });
const own = (core, action, terminal, revision) => ownership(core, { action, terminal, expected, revision, caller: owner });
const bind = (core, terminal, operationId, value = root) => { core.records.get(terminal).labels['herdr.helper-root'] = JSON.stringify({ root: value, session, operationId }); };
const locate = (core, terminal = root, caller = owner) => helperLocate(core, { terminal, session, caller });

test('helper route survives a round trip and preserves its owner revision after the source disappears', async () => {
  const core = fixture();
  const original = await own(core, 'read', root);
  const prepared = await hop(core, 'prepare', root, 'out');
  assert.equal(prepared.root, root); assert.match(prepared.token, /^[a-f0-9]{64}$/);
  bind(core, destination, 'out');
  await assert.rejects(own(core, 'read', destination));
  await assert.rejects(hop(core, 'arrive', destination, 'out', '0'.repeat(64)));
  assert.deepEqual(await hop(core, 'arrive', destination, 'out', prepared.token), { root });
  assert.deepEqual(await hop(core, 'arrive', destination, 'out', prepared.token), { root });
  core.records.delete(root);
  assert.deepEqual(await locate(core), { terminal: destination, root, revision: original.revision });
  assert.deepEqual(await locate(core, destination), { terminal: destination, root, revision: original.revision });
  assert.equal((await own(core, 'read', destination)).revision, original.revision);
  assert.equal(await locate(core, root, { terminal: 'other/t1', session: owner.session }), null);
  const back = await hop(core, 'prepare', destination, 'back');
  core.records.set(root, { state: 'live', pid: 22, labels: { 'herdr.pi': JSON.stringify({ version: 1, ...expected }) } });
  bind(core, root, 'back');
  await hop(core, 'arrive', root, 'back', back.token);
  assert.equal((await locate(core)).terminal, root);
  assert.equal((await own(core, 'read', root)).revision, original.revision);
});

test('a relocated helper keeps its verified lineage while asleep or waking', async () => {
  const core = fixture();
  const prepared = await hop(core, 'prepare', root, 'out');
  bind(core, destination, 'out');
  await hop(core, 'arrive', destination, 'out', prepared.token);
  const record = core.records.get(destination);
  for (const state of ['asleep', 'waking']) {
    record.state = state; record.pid = null;
    assert.deepEqual((await own(core, 'read', destination)).owner, owner);
    bind(core, destination, 'forged');
    await assert.rejects(own(core, 'read', destination), error => error.code === 'HERDR_OWNERSHIP_STALE');
    bind(core, destination, 'out');
  }
});

test('release racing arrival is not undone by a CAS retry', async () => {
  const core = fixture();
  const original = await own(core, 'read', root);
  const prepared = await hop(core, 'prepare', root, 'out'); bind(core, destination, 'out');
  core.conflictOnce(() => own(core, 'release', root, original.revision));
  await hop(core, 'arrive', destination, 'out', prepared.token);
  assert.equal(await locate(core), null);
  const state = await own(core, 'read', destination);
  assert.equal(state.owner, null); assert.equal(state.revision, original.revision + 1);
});

test('a staged or forged route cannot act as the current helper', async () => {
  const core = fixture();
  const prepared = await hop(core, 'prepare', root, 'out');
  bind(core, destination, 'wrong');
  await assert.rejects(hop(core, 'arrive', destination, 'wrong', prepared.token));
  await assert.rejects(own(core, 'read', destination));
  bind(core, destination, 'out', 'other/t3');
  await assert.rejects(hop(core, 'arrive', destination, 'out', prepared.token));
  await hop(core, 'abort', root, 'out');
  bind(core, destination, 'out');
  await assert.rejects(hop(core, 'arrive', destination, 'out', prepared.token));
});

test('an unowned unmoved terminal does not create a handoff', async () => {
  const core = fixture(); delete core.records.get(root).labels['herdr.helper-owner'];
  assert.equal(await hop(core, 'prepare', root, 'op'), null);
  assert.equal(await locate(core), null);
});

test('a replacement session does not inherit a moved helper owner', async () => {
  const core = fixture();
  const prepared = await hop(core, 'prepare', root, 'out');
  bind(core, destination, 'out');
  await hop(core, 'arrive', destination, 'out', prepared.token);
  const replacement = { pid: 33, session: 'replacement' };
  const record = core.records.get(destination);
  record.pid = replacement.pid;
  record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...replacement });
  const input = { terminal: destination, expected: replacement, caller: owner };
  assert.equal((await ownership(core, { ...input, action: 'read' })).owner, null);
  assert.deepEqual((await ownership(core, { ...input, action: 'claim' })).owner, owner);
});

test('a GUI v2 helper can prepare a handoff only as its broker\'s live child', { skip: process.platform !== 'linux' && 'GUI v2 runs on Linux only' }, async () => {
  const core = fixture();
  const record = core.records.get(root);
  const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
  try {
    record.pid = process.pid;
    record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: child.pid, session, rpcOwner: process.pid });
    const prepare = pid => teleportOwnership(core, { action: 'prepare', operationId: 'gui', caller: { terminal: root, session }, pid });
    assert.match((await prepare(child.pid)).token, /^[a-f0-9]{64}$/);
    await assert.rejects(prepare(child.pid + 1), error => error.code === 'HERDR_OWNERSHIP_STALE');
    record.pid = process.ppid;
    await assert.rejects(prepare(child.pid), error => error.code === 'HERDR_OWNERSHIP_STALE');
  } finally { child.kill('SIGKILL'); await once(child, 'exit'); }
});
