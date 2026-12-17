import assert from 'node:assert/strict';
import test from 'node:test';
import { createReviewRegistry } from '../reviews.mjs';

const review = id => ({ id, title: id, fileCount: 1, waitsFor: 'feedback', createdAt: '2026-01-01T00:00:00.000Z', url: `http://localhost/${id}`, session: 'session' });

test('publishes the whole list and clears it on finish and shutdown', async () => {
  const snapshots = [];
  const registry = createReviewRegistry({ publish: async value => snapshots.push(value), inspect: async () => true });
  await registry.start();
  await Promise.all([registry.add(review('one')), registry.add(review('two'))]);
  await registry.remove('one');
  await registry.stop();
  assert.deepEqual(snapshots.map(list => list.map(item => item.id)), [[], ['one'], ['one', 'two'], ['two'], []]);
});

test('a failed publication does not leave a phantom review', async () => {
  let fail = true;
  const snapshots = [];
  const registry = createReviewRegistry({
    publish: async value => { if (fail && value.length) { fail = false; throw Error('unavailable'); } snapshots.push(value); },
    inspect: async () => true,
    report: () => {},
  });
  await assert.rejects(registry.add(review('one')));
  await registry.add(review('two'));
  assert.deepEqual(snapshots.at(-1).map(item => item.id), ['two']);
  await registry.stop();
});

test('retries a failed removal until the terminal snapshot is cleared', async () => {
  let failRemoval = false;
  let cleared;
  const publishedEmpty = new Promise(resolve => { cleared = resolve; });
  const registry = createReviewRegistry({
    publish: async value => {
      if (failRemoval) { failRemoval = false; throw Error('unavailable'); }
      if (!value.length) cleared();
    },
    inspect: async () => true,
    report: () => {},
    interval: 10,
  });
  try {
    await registry.add(review('one'));
    failRemoval = true;
    await assert.rejects(registry.remove('one'));
    await Promise.race([publishedEmpty, new Promise((_, reject) => setTimeout(() => reject(Error('snapshot was not retried')), 1000))]);
  } finally { await registry.stop(); }
});
