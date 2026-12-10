import test from 'node:test';
import assert from 'node:assert/strict';
import { startProvider } from './provider.mjs';

test('HTTP streaming rejects invalid requests without consuming replies and reports exhaustion', async () => {
  const provider = await startProvider([{ text: 'HTTP answer' }]);
  try {
    const url = `http://127.0.0.1:${provider.port}/v1/chat/completions`;
    const post = body => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
    const invalid = await post({ model: 'stand-model', messages: [] });
    assert.equal(invalid.status, 400);
    await invalid.text();

    const response = await post({ model: 'stand-model', messages: [], stream: true });
    assert.equal(response.status, 200);
    assert.match(response.headers.get('content-type'), /^text\/event-stream/);
    const events = (await response.text()).trim().split(/\r?\n\r?\n/).map(event => event.slice('data: '.length));
    assert.equal(events.pop(), '[DONE]');
    const chunks = events.map(event => JSON.parse(event));
    assert.equal(chunks.flatMap(chunk => chunk.choices).find(choice => choice.delta.content)?.delta.content, 'HTTP answer');
    assert.equal(chunks.flatMap(chunk => chunk.choices).at(-1).finish_reason, 'stop');

    const exhausted = await post({ model: 'stand-model', messages: [], stream: true });
    assert.equal(exhausted.status, 409);
    await exhausted.text();
  } finally {
    await provider.close();
  }
});
