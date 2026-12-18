import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import test from 'node:test';
import { ownership } from '../ownership.mjs';

const target = { pid: 22, session: 'worker' };
const alice = { terminal: 'workstation/t1', session: 'alice' };
const bob = { terminal: 'workstation/t2', session: 'bob' };
function fixture(options = {}) {
  const { marker, unknown = false, others = {} } = options;
  let value = null, version = 0, writes = 0;
  const record = { address: 't9', state: 'live', pid: 22, labels: {
    'herdr.pi': JSON.stringify({ version: 1, ...target }),
    ...(marker ? { 'herdr.helper-owner': JSON.stringify(marker) } : {}),
  } };
  const calls = [];
  return { record, calls, get writes() { return writes; }, async call(method, args) {
    calls.push([method, structuredClone(args)]);
    if (method === 'terminal.get') {
      let result;
      if (args.terminal in others) {
        if (others[args.terminal] instanceof Error) throw others[args.terminal];
        result = structuredClone(others[args.terminal]);
      } else result = structuredClone(record);
      if (args.identity === true) {
        let proof;
        if (result.state !== 'live') proof = { state: 'not-live', reason: 'state' };
        else if (!('identity' in options)) proof = { state: 'unavailable', reason: 'proof' };
        else {
          try {
            proof = typeof options.identity === 'function' ? options.identity(args) : options.identity;
          } catch { proof = { state: 'unavailable', reason: 'proof' }; }
          if (proof instanceof Error || proof === undefined) proof = { state: 'unavailable', reason: 'proof' };
        }
        result.ownershipIdentity = structuredClone(proof);
      }
      return result;
    }
    if (method === 'doc.get') return { value: structuredClone(value), version };
    if (method === 'doc.set') {
      writes++;
      if (unknown) throw Object.assign(new Error('transport failed'), { code: 'transport' });
      if (args.version !== version) throw Object.assign(new Error('conflict'), { code: 'conflict' });
      value = structuredClone(args.value); return { version: ++version };
    }
    throw Error(`unexpected ${method}`);
  } };
}
const run = (core, action, caller = alice, expected = target, revision) => ownership(core, { action, terminal: 'remote/t9', caller, expected, revision });

test('ownership records a tamed relation atomically with the current owner', async () => {
  const core = fixture();
  await run(core, 'claim', alice);
  const write = core.calls.find(([method]) => method === 'doc.set')[1];
  assert.equal(write.value.relation, 'tamed');
  assert.deepEqual(write.value.owner, alice);
  await run(core, 'release', alice, target, 1);
  const release = core.calls.filter(([method]) => method === 'doc.set').at(-1)[1];
  assert.equal(release.value.relation, null);
  assert.equal(release.value.owner, null);
});

test('a free agent can be claimed by only one simultaneous caller', async () => {
  const core = fixture();
  const results = await Promise.allSettled([run(core, 'claim', alice), run(core, 'claim', bob)]);
  assert.equal(results.filter(x => x.status === 'fulfilled').length, 1);
  assert.equal(results.filter(x => x.status === 'rejected').length, 1);
  assert.ok([alice.session, bob.session].includes((await run(core, 'read')).owner.session));
  for (const [, args] of core.calls.filter(([name]) => name.startsWith('doc.'))) {
    assert.equal(args.on, 'remote');
    assert.ok(args.name.length <= 32);
  }
});

test('initial launch ownership prevents adoption until the owner releases it', async () => {
  const core = fixture({ marker: alice });
  assert.equal((await run(core, 'read')).owner.session, alice.session);
  await assert.rejects(run(core, 'claim', bob));
  await run(core, 'release', alice, target, (await run(core, 'read')).revision);
  assert.equal((await run(core, 'read')).owner, null);
  assert.equal((await run(core, 'claim', bob)).owner.session, bob.session);
  await assert.rejects(run(core, 'release', alice));
});

const ownerPi = { version: 1, pid: 7, session: alice.session };
const ownerRecord = (extra = {}) => ({ address: 't1', state: 'live', pid: 7, foreground: { pid: 7 }, labels: { 'herdr.pi': JSON.stringify(ownerPi) }, ...extra });
const gone = {
  'a terminal that no longer exists': Object.assign(new Error('not found'), { code: 'not_found' }),
  'a finished terminal': ownerRecord({ state: 'finished', pid: null, foreground: null }),
  'a Pi that exited and left its shell': ownerRecord({ pid: 3, foreground: { pid: 3 } }),
  'a Pi killed by a signal': ownerRecord({ pid: 3, foreground: { pid: 5 }, _herdr_pi_crash: { signal: 9, pid: 7, session: alice.session } }),
};
for (const [name, state] of Object.entries(gone)) {
  test(`${name} no longer owns its helper: another agent claims it and releases it`, async () => {
    const core = fixture({ marker: alice, others: { [alice.terminal]: state } });
    const claimed = await run(core, 'claim', bob);
    assert.equal(claimed.owner.session, bob.session);
    const released = await run(core, 'release', bob, target, claimed.revision);
    assert.equal(released.owner, null);
  });
  test(`${name} can have its helper released by someone else, once, at the read revision`, async () => {
    const core = fixture({ marker: alice, others: { [alice.terminal]: state } });
    const { revision } = await run(core, 'read');
    await assert.rejects(run(core, 'release', bob, target, revision + 1), error => error.code === 'HERDR_OWNERSHIP_STALE');
    assert.equal((await run(core, 'release', bob, target, revision)).owner, null);
  });
}

test('a live, sleeping, replaced or unreadable owner keeps its helper', async () => {
  const alive = {
    'a running Pi': ownerRecord(),
    'a foreground process that is not the terminal shell': ownerRecord({ pid: 3, foreground: { pid: 5 } }),
    'a sleeping owner': ownerRecord({ state: 'asleep', pid: null, foreground: null }),
    'a waking owner': ownerRecord({ state: 'waking', pid: null, foreground: null }),
    'a replaced session': ownerRecord({ pid: 3, foreground: { pid: 3 }, labels: { 'herdr.pi': JSON.stringify({ ...ownerPi, session: 'replacement' }) } }),
    'a Pi still starting': ownerRecord({ labels: {} , pid: 3, foreground: { pid: 3 } }),
    'a failed read': Object.assign(new Error('transport failed'), { code: 'transport' }),
  };
  for (const [name, state] of Object.entries(alive)) {
    const core = fixture({ marker: alice, others: { [alice.terminal]: state } });
    await assert.rejects(run(core, 'claim', bob), error => error.code === 'HERDR_OWNERSHIP_BUSY', name);
    await assert.rejects(run(core, 'release', bob, target, 0), error => error.code === 'HERDR_OWNERSHIP_NOT_OWNER', name);
    assert.equal(core.writes, 0, name);
  }
});

test('repeating a claim by the owner does not write again', async () => {
  const core = fixture();
  await run(core, 'claim');
  const writes = core.writes;
  await run(core, 'claim');
  assert.equal(core.writes, writes);
});

test('ownership revisions distinguish release and later reacquisition by the same owner', async () => {
  const core = fixture();
  const first = await run(core, 'claim');
  await run(core, 'release', alice, target, first.revision);
  const second = await run(core, 'claim');
  assert.notEqual(first.revision, second.revision);
  await assert.rejects(run(core, 'release', alice, target, first.revision));
  assert.equal((await run(core, 'read')).revision, second.revision);
});

test('an uncertain write is not retried', async () => {
  const core = fixture({ unknown: true });
  await assert.rejects(run(core, 'claim'), error => error.effect === 'unknown');
  assert.equal(core.writes, 1);
});

test('sleeping and waking helpers retain ownership and reject a stale identity', async () => {
  const core = fixture({ marker: alice });
  for (const state of ['asleep', 'waking']) {
    core.record.state = state;
    core.record.pid = null;
    assert.equal((await run(core, 'read')).owner.session, alice.session);
    await assert.rejects(run(core, 'read', alice, { pid: 23, session: 'worker' }), error => error.code === 'HERDR_OWNERSHIP_STALE');
  }
  const revision = (await run(core, 'read')).revision;
  await run(core, 'release', alice, target, revision);
  assert.equal((await run(core, 'claim', bob)).owner.session, bob.session);
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: 23, session: 'replacement' });
  await assert.rejects(run(core, 'release', bob, target, 2), error => error.code === 'HERDR_OWNERSHIP_STALE');
});

test('the owner can read a finished helper for its final stop but cannot claim it', async () => {
  const core = fixture({ marker: alice });
  core.record.state = 'finished';
  core.record.pid = null;
  assert.equal((await run(core, 'read')).owner.session, alice.session);
  await assert.rejects(run(core, 'claim', bob));
});
test('shell recovery after a signal allows the owner to read the old Pi but not claim it', async () => {
  const core = fixture({ marker: alice });
  core.record.pid = 50;
  core.record.foreground = { pid: 50 };
  core.record._herdr_pi_crash = { ...target, signal: 9 };
  assert.equal((await run(core, 'read')).owner.session, alice.session);
  await assert.rejects(run(core, 'claim', bob), error => error.code === 'HERDR_OWNERSHIP_STALE');
  core.record._herdr_pi_crash.session = 'another-session';
  await assert.rejects(run(core, 'read'), error => error.code === 'HERDR_OWNERSHIP_STALE');
});
test('a finished helper can be checked before its Pi identity was observed', async () => {
  const core = fixture({ marker: alice });
  core.record.state = 'finished';
  core.record.pid = null;
  const result = await ownership(core, { action: 'read', terminal: 'remote/t9', caller: alice });
  assert.equal(result.owner.session, alice.session);
});
test('an early-exited helper without a Pi label retains its initial owner', async () => {
  const core = fixture({ marker: alice });
  core.record.state = 'finished';
  core.record.pid = null;
  delete core.record.labels['herdr.pi'];
  const args = { terminal: 'remote/t9', caller: alice };
  assert.equal((await ownership(core, { ...args, action: 'read' })).owner.session, alice.session);
  await assert.rejects(ownership(core, { ...args, action: 'claim' }));
});
test('a stale Pi identity is refused before changing ownership', async () => {
  const core = fixture();
  await assert.rejects(run(core, 'claim', alice, { pid: 42, session: 'worker' }));
  assert.equal(core.writes, 0);
  await run(core, 'claim');
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: 22, session: 'replacement' });
  await assert.rejects(run(core, 'release', alice, target, 1));
});

test('a replacement session can be claimed after earlier ownership', async () => {
  const core = fixture({ marker: alice });
  await run(core, 'release', alice, target, (await run(core, 'read')).revision);
  const replacement = { pid: 22, session: 'replacement' };
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...replacement, helperSession: target.session });
  assert.equal((await run(core, 'read', bob, replacement)).owner, null);
  const result = await run(core, 'claim', bob, replacement);
  assert.equal(result.owner.session, bob.session);
  await assert.rejects(run(core, 'release', alice, replacement, result.revision));
});

test('initial launch ownership does not carry into a replacement session', async () => {
  const core = fixture({ marker: alice });
  const replacement = { pid: 22, session: 'replacement' };
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...replacement, helperSession: target.session });
  assert.equal((await run(core, 'read', bob, replacement)).owner, null);
  assert.equal((await run(core, 'claim', bob, replacement)).owner.session, bob.session);
});

// GUI v2: the terminal's process is the broker and the Pi is the broker's child.
const linux = { skip: process.platform !== 'linux' && 'GUI v2 runs on Linux only' };
async function guiV2(core, body) {
  const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
  try {
    core.record.pid = process.pid;
    core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: child.pid, session: target.session, rpcOwner: process.pid });
    return await body({ pid: child.pid, session: target.session });
  } finally { child.kill('SIGKILL'); await once(child, 'exit'); }
}

const localAlice = { terminal: 'remote/t1', session: alice.session };
test('a GUI v2 helper whose Pi is its broker\'s child can be read and claimed', linux, async () => {
  const core = fixture({ marker: alice });
  await guiV2(core, async identity => {
    assert.equal((await run(core, 'read', localAlice, identity)).owner.session, alice.session);
    await assert.rejects(run(core, 'claim', bob, identity), error => error.code === 'HERDR_OWNERSHIP_BUSY');
    await run(core, 'release', alice, identity, 0);
    assert.equal((await run(core, 'claim', bob, identity)).owner.session, bob.session);
    assert.ok(core.calls.filter(([method]) => method === 'terminal.get').every(([, args]) => args.identity === undefined));
    assert.ok(!core.calls.some(([method]) => method === 'terminal.identity'));
  });
});

test('an unqualified local GUI v2 helper keeps the local /proc route', linux, async () => {
  const caller = { terminal: 't1', session: alice.session };
  const core = fixture({ marker: caller });
  await guiV2(core, async identity => {
    const result = await ownership(core, { action: 'read', terminal: 't9', caller, expected: identity });
    assert.equal(result.owner.session, caller.session);
    assert.ok(core.calls.filter(([method]) => method === 'terminal.get').every(([, args]) => args.identity === undefined));
    assert.ok(!core.calls.some(([method]) => method === 'terminal.identity'));
  });
});

test('a GUI v2 identity is refused when its parent is not the recorded broker', linux, async () => {
  const core = fixture({ marker: alice });
  await guiV2(core, async identity => {
    core.record.pid = process.ppid;
    await assert.rejects(run(core, 'read', localAlice, identity), error => error.code === 'HERDR_OWNERSHIP_STALE');
    core.record.pid = process.pid;
    core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...identity, rpcOwner: process.ppid });
    await assert.rejects(run(core, 'read', localAlice, identity), error => error.code === 'HERDR_OWNERSHIP_STALE');
    assert.ok(!core.calls.some(([method]) => method === 'terminal.identity'));
  });
});

test('a GUI v2 identity is refused once its Pi has exited', linux, async () => {
  const core = fixture({ marker: alice });
  let identity;
  await guiV2(core, async value => { identity = value; });
  await assert.rejects(run(core, 'read', localAlice, identity), error => error.code === 'HERDR_OWNERSHIP_STALE');
});

// Remote GUI v2: only the target machine's proof can establish the broker child.
const remoteTarget = { pid: 999999, session: 'remote-worker' };
const remoteAlice = { terminal: 'laptop-wsl/t1', session: 'alice' };
const remoteBob = { terminal: 'laptop-wsl/t2', session: 'bob' };
function remoteFixture(options = {}) {
  const core = fixture(options);
  core.record.address = 'zinpc-wsl/t9';
  core.record.pid = 999998;
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...remoteTarget, rpcOwner: 999998 });
  return core;
}
const runRemote = (core, action = 'read', caller = remoteAlice, expected = remoteTarget, revision) => ownership(core, { action, terminal: 'zinpc-wsl/t9', caller, expected, revision });
const remoteProof = (extra = {}) => ({ state: 'live', terminal: 'zinpc-wsl/t9', pid: remoteTarget.pid, session: remoteTarget.session, brokerPid: 999998, ...extra });

test('a remote GUI v2 helper is read only with matching target-machine proof folded into terminal.get', async () => {
  const seen = [];
  const core = remoteFixture({ marker: remoteAlice, identity(args) { seen.push(args); return remoteProof(); } });
  assert.equal((await runRemote(core)).owner.session, remoteAlice.session);
  assert.deepEqual(seen, [{ terminal: 'zinpc-wsl/t9', identity: true }]);
  assert.deepEqual(core.calls.map(([method]) => method), ['terminal.get', 'doc.get']);
  assert.equal(core.writes, 0);
});

test('a cross-machine read resolved by the authoritative record still uses only two mailbox ops', async () => {
  const core = fixture({ marker: remoteAlice });
  assert.equal((await run(core, 'read', remoteAlice, target)).owner.session, remoteAlice.session);
  assert.deepEqual(core.calls.map(([method]) => method), ['terminal.get', 'doc.get']);
  assert.equal(core.calls[0][1].identity, true);
});

test('remote claim and release keep caller-local validation and never ask the read-only proof', async () => {
  const core = remoteFixture({ marker: remoteAlice, identity() { throw new Error('mutation must not probe'); } });
  await assert.rejects(runRemote(core, 'claim'), error => error.code === 'HERDR_OWNERSHIP_STALE');
  await assert.rejects(runRemote(core, 'release', remoteAlice, remoteTarget, 0), error => error.code === 'HERDR_OWNERSHIP_STALE');
  assert.equal(core.writes, 0);
  assert.ok(core.calls.filter(([method]) => method === 'terminal.get').every(([, args]) => args.identity === undefined));
  assert.ok(!core.calls.some(([method]) => method === 'terminal.identity'));
});

test('a remote GUI v2 helper is refused even when a local process collides with its broker pid', linux, async () => {
  const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
  try {
    const core = remoteFixture({ marker: remoteAlice, identity: { state: 'not-live', reason: 'missing' } });
    core.record.pid = process.pid;
    core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: child.pid, session: remoteTarget.session, rpcOwner: process.pid });
    await assert.rejects(runRemote(core, 'read', remoteAlice, { pid: child.pid, session: remoteTarget.session }), error => error.code === 'HERDR_OWNERSHIP_STALE');
    assert.ok(core.calls.some(([method, args]) => method === 'terminal.get' && args.identity === true));
    assert.ok(!core.calls.some(([method]) => method === 'terminal.identity'));
  } finally { child.kill('SIGKILL'); await once(child, 'exit'); }
});

test('remote target proof mismatches and unavailable results fail closed without writes', async () => {
  const cases = [
    ['not-live child', { state: 'not-live', reason: 'child' }, 'HERDR_OWNERSHIP_STALE'],
    ['not-live missing', { state: 'not-live', reason: 'missing' }, 'HERDR_OWNERSHIP_STALE'],
    ['not-live without reason', { state: 'not-live' }, 'HERDR_OWNERSHIP_UNAVAILABLE'],
    ['unsupported probe platform', { state: 'not-live', reason: 'platform' }, 'HERDR_OWNERSHIP_UNAVAILABLE'],
    ['replaced session', remoteProof({ session: 'replacement' }), 'HERDR_OWNERSHIP_STALE'],
    ['wrong Pi pid', remoteProof({ pid: 999997 }), 'HERDR_OWNERSHIP_STALE'],
    ['wrong broker pid', remoteProof({ brokerPid: 999997 }), 'HERDR_OWNERSHIP_STALE'],
    ['malformed proof terminal', remoteProof({ terminal: 'zinpc-wsl/t8' }), 'HERDR_OWNERSHIP_UNAVAILABLE'],
    ['malformed proof', { ok: true }, 'HERDR_OWNERSHIP_UNAVAILABLE'],
    ['unavailable state', { state: 'unavailable' }, 'HERDR_OWNERSHIP_UNAVAILABLE'],
    ['unavailable platform probe', { state: 'unavailable', reason: 'platform' }, 'HERDR_OWNERSHIP_UNAVAILABLE'],
    ['transport error', Object.assign(new Error('timeout'), { code: 'transport' }), 'HERDR_OWNERSHIP_UNAVAILABLE'],
  ];
  for (const [name, identity, code] of cases) {
    const core = remoteFixture({ marker: remoteAlice, identity });
    await assert.rejects(runRemote(core), error => error.code === code, name);
    assert.equal(core.writes, 0, name);
  }
});

test('a finished remote helper reads without probing the target machine', async () => {
  let probed = false;
  const core = remoteFixture({ marker: remoteAlice, identity() { probed = true; return remoteProof(); } });
  core.record.state = 'finished';
  core.record.pid = null;
  assert.equal((await runRemote(core)).owner.session, remoteAlice.session);
  assert.equal(probed, false);
});

test('an unverifiable remote owner stays alive for a claim', async () => {
  const ownerRecord = { address: 'laptop-wsl/t1', state: 'live', pid: 999998, foreground: null, labels: { 'herdr.pi': JSON.stringify({ version: 1, pid: 999999, session: remoteAlice.session, rpcOwner: 999998 }) } };
  const core = fixture({ marker: remoteAlice, others: { [remoteAlice.terminal]: ownerRecord }, identity() { throw new Error('ownerGone must not use the read proof'); } });
  await assert.rejects(run(core, 'claim', bob), error => error.code === 'HERDR_OWNERSHIP_BUSY');
  assert.ok(core.calls.filter(([method]) => method === 'terminal.get').every(([, args]) => args.identity === undefined));
  assert.ok(!core.calls.some(([method]) => method === 'terminal.identity'));
});

test('a changed pid, session, broker, replacement or disconnection is seen on the next read without a cache', async () => {
  let proof = remoteProof();
  const core = remoteFixture({ marker: remoteAlice, identity: () => proof });
  const read = (expected = remoteTarget, caller = remoteAlice) => runRemote(core, 'read', caller, expected);
  assert.equal((await read()).owner.session, remoteAlice.session);

  proof = { state: 'unavailable', reason: 'probe' };
  await assert.rejects(read(), error => error.code === 'HERDR_OWNERSHIP_UNAVAILABLE');
  proof = remoteProof();
  assert.equal((await read()).owner.session, remoteAlice.session);

  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: 999997, session: remoteTarget.session, rpcOwner: 999998 });
  await assert.rejects(read({ pid: 999997, session: remoteTarget.session }), error => error.code === 'HERDR_OWNERSHIP_STALE');
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...remoteTarget, rpcOwner: 999998 });
  assert.equal((await read()).owner.session, remoteAlice.session);

  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, pid: remoteTarget.pid, session: 'replacement', rpcOwner: 999998 });
  await assert.rejects(read({ pid: remoteTarget.pid, session: 'replacement' }), error => error.code === 'HERDR_OWNERSHIP_STALE');
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...remoteTarget, rpcOwner: 999998 });
  assert.equal((await read()).owner.session, remoteAlice.session);

  core.record.pid = 999997;
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...remoteTarget, rpcOwner: 999997 });
  await assert.rejects(read(), error => error.code === 'HERDR_OWNERSHIP_STALE');
  core.record.pid = 999998;
  core.record.labels['herdr.pi'] = JSON.stringify({ version: 1, ...remoteTarget, rpcOwner: 999998 });
  assert.equal((await read()).owner.session, remoteAlice.session);

  core.record.state = 'finished';
  core.record.pid = null;
  assert.equal((await read()).owner.session, remoteAlice.session);
});
