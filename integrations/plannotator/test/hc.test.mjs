import assert from 'node:assert/strict';
import test from 'node:test';
import { ownsTerminal, resolveHc, reviewOwnership } from '../hc.mjs';

test('the active managed GUI v2 Pi owns its review snapshot', { skip: process.platform !== 'linux' }, () => {
  const pid = process.pid, parent = process.ppid, session = 'session';
  const previous = { id: process.env.HC_TERMINAL_ID, owner: process.env.PI_HERDR_RPC_OWNER };
  process.env.HC_TERMINAL_ID = 't1';
  process.env.PI_HERDR_RPC_OWNER = String(parent);
  try {
    const pi = { version: 1, pid, session, rpcOwner: parent, inspect: 1 };
    const route = { version: 1, pid, session, owner: parent, socket: '/tmp/pi-rpc-preview-aBc012/s' };
    const record = { address: 't1', state: 'live', keep: true, pid: parent, foreground: { pid: parent }, labels: {
      'herdr.view': 'gui-v2', 'herdr.pi': JSON.stringify(pi), 'herdr.rpc': JSON.stringify(route),
    } };
    assert.equal(ownsTerminal(record, pid, { session, managed: true }), true);
    const check = candidate => ownsTerminal(candidate, pid, { session, managed: true });
    const startup = { ...record, labels: {} };
    assert.equal(ownsTerminal(startup, pid, { session, managed: true, startup: true }), true);
    assert.equal(check(startup), false); // Do not write until the broker publishes its route.
    const opening = { ...record, labels: { 'herdr.rpc.transition': 'Opening GUI v2…' } };
    assert.equal(reviewOwnership(opening, pid, { session, managed: true, routeSeen: false }), 'pending');
    assert.equal(reviewOwnership({ ...opening, labels: { ...opening.labels, 'herdr.rpc': JSON.stringify({ ...route, owner: parent + 1, pid: pid + 1 }) } }, pid, { session, managed: true, routeSeen: false }), 'pending');
    for (const labels of [
      { 'herdr.rpc.transition': 'Returning to Pi…' },
      { 'herdr.rpc.transition': 'Opening GUI v2…', 'herdr.rpc': '{' },
      { 'herdr.rpc.transition': 'Opening GUI v2…', 'herdr.rpc': false },
      { 'herdr.rpc.transition': 'Opening GUI v2…', 'herdr.rpc': JSON.stringify({ ...route, pid: pid + 1 }) },
      { 'herdr.rpc.transition': 'Opening GUI v2…', 'herdr.rpc': JSON.stringify({ ...route, owner: parent + 1, pid: parent + 1 }) },
      { 'herdr.rpc.transition': 'Opening GUI v2…', 'herdr.rpc': JSON.stringify(route) },
      { 'herdr.rpc.transition': 'Opening GUI v2…', 'herdr.rpc': JSON.stringify({ ...route, pid: pid + 1, session: 'other' }) },
    ]) assert.equal(reviewOwnership({ ...record, labels }, pid, { session, managed: true, routeSeen: false }), 'lost');
    assert.equal(reviewOwnership(opening, pid, { session, managed: true, routeSeen: true }), 'lost');
    for (const fields of [
      { state: 'finished' }, { keep: false }, { address: 'other' }, { pid: parent + 1 },
    ]) assert.equal(check({ ...record, ...fields }), false);
    for (const labels of [
      { 'herdr.view': 'tui' }, { 'herdr.rpc.transition': 'returning' }, { 'herdr.rpc': '' },
      { 'herdr.rpc': '{' }, { 'herdr.pi': '{' },
      { 'herdr.rpc': JSON.stringify({ ...route, pid: pid + 1 }) },
      { 'herdr.rpc': JSON.stringify({ ...route, session: 'old' }) },
      { 'herdr.rpc': JSON.stringify({ ...route, owner: parent + 1 }) },
      { 'herdr.pi': JSON.stringify({ ...pi, pid: pid + 1 }) },
      { 'herdr.pi': JSON.stringify({ ...pi, session: 'old' }) },
      { 'herdr.pi': JSON.stringify({ ...pi, rpcOwner: parent + 1 }) },
    ]) assert.equal(check({ ...record, labels: { ...record.labels, ...labels } }), false);
    assert.equal(ownsTerminal(record, pid + 1, { session, managed: true, startup: true }), false);
    process.env.PI_HERDR_RPC_OWNER = String(parent + 1); // inherited owner in a nested Pi
    assert.equal(ownsTerminal(record, pid, { session, managed: true, startup: true }), false);
  } finally {
    for (const [key, value] of Object.entries({ HC_TERMINAL_ID: previous.id, PI_HERDR_RPC_OWNER: previous.owner })) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
  }
});

test('hc is found on PATH first', () => {
  const found = new Set(['/opt/bin/hc', '/home/u/.local/bin/hc']);
  assert.equal(resolveHc({ env: { PATH: '/usr/bin:/opt/bin' }, home: '/home/u', platform: 'linux', exists: f => found.has(f) }), '/opt/bin/hc');
});

test('a Pi started without a login shell finds hc in ~/.local/bin', () => {
  const found = new Set(['/home/u/.local/bin/hc']);
  assert.equal(resolveHc({ env: { PATH: '/usr/bin:/bin' }, home: '/home/u', platform: 'linux', exists: f => found.has(f) }), '/home/u/.local/bin/hc');
});

test('Windows looks in herdr-core\'s install folder', () => {
  const file = 'C:\\Users\\u\\AppData\\Local\\Programs\\herdr-core\\hc.exe';
  assert.equal(resolveHc({ env: { PATH: 'C:\\Windows', LOCALAPPDATA: 'C:\\Users\\u\\AppData\\Local' }, home: 'C:\\Users\\u', platform: 'win32', exists: f => f === file }), file);
});

test('HC_BIN wins, and a missing hc stays bare', () => {
  assert.equal(resolveHc({ env: { HC_BIN: '/x/hc', PATH: '/opt/bin' }, home: '/h', platform: 'linux', exists: () => true }), '/x/hc');
  assert.equal(resolveHc({ env: {}, home: '/h', platform: 'linux', exists: () => false }), 'hc');
});
