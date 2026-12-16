import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';
import { createReviewProducer } from '../producer.mjs';
import { createReviewRouter } from '../router.mjs';
import { readReviewMetadata, checkReviewAlive } from '../review-metadata.mjs';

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
