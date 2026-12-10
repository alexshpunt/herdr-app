// Minimal isolated Core peer for real-Pi IPC tests. It never connects to a real Core.
const fs = require('node:fs');
const readline = require('node:readline');
const path = require('node:path');
const state = path.resolve('ask-fixture-labels.json');
const read = file => { try { return JSON.parse(fs.readFileSync(file, 'utf8')); } catch { return {}; } };
readline.createInterface({ input: process.stdin }).on('line', line => {
  const { id, method, params = {} } = JSON.parse(line);
  let result = null;
  if (method === 'hello') result = { features: [] };
  if (method === 'terminal.get') {
    const identity = read(path.resolve('ask-fixture-identity.json'));
    const labels = read(state);
    if (identity.rpc && labels['herdr.pi']) {
      const pi = JSON.parse(labels['herdr.pi']);
      labels['herdr.view'] = 'gui-v2';
      labels['herdr.rpc'] = JSON.stringify({ version: 1, owner: identity.parent, pid: identity.pid, session: pi.session, socket: '/tmp/pi-rpc-preview-abcdef/s' });
    }
    result = { address: 't1', state: 'live', keep: true, pid: identity.rpc ? identity.parent : identity.pid, foreground: { pid: identity.pid }, labels, status: { state: 'blocked', kind: 'question' } };
  }
  if (method === 'terminal.label') {
    const labels = { ...read(state), ...params.labels };
    fs.writeFileSync(state, JSON.stringify(labels));
    result = {};
  }
  if (method === 'terminal.process') result = params.token ? { in_front: true } : { token: '0123456789abcdef0123456789abcdef' };
  if (method === 'terminal.sleep_options') result = {};
  if (method === 'doc.get') result = { version: 0, value: null };
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\n');
});
