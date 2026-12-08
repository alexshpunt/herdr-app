import assert from 'node:assert/strict';
import test from 'node:test';
import { interruptedTurn } from '../interrupted-turn.mjs';

const message = (role, extra = {}) => ({ type: 'message', message: { role, ...extra } });
const note = { type: 'custom', customType: 'herdr:workflow-prompt', data: 'x' };
const aborted = { ...message('assistant', { stopReason: 'aborted' }), id: 'aborted' };
const source = (messageId, source) => ({ type: 'custom', customType: 'herdr:abort-source', data: { messageId, source } });

test('only shutdown provenance attached to the current abort allows continuation', () => {
  assert.equal(interruptedTurn([message('user'), aborted, source('aborted', 'shutdown'), note]), true);
  assert.equal(interruptedTurn([message('user'), aborted, source('aborted', 'user')]), false);
  assert.equal(interruptedTurn([message('user'), aborted, source('other', 'shutdown')]), false);
  assert.equal(interruptedTurn([message('user'), aborted, source('aborted', 'unknown')]), false);
  assert.equal(interruptedTurn([message('user'), aborted, source('aborted', 'shutdown'), { ...aborted, id: 'next-abort' }]), false);
  assert.equal(interruptedTurn([message('user'), aborted, source('aborted', 'shutdown'), message('user'), message('assistant', { stopReason: 'stop' })]), false);
});

test('an explicit stop while tools are running also prevents continuation', () => {
  const result = { ...message('toolResult'), id: 'result' };
  assert.equal(interruptedTurn([message('user'), result, source('result', 'user')]), false);
  assert.equal(interruptedTurn([message('user'), result, source('result', 'shutdown')]), true);
});

test('a prompt nobody answered, a tool result nobody answered and a pending tool call are interrupted turns', () => {
  assert.equal(interruptedTurn([message('user')]), true);
  assert.equal(interruptedTurn([message('user'), message('assistant', { stopReason: 'toolUse' }), message('toolResult')]), true);
  assert.equal(interruptedTurn([message('user'), message('assistant', { stopReason: 'toolUse' })]), true);
});

test('a finished answer, a provider error and an abort are not interrupted: a turn that was not running is never started', () => {
  for (const stopReason of ['stop', 'length', 'error', 'aborted']) {
    assert.equal(interruptedTurn([message('user'), message('assistant', { stopReason })]), false, stopReason);
  }
  assert.equal(interruptedTurn([]), false);
  assert.equal(interruptedTurn([note]), false);
});

test('entries that are not messages are skipped, and shell output or summaries are not a turn', () => {
  assert.equal(interruptedTurn([message('user'), note, { type: 'model_change' }, { type: 'label' }]), true);
  assert.equal(interruptedTurn([message('user'), message('assistant', { stopReason: 'stop' }), note]), false);
  assert.equal(interruptedTurn([message('user'), message('bashExecution')]), false);
  assert.equal(interruptedTurn([message('user'), message('assistant', { stopReason: 'stop' }), message('custom')]), false);
});
