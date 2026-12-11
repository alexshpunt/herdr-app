import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { requestAgentMessage } from '../ipc.mjs';

// A real peer publishes its IPC endpoint and then monopolizes its event loop.
// This models Pi rendering a large startup transcript after publishing its label.
test('a CPU-busy Pi can confirm handoff after the old ten-second deadline', { skip: process.platform !== 'linux' && 'Linux/WSL-only process liveness', timeout: 35_000 }, async t => {
  const ipcModule = new URL('../ipc.mjs', import.meta.url).href;
  const source = `
    import { startAgentIpc } from ${JSON.stringify(ipcModule)};
    const ipc = await startAgentIpc({ pid: process.pid, session: 'synthetic', handoff: async () => {} });
    process.stdout.write(JSON.stringify({ socket: ipc.socket, token: ipc.token, pid: process.pid }) + '\\n');
    const until = performance.now() + 12_000;
    while (performance.now() < until) {}
  `;
  const child = spawn(process.execPath, ['--input-type=module', '-e', source], { stdio: ['ignore', 'pipe', 'pipe'] });
  t.after(() => child.kill());
  let errors = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', chunk => { errors += chunk; });
  const [output] = await once(child.stdout, 'data');
  const route = JSON.parse(String(output).trim());
  const before = performance.now();
  const reply = await requestAgentMessage(route, { action: 'pane-rpc', pid: route.pid, session: 'synthetic' }, { handoffLiveness: true });
  const elapsed = performance.now() - before;
  assert.deepEqual(reply, { outcome: 'switching' }, errors);
  assert.ok(elapsed > 10_000, `expected to cross old deadline, waited ${elapsed} ms`);
});
