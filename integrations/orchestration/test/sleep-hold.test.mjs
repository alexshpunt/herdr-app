import assert from 'node:assert/strict';
import test from 'node:test';
import { hasPendingWork } from '../pending.mjs';
import { createSleepHold } from '../sleep-hold.mjs';

test('all unfinished publisher entries hold sleep, even beyond timeline limits', () => {
  const events = { emit(_event, request) {
    for (let i = 0; i < 50; i++) request.add({ endedAt: 1 });
    request.add({ kind: 'question', state: 'awaiting answer' });
  } };
  assert.equal(hasPendingWork(events), true);
  assert.equal(hasPendingWork({ emit(_event, request) { request.add({ endedAt: 1 }); } }), false);
});

test('a bound task stays visible without holding sleep, while other work holds it', async () => {
  let items = [{ kind: 'task', summary: 'Bound task LPT-1 [In Progress]', state: 'In Progress', wakes: false, startedAt: 1 }];
  const events = { emit(_event, request) { items.forEach(item => request.add(item)); } };
  const changes = [];
  const coreFactory = () => ({ async call(method, params) {
    if (method === 'terminal.get') return { pid: 123 };
    changes.push(params.hold);
  }, close() {} });
  const hold = createSleepHold({ events, terminal: 't1', pid: 123, coreFactory });
  await hold.settled();
  assert.deepEqual(changes, [false]);
  items = [...items, { kind: 'shell', wakes: true }];
  await hold.update();
  assert.deepEqual(changes, [false, true]);
  await hold.shutdown();
});
test('holds during a turn and pending work, clears on completion and shutdown', async () => {
  let pending = false;
  const changes = [];
  const events = { emit(_event, request) { if (pending) request.add({ kind: 'subagent', paneHandoff: 'restore-from-session' }); } };
  const coreFactory = () => ({ async call(method, params) {
    if (method === 'terminal.get') return { pid: 123 };
    changes.push(params.hold);
  }, close() {} });
  const hold = createSleepHold({ events, terminal: 't1', pid: 123, coreFactory });
  await hold.update();
  await hold.working();
  pending = true;
  await hold.settled();
  assert.deepEqual(changes, [false, true], 'following keeps the hold after the turn settles');
  pending = false;
  await hold.update();
  await hold.shutdown();
  assert.deepEqual(changes, [false, true, false, false]);
});

test('a failed hold change is reported and retried on reconciliation', async () => {
  const reports = [], changes = [];
  let fail = true;
  const hold = createSleepHold({ events: { emit() {} }, terminal: 't1', pid: 123, report: error => reports.push(error), coreFactory: () => ({
    async call(method, params) {
      if (method === 'terminal.get') return { pid: 123 };
      if (fail) { fail = false; throw new Error('offline'); }
      changes.push(params.hold);
    }, close() {},
  }) });
  await hold.working();
  assert.equal(reports.length, 1);
  await hold.update();
  assert.deepEqual(changes, [true]);
  await hold.shutdown();
  assert.deepEqual(changes, [true, false]);
});

test('a failed pending-work snapshot holds sleep until a later snapshot succeeds', async () => {
  let broken = true;
  const reports = [], changes = [];
  const hold = createSleepHold({ events: { emit() { if (broken) throw new Error('publisher failed'); } }, terminal: 't1', pid: 123, report: error => reports.push(error), coreFactory: () => ({
    async call(method, params) { if (method === 'terminal.get') return { pid: 123 }; changes.push(params.hold); }, close() {},
  }) });
  await hold.update();
  assert.equal(reports.length, 1);
  assert.deepEqual(changes, [true]);
  broken = false;
  await hold.update();
  assert.deepEqual(changes, [true, false]);
  await hold.shutdown();
});

test('does not alter an inherited terminal owned by another process', async () => {
  const calls = [];
  const hold = createSleepHold({ events: { emit() {} }, terminal: 't1', pid: 123, coreFactory: () => ({ async call(method) { calls.push(method); return { pid: 456 }; }, close() {} }) });
  await hold.working();
  await hold.shutdown();
  assert.deepEqual(calls, ['terminal.get', 'terminal.get']);
});
