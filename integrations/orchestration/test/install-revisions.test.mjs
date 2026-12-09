import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

// Exercise the script that App sends to each machine, with modules small enough
// that the only relevant behavior is native ESM linking and caching.
const rust = await readFile(new URL('../../../src/pi_install.rs', import.meta.url), 'utf8');
const installer = rust.match(/const INSTALLER: &str = r###"([\s\S]*?)"###;/)?.[1];
assert.ok(installer, 'embedded Pi installer');
const marker = '.herdr-managed.json';
const fixture = version => [
  ['index.ts', `import './state.mjs';
    export default () => import(new URL('./inspect.mjs?load=' + Math.random(), import.meta.url).href);`],
  ['inspect.mjs', `export { ${version === 1 ? 'state' : 'newState'} as value } from './state.mjs';`],
  ['state.mjs', version === 1 ? 'export const state = 1;' : `export const state = 1, newState = ${version};`],
  ['request.mjs', `export const revision = ${version};`],
];
function install(agent, files) {
  const script = installer
    .replace('__HERDR_FILES_BASE64__', Buffer.from(JSON.stringify(files)).toString('base64'))
    .replace('__HERDR_FEATURES_JSON__', '{"usage":false,"workflow":true}');
  const result = spawnSync(process.execPath, ['-'], {
    input: script, encoding: 'utf8', timeout: 10_000,
    env: { ...process.env, HOME: agent, USERPROFILE: agent, PI_CODING_AGENT_DIR: agent, SHELL: '/bin/sh' },
  });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout.split('herdr-pi-install:').at(-1));
}
const load = async entry => (await import(`${pathToFileURL(entry).href}?entry=${randomUUID()}`)).default;

test('installer leaves legacy imports intact and gives every new module graph its own path', async t => {
  const agent = await mkdtemp(path.join(tmpdir(), 'herdr-install-revisions-'));
  t.after(() => rm(agent, { recursive: true, force: true }));
  const target = path.join(agent, 'extensions', 'herdr-orchestration');
  const entry = path.join(target, 'index.ts');
  await mkdir(target, { recursive: true });
  const legacy = fixture(1);
  for (const [file, source] of legacy) await writeFile(path.join(target, file), source);
  await writeFile(path.join(target, marker), JSON.stringify({ owner: 'herdr-app', files: legacy.map(([file]) => file) }));
  const oldPi = await load(entry); // Warms the legacy state.mjs URL before the update.
  assert.equal((await oldPi()).value, 1);

  const v2 = install(agent, fixture(2));
  assert.equal(v2.changed, true);
  assert.equal(v2.node, process.execPath);
  const snapshot = path.join(agent, 'herdr-orchestration-revisions', v2.revision);
  assert.equal(v2.request, path.join(snapshot, 'request.mjs'));
  assert.equal(await readFile(v2.request, 'utf8'), fixture(2).find(([name]) => name === 'request.mjs')[1]);
  if (process.platform === 'linux' && typeof process.execve === 'function') {
    assert.deepEqual(v2.interactive, {
      launcher: path.join(snapshot, 'login-exec.sh'),
      fallback: path.join(snapshot, 'fallback-shell.sh'),
      shell: '/bin/sh',
    });
  }
  assert.equal((await oldPi()).value, 1, 'a legacy Pi fresh-imports the old graph after updating');
  assert.deepEqual(await readdir(path.join(agent, 'extensions')), ['herdr-orchestration']);
  const reloadedPi = await load(entry);
  assert.equal((await reloadedPi()).value, 2, 'reload uses the new named export, not the cached legacy module');
  assert.deepEqual(install(agent, fixture(2)), { ...v2, changed: false });

  const v3 = install(agent, fixture(3));
  assert.notEqual(v3.revision, v2.revision);
  assert.equal((await reloadedPi()).value, 2, 'a running Pi stays on the revision it loaded');
  assert.equal((await (await load(entry))()).value, 3, 'a later reload sees the current graph');
  assert.equal((await oldPi()).value, 1, 'the second update does not replace legacy files either');
});
