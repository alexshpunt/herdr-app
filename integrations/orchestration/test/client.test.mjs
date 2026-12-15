import assert from 'node:assert/strict';
import test from 'node:test';
import { AppClient, ownsTerminal, requestViaMailbox, resolveHc, workflowSelectionError } from '../client.mjs';
import { bindPlacement } from '../orchestration.mjs';
import { reachable } from '../request.mjs';
import { copyFile, mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
test('workflow startup refuses a silently substituted model or thinking level', () => {
  const selected = { provider: 'p', id: 'model' };
  assert.equal(workflowSelectionError('p/model', 'high', selected, 'high'), undefined);
  for (const [model, level] of [[selected, 'off'], [{ provider: 'p', id: 'different' }, 'high'], [undefined, 'high']]) {
    const error = workflowSelectionError('p/model', 'high', model, level);
    assert.equal(typeof error, 'string');
    assert.ok(error.includes('p/model'));
  }
  assert.equal(workflowSelectionError(undefined, undefined, selected, 'off'), undefined);
});
test('a skinny caller record still reports when Pi is blocked on a question', async () => {
  const keys = ['HC_TERMINAL_ID', 'HC_TERMINAL_SOCKET'];
  const previous = keys.map(key => process.env[key]);
  try {
    process.env.HC_TERMINAL_ID = 't1';
    process.env.HC_TERMINAL_SOCKET = 'fixture';
    const record = { address: 't1', pid: 12, status: { state: 'blocked' }, labels: {} };
    for (const features of [[], ['terminal_get_fields']]) {
      const client = new AppClient(() => {}, 12, 'fixture', { coreFactory: () => ({
        ready: Promise.resolve({ features }),
        async call(method, params) {
          assert.equal(method, 'terminal.get');
          if (!features.length) assert.ok(!('fields' in params));
          return params.fields ? Object.fromEntries(params.fields.map(field => [field, record[field]])) : record;
        },
        close() {},
      }) });
      assert.equal((await client.owner()).status.state, 'blocked');
    }
  } finally {
    for (const [i, key] of keys.entries()) {
      if (previous[i] === undefined) delete process.env[key];
      else process.env[key] = previous[i];
    }
  }
});
test('a kept Pi publishes its session for a fallback shell; a new Pi inside that shell cannot replace it', async t => {
  const keys = { HC_TERMINAL_ID: 't1', HC_TERMINAL_SOCKET: 'fixture' };
  const old = Object.fromEntries(Object.keys(keys).map(key => [key, process.env[key]]));
  Object.assign(process.env, keys);
  t.after(() => { for (const [key, value] of Object.entries(old)) {
    if (value === undefined) delete process.env[key]; else process.env[key] = value;
  } });

  let features = ['terminal_get_fields', 'exit_fallback'];
  let owner = { address: 't1', state: 'live', pid: 12, keep: true, exit_fallback: { env_policy: 'login' } };
  const writes = [];
  const coreFactory = () => ({
    ready: Promise.resolve({ features }),
    async call(method, params) {
      if (method === 'terminal.get') {
        return params.fields ? Object.fromEntries(params.fields.map(field => [field, owner[field]])) : owner;
      }
      assert.equal(method, 'terminal.label');
      writes.push(params.labels);
      return {};
    },
    close() {},
  });
  const first = { version: 1, pid: 12, session: 'first', token: 'private' };
  await new AppClient(bindPlacement, 12, first.session, { coreFactory }).publish(first);
  assert.deepEqual(writes.at(-1), {
    'herdr.pi': JSON.stringify(first),
    'herdr.retained-pi': JSON.stringify({ version: 1, pid: 12, session: 'first' }),
  });

  const nested = { version: 1, pid: 14, session: 'second' };
  owner = { ...owner, pid: 13, foreground: { pid: 14 } };
  await new AppClient(bindPlacement, 14, nested.session, { coreFactory }).publish(nested);
  assert.deepEqual(writes.at(-1), { 'herdr.pi': JSON.stringify(nested) });

  owner = { ...owner, pid: 14, exit_fallback: undefined };
  await new AppClient(bindPlacement, 14, nested.session, { coreFactory }).publish(nested);
  assert.deepEqual(writes.at(-1), { 'herdr.pi': JSON.stringify(nested) });

  // Old cores don't know the exit_fallback projection field.
  features = ['terminal_get_fields'];
  await new AppClient(bindPlacement, 14, nested.session, { coreFactory }).publish(nested);
  assert.deepEqual(writes.at(-1), { 'herdr.pi': JSON.stringify(nested) });
});

test('an exited Pi cannot be reached through a retained shell, but its new foreground Pi can', () => {
  const identity = { version: 1, socket: 'socket', token: 'token', node: 'node', request: 'request', hc: 'hc' };
  const labels = pi => ({ 'herdr.pi': JSON.stringify({ ...identity, ...pi }) });
  const shell = { state: 'live', pid: 13, exit_fallback_started: { previous_pid: 12 } };
  const old = { pid: 12, session: 'old' };
  const fresh = { pid: 14, session: 'new' };
  // Even a reported foreground PID that still matches the exited root isn't a route.
  assert.equal(reachable({ ...shell, labels: labels(old), foreground: { pid: old.pid } }, old.pid, old.session), null);
  const reopened = { ...shell, labels: labels(fresh), foreground: { pid: fresh.pid } };
  assert.deepEqual(reachable(reopened, fresh.pid, fresh.session), { ...identity, ...fresh });
});

test('a GUI v2 launch uses the exact managed child and a current holder proof', { skip: process.platform !== 'linux' }, async t => {
  const pid = process.pid, broker = process.ppid, session = 'saved-session';
  const token = '0'.repeat(32);
  const keys = { HC_TERMINAL_ID: 't1', HC_TERMINAL_SOCKET: 'fixture', PI_HERDR_RPC_OWNER: String(broker) };
  const old = Object.fromEntries(Object.keys(keys).map(key => [key, process.env[key]]));
  Object.assign(process.env, keys);
  t.after(() => { for (const [key, value] of Object.entries(old)) {
    if (value === undefined) delete process.env[key]; else process.env[key] = value;
  } });
  const pi = { version: 1, pid, session, rpcOwner: broker, inspect: 1 };
  const rpc = { version: 1, pid, session, owner: broker, socket: '/tmp/pi-rpc-preview-aBc012/s' };
  const base = { address: 't1', keep: true, state: 'live', pid: broker, foreground: { pid: broker } };
  const valid = { ...base, exit_fallback: { env_policy: 'login' }, labels: {
    'herdr.view': 'gui-v2', 'herdr.pi': JSON.stringify(pi), 'herdr.rpc': JSON.stringify(rpc),
    'herdr.space': 'sp1', 'herdr.app': JSON.stringify({ ...route, mailbox: 'mailbox' }),
  } };
  const snapshot = { spaces: [{ id: 'm/sp1', machine: 'm', tabs: [{ id: 'm/tb1', terminals: [{ terminal: 'm/t1' }] }] }] };
  const calls = [];
  let record = valid, registered = token, observed = true;
  let stored = null, version = 0;
  const core = { close() {}, ready: Promise.resolve({ features: ['terminal_get_fields', 'exit_fallback'] }), async call(method, params) {
    calls.push([method, structuredClone(params)]);
    if (method === 'terminal.get') return record;
    if (method === 'terminal.process') {
      assert.equal(params.terminal, 't1');
      assert.equal(params.pid, pid);
      if (!params.token) return { token: registered };
      assert.equal(params.token, token);
      return { in_front: observed };
    }
    if (method === 'doc.get') return { version, value: structuredClone(stored) };
    if (method === 'doc.set') { assert.equal(params.version, version); stored = structuredClone(params.value); version++; return {}; }
    if (method === 'terminal.label') {
      if (params.labels['herdr.pi']) return {};
      const request = Object.values(stored.requests).find(entry => entry.state === 'ready');
      assert.equal(request.processToken, token);
      assert.equal(request.pid, pid);
      assert.equal(request.session, session);
      request.state = 'done';
      request.result = request.wire.ls ? snapshot : { terminal: 'm/t2', space: 'm/sp2', tab: 'm/tb2' };
      version++;
      return {};
    }
    throw new Error(`Unexpected ${method}`);
  } };
  const app = new AppClient(bindPlacement, pid, session, { coreFactory: () => core, rpc: true });
  assert.deepEqual(await app.context(), { pid, session, terminal: 'm/t1', space: 'm/sp1', tab: 'm/tb1', machine: 'm' });
  assert.equal((await app.launch({ name: 'child', folder: '/work', model: 'offline/test', thinking: 'off', message: 'Test' })).terminal, 'm/t2');
  assert.equal(calls.filter(([method]) => method === 'terminal.process').length, 6);
  await app.publish(pi);
  assert.deepEqual(calls.at(-1), ['terminal.label', { terminal: 't1', labels: {
    'herdr.pi': JSON.stringify(pi), 'herdr.retained-pi': JSON.stringify({ version: 1, pid: broker, session }),
  } }]);
  const rejected = async (target, client = app) => {
    record = target;
    calls.length = 0;
    await assert.rejects(client.context());
    assert.ok(!calls.some(([method]) => method.startsWith('doc.') || method === 'terminal.label'));
  };
  await rejected({ ...valid, address: 't9' });
  await rejected({ ...valid, pid: broker + 1 });
  await rejected({ ...valid, keep: false });
  await rejected({ ...valid, state: 'finished' });
  for (const fields of [
    { 'herdr.rpc': '' }, { 'herdr.rpc': '{' }, { 'herdr.rpc.transition': 'Returning to Pi' },
    { 'herdr.rpc': JSON.stringify({ ...rpc, pid: pid + 1 }) },
    { 'herdr.rpc': JSON.stringify({ ...rpc, session: 'old-session' }) },
    { 'herdr.rpc': JSON.stringify({ ...rpc, owner: broker + 1 }) },
    { 'herdr.pi': JSON.stringify({ ...pi, rpcOwner: broker + 1 }) },
    { 'herdr.pi': JSON.stringify({ ...pi, session: 'old-session' }) },
  ]) await rejected({ ...valid, labels: { ...valid.labels, ...fields } });
  await rejected(valid, new AppClient(bindPlacement, pid, session, { coreFactory: () => core }));
  registered = null;
  await rejected(valid);
  registered = token;
  observed = false;
  await rejected(valid);
});

test('message delivery has time for wake and Pi startup', async () => {
  const client = new AppClient(() => {}, 1, 'session');
  const calls = [];
  client.app = async (args, options) => { calls.push({ args, options }); };
  await client.command('agent.send', { message: 'hello' });
  await client.command('agent.inspect', {});
  assert.equal(calls[0].options.timeout, 70000);
  assert.equal(calls[1].options.timeout, 35000);
});
const route = { version: 1, app: 'app-a', epoch: 'epoch-a', mailbox: 'herdr.orchestration.t1' };
const identity = { pid: 12, session: 'session-a', terminal: 't1' };
function fixture({ restart = false, accepted = false, conflicts = 0, unknown = false, acknowledgementConflicts = 0, concurrentEntry, initialValue = null, refusal, hold = false } = {}) {
  let version = 0, value = structuredClone(initialValue), writes = 0;
  const calls = [];
  return {
    calls, get writes() { return writes; }, get value() { return structuredClone(value); },
    remove(id) { delete value.requests[id]; version++; },
    completeNext() {
      const request = Object.values(value.requests).filter(entry => entry.state === 'ready')
        .sort((a, b) => a.sequence - b.sequence)[0];
      assert.ok(request);
      request.state = 'done';
      request.result = { removed: request.wire.args.terminal };
      version++;
      return request.result.removed;
    },
    async call(method, args) {
    calls.push([method, structuredClone(args)]);
    if (method === 'doc.get') {
      if (value && restart) return { version, value: { version: 1, epoch: 'new-epoch', requests: {} } };
      return { version, value: structuredClone(value) };
    }
    if (method === 'doc.set') {
      if (unknown) throw Object.assign(new Error('Connection lost; effect unknown'), { code: 'disconnected' });
      const acknowledging = value && Object.keys(value.requests).some(id => value.requests[id].state === 'done' && !(id in args.value.requests));
      if (acknowledging && acknowledgementConflicts > 0) {
        if (concurrentEntry) value.requests['concurrent'] = structuredClone(concurrentEntry);
        acknowledgementConflicts--; version++;
        throw Object.assign(new Error('Concurrent edit'), { code: 'conflict' });
      }
      if (conflicts-- > 0 || args.version !== version) throw Object.assign(new Error('Concurrent edit'), { code: 'conflict' });
      writes++;
      value = structuredClone(args.value); version++;
      for (const request of Object.values(value.requests)) if (!hold && request.state === 'ready') {
        request.state = accepted ? 'accepted' : 'done';
        request.result = refusal ?? { agents: [], marker: 'origin-app' };
      }
      return { version };
    }
    if (method === 'terminal.label') return {};
    throw new Error(`Unexpected ${method}`);
  } };
}
test('ownership reports use the verified claimant and downgrade only for an older App route', async t => {
  const priorTerminal = process.env.HC_TERMINAL_ID;
  process.env.HC_TERMINAL_ID = identity.terminal;
  t.after(() => {
    if (priorTerminal === undefined) delete process.env.HC_TERMINAL_ID;
    else process.env.HC_TERMINAL_ID = priorTerminal;
  });
  const result = { state: 'queued' };
  const makeClient = (capability, core = fixture({ refusal: result })) => {
    const client = new AppClient(() => {}, identity.pid, identity.session, { coreFactory: () => ({ ...core, close() {} }) });
    client.requestOwner = async () => ({ terminal: { labels: { 'herdr.app': JSON.stringify(capability) } } });
    return { client, core };
  };
  const target = { terminal: 't2', session: 'helper', root: 't2', pid: 13 };
  const report = { customType: 'herdr-replica', content: 'Result', details: {}, wake: true };
  const input = { id: 'report-1', target, revision: 1, report, claimant: { pid: 99, session: 'not-the-caller' } };

  const legacy = makeClient(route);
  assert.deepEqual(await legacy.client.ownershipReport(input), { state: 'unsupported' });
  assert.deepEqual(legacy.core.calls, []);

  const stale = makeClient({ ...route, ownershipReports: 1, ownershipEpoch: 'old-epoch' });
  assert.deepEqual(await stale.client.ownershipReport(input), { state: 'unsupported' });
  assert.deepEqual(stale.core.calls, []);

  const reportRoute = { ...route, ownershipReports: 1, ownershipEpoch: route.epoch };
  const modern = makeClient(reportRoute);
  assert.deepEqual(await modern.client.ownershipReport(input), result);
  const [, args] = modern.core.calls.find(([method]) => method === 'doc.set');
  const [submitted] = Object.values(args.value.requests);
  assert.deepEqual(submitted.wire, { do: 'agent.ownership.report', args: {
    ...input, claimant: { pid: identity.pid, session: identity.session },
  } });

  const uncertain = makeClient(reportRoute, fixture({ unknown: true }));
  await assert.rejects(uncertain.client.ownershipReport(input), /effect unknown/u);
  assert.equal(uncertain.core.calls.filter(([method]) => method === 'doc.set').length, 1);

  const invalid = makeClient({ ...route, mailbox: '' });
  await assert.rejects(invalid.client.ownershipReport(input), /missing or invalid/u);
  assert.deepEqual(invalid.core.calls, []);
});

test('requests retain the revision of the loaded snapshot across an App update', async t => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-revision-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const oldRevision = 'a'.repeat(64), newRevision = 'b'.repeat(64);
  async function snapshot(revision) {
    const dir = path.join(root, 'herdr-orchestration-revisions', revision);
    await mkdir(dir, { recursive: true });
    for (const file of ['client.mjs', 'recovery.mjs', 'workflow-prompt.mjs']) {
      await copyFile(new URL('../' + file, import.meta.url), path.join(dir, file));
    }
    return import(pathToFileURL(path.join(dir, 'client.mjs')).href);
  }
  const oldPi = await snapshot(oldRevision);
  const updatedPi = await snapshot(newRevision);
  for (const [module, expected] of [[oldPi, oldRevision], [updatedPi, newRevision], [oldPi, oldRevision]]) {
    const core = fixture();
    await module.requestViaMailbox(core, route, identity, { do: 'agent.list', args: {} }, { timeout: 50, pollMs: 0 });
    const [, args] = core.calls.find(([method, args]) => method === 'doc.set' && Object.keys(args.value.requests).length);
    assert.equal(Object.values(args.value.requests)[0].extensionRevision, expected);
  }
});
test('a stale extension warning is retained without refusing the request', async () => {
  const warning = { code: 'HERDR_EXTENSION_STALE', message: 'Orchestration is outdated; run reload_pi.' };
  const core = fixture({ refusal: { marker: 'origin-app', orchestrationWarning: warning } });
  const result = await requestViaMailbox(core, route, identity, { do: 'agent.list', args: {} }, { timeout: 50, pollMs: 0 });
  assert.equal(result.marker, 'origin-app');
  assert.deepEqual(result.orchestrationWarning, warning);
});
test('an indeterminate guest launch reports a safe refusal', async () => {
  const core = fixture({ refusal: { error: 'Cannot determine guest status. Run reload_pi.', code: 'HERDR_GUEST_UNDETERMINED', effect: 'not-applied' } });
  await assert.rejects(requestViaMailbox(core, route, identity, { do: 'space.new', args: {} }, { timeout: 50, pollMs: 0 }), error => {
    assert.equal(error.code, 'HERDR_NOT_SUBMITTED');
    assert.equal(error.refusal.code, 'HERDR_GUEST_UNDETERMINED');
    assert.equal(error.effect, 'not-applied');
    assert.equal(error.notDispatched, true);
    return true;
  });
});
test('mailbox routes through the terminal core, not an arbitrary local App', async () => {
  const core = fixture();
  const result = await requestViaMailbox(core, route, identity, { do: 'agent.list', args: {} }, { timeout: 50, pollMs: 0 });
  assert.equal(result.marker, 'origin-app');
  const submitted = core.calls.find(([method, args]) => method === 'doc.set' && Object.keys(args.value.requests).length);
  const request = Object.values(submitted[1].value.requests)[0];
  assert.equal(request.pid, 12); assert.equal(request.session, 'session-a');
  assert.deepEqual(request.wire, { do: 'agent.list', args: {} });
  const trigger = core.calls.find(([method]) => method === 'terminal.label')[1];
  assert.equal(typeof trigger.labels['herdr.app.request'], 'string');
  assert.equal(Array.isArray(trigger.labels), false, 'core JSON labels use an object, not CLI key=value arguments');
});
test('mailbox retries explicit CAS conflicts but not unknown effects', async () => {
  const conflict = fixture({ conflicts: 1 });
  assert.equal((await requestViaMailbox(conflict, route, identity, { ls: true }, { timeout: 50, pollMs: 0 })).marker, 'origin-app');
  const unknown = fixture({ unknown: true });
  await assert.rejects(requestViaMailbox(unknown, route, identity, { do: 'tab.new', args: {} }, { timeout: 50, pollMs: 0 }), /unknown/);
  assert.equal(unknown.calls.filter(([method]) => method === 'doc.set').length, 1);
});
test('concurrent mailbox mutations survive explicit admission conflicts', async () => {
  const core = fixture();
  const calls = Array.from({ length: 6 }, (_, i) => requestViaMailbox(core, route, identity, { do: 'agent.send', args: { terminal: `t${i}` } }, { timeout: 2000, pollMs: 1 }));
  const results = await Promise.all(calls);
  assert.equal(results.length, 6);
  assert.equal(core.calls.filter(([method]) => method === 'terminal.label').length, 6);
  assert.deepEqual(core.value.requests, {});
});
test('54 parallel closes drain in FIFO while other sources complete mixed work', async () => {
  const owner = fixture({ hold: true });
  const targets = Array.from({ length: 54 }, (_, i) => `helper-${i}`);
  const closes = targets.map(terminal =>
    requestViaMailbox(owner, route, identity, { do: 'agent.remove', args: { terminal } }, { timeout: 5000, pollMs: 1 }));
  const counts = closes.map(p => p.then(result => result.removed));
  const pending = Promise.all(counts);
  const mixed = await Promise.all(['t2', 't3', 't4'].map((terminal, i) => {
    const core = fixture();
    const source = { ...route, mailbox: `herdr.orchestration.${terminal}` };
    const caller = { ...identity, terminal, session: `session-${terminal}` };
    return requestViaMailbox(core, source, caller, [
      { do: 'agent.inspect', args: { terminal: 't10' } },
      { do: 'agent.send', args: { terminal: 't11', message: 'Fixture message' } },
      { ls: true },
    ][i], { timeout: 1000, pollMs: 1 });
  }));
  assert.ok(mixed.every(result => result.marker === 'origin-app'));
  await until(() => owner.calls.filter(([method]) => method === 'terminal.label').length === 54);
  assert.equal(Object.keys(owner.value.requests).length, 54, 'nothing has to finish to admit the whole burst');
  for (const [i, target] of targets.entries()) {
    assert.equal(owner.completeNext(), target);
    assert.equal(await counts[i], target);
  }
  assert.deepEqual(await pending, targets);
  assert.deepEqual(owner.value.requests, {});
});

async function until(predicate) {
  const end = Date.now() + 2000;
  while (!predicate() && Date.now() < end) await delay(1);
  assert.ok(predicate());
}
test('contention waits until the request deadline and suggests a safe retry', async () => {
  const core = fixture({ conflicts: Infinity });
  await assert.rejects(requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: 25, pollMs: 1 }), error =>
    error.code === 'HERDR_NOT_SUBMITTED' && error.effect === 'not-applied' && error.reason === 'deadline'
    && /before its deadline/.test(error.message) && /wait.*retry/i.test(error.message));
  assert.equal(core.calls.filter(([method]) => method === 'terminal.label').length, 0);
});
test('a request can expire behind a stalled admission without running later', async () => {
  const base = fixture();
  let unblock;
  const gate = new Promise(resolve => { unblock = resolve; });
  let first = true;
  const blocked = { async call(method, args) {
    if (method === 'doc.get' && first) { first = false; await gate; }
    return base.call(method, args);
  } };
  const submit = core => requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: core === blocked ? 500 : 15, pollMs: 1 });
  const earlier = submit(blocked);
  try {
    await assert.rejects(submit(base), error => error.reason === 'deadline');
    assert.equal(base.calls.length, 0);
  } finally { unblock(); }
  await earlier;
  assert.equal(base.calls.filter(([method]) => method === 'terminal.label').length, 1);
});
test('a completed request is acknowledged after a concurrent mailbox update', async () => {
  const core = fixture({ acknowledgementConflicts: 2 });
  const result = await requestViaMailbox(core, route, identity, { do: 'agent.list', args: {} }, { timeout: 200, pollMs: 1 });
  assert.equal(result.marker, 'origin-app');
  assert.deepEqual(core.value.requests, {});
  assert.equal(core.calls.filter(([method, args]) => method === 'doc.set' && Object.keys(args.value.requests).length > 0).length, 1);
});
test('acknowledgement after a conflict preserves a concurrent request', async () => {
  const concurrentEntry = { state: 'accepted', expires: Date.now() + 5000, wire: { do: 'tab.new', args: {} } };
  const core = fixture({ acknowledgementConflicts: 1, concurrentEntry });
  const result = await requestViaMailbox(core, route, identity, { do: 'agent.list', args: {} }, { timeout: 200, pollMs: 1 });
  assert.equal(result.marker, 'origin-app');
  assert.deepEqual(core.value.requests, { concurrent: concurrentEntry });
});
test('an unconfirmed acknowledgement does not replay a completed mutation', async () => {
  const base = fixture();
  const core = { calls: base.calls, async call(method, args) {
    if (method === 'doc.set' && base.value && Object.keys(args.value.requests).length === 0) {
      base.calls.push([method, structuredClone(args)]);
      throw Object.assign(new Error('Connection lost'), { code: 'disconnected' });
    }
    return base.call(method, args);
  } };
  const result = await requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: 200, pollMs: 1 });
  assert.equal(result.marker, 'origin-app');
  assert.equal(Object.keys(base.value.requests).length, 1);
  assert.equal(core.calls.filter(([method, args]) => method === 'doc.set' && Object.keys(args.value.requests).length === 0).length, 1);
  assert.equal(core.calls.filter(([method]) => method === 'terminal.label').length, 1);
});
test('an occupied document waits for byte space without refusing an ordinary request', async () => {
  const entries = { prior: { state: 'done', expires: Date.now() + 5000, result: 'x'.repeat(899800) } };
  const core = fixture({ initialValue: { version: 1, epoch: route.epoch, requests: entries } });
  const request = requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: 500, pollMs: 5 });
  await until(() => core.calls.some(([method]) => method === 'doc.get'));
  assert.equal(core.writes, 0);
  core.remove('prior');
  assert.equal((await request).marker, 'origin-app');
  assert.deepEqual(core.value.requests, {});
});
test('an individually oversized request asks the caller to shorten it', async () => {
  const core = fixture();
  await assert.rejects(requestViaMailbox(core, route, identity, { do: 'tab.new', args: { text: 'x'.repeat(900000) } }), error =>
    error.code === 'HERDR_NOT_SUBMITTED' && error.effect === 'not-applied' && error.reason === 'size' && /shorten/i.test(error.message));
  assert.equal(core.calls.length, 0);
});
test('a still-unclaimed request is withdrawn at its deadline', async () => {
  const core = fixture({ hold: true });
  await assert.rejects(requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: 30, pollMs: 1 }), error =>
    error.code === 'HERDR_NOT_SUBMITTED' && error.effect === 'not-applied' && error.reason === 'deadline' && /was not run.*retry/i.test(error.message));
  assert.deepEqual(core.value.requests, {});
  assert.equal(core.calls.filter(([method]) => method === 'terminal.label').length, 1);
});
test('concurrent reads complete without losing or leaving results', async () => {
  const core = fixture();
  const calls = Array.from({ length: 12 }, (_, i) => requestViaMailbox(core, route, identity, { do: 'agent.inspect', args: { terminal: `t${i}` } }, { timeout: 2000, pollMs: 1 }));
  const results = await Promise.all(calls);
  assert.equal(results.length, 12);
  assert.ok(results.every(result => result.marker === 'origin-app'));
  assert.deepEqual(core.value.requests, {});
});
test('a delayed mailbox read cannot submit a mutation after the admission deadline', async () => {
  const base = fixture();
  const core = { calls: base.calls, async call(method, args) {
    if (method === 'doc.get') await new Promise(resolve => setTimeout(resolve, 30));
    return base.call(method, args);
  } };
  await assert.rejects(requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: 10, pollMs: 1 }));
  assert.equal(core.calls.filter(([method]) => method === 'doc.set' || method === 'terminal.label').length, 0);
});
test('accepted requests time out without replay and an App restart is unknown', async () => {
  const core = fixture({ accepted: true });
  await assert.rejects(requestViaMailbox(core, route, identity, { do: 'tab.new', args: {} }, { timeout: 8, pollMs: 1 }), /unknown|not confirmed/i);
  assert.equal(core.writes, 1);
  await assert.rejects(requestViaMailbox(fixture({ restart: true }), route, identity, { ls: true }, { timeout: 50, pollMs: 0 }), /restart|epoch|unknown/i);
});
test('each agent opens in a new space named after it; a fallback joins its given space', async () => {
  const app = new AppClient(() => {}, 12, 'session-a');
  const calls = [];
  app.context = async () => ({ machine: 'laptop', space: 'laptop/sp1' });
  app.command = async (name, args) => { calls.push([name, args]); return name === 'tab.new' ? { terminal: 'laptop/t3', tab: 'laptop/tb3' } : { space: 'laptop/sp2', tab: 'laptop/tb2', terminal: 'laptop/t2' }; };
  const input = { name: 'LPT-1 task', folder: '/repo', model: 'p/main', thinking: 'high', message: 'Implement LPT-1' };
  assert.equal((await app.launch(input)).space, 'laptop/sp2');
  assert.deepEqual(calls[0], ['space.new', { folder: '/repo', argv: ['pi', '--model', 'p/main', '--thinking', 'high', '--herdr-workflow-model', 'p/main', '--herdr-workflow-thinking', 'high'], task: 'Implement LPT-1', focus: false, name: 'LPT-1 task', tab: 'LPT-1 task', machine: 'laptop' }]);
  await app.launch({ ...input, machine: '' });
  assert.equal(calls[1][1].machine, '', 'an explicit empty machine selects the App\u2019s own computer');
  assert.equal((await app.launch({ ...input, space: 'laptop/sp2' })).space, 'laptop/sp2');
  assert.deepEqual([calls[2][0], calls[2][1].space, calls[2][1].focus], ['tab.new', 'laptop/sp2', false]);
  // A sub-agent's launch tells its Pi how deeply it is nested.
  await app.launch({ ...input, space: 'laptop/sp1', depth: 1 });
  assert.deepEqual(calls[3][1].argv.slice(-2), ['--herdr-depth', '1']);
  assert.equal(calls[3][1].helper, 'subagent');
  assert.equal(calls[0][1].helper, undefined);
  // `askUser` rides a helper launch, on a new space and on a fallback tab alike; without it the App keeps the helper visible.
  assert.equal('askUser' in calls[3][1], false);
  for (const askUser of [false, true]) {
    await app.launch({ ...input, depth: 1, askUser });
    await app.launch({ ...input, depth: 1, askUser, space: 'laptop/sp1' });
    assert.deepEqual(calls.slice(-2).map(([, args]) => [args.helper, args.askUser]), [['subagent', askUser], ['subagent', askUser]]);
  }
  // Only a helper launch carries it: an agent the user asked for is never marked from here.
  await app.launch({ ...input, askUser: false });
  assert.equal('askUser' in calls.at(-1)[1], false);
});
test('guest subagent launches retain their marker on a new space and a fallback tab', async () => {
  const app = new AppClient(() => {}, 12, 'session-a');
  const calls = [];
  app.context = async () => ({ machine: 'laptop' });
  app.command = async (name, args) => { calls.push([name, args]); return { terminal: 'laptop/t2', tab: 'laptop/tb2' }; };
  const input = { name: 'worker', folder: '/repo', model: 'p/main', message: 'Work', depth: 1 };
  await app.launch({ ...input, guest: true });
  await app.launch({ ...input, guest: true, space: 'laptop/sp1' });
  await app.launch(input);
  await app.launch({ ...input, guest: false });
  assert.deepEqual(calls.map(([name, args]) => [name, args.argv.includes('--herdr-guest')]), [
    ['space.new', true], ['tab.new', true], ['space.new', false], ['space.new', false],
  ]);
  assert.deepEqual(calls.map(([, args]) => args.guest), [true, true, undefined, false]);
});
test('a fallback requested as a tab preserves a terminal-only helper receipt', async () => {
  const app = new AppClient(() => {}, 12, 'session-a');
  app.command = async () => ({ terminal: 'laptop/t3' });
  const result = await app.launch({ name: 'worker', folder: '/repo', model: 'p/backup', thinking: 'high', message: 'Work', depth: 1, space: 'laptop/sp2' });
  assert.deepEqual(result, { terminal: 'laptop/t3' });
});
test('a replica opens its session copy with Pi in a new space on the caller’s machine', async () => {
  const app = new AppClient(() => {}, 12, 'session-a');
  const calls = [];
  app.context = async () => ({ machine: 'laptop', space: 'laptop/sp1' });
  app.command = async (name, args) => { calls.push([name, args]); return { terminal: 'laptop/t4', tab: 'laptop/tb4', space: 'laptop/sp2' }; };
  const input = { name: 'check-auth', session: '/home/u/.pi/agent/sessions/x/replica.jsonl', folder: '/repo', model: 'p/main', thinking: 'high', task: 'Check auth\n"quoted"' };
  assert.deepEqual(await app.replicate(input), { terminal: 'laptop/t4', tab: 'laptop/tb4', space: 'laptop/sp2' });
  assert.equal(calls[0][1].argv.filter(arg => arg === '--herdr-guest').length, 1);
  assert.deepEqual([calls[0][0], { ...calls[0][1], argv: calls[0][1].argv.filter(arg => arg !== '--herdr-guest') }],
    ['space.new', { machine: 'laptop', tab: 'check-auth', name: 'check-auth', folder: '/repo',
      argv: ['pi', '--session', input.session, '--model', 'p/main', '--thinking', 'high'], task: input.task, focus: false, helper: 'replica' }]);
  await app.replicate({ ...input, session: 'C:\\Users\\u\\s.jsonl', folder: 'C:\\repo', thinking: undefined });
  assert.equal(calls[1][1].argv.filter(arg => arg === '--herdr-guest').length, 1);
  assert.deepEqual(calls[1][1].argv.filter(arg => arg !== '--herdr-guest'), ['pi', '--session', 'C:\\Users\\u\\s.jsonl', '--model', 'p/main']);
  await app.replicate({ ...input, depth: 2 });
  assert.equal(calls[2][1].argv.filter(arg => arg === '--herdr-guest').length, 1);
  assert.equal(calls[2][1].argv[calls[2][1].argv.indexOf('--herdr-depth') + 1], '2');
  for (const bad of [{ task: ' ' }, { folder: 'repo' }, { session: '/tmp/s.txt' }, { session: 'relative.jsonl' }, { thinking: 'max' }, { model: undefined }, { depth: 0 }, { depth: '1' }])
    await assert.rejects(app.replicate({ ...input, ...bad }), /agent\.replicate/);
  assert.equal(calls.length, 3, 'invalid input launches nothing');
});
test('ownership requests authenticate the caller and operate on the target core', async () => {
  const calls = [];
  const target = { pid: 22, session: 'target-session' };
  const core = { async call(method, args) {
    calls.push([method, args]);
    if (method === 'terminal.get') return { state: 'live', pid: 22, labels: { 'herdr.pi': JSON.stringify({ version: 1, ...target }) } };
    if (method === 'doc.get') return { version: 0, value: null };
    if (method === 'doc.set') return { version: 1 };
    throw new Error(`Unexpected ${method}`);
  }, close() {} };
  const app = new AppClient(() => {}, 12, 'caller-session');
  app.owner = async () => ({ address: 't1' });
  app.context = async () => ({ terminal: 'workstation/t1' });
  app.coreFactory = () => { throw new Error('ownership must route through the App, not the caller core'); };
  app.app = async args => { const wire = JSON.parse(args[2]); return { value: await core.call(wire.method, wire.params) }; };
  const result = await app.ownership({ action: 'claim', terminal: 'remote/t9', expected: target, caller: { terminal: 'fake/t1', session: 'fake' } });
  assert.deepEqual(result.owner, { terminal: 'workstation/t1', session: 'caller-session' });
  assert.equal(calls.find(([method]) => method === 'doc.set')[1].on, 'remote');
});
test('tracked calls preserve session, tool call, and result until the exact revision is acknowledged', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-tracked-'));
  try {
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root });
    app.owner = async () => ({});
    const call = await app.tracked('agent.inspect', 'call-1', async () => ({ terminal: 'workstation/t1' }));
    const entries = await app.recoveryList();
    assert.equal(entries.length, 1);
    assert.equal(entries[0].id, call.id);
    assert.equal(entries[0].revision, call.revision);
    assert.equal(entries[0].toolCallId, 'call-1');
    assert.deepEqual(entries[0].result, call.result);
    await app.recoveryAck({ items: [{ id: call.id, revision: entries[0].revision }] });
    assert.deepEqual(await app.recoveryList(), []);
  } finally { await rm(root, { recursive: true, force: true }); }
});
for (const supportsDelete of [false, true]) test(`acknowledged receipts are reclaimed with ${supportsDelete ? 'doc.delete' : 'legacy nulling'}`, async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-tracked-'));
  const previous = process.env.HC_TERMINAL_ID;
  const documents = new Map();
  let failCleanup = true;
  const read = name => documents.get(name) ?? { version: 0, value: null };
  const core = { ready: Promise.resolve({ methods: supportsDelete ? ['doc.delete'] : [] }), close() {}, async call(method, args, timeout) {
    if (method === 'doc.get') return structuredClone(read(args.name));
    if (method === 'doc.delete') {
      assert.equal(supportsDelete, true);
      assert.ok(timeout > 37000, 'first delete may wait for core import');
      assert.equal(read(args.name).version, args.version);
      if (failCleanup) { failCleanup = false; throw Object.assign(new Error('import unavailable'), { code: 'unavailable' }); }
      documents.delete(args.name);
      return { removed: args.name };
    }
    if (method === 'doc.set') {
      const current = read(args.name);
      if (args.version !== current.version) throw Object.assign(new Error('conflict'), { code: 'conflict' });
      if (args.value === null) {
        assert.equal(supportsDelete, false);
        if (failCleanup) { failCleanup = false; throw new Error('offline'); }
      }
      documents.set(args.name, { version: current.version + 1, value: structuredClone(args.value) });
      return {};
    }
    if (method === 'terminal.label') {
      const mailbox = read('mailbox');
      for (const request of Object.values(mailbox.value.requests)) if (request.state === 'ready') {
        const receipt = read(request.receipt);
        const result = { sent: true };
        documents.set(request.receipt, { version: receipt.version + 1, value: { ...receipt.value, state: 'done', result } });
        request.state = 'done'; request.result = result;
      }
      documents.set('mailbox', { version: mailbox.version + 1, value: mailbox.value });
      return {};
    }
    throw new Error(`Unexpected ${method}`);
  } };
  try {
    process.env.HC_TERMINAL_ID = 't1';
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root, coreFactory: () => core });
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify({ ...route, mailbox: 'mailbox', receipts: 1 }) } });
    const call = await app.tracked('agent.send', 'call-1', () => app.command('agent.send', { terminal: 'workstation/t2' }));
    assert.deepEqual(call.result, { sent: true });
    const receiptName = [...documents.keys()].find(name => name.startsWith('hr.'));
    assert.equal(read(receiptName).value.state, 'done');
    assert.equal((await app.recoveryAck({ items: [{ id: call.id, revision: call.revision }] })).cleanupPending.length, 1);
    assert.equal(read(receiptName).value.state, 'done');
    assert.deepEqual(await app.recoveryAck({ items: [] }), { cleanupPending: [] });
    assert.equal(read(receiptName).value, null);
    assert.equal(documents.has(receiptName), !supportsDelete);
  } finally {
    if (previous === undefined) delete process.env.HC_TERMINAL_ID; else process.env.HC_TERMINAL_ID = previous;
    await rm(root, { recursive: true, force: true });
  }
});
test('a definitely unsubmitted tracked request exposes its recorded revision', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-tracked-'));
  try {
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root });
    app.owner = async () => ({});
    let failure;
    try { await app.tracked('agent.send', null, async () => { throw Object.assign(new Error('busy'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' }); }); }
    catch (error) { failure = error; }
    assert.equal(failure.code, 'HERDR_NOT_SUBMITTED');
    assert.equal(failure.effect, 'not-applied');
    const entry = (await app.recoveryList())[0];
    assert.equal(failure.requestId, entry.id);
    assert.equal(failure.revision, entry.revision);
  } finally { await rm(root, { recursive: true, force: true }); }
});
test('an App refusal before dispatch is recorded as not applied and can be acknowledged', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-refused-'));
  const previous = process.env.HC_TERMINAL_ID;
  const documents = new Map();
  const mailbox = fixture({ refusal: { error: 'fixture', code: 'HERDR_RECEIPT_REFUSED', effect: 'not-applied' } });
  const core = { close() {}, async call(method, args) {
    if (args.name?.startsWith('hr.')) {
      if (method === 'doc.set') { documents.set(args.name, { version: 1, value: args.value }); return {}; }
      if (method === 'doc.get') return documents.get(args.name) ?? { version: 0, value: null };
    }
    return mailbox.call(method, args);
  } };
  try {
    process.env.HC_TERMINAL_ID = 't1';
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root, coreFactory: () => core });
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify({ ...route, receipts: 1 }) } });
    let failure;
    try { await app.tracked('agent.send', null, () => app.command('agent.send', { terminal: 'workstation/t2' })); }
    catch (error) { failure = error; }
    assert.equal(failure?.code, 'HERDR_NOT_SUBMITTED');
    assert.equal(failure.effect, 'not-applied');
    assert.equal(failure.reason, 'storage');
    const [entry] = await app.recoveryList();
    assert.equal(entry.state, 'error');
    assert.deepEqual(await app.recoveryAck({ items: [{ id: entry.id, revision: entry.revision }] }), { cleanupPending: [] });
    assert.deepEqual(await app.recoveryList(), []);
    assert.equal([...documents.values()][0].value.state, 'pending');
    let composite;
    try { await app.tracked('agent.subagent', null, () => {
      app.tracking.getStore().admittedMutation = 1;
      return app.command('agent.send', { terminal: 'workstation/t2' });
    }); } catch (error) { composite = error; }
    assert.equal(composite?.code, 'HERDR_OUTCOME_UNKNOWN');
    assert.equal(composite.effect, 'unknown');
    const [partial] = await app.recoveryList();
    assert.equal(partial.state, 'unknown');
    assert.equal(partial.evidence[0].state, 'done');
    await app.recoveryAck({ items: [{ id: partial.id, revision: partial.revision }] });
    assert.deepEqual(await app.recoveryList(), []);
  } finally {
    if (previous === undefined) delete process.env.HC_TERMINAL_ID; else process.env.HC_TERMINAL_ID = previous;
    await rm(root, { recursive: true, force: true });
  }
});
test('an initial delivery failure keeps the created helper address through a tracked call', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-initial-delivery-'));
  const previous = process.env.HC_TERMINAL_ID;
  const documents = new Map();
  const address = 'workstation/t42';
  const message = `Helper ${address} was created, but its initial task could not be confirmed: broker timed out. Inspect this helper before taking further action; do not retry the launch.`;
  const mailbox = fixture({ refusal: { terminal: address, error: message, effect: 'unknown' } });
  const core = { close() {}, async call(method, args) {
    if (args.name?.startsWith('hr.')) {
      if (method === 'doc.set') { documents.set(args.name, { version: 1, value: args.value }); return {}; }
      if (method === 'doc.get') return documents.get(args.name) ?? { version: 0, value: null };
    }
    return mailbox.call(method, args);
  } };
  try {
    process.env.HC_TERMINAL_ID = 't1';
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root, coreFactory: () => core });
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify({ ...route, receipts: 1 }) } });
    for (const [operation, command] of [['agent.subagent', 'space.new'], ['agent.restore', 'agent.restore']]) {
      let failure;
      try { await app.tracked(operation, null, () => app.command(command, {})); }
      catch (error) { failure = error; }
      assert.equal(failure?.code, 'HERDR_OUTCOME_UNKNOWN');
      assert.equal(failure.effect, 'unknown');
      assert.ok(failure.message.includes(address));
      assert.ok(failure.message.includes('do not retry'));
    }
  } finally {
    if (previous === undefined) delete process.env.HC_TERMINAL_ID; else process.env.HC_TERMINAL_ID = previous;
    await rm(root, { recursive: true, force: true });
  }
});

test('a confirmed wake failure preserves the reason and message effect, but not for a composite call', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-wake-failure-'));
  const previous = process.env.HC_TERMINAL_ID;
  const documents = new Map();
  const mailbox = fixture({ refusal: { error: 'Cannot wake target; no message was sent', code: 'HERDR_WAKE_FAILED', effect: 'message-not-sent' } });
  const core = { close() {}, async call(method, args) {
    if (args.name?.startsWith('hr.')) {
      if (method === 'doc.set') { documents.set(args.name, { version: 1, value: args.value }); return {}; }
      if (method === 'doc.get') return documents.get(args.name) ?? { version: 0, value: null };
    }
    return mailbox.call(method, args);
  } };
  try {
    process.env.HC_TERMINAL_ID = 't1';
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root, coreFactory: () => core });
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify({ ...route, receipts: 1 }) } });
    let failure;
    try { await app.tracked('agent.send', null, () => app.command('agent.send', { terminal: 'workstation/t2' })); }
    catch (error) { failure = error; }
    assert.equal(failure.code, 'HERDR_WAKE_FAILED');
    assert.equal(failure.effect, 'message-not-sent');
    assert.match(failure.message, /Cannot wake/);
    const [entry] = await app.recoveryList();
    assert.equal(entry.state, 'error');
    assert.equal(entry.error.effect, 'message-not-sent');
    assert.equal(entry.revision, failure.revision);
    await app.recoveryAck({ items: [{ id: entry.id, revision: entry.revision }] });
    let composite;
    try { await app.tracked('agent.subagent', null, () => {
      app.tracking.getStore().admittedMutation = 1;
      return app.command('agent.send', { terminal: 'workstation/t2' });
    }); } catch (error) { composite = error; }
    assert.equal(composite.code, 'HERDR_OUTCOME_UNKNOWN');
    assert.equal(composite.effect, 'unknown');
  } finally {
    if (previous === undefined) delete process.env.HC_TERMINAL_ID; else process.env.HC_TERMINAL_ID = previous;
    await rm(root, { recursive: true, force: true });
  }
});

test('an App refusal of a park keeps its code and blocking items and counts as not applied', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-park-refusal-'));
  const previous = process.env.HC_TERMINAL_ID;
  const documents = new Map();
  const data = { reason: 'pending', items: [{ kind: 'shell', summary: 'npm test' }] };
  const mailbox = fixture({ refusal: { error: 'The helper has pending work', code: 'HERDR_PARK_WORKING', effect: 'not-applied', data } });
  const core = { close() {}, async call(method, args) {
    if (args.name?.startsWith('hr.')) {
      if (method === 'doc.set') { documents.set(args.name, { version: 1, value: args.value }); return {}; }
      if (method === 'doc.get') return documents.get(args.name) ?? { version: 0, value: null };
    }
    return mailbox.call(method, args);
  } };
  try {
    process.env.HC_TERMINAL_ID = 't1';
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root, coreFactory: () => core });
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify({ ...route, receipts: 1 }) } });
    let failure;
    try { await app.tracked('agent.park', null, () => app.command('agent.park', { terminal: 'workstation/t2', pid: 7, session: 's', revision: 0 })); }
    catch (error) { failure = error; }
    assert.equal(failure.code, 'HERDR_NOT_SUBMITTED');
    assert.equal(failure.effect, 'not-applied');
    assert.equal(failure.reason, 'refused');
    assert.deepEqual(failure.refusal, { code: 'HERDR_PARK_WORKING', data });
    const [entry] = await app.recoveryList();
    assert.equal(entry.state, 'error');
    assert.deepEqual(entry.error.refusal, { code: 'HERDR_PARK_WORKING', data });
    await app.recoveryAck({ items: [{ id: entry.id, revision: entry.revision }] });
    // The same refusal inside a composite call that already changed something stays unknown.
    let composite;
    try { await app.tracked('agent.subagent', null, () => {
      app.tracking.getStore().admittedMutation = 1;
      return app.command('agent.park', { terminal: 'workstation/t2', pid: 7, session: 's', revision: 0 });
    }); } catch (error) { composite = error; }
    assert.equal(composite.code, 'HERDR_OUTCOME_UNKNOWN');
  } finally {
    if (previous === undefined) delete process.env.HC_TERMINAL_ID; else process.env.HC_TERMINAL_ID = previous;
    await rm(root, { recursive: true, force: true });
  }
});

test('tracked refusals retain the reason for a safe recovery action', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-tracked-reasons-'));
  try {
    const core = { close() {}, async call() { throw new Error('storage fixture'); } };
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root, coreFactory: () => core });
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify(route) } });
    await assert.rejects(app.tracked('agent.list', null, () => app.command('agent.list')), error =>
      error.code === 'HERDR_NOT_SUBMITTED' && error.effect === 'not-applied' && error.reason === 'app-version');
    app.owner = async () => ({ labels: { 'herdr.app': JSON.stringify({ ...route, receipts: 1 }) } });
    await assert.rejects(app.tracked('agent.list', null, () => app.command('agent.list')), error =>
      error.code === 'HERDR_NOT_SUBMITTED' && error.effect === 'not-applied' && error.reason === 'storage');
  } finally { await rm(root, { recursive: true, force: true }); }
});
test('an unsubmitted refusal recovers as an error and releases its reserved slot after acknowledgement', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-tracked-'));
  try {
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root });
    app.journal.limit = 1;
    app.owner = async () => ({});
    let failure;
    try { await app.tracked('agent.send', null, async () => { throw Object.assign(new Error('busy'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' }); }); }
    catch (error) { failure = error; }
    await assert.rejects(app.tracked('agent.send', null, async () => ({ sent: true })));
    const resumed = new AppClient(() => {}, 13, 'session-a', { recoveryRoot: root });
    resumed.journal.limit = 1;
    resumed.owner = async () => ({});
    const [entry] = await resumed.recoveryList();
    assert.equal(entry.state, 'error');
    assert.equal(entry.error.code, 'HERDR_NOT_SUBMITTED');
    assert.equal(entry.error.effect, 'not-applied');
    assert.equal(entry.recoverable, true);
    assert.equal(entry.id, failure.requestId);
    await resumed.recoveryAck({ items: [{ id: entry.id, revision: entry.revision }] });
    const next = await resumed.tracked('agent.list', null, async () => ({ agents: [] }));
    assert.deepEqual(next.result, { agents: [] });
  } finally { await rm(root, { recursive: true, force: true }); }
});
test('a compound tracked call reports unknown after a previously admitted mutation', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-tracked-'));
  try {
    const app = new AppClient(() => {}, 12, 'session-a', { recoveryRoot: root });
    app.owner = async () => ({});
    let error;
    try { await app.tracked('agent.subagent', null, async () => {
      app.tracking.getStore().admittedMutation = true;
      throw Object.assign(new Error('not submitted'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' });
    }); } catch (value) { error = value; }
    assert.equal(error.code, 'HERDR_OUTCOME_UNKNOWN');
    assert.equal(error.effect, 'unknown');
    assert.equal((await app.recoveryList())[0].id, error.requestId);
  } finally { await rm(root, { recursive: true, force: true }); }
});
test('tracked requests add their durable receipt before dispatch', async () => {
  const core = fixture();
  const prepared = [];
  const result = await requestViaMailbox(core, route, identity, { do: 'agent.list', args: {} }, {
    timeout: 200, pollMs: 1,
    prepareReceipt: async id => { prepared.push(id); return `hr.${'a'.repeat(28)}`; },
  });
  assert.equal(result.marker, 'origin-app');
  const written = core.calls.find(([method, args]) => method === 'doc.set' && Object.keys(args.value.requests).length);
  const [id, request] = Object.entries(written[1].value.requests)[0];
  assert.deepEqual(prepared, [id]);
  assert.equal(request.receipt, `hr.${'a'.repeat(28)}`);
});
test('a missing route refuses instead of contacting an unrelated App', async () => {
  await assert.rejects(requestViaMailbox(fixture(), undefined, identity, { ls: true }), /reload|route/i);
});
test('direct launches find hc without a login-shell PATH', async () => {
  const home = await mkdtemp(path.join(tmpdir(), 'herdr-hc-path-'));
  try {
    const directory = process.platform === 'win32' ? path.join(home, 'AppData', 'Local', 'Programs', 'herdr-core') : path.join(home, '.local', 'bin');
    await mkdir(directory, { recursive: true });
    const command = path.join(directory, process.platform === 'win32' ? 'hc.exe' : 'hc');
    await writeFile(command, 'fixture');
    assert.equal(resolveHc({ home, env: { PATH: '' } }), command);
    assert.equal(resolveHc({ home, env: { PATH: '', HC_BIN: 'explicit-hc' } }), 'explicit-hc');
  } finally { await rm(home, { recursive: true, force: true }); }
});test('only the terminal root or foreground process owns a Herdr terminal', () => {
  assert.equal(ownsTerminal({ pid: 12, foreground: { pid: 30 } }, 12), true);
  assert.equal(ownsTerminal({ pid: 10, foreground: { pid: 12 } }, 12), true);
  // A replicate copy runs behind a wrapper shell that is the foreground process.
  assert.equal(ownsTerminal({ pid: 10, foreground: { pid: 11 } }, 12), false);
  assert.equal(ownsTerminal({ pid: 10 }, 12), false);
});
