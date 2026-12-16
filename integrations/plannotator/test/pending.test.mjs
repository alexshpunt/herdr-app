import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import test from 'node:test';
import { createPendingReviews } from '../pending.mjs';
import herdrPlannotator from '../index.ts';
import { collectPending, hasPendingWork, paneHandoffBlocker } from '../../orchestration/pending.mjs';

const review = (session, id, url = 'http://localhost:12345') => ({ piSessionId: session, id, url });
const open = (events, event) => events.emit('plannotator:session-opened', event);
const close = (events, event) => events.emit('plannotator:session-closed', event);

test('open reviews publish one stable waking item each and block handoff until closed', () => {
  const events = new EventEmitter();
  const pending = createPendingReviews(events);
  pending.session('a');
  const first = review('a', 'one'), second = review('a', 'two');
  open(events, first);
  const item = collectPending(events).items[0];
  assert.deepEqual(item, { kind: 'review', summary: 'Plannotator review', state: 'open', wakes: true, wakeOn: "the reviewer's feedback", startedAt: item.startedAt });
  assert.equal(Number.isFinite(item.startedAt), true);
  open(events, first);
  open(events, second);
  assert.equal(collectPending(events).items.length, 2);
  assert.equal(collectPending(events).items.find(value => value.startedAt === item.startedAt)?.startedAt, item.startedAt);
  assert.equal(hasPendingWork(events), true);
  assert.equal(paneHandoffBlocker(events), 'pending-work');
  close(events, { ...first, url: 'http://localhost:9999' });
  close(events, review('foreign', 'one'));
  assert.equal(collectPending(events).items.length, 2);
  close(events, first);
  assert.equal(hasPendingWork(events), true);
  close(events, second);
  assert.equal(hasPendingWork(events), false);
  assert.equal(paneHandoffBlocker(events), undefined);
});

test('a switch retains process-owned reviews, admits only the current session, and closes by original identity', () => {
  const events = new EventEmitter();
  const pending = createPendingReviews(events);
  const old = review('old', 'same'), current = review('new', 'same');
  open(events, old);
  assert.equal(hasPendingWork(events), false);
  pending.session('old');
  open(events, old);
  pending.session('new');
  open(events, review('old', 'late'));
  open(events, current);
  assert.equal(collectPending(events).items.length, 2);
  close(events, old);
  assert.equal(collectPending(events).items.length, 1);
  pending.shutdown();
  assert.equal(hasPendingWork(events), false);
  open(events, current);
  assert.equal(hasPendingWork(events), false);
});

test('malformed events and unknown close events do not affect pending work', () => {
  const events = new EventEmitter();
  const pending = createPendingReviews(events);
  pending.session('a');
  for (const event of [null, {}, review('a', ''), { id: 'one', piSessionId: 'a' }, review('other', 'one')]) open(events, event);
  assert.equal(hasPendingWork(events), false);
  open(events, review('a', 'one'));
  for (const event of [null, {}, review('a', 'other')]) close(events, event);
  assert.equal(hasPendingWork(events), true);
});

test('extension wires lifecycle even when the browser hook is disabled', async () => {
  const previous = process.env.HERDR_PLANNOTATOR_MODE;
  process.env.HERDR_PLANNOTATOR_MODE = 'disabled';
  try {
    const events = new EventEmitter(), hooks = new Map();
    herdrPlannotator({ events, on(name, handler) { hooks.set(name, handler); } });
    const start = id => hooks.get('session_start')({ reason: 'new' }, { sessionManager: { getSessionId: () => id } });
    await start('a');
    open(events, review('a', 'one'));
    await start('b');
    open(events, review('b', 'two'));
    assert.equal(collectPending(events).items.length, 2);
    close(events, review('a', 'one'));
    assert.equal(hasPendingWork(events), true);
    await hooks.get('session_shutdown')();
    assert.equal(hasPendingWork(events), false);
  } finally {
    if (previous === undefined) delete process.env.HERDR_PLANNOTATOR_MODE;
    else process.env.HERDR_PLANNOTATOR_MODE = previous;
  }
});
