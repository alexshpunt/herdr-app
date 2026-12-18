import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { paneHandoffComponentRefusal, preparePaneHandoff, waitForPaneHandoff } from '../pane-handoff.mjs';
import { handoffSessionOptions, piArguments } from '../pane-handoff.mjs';

test('a refusal carries causes from the same pending-work emission as the guard', t => {
  const token = '11111111-1111-4111-8111-111111111111';
  const { pi, ctx } = fixture(t, { pending: [{ kind: 'review', paneHandoffCause: { type: 'review', token } }] });
  let calls = 0;
  const emit = pi.events.emit;
  pi.events.emit = (name, request) => {
    if (name === 'agent:pending-work' && ++calls > 1) throw Error('guard emitted twice');
    emit(name, request);
  };
  assert.throws(() => preparePaneHandoff(pi, ctx, launch), error => {
    assert.equal(error.code, 'pending-work');
    assert.deepEqual(error.causes, [{ type: 'review', token }]);
    return true;
  });
  assert.equal(calls, 1);
});

test('handoff preserves public launch options without inspecting Pi package internals', async t => {
  const dir = mkdtempSync(path.join(tmpdir(), 'herdr-pi-launch-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const entry = path.join(dir, 'custom-pi-entry.js');
  writeFileSync(entry, '');
  const result = await piArguments(['node', entry, '--tools', 'read', '--no-skills', '--session', 'old', '--model', 'old', '--offline']);
  assert.equal(result.entry, entry);
  assert.deepEqual(result.options, ['--tools', 'read', '--no-skills', '--offline']);
});

test('handoff accepts a real Herdr helper launch and drops shell-only state', async t => {
  const dir = mkdtempSync(path.join(tmpdir(), 'herdr-pi-launch-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const entry = path.join(dir, 'pi.js');
  writeFileSync(entry, '');
  const result = await piArguments(['node', entry, '--model', 'provider/model', '--thinking', 'high',
    '--herdr-workflow-model', 'provider/model', '--herdr-workflow-thinking', 'high', '--herdr-depth', '2', '--herdr-shell-hosted']);
  assert.deepEqual(result.options, []);
});

test('handoff refuses options it cannot safely reproduce', async t => {
  const dir = mkdtempSync(path.join(tmpdir(), 'herdr-pi-launch-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const entry = path.join(dir, 'pi.js');
  writeFileSync(entry, '');
  for (const args of [['--api-key', 'secret'], ['--new-unknown-option'], ['--tools'], ['--no-session']]) {
    await assert.rejects(piArguments(['node', entry, ...args]));
  }
  await assert.rejects(piArguments(['node', entry, '--new-unknown-option=secret']), error =>
    error.message.includes('--new-unknown-option') && !error.message.includes('secret'));
});

const following = { kind: 'subagent', paneHandoff: 'restore-from-session' };
const launch = { entry: '/pi/cli.js', options: [] };

function fixture(t, { pending = [], idle = true, queued = false, draft = '', refuse, stereo = 'current', paste = true } = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), 'herdr-pane-handoff-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'session.jsonl');
  writeFileSync(file, 'fixture');
  const staged = () => { throw new Error('Preparing a handoff must not launch it'); };
  const leaf = { id: 'leaf' };
  const ctx = {
    mode: 'tui', cwd: process.cwd(), model: { provider: 'fixture', id: 'model' },
    isIdle: () => idle, hasPendingMessages: () => queued,
    ui: { getEditorText: () => draft },
    sessionManager: {
      getSessionFile: () => file, getSessionId: () => 'saved-session',
      getLeafEntry: () => leaf, getEntries: () => [leaf],
    },
  };
  const listeners = new Set();
  const pi = {
    getThinkingLevel: () => 'off',
    events: { on(name, listener) {
      assert.equal(name, 'herdr:rpc-pane-support-changed');
      listeners.add(listener);
      return () => listeners.delete(listener);
    }, emit(name, request) {
      if (name === 'herdr:rpc-pane-support-changed') for (const listener of listeners) listener(request);
      if (name === 'agent:pending-work') for (const item of pending) request.add(item);
      if (name === 'herdr:prepare-rpc-pane') {
        if (stereo === 'current') request.setStereo(staged, 1);
        if (stereo === 'old') request.setStereo(staged);
        if (paste) request.setPaste();
        if (refuse) request.refuse(refuse);
      }
    } },
  };
  return { pi, ctx, file, staged, listeners, setStereo: value => { stereo = value; } };
}

test('an idle TUI prepares the same saved session while following a live helper', t => {
  const { pi, ctx, file, staged } = fixture(t, { pending: [following, { endedAt: 1 }] });
  const result = preparePaneHandoff(pi, ctx, launch);
  assert.equal(result.sessionId, 'saved-session');
  assert.equal(result.sessionFile, file);
  assert.equal(result.leafId, 'leaf');
  assert.equal(result.stereo, staged);
});

test('a guest handoff reopens the session with its guest marker', async t => {
  const { pi, ctx, file } = fixture(t);
  const flags = { 'herdr-guest': true, 'herdr-depth': '1' };
  pi.getFlag = name => flags[name];
  const entry = path.join(path.dirname(file), 'pi.js');
  writeFileSync(entry, '');
  const parsed = await piArguments(['node', entry, '--herdr-guest', '--herdr-depth', '1']);
  const options = [...parsed.options, ...handoffSessionOptions(pi)];
  const result = preparePaneHandoff(pi, ctx, { entry, options });
  assert.equal(result.args.filter(arg => arg === '--herdr-guest').length, 1);
  flags['herdr-guest'] = false;
  assert.ok(!handoffSessionOptions(pi).includes('--herdr-guest'));
});
test('the compatibility probe does not stage a handoff', t => {
  const { pi } = fixture(t);
  assert.equal(paneHandoffComponentRefusal(pi), undefined);
});

for (const [name, options, reason] of [
  ['with an older Stereo producer that may return a login prefix', { stereo: 'old' }, /Stereo View/],
  ['with no Paste Composer listener', { paste: false }, /compatible Paste Composer/],
]) {
  test(`the eligibility probe and command refuse for the same reason ${name}`, t => {
    const { pi, ctx } = fixture(t, options);
    const refusal = paneHandoffComponentRefusal(pi);
    assert.match(refusal, reason);
    assert.throws(() => preparePaneHandoff(pi, ctx, launch), { code: 'unavailable', message: refusal });
  });
}

test('a fast switch waits for Stereo and repeats the handoff checks', async t => {
  const { pi, ctx, staged, setStereo, listeners } = fixture(t, { stereo: 'missing' });
  assert.equal(paneHandoffComponentRefusal(pi), undefined);
  let checks = 0;
  const waiting = waitForPaneHandoff(pi, () => { checks++; return preparePaneHandoff(pi, ctx, launch); }, 1000);
  assert.equal(checks, 1);
  setStereo('current');
  pi.events.emit('herdr:rpc-pane-support-changed', {});
  assert.equal((await waiting).stereo, staged);
  assert.equal(checks, 2);
  assert.equal(listeners.size, 0);
});

test('a silent Stereo times out without suggesting an update', async t => {
  const { pi, ctx, listeners } = fixture(t, { stereo: 'missing' });
  await assert.rejects(waitForPaneHandoff(pi, () => preparePaneHandoff(pi, ctx, launch), 5), error =>
    error.code === 'unavailable' && !/update/i.test(error.message));
  assert.equal(listeners.size, 0);
});

test('a new draft stops a waiting switch instead of fencing input', async t => {
  const { pi, ctx, setStereo, listeners } = fixture(t, { stereo: 'missing' });
  const waiting = waitForPaneHandoff(pi, () => preparePaneHandoff(pi, ctx, launch), 1000);
  ctx.ui.getEditorText = () => 'new draft';
  setStereo('current');
  pi.events.emit('herdr:rpc-pane-support-changed', {});
  await assert.rejects(waiting, { code: 'draft' });
  assert.equal(listeners.size, 0);
});

test('a current Paste Composer draft is not mistaken for a missing companion', t => {
  const { pi, ctx } = fixture(t, { paste: false, refuse: 'fixture-refusal' });
  assert.equal(paneHandoffComponentRefusal(pi), undefined);
  assert.throws(() => preparePaneHandoff(pi, ctx, launch), { code: 'dialog', message: 'fixture-refusal' });
});

for (const [label, options, code] of [
  ['a turn is active', { idle: false }, 'busy'],
  ['a message is queued', { queued: true }, 'queued'],
  ['an editor draft is unsent', { draft: 'unfinished' }, 'draft'],
  ['an extension dialog refuses to switch', { refuse: 'fixture-refusal' }, 'dialog'],
  ['following is not explicitly restorable', { pending: [{ kind: 'subagent' }] }, 'pending-work'],
  ['a non-restorable operation is also pending', { pending: [...Array(42).fill(following), { kind: 'shell' }] }, 'terminal-running'],
  ['the publisher supplies an unknown marker', { pending: [{ kind: 'subagent', paneHandoff: 'unknown' }] }, 'pending-work'],
]) {
  test(`the TUI refuses to prepare a handoff when ${label}`, t => {
    const { pi, ctx } = fixture(t, { pending: [following], ...options });
    assert.throws(() => preparePaneHandoff(pi, ctx, launch), { code });
  });
}
