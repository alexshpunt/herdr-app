import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { paneHandoffComponentRefusal, preparePaneHandoff } from '../pane-handoff.mjs';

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
  const pi = {
    getThinkingLevel: () => 'off',
    events: { emit(name, request) {
      if (name === 'agent:pending-work') for (const item of pending) request.add(item);
      if (name === 'herdr:prepare-rpc-pane') {
        if (stereo === 'current') request.setStereo(staged, 1);
        if (stereo === 'old') request.setStereo(staged);
        if (paste) request.setPaste();
        if (refuse) request.refuse(refuse);
      }
    } },
  };
  return { pi, ctx, file, staged };
}

test('an idle TUI prepares the same saved session while following a live helper', t => {
  const { pi, ctx, file, staged } = fixture(t, { pending: [following, { endedAt: 1 }] });
  const result = preparePaneHandoff(pi, ctx, launch);
  assert.equal(result.sessionId, 'saved-session');
  assert.equal(result.sessionFile, file);
  assert.equal(result.leafId, 'leaf');
  assert.equal(result.stereo, staged);
});

test('the compatibility probe does not stage a handoff', t => {
  const { pi } = fixture(t);
  assert.equal(paneHandoffComponentRefusal(pi), undefined);
});

for (const [name, options, reason] of [
  ['with no Stereo listener', { stereo: 'missing' }, /compatible Stereo View/],
  ['with an older Stereo producer that may return a login prefix', { stereo: 'old' }, /compatible Stereo View/],
  ['with no Paste Composer listener', { paste: false }, /compatible Paste Composer/],
]) {
  test(`the eligibility probe and command refuse for the same reason ${name}`, t => {
    const { pi, ctx } = fixture(t, options);
    const refusal = paneHandoffComponentRefusal(pi);
    assert.match(refusal, reason);
    assert.throws(() => preparePaneHandoff(pi, ctx, launch), { code: 'unavailable', message: refusal });
  });
}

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
