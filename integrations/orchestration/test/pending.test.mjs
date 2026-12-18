import assert from 'node:assert/strict';
import test from 'node:test';
import { collectPending, hasPendingWork, paneHandoffBlocker } from '../pending.mjs';
import { paneHandoffSnapshot } from '../pending.mjs';

const reviewToken = '11111111-1111-4111-8111-111111111111';
const secondReviewToken = '22222222-2222-4222-8222-222222222222';
const workEvents = (...items) => ({ emit(name, request) {
  assert.equal(name, 'agent:pending-work');
  assert.equal(request.purpose, 'pane-handoff');
  items.forEach(item => request.add(item));
} });
const review = token => ({ kind: 'review', paneHandoffCause: { type: 'review', token } });

test('captures distinct review capabilities and text-only questions in the guard event', () => {
  let emissions = 0;
  const events = { emit(name, request) {
    emissions++;
    workEvents(review(reviewToken), { kind: 'question' }, review(secondReviewToken)).emit(name, request);
  } };
  assert.deepEqual(paneHandoffSnapshot(events), {
    code: 'pending-work', causes: [
      { type: 'review', token: reviewToken }, { type: 'question' }, { type: 'review', token: secondReviewToken },
    ],
  });
  assert.equal(emissions, 1);
  const tooMany = Array.from({ length: 41 }, () => ({ kind: 'question' }));
  assert.deepEqual(paneHandoffSnapshot(workEvents(...tooMany)), { code: 'pending-work', causes: [] });
});

test('unattributed, duplicate and malformed blockers never produce a partial cause', () => {
  for (const other of [
    { kind: 'review' }, { kind: 'unknown' }, { kind: 'review', paneHandoffCause: { type: 'unknown', token: reviewToken } },
    review('private content'), review(reviewToken), { kind: 'agent wait' }, { kind: 'web search' },
    { kind: 'review', get paneHandoffCause() { throw new Error('bad metadata'); } },
  ]) {
    assert.deepEqual(paneHandoffSnapshot(workEvents(review(reviewToken), other)), { code: 'pending-work', causes: [] });
  }
  assert.deepEqual(paneHandoffSnapshot(workEvents({ ...review(reviewToken), endedAt: 1 }, { ...review(reviewToken), paneHandoff: 'restore-from-session' })), { code: undefined, causes: [] });
});

test('causal metadata never adds review capabilities or question content to the pending timeline', () => {
  const events = { emit(_name, request) {
    request.add({ ...review(reviewToken), summary: 'Review', state: 'open', wakes: true, startedAt: 1 });
    request.add({ kind: 'question', summary: 'Question', state: 'awaiting answer', wakes: true, startedAt: 2,
      prompt: 'private question', paneHandoffCause: { type: 'question', token: 'private token' } });
  } };
  const timeline = JSON.stringify(collectPending(events));
  assert.equal(timeline.includes(reviewToken), false);
  assert.equal(timeline.includes('private question'), false);
  assert.equal(timeline.includes('private token'), false);
});

test('cause collection keeps the existing blocker precedence in either publication order', () => {
  const attributed = review(reviewToken);
  const shellStarting = { kind: 'shell', state: 'starting' };
  const shellDelivering = { kind: 'shell', state: 'delivering' };
  for (const items of [[attributed, shellStarting], [shellStarting, attributed]]) {
    assert.deepEqual(paneHandoffSnapshot(workEvents(...items)), { code: 'terminal-starting', causes: [] });
  }
  assert.deepEqual(paneHandoffSnapshot(workEvents(shellStarting, shellDelivering, attributed)), { code: 'terminal-delivering', causes: [] });
  assert.deepEqual(paneHandoffSnapshot(workEvents(shellDelivering, shellStarting, attributed)), { code: 'terminal-starting', causes: [] });
  assert.deepEqual(paneHandoffSnapshot(workEvents({ kind: 'agent wait' }, attributed)), { code: 'background-wait', causes: [] });
  assert.deepEqual(paneHandoffSnapshot(workEvents({ kind: 'web search' }, attributed)), { code: 'web-search', causes: [] });
});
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
