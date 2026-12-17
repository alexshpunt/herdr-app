import assert from 'node:assert/strict';
import test from 'node:test';
import { createPaneSwitchCauses } from '../pane-switch-causes.mjs';
import { paneSwitchRequest } from '../pane-switch-request.mjs';

const generation = '11111111-1111-4111-8111-111111111111';
const other = '22222222-2222-4222-8222-222222222222';
function fixture() {
  const store = createPaneSwitchCauses();
  store.remember('session', 'proof', [{ type: 'question' }, { type: 'review', token: generation }]);
  const review = { session: 'session', id: 'review-id', url: 'http://localhost:1234', generation };
  let live = true, verifies = 0;
  const options = { store, session: 'session', proof: 'proof', events: { emit(_name, request) {
    request.provide(Promise.resolve({ review, current: () => live }));
  } }, verify: async () => { verifies++; return live; }, cancelled: () => false };
  return { options, store, review, stop: () => { live = false; }, verifies: () => verifies };
}

test('only the captured session and generation can be resolved', async () => {
  const f = fixture();
  assert.deepEqual(await paneSwitchRequest(f.options), { causes: [{ type: 'question' }, { type: 'review', token: generation }] });
  assert.deepEqual(await paneSwitchRequest({ ...f.options, generation }), { review: f.review });
  assert.equal(await paneSwitchRequest({ ...f.options, generation: other }), undefined);
  assert.equal(await paneSwitchRequest({ ...f.options, session: 'other', generation }), undefined);
  assert.equal(await paneSwitchRequest({ ...f.options, proof: '../invalid', generation }), undefined);
});

test('fails closed if the producer, owner, guard proof, or requester changes across the probe', async () => {
  for (const change of ['producer', 'owner', 'proof', 'cancel']) {
    const f = fixture();
    let cancelled = false, owner = true, alive = true;
    f.options.cancelled = () => cancelled;
    f.options.verify = async () => owner;
    f.options.events.emit = (_name, request) => request.provide(Promise.resolve().then(() => {
      if (change === 'producer') alive = false;
      if (change === 'owner') owner = false;
      if (change === 'proof') f.store.remember('session', 'proof', [{ type: 'review', token: generation }]);
      if (change === 'cancel') cancelled = true;
      return { review: f.review, current: () => alive };
    }));
    assert.equal(await paneSwitchRequest({ ...f.options, generation }), undefined, change);
  }
});

test('fails closed for missing, ambiguous or mismatched producers', async () => {
  for (const mode of ['none', 'duplicate', 'mismatch', 'throw']) {
    const f = fixture();
    f.options.events.emit = (_name, request) => {
      if (mode === 'none') return;
      const review = mode === 'mismatch' ? { ...f.review, generation: other } : f.review;
      const response = mode === 'throw' ? Promise.reject(new Error('probe failed')) : Promise.resolve({ review, current: () => true });
      request.provide(response);
      if (mode === 'duplicate') request.provide(Promise.resolve({ review, current: () => true }));
    };
    assert.equal(await paneSwitchRequest({ ...f.options, generation }), undefined, mode);
  }
});
