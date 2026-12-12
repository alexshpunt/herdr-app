'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const source = fs.readFileSync(path.join(__dirname, 'pi-headless-discovery.cjs'));
const supported = process.platform === 'linux' && Number(process.versions.node.split('.')[0]) >= 24 && typeof process.execve === 'function';

function install(agent, revision) {
  const root = path.join(agent, 'pierdr-packages', 'pi-stereo-view');
  const src = path.join(root, 'revisions', revision, 'src');
  fs.mkdirSync(src, { recursive: true });
  fs.writeFileSync(path.join(root, 'package.json'), JSON.stringify({ pierdrManaged: { owner: 'pierdr/curated-package-v1', revision } }));
  fs.writeFileSync(path.join(src, 'rpc-switch-contract.json'), JSON.stringify({ version: 1 }));
  for (const file of ['rpc-pane-runtime.ts', 'rpc-headless-launch.ts', 'rpc-pane-supervisor.mjs', 'rpc-pane-writer-watchdog.mjs']) fs.writeFileSync(path.join(src, file), '');
  return src;
}

function probe(home, configured, cwd, explicit = '', cwdKnown = true) {
  return spawnSync(process.execPath, ['--input-type=commonjs', '-', explicit, cwdKnown ? '1' : '0'], {
    cwd, input: source, encoding: 'utf8', env: { ...process.env, HOME: home, PI_CODING_AGENT_DIR: configured },
  });
}

function runtime(output) {
  const line = output.stdout.split('\n').find(line => line.startsWith('herdr-headless-runtime:'));
  return line && JSON.parse(line.slice('herdr-headless-runtime:'.length)).runtime;
}

test('discovers the current managed headless pin and refuses invalid or incomplete pins', { skip: !supported }, t => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'headless-pin-'));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const agent = path.join(home, '.pi', 'agent');
  const first = install(agent, 'a'.repeat(40));
  let result = probe(home, '', home);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(runtime(result), path.join(first, 'rpc-pane-runtime.ts'));

  const second = install(agent, 'b'.repeat(40));
  result = probe(home, '', home);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(runtime(result), path.join(second, 'rpc-pane-runtime.ts'));

  fs.unlinkSync(path.join(second, 'rpc-headless-launch.ts'));
  assert.notEqual(probe(home, '', home).status, 0);
  fs.writeFileSync(path.join(second, 'rpc-headless-launch.ts'), '');
  fs.writeFileSync(path.join(second, 'rpc-switch-contract.json'), '{"version":2}');
  assert.notEqual(probe(home, '', home).status, 0);
  const manifest = path.join(agent, 'pierdr-packages', 'pi-stereo-view', 'package.json');
  for (const pin of [
    { owner: 'someone-else', revision: 'a'.repeat(40) },
    { owner: 'pierdr/curated-package-v1', revision: '../outside' },
    { owner: 'pierdr/curated-package-v1', revision: 'A'.repeat(40) },
  ]) {
    fs.writeFileSync(manifest, JSON.stringify({ pierdrManaged: pin }));
    assert.notEqual(probe(home, '', home).status, 0);
  }
});

test('selects the launch profile and resolves relative agent directories against the launch folder', { skip: !supported }, t => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'headless-profile-'));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const fromEnv = install(path.join(home, 'environment'), 'c'.repeat(40));
  const fromFlag = install(path.join(home, 'profile'), 'd'.repeat(40));
  assert.equal(runtime(probe(home, path.join(home, 'environment'), home)), path.join(fromEnv, 'rpc-pane-runtime.ts'));
  assert.equal(runtime(probe(home, path.join(home, 'environment'), home, 'profile')), path.join(fromFlag, 'rpc-pane-runtime.ts'));
  assert.notEqual(probe(home, path.join(home, 'environment'), home, 'profile', false).status, 0);
});
