import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { createServer } from 'node:http';
import test from 'node:test';
import { createPendingReviews, probeReview } from '../pending.mjs';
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

test('handoff attribution follows each exact opening without entering the timeline', () => {
  const events = new EventEmitter(), pending = createPendingReviews(events);
  pending.session('a');
  const first = review('a', 'one');
  open(events, first);
  const generation = pending.generation(first);
  assert.match(generation, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  let cause;
  events.emit('agent:pending-work', { version: 1, purpose: 'pane-handoff', add: item => { cause = item.paneHandoffCause; } });
  assert.deepEqual(cause, { type: 'review', token: generation });
  assert.equal(JSON.stringify(collectPending(events)).includes(generation), false);
  assert.equal(pending.generation({ ...first, url: 'http://localhost:9999' }), undefined);
  close(events, first);
  assert.equal(pending.generation(first), undefined);
  open(events, first);
  assert.notEqual(pending.generation(first), generation);
  pending.shutdown();
});

test('legacy retained review without a generation stays blocked without attribution', () => {
  const events = new EventEmitter();
  const reviews = new Map([[JSON.stringify(['a', 'one']), { url: 'http://localhost:12345', startedAt: 1 }]]);
  const pending = createPendingReviews(events, { reviews });
  pending.session('a');
  assert.equal(pending.generation(review('a', 'one')), undefined);
  let item;
  events.emit('agent:pending-work', { version: 1, purpose: 'pane-handoff', add: value => { item = value; } });
  assert.equal(item.paneHandoffCause, undefined);
  assert.equal(paneHandoffBlocker(events), 'pending-work');
  pending.shutdown();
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

test('reload keeps open reviews, drops a lost close only when its server is gone, and keeps inconclusive results', async () => {
  const reviews = new Map(), oldEvents = new EventEmitter();
  const old = createPendingReviews(oldEvents, { reviews });
  old.session('a');
  for (const id of ['open', 'closed', 'uncertain']) open(oldEvents, review('a', id, `http://localhost/${id}`));
  old.shutdown('reload');
  const events = new EventEmitter();
  const next = createPendingReviews(events, { reviews, probe: async url => url.endsWith('/closed') ? 'gone' : 'unknown' });
  next.session('a');
  assert.equal(collectPending(events).items.length, 3);
  await next.reconcile();
  assert.equal(collectPending(events).items.length, 2);
  close(events, review('a', 'open', 'http://localhost/open'));
  assert.equal(collectPending(events).items.length, 1);
  next.shutdown('quit');
  assert.equal(reviews.size, 0);
});

test('new, resume and fork retain reviews through runtime replacement', () => {
  for (const reason of ['new', 'resume', 'fork']) {
    const reviews = new Map(), oldEvents = new EventEmitter();
    const old = createPendingReviews(oldEvents, { reviews });
    old.session('old'); open(oldEvents, review('old', reason)); old.shutdown(reason);
    const events = new EventEmitter(), next = createPendingReviews(events, { reviews });
    next.session('new');
    assert.equal(hasPendingWork(events), true, reason);
    close(events, review('old', reason));
    assert.equal(hasPendingWork(events), false, reason);
    next.shutdown('quit');
  }
});

test('probe keeps HTTP failures and non-local URLs but recognises a stopped local server', async () => {
  const server = createServer((_request, response) => { response.writeHead(503); response.end(); });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const url = `http://127.0.0.1:${server.address().port}/`;
  try {
    assert.equal(await probeReview(url), 'unknown');
    // The real server binds IPv4 even if localhost resolves to IPv6 first.
    assert.equal(await probeReview(url.replace('127.0.0.1', 'localhost')), 'unknown');
  } finally { await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve())); }
  assert.equal(await probeReview(url), 'gone');
  assert.equal(await probeReview('https://example.invalid/'), 'unknown');
});

test('a running server that resets a probe does not release the review hold', async () => {
  const server = createServer((request) => { request.socket.destroy(); });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const url = `http://127.0.0.1:${server.address().port}/`;
  try {
    assert.equal(await probeReview(url), 'unknown');
  } finally { await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve())); }
});

test('extension retains its pending review across reload and clears it on a real shutdown', async () => {
  const previous = process.env.HERDR_PLANNOTATOR_MODE;
  process.env.HERDR_PLANNOTATOR_MODE = 'disabled';
  const make = () => {
    const events = new EventEmitter(), hooks = new Map();
    herdrPlannotator({ events, on(name, handler) { hooks.set(name, handler); } });
    return { events, hooks };
  };
  try {
    const first = make(), ctx = { sessionManager: { getSessionId: () => 'a' } };
    await first.hooks.get('session_start')({ reason: 'startup' }, ctx);
    open(first.events, review('a', 'one', 'https://example.invalid/review'));
    await first.hooks.get('session_shutdown')({ reason: 'reload' });
    const second = make();
    await second.hooks.get('session_start')({ reason: 'reload' }, ctx);
    assert.equal(hasPendingWork(second.events), true);
    await second.hooks.get('session_shutdown')({ reason: 'quit' });
    assert.equal(hasPendingWork(second.events), false);
  } finally {
    if (previous === undefined) delete process.env.HERDR_PLANNOTATOR_MODE;
    else process.env.HERDR_PLANNOTATOR_MODE = previous;
  }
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
    await hooks.get('session_shutdown')({ reason: 'quit' });
    assert.equal(hasPendingWork(events), false);
  } finally {
    if (previous === undefined) delete process.env.HERDR_PLANNOTATOR_MODE;
    else process.env.HERDR_PLANNOTATOR_MODE = previous;
  }
});
