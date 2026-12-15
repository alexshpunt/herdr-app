import assert from 'node:assert/strict';
import test from 'node:test';
import { startSubagent } from '../index.ts';

test('subagent forwards overrides and creates an independent space at its nesting depth', async () => {
  const calls = [];
  const service = { create: async (...args) => { calls.push(args); return { outcome: 'started' }; } };
  const input = { requestId: 'ENG-1', name: 'worker', folder: '/repo', profile: 'feature', task: 'Work', machine: 'server', model: 'p/m', thinking: 'low', fallbackModel: null };
  assert.deepEqual(await startSubagent(service, input, 2), { outcome: 'started' });
  assert.deepEqual(calls, [[{ requestId: 'ENG-1', name: 'worker', folder: '/repo', profile: 'feature', message: 'Work', machine: 'server', model: 'p/m', thinking: 'low', fallbackModel: null }, undefined, undefined, { depth: 2 }]]);
});
test('subagent forwards the explicit guest choice and rejects non-booleans', async () => {
  const calls = [];
  const service = { create: async (...args) => { calls.push(args); } };
  const input = { requestId: 'ENG-1', name: 'worker', folder: '/repo', profile: 'feature', task: 'Work' };
  await startSubagent(service, { ...input, guest: true }, 1);
  await startSubagent(service, { ...input, guest: false }, 1);
  await startSubagent(service, input, 1);
  assert.equal(calls[0][0].guest, true);
  assert.equal(calls[1][0].guest, false);
  assert.equal('guest' in calls[2][0], false);
  await assert.rejects(startSubagent(service, { ...input, guest: 'true' }, 1));
  assert.equal(calls.length, 3);
});
test('invalid overrides cannot start an agent', async () => {
  const calls = [];
  const service = { create: async (...args) => { calls.push(args); } };
  const input = { requestId: 'ENG-1', name: 'worker', folder: '/repo', profile: 'feature', task: 'Work' };
  for (const bad of [{ model: '' }, { thinking: 'extreme' }, { fallbackModel: '' }, { machine: 5 }])
    await assert.rejects(startSubagent(service, { ...input, ...bad }, 1));
  assert.equal(calls.length, 0);
});
