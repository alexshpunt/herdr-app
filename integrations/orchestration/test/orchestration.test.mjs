import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { Orchestrator, startupOutcome, bindPlacement } from '../orchestration.mjs';

const origin = { pid: 12, session: 'caller', terminal: 'm/t1', machine: 'm', space: 'm/sp1' };
const config = { version: 1, profiles: [{ id: 'feature', name: 'Features', model: 'p/main', fallbackModel: 'p/backup', thinking: 'high' }] };
const record = startup => ({ terminal: 'm/t2', tab: 'm/tb2', space: 'm/sp1', state: 'live', pid: 22, session: 'child', startup });
function client(states = [record('started')]) {
  const calls = [];
  return { calls, context: async () => origin, workflowSnapshot: async profile => {
      const row = config.profiles.find(row => row.id === profile);
      if (!row) throw new Error(`Unknown workflow profile ${profile}. Current profiles: feature. Read herdr:profiles for what each is for.`);
      return row;
    },
    launch: async args => { calls.push(['launch', args]); return { terminal: 'm/t2', tab: 'm/tb2', space: 'm/sp1' }; },
    inspect: async () => states.length > 1 ? states.shift() : states[0],
    remove: async args => { calls.push(['remove', args]); },
    send: async args => { calls.push(['send', args]); }, stop: async args => { calls.push(['stop', args]); },
  };
}
const input = { requestId: 'LPT-1', name: 'LPT-1 task', folder: '/repo', profile: 'feature', message: 'Implement task LPT-1' };
async function fixture(run) {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-orchestration-unit-'));
  try { await run(root); } finally { await rm(root, { recursive: true, force: true }); }
}
test('a verified caller still needs an unambiguous live App placement', () => {
  const terminal = { address: 't1', state: 'live', labels: { 'herdr.space': 'sp1' } };
  const snapshot = { spaces: [{ id: 'm/sp1', machine: 'm', tabs: [{ id: 'm/tb1', terminals: [{ terminal: 'm/t1', pane: 'm/p1' }] }] }] };
  assert.equal(bindPlacement(snapshot, terminal, 12, 's').terminal, 'm/t1');
  assert.throws(() => bindPlacement(snapshot, { ...terminal, state: 'finished' }, 12, 's'), /not live/);
  assert.throws(() => bindPlacement({ spaces: [...snapshot.spaces, ...snapshot.spaces] }, terminal, 12, 's'), /unambiguous/);
});
test('a paneless caller requires a unique matching terminal and App route', () => {
  const terminal = { address: 't1', state: 'live', labels: { 'herdr.app': 'route-a' } };
  const entry = { terminal: 'm/t1', route: 'route-a', machine: 'm' };
  const snapshot = { spaces: [], paneless: [entry] };
  assert.deepEqual(bindPlacement(snapshot, terminal, 12, 's'), { pid: 12, session: 's', terminal: 'm/t1', machine: 'm' });
  assert.throws(() => bindPlacement({ ...snapshot, paneless: [{ ...entry, route: 'route-b' }] }, terminal, 12, 's'), /unambiguous/);
  assert.throws(() => bindPlacement({ ...snapshot, paneless: [entry, entry] }, terminal, 12, 's'), /unambiguous/);
  assert.throws(() => bindPlacement(snapshot, { ...terminal, labels: {} }, 12, 's'), /unambiguous/);
  assert.throws(() => bindPlacement(snapshot, { ...terminal, address: 't2' }, 12, 's'), /unambiguous/);
});
test('paneless launch receipts support startup observation and fallback', () => fixture(async root => {
  const api = client([record('failed'), record('failed'), record('started')]);
  let next = 1;
  api.launch = async args => { api.calls.push(['launch', args]); return { terminal: `m/t${++next}` }; };
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input, undefined, undefined, { depth: 1 });
  assert.equal(result.outcome, 'started');
  assert.equal(result.terminal, 'm/t3');
  assert.equal(result.retainedPrimary.terminal, 'm/t2');
  assert.deepEqual(api.calls.filter(([kind]) => kind === 'launch').map(([, args]) => args.space), [undefined, undefined]);
  assert.equal((await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 1 })).reused, true);
}));
test('partial pane launch receipts remain unconfirmed', () => fixture(async root => {
  const api = client();
  api.launch = async () => ({ terminal: 'm/t2', tab: 'm/tb2' });
  const result = await new Orchestrator(api, root).create(input);
  assert.equal(result.outcome, 'unknown');
  assert.match(result.detail, /launch result space/);
}));
test('first successful response is a permanent startup boundary', () => {
  assert.equal(startupOutcome({ state: 'live', startup: 'started', status: 'error' }), 'started');
  assert.equal(startupOutcome({ state: 'live', startup: 'failed' }), 'model-failed');
  assert.equal(startupOutcome({ state: 'live', status: 'blocked' }), 'blocked');
  assert.equal(startupOutcome({ state: 'live', status: 'error' }), 'pending');
  assert.equal(startupOutcome({ state: 'finished', startup: 'started' }), 'started');
});
test('request receipts survive reload and prevent duplicate launches', () => fixture(async root => {
  const api = client();
  const first = await new Orchestrator(api, root, { pollMs: 0 }).create(input);
  const second = await new Orchestrator(api, root).create(input);
  assert.equal(first.outcome, 'started');
  assert.equal(second.reused, true);
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
  await assert.rejects(new Orchestrator(api, root).create({ ...input, message: 'different task' }), /different/);
}));
test('a request cannot be replayed with a different helper depth', () => fixture(async root => {
  const api = client();
  await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 1 });
  await assert.rejects(new Orchestrator(api, root).create(input, undefined, undefined, { depth: 2 }));
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
}));
test('a caller cannot put an agent into an existing space', () => fixture(async root => {
  const api = client();
  await new Orchestrator(api, root, { pollMs: 0 }).create({ ...input, space: 'm/sp1', newSpace: { name: 'shared' } });
  assert.equal(api.calls[0][1].space, undefined);
}));
test('concurrent same-key calls start one agent while other callers read its receipt', () => fixture(async root => {
  const api = client();
  const results = await Promise.allSettled(Array.from({ length: 4 }, () => new Orchestrator(api, root).create(input)));
  assert.ok(results.some(result => result.status === 'fulfilled' && result.value.outcome === 'started'), JSON.stringify(results, (_, value) => value instanceof Error ? String(value) : value));
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
  const retry = await new Orchestrator(api, root).create(input);
  assert.equal(retry.outcome, 'started');
  assert.equal(retry.reused, true);
}));
test('only explicit first-response failure starts fallback, exactly once', () => fixture(async root => {
  const api = client([record('failed'), record('failed'), record('started')]);
  let next = 1;
  api.launch = async args => { api.calls.push(['launch', args]); return { terminal: `m/t${++next}`, tab: `m/tb${next}`, space: 'm/sp1' }; };
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input);
  assert.equal(result.outcome, 'started');
  assert.equal(result.model, 'p/backup');
  assert.deepEqual(api.calls.filter(c => c[0] === 'launch').map(c => c[1].model), ['p/main', 'p/backup']);
  // The primary gets a space of its own; its fallback joins the primary there.
  assert.deepEqual(api.calls.filter(c => c[0] === 'launch').map(c => c[1].space), [undefined, 'm/sp1']);
  assert.equal(api.calls.filter(c => c[0] === 'remove').length, 0);
  assert.equal(result.retainedPrimary.terminal, 'm/t2');
}));
test('a role snapshot is reused for fallback and a repeated request does not read the edited role', () => fixture(async root => {
  const api = client([record('failed'), record('failed'), record('started')]);
  const promptRef = 'replace:fedcba9876543210fedcba9876543210';
  let snapshots = 0;
  api.workflowSnapshot = async (id, machine) => {
    assert.equal(id, input.profile);
    assert.equal(machine, 'remote');
    return { ...config.profiles[0], promptRef: snapshots++ ? 'append:different' : promptRef };
  };
  const args = { ...input, machine: 'remote' };
  const first = await new Orchestrator(api, root, { pollMs: 0 }).create(args);
  assert.equal(first.outcome, 'started');
  assert.equal(first.fallbackUsed, true);
  assert.equal(JSON.stringify(first).includes(promptRef), false);
  assert.deepEqual(api.calls.filter(c => c[0] === 'launch').map(([, launch]) => [launch.machine, launch.promptRef]), [
    ['remote', promptRef], ['remote', promptRef],
  ]);
  assert.equal((await new Orchestrator(api, root).create(args)).reused, true);
  assert.equal(snapshots, 1);
}));

test('a target staging failure refuses before submission and the same key can retry', () => fixture(async root => {
  const api = client();
  const snapshot = api.workflowSnapshot;
  api.workflowSnapshot = async () => { throw new Error('Target snapshot unavailable'); };
  await assert.rejects(new Orchestrator(api, root).create(input), /Target snapshot unavailable/);
  assert.equal(api.calls.length, 0);
  api.workflowSnapshot = snapshot;
  assert.equal((await new Orchestrator(api, root).create(input)).outcome, 'started');
}));

test('a recovered workflow interrupted during startup does not launch a fallback or replay its task', () => fixture(async root => {
  const interruption = { ...record('interrupted'), startupError: 'The first response was interrupted' };
  const api = client([interruption]);
  const result = await new Orchestrator(api, root, { pollMs: 0, startupMs: 50 }).create(input);
  assert.equal(result.outcome, 'interrupted');
  assert.equal(result.detail, interruption.startupError);
  const retry = await new Orchestrator(api, root).create(input);
  assert.equal(retry.reused, true);
  assert.equal(retry.outcome, 'interrupted');
  assert.equal(api.calls.filter(([kind]) => kind === 'launch').length, 1);
}));

test('fallback retains the primary selection failure in its launch receipt', () => fixture(async root => {
  const failed = { ...record('failed'), startupError: 'p/main high rejected' };
  const api = client([failed, failed, record('started')]);
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input);
  assert.equal(result.outcome, 'started');
  assert.equal(result.attempts[0].outcome, 'model-failed');
  assert.equal(result.attempts[0].detail, failed.startupError);
  assert.equal(result.attempts[0].thinking, 'high');
  assert.equal(result.attempts[1].outcome, 'started');
}));
test('fallback opens a new space after an early exit closes the primary space', () => fixture(async root => {
  const api = client();
  let next = 1;
  api.launch = async args => {
    api.calls.push(['launch', args]);
    if (args.space === 'm/sp1') throw new Error('missing primary space');
    return { terminal: `m/t${++next}`, tab: `m/tb${next}`, space: next === 2 ? 'm/sp1' : 'm/sp2' };
  };
  api.inspect = async (terminal, _lines, screen) => terminal === 'm/t2'
    ? { ...record(null), state: 'finished', screen: screen ? 'Unknown provider p/main' : undefined }
    : record('started');
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input);
  assert.equal(result.outcome, 'started');
  assert.equal(result.fallbackUsed, true);
  assert.deepEqual(api.calls.filter(call => call[0] === 'launch').map(call => call[1].space), [undefined, undefined]);
  assert.equal(result.attempts[0].outcome, 'exited');
  assert.equal(result.attempts[1].space, 'm/sp2');
}));
test('a sub-agent and its fallback preserve depth in a dedicated space', () => fixture(async root => {
  const api = client([record('failed'), record('failed'), record('started')]);
  let next = 1;
  api.launch = async args => { api.calls.push(['launch', args]); return { terminal: `m/t${++next}`, tab: `m/tb${next}`, space: 'm/sp2' }; };
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input, undefined, undefined, { depth: 11 });
  assert.equal(result.outcome, 'started');
  assert.deepEqual(api.calls.map(call => [call[1].model, call[1].space, call[1].depth]), [['p/main', undefined, 11], ['p/backup', 'm/sp2', 11]]);
}));
test('an unknown profile names the current ones and launches nothing', () => fixture(async root => {
  const api = client();
  await assert.rejects(new Orchestrator(api, root).create({ ...input, profile: 'research' }), /Unknown workflow profile research\. Current profiles: feature\. Read herdr:profiles/);
  api.workflowSnapshot = async () => { throw new Error("Current profiles: none; the user adds them in Herdr App's Workflow settings"); };
  await assert.rejects(new Orchestrator(api, root).create({ ...input, profile: 'feature' }), /Current profiles: none; the user adds them in Herdr App's Workflow settings/);
  assert.equal(api.calls.length, 0);
}));
test('an early model exit reports its terminal error with the requested selection', () => fixture(async root => {
  const api = client();
  api.inspect = async (_terminal, _lines, screen) => ({ ...record(null), state: 'finished', screen: screen ? 'Unknown provider p/main' : undefined });
  const result = await new Orchestrator(api, root).create({ ...input, fallbackModel: null });
  assert.equal(result.outcome, 'exited');
  assert.ok(result.detail.includes('p/main'));
  assert.ok(result.detail.includes('high'));
  assert.ok(result.detail.includes('Unknown provider p/main'));
}));
test('a confirmed unsubmitted primary launch can retry the same request', () => fixture(async root => {
  const api = client();
  const launch = api.launch;
  api.launch = async args => {
    api.calls.push(['refused', args]);
    throw Object.assign(new Error('not submitted'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' });
  };
  await assert.rejects(new Orchestrator(api, root).create(input), error => error.effect === 'not-applied');
  api.launch = launch;
  const again = await new Orchestrator(api, root).create(input);
  assert.equal(again.outcome, 'started');
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
}));

test('legacy confirmed mailbox refusal can retry without duplicating under concurrency', () => fixture(async root => {
  const api = client();
  const launch = api.launch;
  api.launch = async () => { throw new Error('The Herdr App request mailbox remained busy. This request was not submitted.'); };
  const old = await new Orchestrator(api, root).create(input);
  assert.equal(old.outcome, 'unknown');
  api.launch = launch;
  const results = await Promise.allSettled([new Orchestrator(api, root).create(input), new Orchestrator(api, root).create(input)]);
  assert.ok(results.some(result => result.status === 'fulfilled' && result.value.outcome === 'started'));
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
}));

test('a closed Core refusal permits retry at a different depth', () => fixture(async root => {
  const api = client();
  const launch = api.launch;
  api.launch = async () => { throw new Error('Core connection is closed; request not sent'); };
  const first = await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 1 });
  assert.equal(first.outcome, 'unknown');
  assert.deepEqual(first.attempts, []);
  api.launch = launch;
  const retry = await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 2 });
  assert.equal(retry.outcome, 'started');
  assert.equal(api.calls.filter(([kind]) => kind === 'launch').length, 1);
}));

test('only provably unsent receipts permit changed fingerprints', () => fixture(async root => {
  const api = client();
  api.launch = async () => { throw new Error('Core connection is closed; request not sent'); };
  await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 1 });
  const file = path.join(root, (await readdir(root)).find(name => name.endsWith('.json')));
  const original = JSON.parse(await readFile(file, 'utf8'));
  const variants = [
    { ...original, outcome: 'not-sent', detail: 'explicit refusal' },
    { ...original, attempts: [{ model: 'p/main' }] },
    ...['terminal', 'tab', 'space', 'pid', 'session', 'retainedPrimary'].map(field => ({ ...original, [field]: 'identity' })),
    { ...original, detail: 'Other error; request not sent. Inspect the existing agent before using another requestId.' },
    { ...original, outcome: 'pending' },
  ];
  for (const [index, receipt] of variants.entries()) {
    await writeFile(file, JSON.stringify(receipt));
    if (index === 0) {
      const launch = client();
      assert.equal((await new Orchestrator(launch, root).create(input, undefined, undefined, { depth: 2 })).outcome, 'started');
      assert.equal(launch.calls.length, 1);
    } else {
      const same = await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 1 });
      assert.equal(same.reused, true);
      await assert.rejects(new Orchestrator(api, root).create(input, undefined, undefined, { depth: 2 }), /different inputs/);
    }
  }
}));

test('concurrent retries of a closed Core refusal launch at most once', () => fixture(async root => {
  const api = client();
  const launch = api.launch;
  api.launch = async () => { throw new Error('Core connection is closed; request not sent'); };
  await new Orchestrator(api, root).create(input, undefined, undefined, { depth: 1 });
  api.launch = launch;
  const results = await Promise.allSettled(Array.from({ length: 4 }, () => new Orchestrator(api, root).create(input, undefined, undefined, { depth: 2 })));
  assert.ok(results.some(result => result.status === 'fulfilled' && result.value.outcome === 'started'));
  assert.equal(api.calls.filter(([kind]) => kind === 'launch').length, 1);
}));

test('legacy refusal on fallback never retries a created primary', () => fixture(async root => {
  const api = client([record('failed'), record('failed')]);
  const launch = api.launch;
  let calls = 0;
  api.launch = async args => {
    if (++calls === 2) throw new Error('The Herdr App request queue is full. This request was not submitted.');
    return launch(args);
  };
  const first = await new Orchestrator(api, root).create(input);
  assert.equal(first.attempts.length, 1);
  await new Orchestrator(api, root).create(input);
  assert.equal(calls, 2);
}));

test('concurrent retries after non-submission launch at most one agent', () => fixture(async root => {
  const api = client();
  const launch = api.launch;
  api.launch = async () => { throw Object.assign(new Error('not submitted'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' }); };
  await assert.rejects(new Orchestrator(api, root).create(input), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' });
  api.launch = launch;
  const results = await Promise.allSettled([new Orchestrator(api, root).create(input), new Orchestrator(api, root).create(input)]);
  assert.ok(results.some(result => result.status === 'fulfilled' && result.value.outcome === 'started'), JSON.stringify(results, (_, value) => value instanceof Error ? String(value) : value));
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
}));

test('a refused fallback never permits a duplicate primary launch', () => fixture(async root => {
  const api = client([record('failed'), record('failed')]);
  const launch = api.launch;
  let calls = 0;
  api.launch = async args => {
    if (++calls === 2) throw Object.assign(new Error('not submitted'), { code: 'HERDR_NOT_SUBMITTED', effect: 'not-applied' });
    return launch(args);
  };
  await new Orchestrator(api, root).create(input);
  await new Orchestrator(api, root).create(input);
  assert.equal(calls, 2);
}));

test('unknown launch effect is never retried after reload', () => fixture(async root => {
  const api = client();
  api.launch = async () => { api.calls.push(['launch']); throw new Error('connection lost'); };
  const first = await new Orchestrator(api, root).create(input);
  assert.equal(first.outcome, 'unknown');
  const again = await new Orchestrator(api, root).create(input);
  assert.equal(again.outcome, 'unknown');
  assert.equal(api.calls.length, 1);
}));
test('blocked startup and cancellation never trigger fallback', () => fixture(async root => {
  const api = client([{ ...record('pending'), status: 'blocked' }]);
  assert.equal((await new Orchestrator(api, root).create(input)).outcome, 'blocked');
  assert.equal(api.calls.length, 1);
  const controller = new AbortController(); controller.abort();
  await assert.rejects(new Orchestrator(api, root).create({ ...input, requestId: 'cancelled' }, controller.signal), /abort/i);
  assert.equal(api.calls.length, 1);
}));
test('a recovered primary is rechecked before starting fallback', () => fixture(async root => {
  const api = client([record('failed'), record('started')]);
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input);
  assert.equal(result.outcome, 'started');
  assert.equal(result.model, 'p/main');
  assert.equal(api.calls.filter(c => c[0] === 'launch').length, 1);
  assert.equal(api.calls.filter(c => c[0] === 'remove').length, 0);
}));
test('pending fallback never inherits the primary PID or session', () => fixture(async root => {
  const api = client([record('failed'), record('failed'), { ...record('pending'), pid: 33, session: 'fallback' }]);
  let next = 1;
  api.launch = async args => { api.calls.push(['launch', args]); return { terminal: `m/t${++next}`, tab: `m/tb${next}`, space: 'm/sp1' }; };
  const result = await new Orchestrator(api, root, { pollMs: 0, startupMs: 0 }).create(input);
  assert.equal(result.outcome, 'pending');
  assert.equal(result.terminal, 'm/t3');
  assert.equal(result.pid, undefined);
  assert.equal(result.session, undefined);
  assert.equal(result.attempts.length, 2);
  assert.equal(api.calls.filter(c => c[0] === 'remove').length, 0);
}));
test('fallback does not remove a primary which the user may resume', () => fixture(async root => {
  const api = client([record('failed'), record('failed'), record('started')]);
  const result = await new Orchestrator(api, root, { pollMs: 0 }).create(input);
  assert.equal(result.outcome, 'started');
  assert.equal(result.fallbackUsed, true);
  assert.equal(result.retainedPrimary.terminal, 'm/t2');
  assert.equal(api.calls.filter(c => c[0] === 'remove').length, 0);
}));
test('startup observation reads metadata without capturing a starting terminal', () => fixture(async root => {
  const api = client();
  const inspections = [];
  api.inspect = async (...args) => { inspections.push(args); return record('started'); };
  await new Orchestrator(api, root).create(input);
  assert.deepEqual(inspections, [['m/t2', 0, false]]);
}));