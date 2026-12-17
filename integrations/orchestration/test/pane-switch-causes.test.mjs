import assert from 'node:assert/strict';
import test from 'node:test';
import { createPaneSwitchCauses } from '../pane-switch-causes.mjs';

test('causal snapshots are isolated by session and copied at both boundaries', () => {
  const store = createPaneSwitchCauses();
  const causes = [{ type: 'review', token: 'one' }];
  store.remember('session-a', 'attempt-a', causes);
  causes[0].token = 'mutated';
  assert.equal(store.get('session-b', 'attempt-a'), undefined);
  const read = store.get('session-a', 'attempt-a');
  assert.equal(read[0].token, 'one');
  read[0].token = 'mutated again';
  assert.equal(store.get('session-a', 'attempt-a')[0].token, 'one');
  store.forget('attempt-a');
  assert.equal(store.get('session-a', 'attempt-a'), undefined);
});

test('only bounded valid snapshots are retained and evicted proofs fail closed', () => {
  const store = createPaneSwitchCauses();
  store.remember('session', '../invalid', [{ type: 'question' }]);
  assert.equal(store.get('session', '../invalid'), undefined);
  for (let i = 0; i < 65; i++) store.remember('session', `attempt-${i}`, [{ type: 'question' }]);
  assert.equal(store.get('session', 'attempt-0'), undefined);
  assert.deepEqual(store.get('session', 'attempt-64'), [{ type: 'question' }]);
  store.clear();
  assert.equal(store.get('session', 'attempt-64'), undefined);
});
