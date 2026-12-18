import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtemp, readFile, writeFile, mkdir, rm, lstat, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = await readFile(path.join(here, '../src/pi_install.rs'), 'utf8');
const installer = source.match(/const INSTALLER: &str = r###"([\s\S]*?)"###;/)?.[1];
assert.ok(installer, 'The bundled installer must have a readable script');
const files = [['package.json', '{"pi":{"extensions":["./index.ts"]}}'], ['index.ts', 'export default function extension() {}']];
const marker = '.herdr-managed.json';
const snapshot = (root, receipt) => path.join(root, 'herdr-orchestration-revisions', receipt.revision);
const scriptFor = (runtime, features = { workflow: true, usage: true }) => installer.replace('__HERDR_FILES_BASE64__', Buffer.from(JSON.stringify(runtime)).toString('base64')).replace('__HERDR_FEATURES_JSON__', JSON.stringify(features));
function run(root, runtime = files, features) {
  const script = scriptFor(runtime, features);
  const result = spawnSync(process.execPath, ['--input-type=commonjs', '-'], {
    input: script, encoding: 'utf8', timeout: 30000,
    env: { ...process.env, PI_CODING_AGENT_DIR: root },
  });
  const receipt = result.stdout.split(/\r?\n/).find(line => line.startsWith('herdr-pi-install:'));
  return { ...result, receipt: receipt ? JSON.parse(receipt.slice('herdr-pi-install:'.length)) : undefined };
}
async function fixture(work) {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-pi-installer-'));
  try { await work(root); } finally { await rm(root, { recursive: true, force: true }); }
}
test('installs every embedded runtime file with its exact source', () => fixture(async root => {
  // A file name starts with a letter; `"-e"` in front of another include_str! is a program argument.
  const runtime = await Promise.all([...source.matchAll(/"([A-Za-z][\w.-]*)",\s*include_str!\("([^"\n]+)"\)/g)].map(async ([, name, relative]) => [name, await readFile(path.resolve(here, '../src', relative), 'utf8')]));
  assert.deepEqual(runtime.map(([name]) => name).sort(), ['client.mjs', 'fallback-bash-env.sh', 'fallback-shell.sh', 'index.ts', 'inspect.mjs', 'interrupted-turn.mjs', 'ipc.mjs', 'launch-shell.sh', 'login-exec.sh', 'orchestration.mjs', 'ownership.mjs', 'package.json', 'pane-handoff.mjs', 'pane-input-fence.mjs', 'pane-switch-causes.mjs', 'pane-switch-request.mjs', 'pending.mjs', 'pi-capability-probe.mjs', 'pi-watchdog.mjs', 'recovery-record.mjs', 'recovery.mjs', 'request.mjs', 'resume.mjs', 'rpc-owner.mjs', 'sleep-hold.mjs', 'workflow-prompt.mjs']);
  const result = run(root, runtime);
  assert.equal(result.status, 0, result.stderr);
  for (const [name, content] of runtime) assert.equal(await readFile(path.join(snapshot(root, result.receipt), name), 'utf8'), content);
}));
test('every file the embedded runtime imports is embedded too', async () => {
  const runtime = await Promise.all([...source.matchAll(/"([A-Za-z][\w.-]*)",\s*include_str!\("([^"\n]+)"\)/g)].map(async ([, name, relative]) => [name, await readFile(path.resolve(here, '../src', relative), 'utf8')]));
  const embedded = new Set(runtime.map(([name]) => name));
  for (const [name, content] of runtime)
    for (const [, specifier] of content.matchAll(/(?:from|import)\s*\(?\s*['"]\.\/([^'"]+)['"]/g))
      assert.ok(embedded.has(specifier), `${name} imports ./${specifier}, which the App does not install`);
});
test('propagates both switches without reinstalling resources and excludes disabled usage history', () => fixture(async root => {
  const featurePath = path.join(root, 'herdr-features.json');
  const read = async () => JSON.parse(await readFile(featurePath, 'utf8'));
  assert.equal(run(root).status, 0);
  assert.deepEqual(await read(), { version: 1, workflow: true, usage: true, usageSince: 0 });
  const off = run(root, files, { workflow: false, usage: false });
  assert.equal(off.status, 0, off.stderr);
  assert.equal(off.receipt.changed, false);
  assert.equal((await read()).workflow, false);
  assert.equal((await read()).usage, false);
  const before = Date.now();
  assert.equal(run(root, files, { workflow: false, usage: true }).status, 0);
  const enabled = await read();
  assert.equal(enabled.workflow, false);
  assert.equal(enabled.usage, true);
  assert.ok(enabled.usageSince >= before);
  assert.equal(run(root).status, 0);
  assert.equal((await read()).usageSince, enabled.usageSince);
}));
test('installs bundled resources without modifying Pi settings or other extensions', () => fixture(async root => {
  await mkdir(path.join(root, 'extensions', 'personal'), { recursive: true });
  await writeFile(path.join(root, 'settings.json'), '{"model":"personal"}');
  await writeFile(path.join(root, 'extensions', 'personal', 'index.ts'), 'personal source');
  const result = run(root);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.receipt.state, 'ready');
  for (const [name, content] of files) assert.equal(await readFile(path.join(snapshot(root, result.receipt), name), 'utf8'), content);
  assert.equal(await readFile(path.join(root, 'settings.json'), 'utf8'), '{"model":"personal"}');
  assert.equal(await readFile(path.join(root, 'extensions', 'personal', 'index.ts'), 'utf8'), 'personal source');
}));
test('reuses unchanged resources and repairs a changed managed file', () => fixture(async root => {
  assert.equal(run(root).status, 0);
  const target = path.join(root, 'extensions', 'herdr-orchestration');
  const before = await lstat(path.join(target, 'index.ts'));
  const second = run(root);
  assert.equal(second.status, 0, second.stderr);
  assert.equal(second.receipt.changed, false);
  assert.equal((await lstat(path.join(target, 'index.ts'))).mtimeMs, before.mtimeMs);
  await writeFile(path.join(target, 'index.ts'), 'changed managed source');
  const repaired = run(root);
  assert.equal(repaired.status, 0, repaired.stderr);
  assert.equal(repaired.receipt.changed, true);
  assert.equal(await readFile(path.join(target, 'index.ts'), 'utf8'), `export { default } from "../../herdr-orchestration-revisions/${repaired.receipt.revision}/index.ts";\n`);
  assert.equal(await readFile(path.join(snapshot(root, repaired.receipt), 'index.ts'), 'utf8'), files[1][1]);
}));
test('switches to a complete new revision while preserving the previous revision', () => fixture(async root => {
  const previous = run(root, [...files, ['obsolete.mjs', 'old']]);
  assert.equal(previous.status, 0);
  const result = run(root, [['package.json', files[0][1]], ['index.ts', 'new source']]);
  assert.equal(result.status, 0, result.stderr);
  const target = path.join(root, 'extensions', 'herdr-orchestration');
  assert.notEqual(result.receipt.revision, previous.receipt.revision);
  assert.equal(await readFile(path.join(target, 'index.ts'), 'utf8'), `export { default } from "../../herdr-orchestration-revisions/${result.receipt.revision}/index.ts";\n`);
  assert.equal(await readFile(path.join(snapshot(root, result.receipt), 'index.ts'), 'utf8'), 'new source');
  await assert.rejects(lstat(path.join(snapshot(root, result.receipt), 'obsolete.mjs')), { code: 'ENOENT' });
  assert.equal(await readFile(path.join(snapshot(root, previous.receipt), 'obsolete.mjs'), 'utf8'), 'old');
  const metadata = JSON.parse(await readFile(path.join(target, marker), 'utf8'));
  assert.equal(metadata.owner, 'herdr-app');
  assert.deepEqual(metadata.files.sort(), ['index.ts']);
}));
test('refuses to replace an unrelated directory or discard personal files', () => fixture(async root => {
  const target = path.join(root, 'extensions', 'herdr-orchestration');
  await mkdir(target, { recursive: true });
  await writeFile(path.join(target, 'index.ts'), 'personal');
  assert.notEqual(run(root).status, 0);
  assert.equal(await readFile(path.join(target, 'index.ts'), 'utf8'), 'personal');
  await rm(target, { recursive: true });
  assert.equal(run(root).status, 0);
  await writeFile(path.join(target, 'notes.txt'), 'personal notes');
  assert.notEqual(run(root).status, 0);
  assert.equal(await readFile(path.join(target, 'notes.txt'), 'utf8'), 'personal notes');
}));
test('rejects path traversal before it changes any installed files', () => fixture(async root => {
  const result = run(root, [['../escape.txt', 'no']]);
  assert.notEqual(result.status, 0);
  await assert.rejects(lstat(path.join(root, 'escape.txt')), { code: 'ENOENT' });
}));

test('refuses to follow a personal extension symlink', () => fixture(async root => {
  const personal = path.join(root, 'personal');
  await mkdir(personal);
  await writeFile(path.join(personal, 'index.ts'), 'personal');
  await mkdir(path.join(root, 'extensions'));
  await symlink(personal, path.join(root, 'extensions', 'herdr-orchestration'), process.platform === 'win32' ? 'junction' : 'dir');
  assert.notEqual(run(root).status, 0);
  assert.equal(await readFile(path.join(personal, 'index.ts'), 'utf8'), 'personal');
}));

test('serializes concurrent installations into one complete managed copy', () => fixture(async root => {
  const launch = () => new Promise((resolve, reject) => {
    const child = spawn(process.execPath, ['--input-type=commonjs', '-'], { env: { ...process.env, PI_CODING_AGENT_DIR: root }, stdio: ['pipe', 'pipe', 'pipe'], timeout: 30000 });
    let stdout = '', stderr = '';
    child.stdout.on('data', bytes => { stdout += bytes; });
    child.stderr.on('data', bytes => { stderr += bytes; });
    child.once('error', reject);
    child.once('exit', code => resolve({ code, stdout, stderr }));
    child.stdin.end(scriptFor(files));
  });
  const results = await Promise.all([launch(), launch(), launch()]);
  for (const result of results) assert.equal(result.code, 0, result.stderr);
  const receipt = JSON.parse(results[0].stdout.split(/\r?\n/).find(line => line.startsWith('herdr-pi-install:')).slice('herdr-pi-install:'.length));
  for (const [name, content] of files) assert.equal(await readFile(path.join(snapshot(root, receipt), name), 'utf8'), content);
  await assert.rejects(lstat(path.join(root, '.herdr-orchestration-install.lock')), { code: 'ENOENT' });
}));

test('refuses an expired installation lock without changing it or the installed extension', () => fixture(async root => {
  const initial = run(root);
  assert.equal(initial.status, 0);
  const target = path.join(root, 'extensions', 'herdr-orchestration');
  const metadata = await readFile(path.join(target, marker), 'utf8');
  const lock = path.join(root, '.herdr-orchestration-install.lock');
  const original = JSON.stringify({ owner: 'herdr-app', token: 'expired-fixture', at: Date.now() - 180000 });
  await writeFile(lock, original);
  const result = run(root, [['package.json', files[0][1]], ['index.ts', 'upgraded source']]);
  assert.notEqual(result.status, 0);
  assert.equal(result.receipt, undefined);
  assert.ok(result.stderr.includes(lock));
  assert.equal(await readFile(lock, 'utf8'), original);
  for (const [name, content] of files) assert.equal(await readFile(path.join(snapshot(root, initial.receipt), name), 'utf8'), content);
  assert.equal(await readFile(path.join(target, marker), 'utf8'), metadata);
}));

const discoverySource = source.match(/\/\/ BEGIN_PI_RUNTIME_DISCOVERY\r?\n([\s\S]*?)\/\/ END_PI_RUNTIME_DISCOVERY/)?.[1];
const discover = (...args) => {
  assert.ok(discoverySource, 'The installer must expose its native Pi runtime discovery contract');
  return new Function('fs', 'path', 'os', `${discoverySource}; return discoverPiRuntime;`)(fsForDiscovery, path, { homedir: () => '' })(...args);
};
const fsForDiscovery = await import('node:fs/promises');
test('discovers the Windows npm Pi CLI from its declared bin, not a hardcoded filename', () => fixture(async root => {
  const prefix = path.join(root, 'npm'), pkg = path.join(prefix, 'node_modules', '@earendil-works', 'pi-coding-agent');
  await mkdir(path.join(pkg, 'custom'), { recursive: true });
  await writeFile(path.join(pkg, 'package.json'), JSON.stringify({ name: '@earendil-works/pi-coding-agent', bin: { pi: 'custom/native-entry.js' } }));
  const cli = path.join(pkg, 'custom', 'native-entry.js');
  await writeFile(cli, '#!/usr/bin/env node\nconsole.log("fixture");\n');
  await writeFile(path.join(prefix, 'pi.cmd'), '@node "%~dp0%\\node_modules\\@earendil-works\\pi-coding-agent\\custom\\native-entry.js" %*');
  assert.deepEqual(await discover(prefix, 'win32', []), { launch: [process.execPath, await fsForDiscovery.realpath(cli)] });
}));
const managedShims = {
  'pi.cmd': '@ECHO off\r\nSET "node=node"\r\n"%node%" "%~dp0pi-launcher.js" %*\r\n',
  'pi.ps1': '$basedir=Split-Path $MyInvocation.MyCommand.Definition -Parent\r\n$launcher=Join-Path $basedir "pi-launcher.js"\r\n& node $launcher $args\r\n',
};
async function managedInstall(root, shim) {
  const bin = path.join(root, 'bin'), install = path.join(root, 'install');
  await mkdir(bin);
  await mkdir(install);
  await writeFile(path.join(bin, shim), managedShims[shim]);
  await writeFile(path.join(bin, 'pi-launcher.js'), '');
  return { bin, install, current: path.join(install, 'current-version') };
}
async function managedRelease(install, version) {
  const pkg = path.join(install, 'releases', version, 'node_modules', '@earendil-works', 'pi-coding-agent');
  const cli = path.join(pkg, 'dist', 'entry.js');
  await mkdir(path.dirname(cli), { recursive: true });
  await writeFile(path.join(pkg, 'package.json'), JSON.stringify({ name: '@earendil-works/pi-coding-agent', bin: { pi: './dist/entry.js' } }));
  await writeFile(cli, '#!/usr/bin/env node\nconsole.log("fixture");\n');
  return fsForDiscovery.realpath(cli);
}
for (const shim of Object.keys(managedShims)) {
  test(`discovers the active Windows managed Pi release through ${shim}`, () => fixture(async root => {
    const { bin, install, current } = await managedInstall(root, shim);
    const oldCli = await managedRelease(install, '1.2.3');
    const newCli = await managedRelease(install, '1.2.4-rc.1');
    await writeFile(current, '1.2.3\r\n');
    assert.deepEqual(await discover(bin, 'win32', []), { launch: [process.execPath, oldCli] });
    await writeFile(current, '1.2.4-rc.1\r\n');
    assert.deepEqual(await discover(bin, 'win32', []), { launch: [process.execPath, newCli] });
  }));
}
test('does not launch another Windows Pi release when current-version is missing or invalid', () => fixture(async root => {
  const { bin, install, current } = await managedInstall(root, 'pi.cmd');
  await managedRelease(install, '1.2.3');
  assert.match((await discover(bin, 'win32', [])).launchError, /current-version/);
  for (const value of ['', '.', '..', '../1.2.3', '1.2.3\\..']) {
    await writeFile(current, value);
    assert.match((await discover(bin, 'win32', [])).launchError, /current-version.*invalid/);
  }
  await writeFile(current, '1.2.4');
  assert.match((await discover(bin, 'win32', [])).launchError, /managed Pi release 1\.2\.4/);
}));
test('discovers a POSIX Pi symlink and follows package bin metadata', () => fixture(async root => {
  // Keep host Windows drive letters out of an emulated POSIX PATH list.
  const pkg = path.join(root, 'package'), bin = path.join(root, 'bin');
  await mkdir(path.join(pkg, 'bin'), { recursive: true });
  await writeFile(path.join(pkg, 'package.json'), JSON.stringify({ name: '@earendil-works/pi-coding-agent', bin: { pi: './bin/pi' } }));
  const cli = path.join(pkg, 'bin', 'pi');
  await writeFile(cli, '#!/usr/bin/env node\nconsole.log("fixture");\n');
  if (process.platform === 'win32') await symlink(path.join(pkg, 'bin'), bin, 'junction');
  else { await mkdir(bin); await symlink(cli, path.join(bin, 'pi')); }
  assert.deepEqual(await discover('', 'linux', [bin]), { launch: [process.execPath, await fsForDiscovery.realpath(cli)] });
}));
test('a missing or non-Node Pi command does not prevent extension installation', () => fixture(async root => {
  const missing = await discover('', 'linux', [root]);
  assert.equal(missing.launch, undefined);
  assert.equal(typeof missing.launchError, 'string');
  assert.ok(missing.launchError.length);
  await writeFile(path.join(root, 'pi'), '#!/bin/sh\necho not-node\n');
  const incompatible = await discover('', 'linux', [root]);
  assert.equal(incompatible.launch, undefined);
  assert.equal(typeof incompatible.launchError, 'string');
  assert.ok(incompatible.launchError.length);
}));