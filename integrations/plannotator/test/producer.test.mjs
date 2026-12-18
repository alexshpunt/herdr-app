import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';
import { createReviewProducer } from '../producer.mjs';
import { createReviewRouter } from '../router.mjs';
import { readReviewMetadata, checkReviewAlive } from '../review-metadata.mjs';
import { ownsTerminal, reviewOwnership } from '../hc.mjs';

test('managed producer publishes and removes reviews only while its route owns them', { skip: process.platform !== 'linux' }, async () => {
  const session = 'session', pid = process.pid, parent = process.ppid;
  const previous = { terminal: process.env.HC_TERMINAL_ID, owner: process.env.PI_HERDR_RPC_OWNER };
  process.env.HC_TERMINAL_ID = 't1'; process.env.PI_HERDR_RPC_OWNER = String(parent);
  const pi = { version: 1, pid, session, rpcOwner: parent, inspect: 1 };
  const route = { version: 1, pid, session, owner: parent, socket: '/tmp/pi-rpc-preview-aBc012/s' };
  let record = { address: 't1', state: 'live', keep: true, pid: parent, labels: { 'herdr.rpc.transition': 'Opening GUI v2…' } };
  const snapshots = [], errors = [];
  let published;
  const ready = new Promise(resolve => { published = resolve; });
  let routeSeen = false;
  const producer = createReviewProducer({ session,
    enabled: ownsTerminal(record, pid, { session, managed: true, startup: true }),
    publish: async value => {
      const ownership = reviewOwnership(record, pid, { session, managed: true, routeSeen });
      if (ownership === 'pending') return false;
      if (ownership !== 'owned') throw new Error('not owner');
      routeSeen = true;
      snapshots.push(value);
      if (value.some(review => review.id === 'one')) published();
    }, metadata: async () => ({ title: 'plan.md', fileCount: 1, waitsFor: 'approval' }),
    alive: async () => true, report: error => errors.push(error),
  });
  try {
    await producer.start();
    const receipt = await producer.open({ id: 'one', url: 'http://localhost:1234', action: 'annotate' });
    assert.equal(receipt.kind, 'published');
    assert.deepEqual(snapshots, []);
    assert.deepEqual(errors, []);
    record.labels = { 'herdr.view': 'gui-v2', 'herdr.pi': JSON.stringify(pi), 'herdr.rpc': JSON.stringify(route) };
    await Promise.race([ready, new Promise((_, reject) => setTimeout(() => reject(new Error('deferred snapshot was not published')), 2000))]);
    assert.equal(snapshots.at(-1)[0].id, 'one');
    assert.deepEqual(errors, []);
    await producer.close(receipt);
    assert.deepEqual(snapshots.at(-1), []);
    const second = await producer.open({ id: 'two', url: 'http://localhost:1234', action: 'annotate' });
    record.labels['herdr.rpc'] = JSON.stringify({ ...route, pid: pid + 1 });
    const before = snapshots.length;
    await assert.rejects(producer.close(second), /not owner/);
    await assert.rejects(producer.stop(), /not owner/);
    assert.equal(snapshots.length, before);
  } finally {
    for (const [key, value] of Object.entries({ HC_TERMINAL_ID: previous.terminal, PI_HERDR_RPC_OWNER: previous.owner })) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
  }
});

test('published Pi row carries the captured opening generation, not a later lookup', async () => {
  const snapshots = [];
  const producer = createReviewProducer({ session: 'session', enabled: true,
    publish: async value => snapshots.push(value), metadata: async () => ({ title: 'plan', fileCount: 1, waitsFor: 'approval' }),
    alive: async () => true, report: error => { throw error; } });
  const generation = '11111111-1111-4111-8111-111111111111';
  await producer.start();
  const receipt = await producer.open({ id: 'one', url: 'http://localhost:1234', generation });
  assert.equal(snapshots.at(-1)[0].generation, generation);
  await producer.close(receipt);
  await producer.open({ id: 'legacy', url: 'http://localhost:1234' });
  assert.equal(snapshots.at(-1)[0].generation, undefined);
  await producer.stop();
});

test('Pi and standalone reviews share a terminal snapshot, without opening a browser', async () => {
  const server = createServer((_req, res) => {
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ mode: 'annotate', filePath: '/docs/plan.md', plan: 'Plan', serverSession: 'one' }));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const url = `http://127.0.0.1:${server.address().port}/`;
  const snapshots = [];
  const producer = createReviewProducer({ session: 'session', enabled: true,
    publish: async value => snapshots.push(value), metadata: readReviewMetadata, alive: checkReviewAlive,
    report: error => { throw error; } });
  const router = createReviewRouter('session', { open: producer.open, close: producer.close, standalone: producer.standalone, missingDelay: 1 });
  try {
    await producer.start();
    router.opened({ id: 'pi-review', action: 'annotate', url, piSessionId: 'session', openedAt: 0 });
    assert.equal((await router.request(url)).kind, 'published');
    const standalone = await router.request(url);
    assert.equal(standalone.kind, 'published');
    assert.deepEqual(snapshots.at(-1).map(item => item.title), ['plan.md', 'plan.md']);
    assert.equal(snapshots.at(-1)[0].createdAt, '1970-01-01T00:00:00.000Z');
    await router.closed({ id: 'pi-review', piSessionId: 'session', url });
    assert.deepEqual(snapshots.at(-1).map(item => item.id), [standalone.review]);
  } finally {
    await router.shutdown();
    await producer.stop();
    await new Promise(resolve => server.close(resolve));
  }
  assert.deepEqual(snapshots.at(-1), []);
});
