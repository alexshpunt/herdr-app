import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtemp, rename, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { paneInputFence } from '../pane-input-fence.mjs';
// LPT-2569: Windows needs named-pipe fixtures; keep Unix socket coverage enabled.
const socketTest = (name, fn) => test(name, { skip: process.platform === 'win32' && 'LPT-2569: Windows named-pipe fixture needed', timeout: 60_000 }, fn);

const plain = ['/usr/bin/node', '/pi/broker.mjs', '--resume'];
const login = ['/bin/sh', '/installed/login-exec.sh', '/bin/bash'];
const allFeatures = ['terminal_input_fence', 'exit_fallback', 'exit_fallback_ready', 'exit_fallback_fenced_recovery'];
const env = { HC_TERMINAL_ID: 't1', HC_SCOPE: 'scope', HERDR_PI_LOGIN_EXEC: login[1], HERDR_PI_LOGIN_SHELL: login[2] };

async function fixture(t) {
  const dir = await mkdtemp(path.join(tmpdir(), 'pane-fence-'));
  const sock = path.join(dir, 'core');
  const stop = [];
  t.after(async () => {
    for (const close of stop.reverse()) await close();
    await rm(dir, { recursive: true, force: true });
  });
  const old = new Map(Object.entries({ ...env, HC_TERMINAL_SOCKET: sock }).map(([key, value]) => {
    const original = process.env[key];
    process.env[key] = value;
    return [key, original];
  }));
  t.after(() => {
    for (const [key, value] of old) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  let input;
  const ui = { onTerminalInput(listener) { input = listener; return () => { input = undefined; }; } };

  async function listen(filename, { features = allFeatures, root = process.pid, policy = 'login', argv = [...login, ...plain], onPrepare } = {}) {
    const calls = [];
    const peers = new Set();
    let next = 0;
    const server = createServer(socket => {
      const connection = ++next;
      peers.add(socket);
      socket.on('close', () => peers.delete(socket));
      const lines = createInterface({ input: socket });
      lines.on('line', async line => {
        const { id, method, params } = JSON.parse(line);
        calls.push({ connection, method, params });
        let result;
        if (method === 'hello') result = { features };
        else if (method === 'terminal.get') result = { address: 't1', pid: root, state: 'live', keep: true, argv, exit_fallback: { env_policy: policy } };
        else {
          assert.equal(method, 'terminal.input_fence');
          if (params.operation === 'prepare') {
            assert.deepEqual(input(`\x1b]7578;${params.nonce}\x07`), { consume: true });
            await onPrepare?.(socket, id);
          }
          result = { outcome: params.operation };
        }
        if (!socket.destroyed && !socket.writableEnded) socket.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\n');
      });
    });
    server.listen(filename);
    await once(server, 'listening');
    stop.push(async () => {
      for (const socket of peers) socket.destroy();
      await new Promise(resolve => server.close(resolve));
    });
    return calls;
  }

  return { sock, ui, listen, parked: path.join(dir, 'former-core') };
}

function newFence(t, ui) {
  const fence = paneInputFence(ui);
  t.after(() => fence.close?.());
  return fence;
}

socketTest('the first handoff checks Core and the kept Pi on the same connection as its fence commit', async t => {
  const f = await fixture(t);
  const calls = await f.listen(f.sock);
  const fence = newFence(t, f.ui);
  await fence.prepare();
  await fence.commit(plain);
  assert.deepEqual(calls.map(call => call.connection), calls.map(() => 1));
  assert.equal(calls[0].method, 'hello');
  assert.ok(calls.slice(1, -1).some(call => call.method === 'terminal.get'));
  assert.deepEqual(calls.at(-1).params.recover, [...login, ...plain]);
});

socketTest('a replaced Core never receives a commit authorized by the old connection', async t => {
  const f = await fixture(t);
  const replacement = [];
  await f.listen(f.sock, { onPrepare: async (socket, id) => {
    await rename(f.sock, f.parked);
    replacement.push(await f.listen(f.sock, { features: ['terminal_input_fence'] }));
    // Reply to Prepare, then retire the socket before Commit. The new
    // server now occupies exactly the pathname the first hello used.
    socket.end(JSON.stringify({ jsonrpc: '2.0', id, result: { outcome: 'prepare' } }) + '\n');
  } });
  // Each transport may number requests differently; capture the actual wire id
  // rather than baking in the current implementation's sequence.
  const fence = newFence(t, f.ui);
  await fence.prepare();
  await assert.rejects(fence.commit(plain), /connection.*clos|lost.*connection/i);
  assert.deepEqual(replacement.flat(), []);
});

for (const missing of allFeatures.slice(1)) {
  socketTest(`an ordered-input Core lacking ${missing} gets only plain recovery argv`, async t => {
    const f = await fixture(t);
    const calls = await f.listen(f.sock, { features: allFeatures.filter(feature => feature !== missing) });
    const fence = newFence(t, f.ui);
    await fence.prepare();
    await fence.commit(plain);
    assert.deepEqual(calls.at(-1).params.recover, plain);
  });
}

for (const [label, argv] of [
  ['different launcher', ['/bin/sh', '/other/login-exec.sh', login[2], ...plain]],
  ['different shell', ['/bin/sh', login[1], '/bin/zsh', ...plain]],
  ['unreported launch argv', null],
]) {
  socketTest(`the first handoff uses only plain recovery argv for a ${label}`, async t => {
    const f = await fixture(t);
    const calls = await f.listen(f.sock, { argv });
    const fence = newFence(t, f.ui);
    await fence.prepare();
    await fence.commit(plain);
    assert.deepEqual(calls.at(-1).params.recover, plain);
  });
}

socketTest('the first handoff does not prepare input for a different root Pi', async t => {
  const f = await fixture(t);
  const calls = await f.listen(f.sock, { root: process.pid + 1 });
  const fence = newFence(t, f.ui);
  await assert.rejects(fence.prepare(), /root of this kept pane/i);
  assert.ok(!calls.some(call => call.method === 'terminal.input_fence'));
});
