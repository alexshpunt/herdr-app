import test from 'node:test';
import assert from 'node:assert/strict';
import { completionChunks, parseScript } from './provider.mjs';

test('a scripted answer produces OpenAI streaming text and usage', () => {
  const [reply] = parseScript([{ text: 'Stand reply' }]);
  const chunks = completionChunks(reply, 'stand-model', 0);
  assert.equal(chunks[0].choices[0].delta.role, 'assistant');
  assert.equal(chunks[1].choices[0].delta.content, 'Stand reply');
  assert.equal(chunks[2].choices[0].finish_reason, 'stop');
  assert.equal(chunks[3].usage.total_tokens, 0);
  assert.ok(chunks.every(chunk => chunk.model === 'stand-model'));
});

test('a tool reply has structured function arguments and a tool finish reason', () => {
  const [reply] = parseScript([{ toolCalls: [{ id: 'call-1', name: 'read', arguments: { path: 'example.txt' } }] }]);
  const chunks = completionChunks(reply, 'stand-model', 1);
  const call = chunks[1].choices[0].delta.tool_calls[0];
  assert.equal(call.id, 'call-1');
  assert.equal(call.function.name, 'read');
  assert.deepEqual(JSON.parse(call.function.arguments), { path: 'example.txt' });
  assert.equal(chunks[2].choices[0].finish_reason, 'tool_calls');
});

test('invalid scripts are rejected before the server starts', () => {
  for (const script of [[], [{}], [{ text: 1 }], [{ toolCalls: [] }], [{ toolCalls: [{ id: 'a', name: 'read', arguments: 'x' }] }]]) {
    assert.throws(() => parseScript(script));
  }
});
