import assert from 'node:assert/strict';
import test from 'node:test';
import { collectPending, hasPendingWork, paneHandoffBlocker } from '../pending.mjs';
test('queries terminal lifecycle hazards only for handoff, without copying private state', () => {
  for (const [state, expected] of [['starting', 'terminal-starting'], ['delivering', 'terminal-delivering']]) {
    const events = { emit(_name, request) {
      request.add({ kind: 'task', paneHandoff: 'restore-from-session' });
      if (request.purpose === 'pane-handoff') request.add({ kind: 'shell', state, summary: 'secret' });
    } };
    assert.deepEqual(collectPending(events), { items: [], omitted: 0 });
    assert.equal(hasPendingWork(events), true);
    assert.equal(paneHandoffBlocker(events), expected);
  }
});

test('handoff ignores saved bindings and finished work, but blocks waits and unknown publishers', () => {
  const events = (...items) => ({ emit(_name, request) { items.forEach(item => request.add(item)); } });
  const task = { kind: 'task', paneHandoff: 'restore-from-session' };
  const ended = { kind: 'shell', state: 'completed', endedAt: 1 };
  assert.equal(paneHandoffBlocker(events(task, ended)), undefined);
  assert.equal(paneHandoffBlocker(events(task, { kind: 'agent wait' })), 'background-wait');
  assert.equal(paneHandoffBlocker(events({ paneHandoff: 'unknown' })), 'pending-work');
});

test('a non-waking bound task remains visible but is not pending work for sleep', () => {
  const task = { kind: 'task', summary: 'Bound task LPT-1 [In Progress]', state: 'In Progress', wakes: false, startedAt: 1 };
  const events = (...items) => ({ emit(_name, request) { items.forEach(item => request.add(item)); } });
  assert.deepEqual(collectPending(events(task)).items, [task]);
  assert.equal(hasPendingWork(events(task)), false);
  assert.equal(hasPendingWork(events(task, { kind: 'shell', wakes: false })), true);
  assert.equal(hasPendingWork(events({ ...task, wakes: true })), true);
  assert.equal(hasPendingWork(events({ ...task, wakes: null })), true);
});
test('preserves a bounded wake event supplied by a publisher', () => {
  const result = collectPending({ emit(_name, request) { request.add({ kind: 'fixture', summary: 'job', state: 'running', wakes: true, wakeOn: 'x'.repeat(300), startedAt: 1 }); } });
  assert.equal(result.items[0].wakeOn, 'x'.repeat(200));
});

test('finished work carries its end timestamp through the collector', () => {
  const result = collectPending({ emit(_name, request) { request.add({ kind: 'shell', summary: 'fixture', state: 'finished', wakes: false, startedAt: 100, endedAt: 200 }); } });
  assert.equal(result.items[0].endedAt, 200);
});

test('collects synchronous publications, bounds them, and prioritizes waking and newest items', () => {
  const events = { emit(name, request) {
    assert.equal(name, 'agent:pending-work');
    assert.equal(request.version, 1);
    request.add({ bad: true });
    for (let i = 0; i < 45; i++) request.add({ kind: 'shell', summary: `command ${i}`, state: 'running', wakes: i % 2 === 0, startedAt: i });
  } };
  const result = collectPending(events);
  assert.equal(result.items.length, 40);
  assert.equal(result.omitted, 5);
  assert.deepEqual(result.items.slice(0, 2).map(item => item.startedAt), [44, 42]);
  assert.equal(result.items.at(-1).startedAt, 11);
});
