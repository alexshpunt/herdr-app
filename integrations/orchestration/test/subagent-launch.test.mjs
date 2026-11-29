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
test('invalid overrides cannot start an agent', async () => {
  const calls = [];
  const service = { create: async (...args) => { calls.push(args); } };
  const input = { requestId: 'ENG-1', name: 'worker', folder: '/repo', profile: 'feature', task: 'Work' };
  for (const bad of [{ model: '' }, { thinking: 'extreme' }, { fallbackModel: '' }, { machine: 5 }])
    await assert.rejects(startSubagent(service, { ...input, ...bad }, 1));
  assert.equal(calls.length, 0);
});
