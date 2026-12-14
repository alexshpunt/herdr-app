import assert from 'node:assert/strict';
import { mkdtemp, readdir, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { probePi } from '../pi-capability-probe.mjs';

test('probe verifies RPC responses in an isolated profile and cleans up', async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'probe-test-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const entry = path.join(root, 'pi.mjs');
  await writeFile(entry, `
    import readline from 'node:readline';
    import path from 'node:path';
    if (process.env.HOME !== process.cwd() || process.env.PI_CODING_AGENT_DIR !== path.join(process.cwd(), 'agent')) process.exit(2);
    readline.createInterface({input: process.stdin}).on('line', line => {
      const command = JSON.parse(line);
      console.log(JSON.stringify({type:'response', id:command.id, command:command.type, success:true,
        data: command.type === 'get_state' ? {sessionId:'test'} : {messages:[]}}));
    });
  `);
  await probePi(entry, { tempRoot: root, timeoutMs: 2000 });
  assert.deepEqual(await readdir(root), ['pi.mjs']);
});

test('probe refuses missing or failed RPC capabilities and cleans up', async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'probe-test-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const entry = path.join(root, 'pi.mjs');
  await writeFile(entry, `console.log(JSON.stringify({type:'response', id:'state', command:'get_state', success:false}));`);
  await assert.rejects(probePi(entry, { tempRoot: root, timeoutMs: 1000 }));
  assert.deepEqual(await readdir(root), ['pi.mjs']);
});

test('probe times out and cleans up a stalled candidate', async t => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'probe-test-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const entry = path.join(root, 'pi.mjs');
  await writeFile(entry, `setInterval(() => {}, 1000);`);
  await assert.rejects(probePi(entry, { tempRoot: root, timeoutMs: 200 }));
  assert.deepEqual(await readdir(root), ['pi.mjs']);
});
