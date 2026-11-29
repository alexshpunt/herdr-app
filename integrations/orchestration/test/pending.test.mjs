import assert from 'node:assert/strict';
import test from 'node:test';
import { collectPending } from '../pending.mjs';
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
