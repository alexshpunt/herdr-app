import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';
import { checkReviewAlive, readReviewMetadata } from '../review-metadata.mjs';

// Payloads follow the public /api/plan and /api/diff responses of Plannotator.
async function server(initial) {
  let response = initial;
  const requests = [];
  const http = createServer((request, reply) => {
    requests.push(request.url);
    const result = response[request.url];
    if (!result) { reply.writeHead(404); reply.end(); return; }
    reply.writeHead(200, { 'content-type': 'application/json' });
    reply.end(JSON.stringify(result));
  });
  await new Promise(resolve => http.listen(0, '127.0.0.1', resolve));
  return {
    url: `http://127.0.0.1:${http.address().port}/`,
    requests,
    setResponse(value) { response = value; },
    close: () => new Promise(resolve => http.close(resolve)),
  };
}

test('standalone annotate publishes its title, file count and approval gate', async () => {
  const host = await server({ '/api/plan': { mode: 'annotate-bundle', title: 'Release notes', bundle: [{ path: '/a.md' }, { path: '/b.md' }], gate: true, serverSession: 'first', plan: '' } });
  try {
    const review = await readReviewMetadata(host.url);
    assert.deepEqual(review, { title: 'Release notes', fileCount: 2, waitsFor: 'approve', serverSession: 'first', endpoint: '/api/plan' });
    assert.equal(await checkReviewAlive(host.url, review), true);
    host.setResponse({ '/api/plan': { mode: 'annotate', filePath: '/b.md', serverSession: 'replacement', plan: '' } });
    assert.equal(await checkReviewAlive(host.url, review), false, 'a reused port is not the old review');
  } finally { await host.close(); }
});

test('single files use their basename and folders do not invent a file count', async () => {
  const host = await server({ '/api/plan': { mode: 'annotate', filePath: 'C:\\work\\plan.md', gate: false, serverSession: 'one', plan: '' } });
  try {
    assert.deepEqual(await readReviewMetadata(host.url), { title: 'plan.md', fileCount: 1, waitsFor: 'feedback', serverSession: 'one', endpoint: '/api/plan' });
    host.setResponse({ '/api/plan': { mode: 'annotate-folder', filePath: '/work/docs', serverSession: 'two', plan: '' } });
    const folder = await readReviewMetadata(host.url);
    assert.equal(folder.title, 'docs');
    assert.equal(folder.fileCount, null);
  } finally { await host.close(); }
});

test('Pi plan and code reviews use their own endpoints and metadata', async () => {
  const host = await server({
    '/api/plan': { plan: '# Plan', planFilePath: '/work/proposal.md', serverSession: 'plan' },
    '/api/diff': { rawPatch: 'diff --git a/a b/a\n--- a/a\n+++ b/a\ndiff --git a/b b/b\n', title: 'My changes', serverSession: 'diff' },
  });
  try {
    const plan = await readReviewMetadata(host.url, 'plan-review');
    assert.deepEqual(plan, { title: 'proposal.md', fileCount: 1, waitsFor: 'approve', serverSession: 'plan', endpoint: '/api/plan' });
    const diff = await readReviewMetadata(host.url, 'code-review');
    assert.deepEqual(diff, { title: 'My changes', fileCount: 2, waitsFor: 'feedback', serverSession: 'diff', endpoint: '/api/diff' });
    assert.equal(await checkReviewAlive(host.url, diff), true);
    assert.equal(await readReviewMetadata(host.url), null, 'a non-annotate plan is not a standalone annotation');
  } finally { await host.close(); }
});

test('archive, unrelated servers, unsafe URLs and stopped servers are not reviews', async () => {
  const host = await server({ '/api/plan': { mode: 'archive', plan: 'old', serverSession: 'archive' } });
  let closed = false;
  try {
    assert.equal(await readReviewMetadata(host.url), null);
    host.setResponse({ '/api/plan': { mode: 'annotate', plan: 'not enough identity' } });
    assert.equal(await readReviewMetadata(host.url), null);
    const before = host.requests.length;
    for (const url of ['https://example.com/', 'http://user:pass@127.0.0.1/', host.url + 'archive']) {
      assert.equal(await readReviewMetadata(url), null);
    }
    assert.equal(host.requests.length, before);
    await host.close();
    closed = true;
    assert.equal(await checkReviewAlive(host.url, { endpoint: '/api/plan', serverSession: 'archive' }), false);
  } finally { if (!closed) await host.close(); }
});

test('a temporary server error does not mark a review as gone', async () => {
  const http = createServer((_request, reply) => { reply.writeHead(503); reply.end(); });
  await new Promise(resolve => http.listen(0, '127.0.0.1', resolve));
  try {
    const url = `http://127.0.0.1:${http.address().port}/`;
    await assert.rejects(checkReviewAlive(url, { endpoint: '/api/plan', serverSession: 'one' }));
  } finally { await new Promise(resolve => http.close(resolve)); }
});

test('a server closing its connection during shutdown is no longer live', async () => {
  const http = createServer(request => request.socket.destroy());
  await new Promise(resolve => http.listen(0, '127.0.0.1', resolve));
  try {
    const url = `http://127.0.0.1:${http.address().port}/`;
    assert.equal(await checkReviewAlive(url, { endpoint: '/api/plan', serverSession: 'one' }), false);
  } finally { await new Promise(resolve => http.close(resolve)); }
});
