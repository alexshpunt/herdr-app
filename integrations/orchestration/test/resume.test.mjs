import assert from 'node:assert/strict';
import test from 'node:test';
import { EventEmitter } from 'node:events';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { createResume as makeResume, resumeArgv } from '../resume.mjs';
import * as recoveryRecord from '../recovery-record.mjs';

const createResume = options => makeResume(recoveryRecord, options);
const env = { HC_TERMINAL_ID: 't7', HC_TERMINAL_SOCKET: '/sock' };
const flags = { 'herdr-workflow-model': 'p/m', 'herdr-workflow-thinking': 'high', 'herdr-depth': undefined };
function setup({ record = { pid: 42, keep: true }, processObject = new EventEmitter() } = {}) {
  const calls = [];
  const core = async (method, params) => {
    calls.push([method, params]);
    if (method === 'hello') return { features: [] };
    return method === 'terminal.get' ? record : { keep: true, recover: params.recover };
  };
  processObject.pid ??= 42;
  processObject.kill ??= () => {};
  const resume = createResume({ pid: 42, env, argv: ['/node', '/pi/cli.js', '--model', 'p/m', 'Do the task'], execPath: '/node', processObject, core, debounceMs: 0 });
  return { resume, calls, keeps: () => calls.filter(([method]) => method === 'terminal.keep').map(([, params]) => params.recover), processObject };
}

// A core with the durable record: it keeps `recovery`, bumps its revision on a change and
// refuses a stale `expect_revision`, as the contract says.
function recordCore({ owner = { pid: 42, keep: true }, recovery, features = ['recovery_record'], failures = [], rejectReady = false } = {}) {
  const state = { recovery, calls: [], keeps: [], failures: [...failures] };
  state.core = async (method, params) => {
    state.calls.push([method, params]);
    if (method === 'hello') return { features };
    if (method === 'terminal.get') return { ...owner, ...(state.recovery ? { recovery: state.recovery, recover: state.recovery.command } : {}) };
    if (method === 'terminal.exit_fallback') {
      assert.deepEqual(params, { terminal: 't7' }, 'cwd update does not clear or re-arm Core’s fallback');
      return { exit_fallback: owner.exit_fallback };
    }
    if (method === 'terminal.recovery_ready') {
      assert.deepEqual(params, { terminal: 't7', pid: owner.pid, scope: 'this-launch' });
      if (rejectReady) throw new Error('this holder is no longer current');
      return { ...owner, recovery: state.recovery };
    }
    if (method !== 'terminal.keep') throw new Error(`unexpected ${method}`);
    if (state.failures.length) throw state.failures.shift();
    const { recover, expect_revision: expected } = params;
    if (Array.isArray(recover)) return { keep: true, recover };
    const revision = state.recovery?.revision ?? 0;
    if (expected !== undefined && expected !== revision) throw Object.assign(new Error('revision mismatch'), { code: 'conflict' });
    state.keeps.push(params);
    state.recovery = recover.command.length ? { ...recover, revision: revision + 1 } : undefined;
    return { keep: true, recovery: state.recovery };
  };
  return state;
}
function recorded(core, options = {}) {
  return createResume({ pid: 42, env: { ...env, ...options.env }, argv: ['/node', '/pi/cli.js'], execPath: '/node', processObject: options.processObject ?? Object.assign(new EventEmitter(), { pid: 42, kill() {} }),
    core: core.core, debounceMs: options.debounceMs ?? 0, retryBaseMs: 1, retryCapMs: 4, report: options.report });
}

test('the recovery command reopens the session file with Herdr flags and never the task message', () => {
  assert.deepEqual(resumeArgv({ execPath: '/node', script: '/pi/cli.js', sessionFile: '/s/a.jsonl', flags, started: true }),
    ['/node', '/pi/cli.js', '--session', '/s/a.jsonl', '--herdr-workflow-model', 'p/m', '--herdr-workflow-thinking', 'high']);
  assert.equal(resumeArgv({ execPath: '/node', script: '/pi/cli.js', sessionFile: undefined }), undefined, 'an unsaved, in-memory session has nothing to reopen');
});

test('guest identity survives session resume and durable Core recovery', async () => {
  for (const record of [false, true]) for (const shellHosted of [false, true]) {
    const argv = resumeArgv({ execPath: '/node', script: '/pi/cli.js', sessionFile: '/s/a.jsonl',
      flags: { 'herdr-guest': true }, started: true, record, shellHosted });
    assert.equal(argv.filter(arg => arg === '--herdr-guest').length, 1);
  }
  const core = recordCore();
  const resume = recorded(core, { env: { HERDR_GUEST: '1' } });
  await resume.update({ sessionFile: '/s/a.jsonl', flags: { 'herdr-guest': true } });
  assert.ok(core.recovery.command.includes('--herdr-guest'));
  assert.equal(core.recovery.env.HERDR_GUEST, '1');
  await resume.shutdown('reload');
});
test('a shell-hosted chat still returns to its shell after recovery', () => {
  const sessionFile = `/s/a 'quoted' $(name)\nnext.jsonl`;
  const argv = resumeArgv({ execPath: '/my tools/node', script: '/pi/cli.js', sessionFile, shellHosted: true });
  assert.deepEqual(argv.slice(0, 2), ['sh', '-c']);
  assert.equal(argv[3], 'sh');
  assert.deepEqual(argv.slice(4), ['/my tools/node', '/pi/cli.js', '--session', sessionFile, '--herdr-shell-hosted']);
});

test('a recovered workflow Pi explicitly selects its model and thinking', () => {
  const argv = resumeArgv({ execPath: '/node', script: '/pi/cli.js', sessionFile: '/s/a.jsonl', flags });
  assert.equal(argv[argv.indexOf('--model') + 1], 'p/m');
  assert.equal(argv[argv.indexOf('--thinking') + 1], 'high');
  assert.ok(argv.includes('--herdr-workflow-recovery'));
  assert.ok(!argv.includes('Do the task'));
});

test('it follows the session the Pi shows and calls the core only on a change', async () => {
  const { resume, keeps } = setup();
  await resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  await resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  await resume.update({ sessionFile: '/s/b.jsonl', flags: {} });
  assert.deepEqual(keeps(), [['/node', '/pi/cli.js', '--session', '/s/a.jsonl'], ['/node', '/pi/cli.js', '--session', '/s/b.jsonl']]);
});

test('a nested Pi or a terminal the App does not keep is left alone', async () => {
  for (const record of [{ pid: 1, foreground: { pid: 2 }, keep: true }, { pid: 42, keep: false }]) {
    const { resume, keeps } = setup({ record });
    await resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
    assert.deepEqual(keeps(), []);
  }
  const { resume, keeps } = setup({ record: { pid: 1, foreground: { pid: 42 }, keep: true } });
  await resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  assert.equal(keeps().length, 1, 'a Pi started from the shell owns the terminal as its foreground');
});

test('a deliberate quit forgets the command; a reload, a session switch or a signal keeps it', async () => {
  for (const reason of ['reload', 'new', 'resume', 'fork']) {
    const { resume, keeps } = setup();
    await resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
    await resume.shutdown(reason);
    assert.equal(keeps().length, 1, reason);
  }
  const quit = setup();
  await quit.resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  await quit.resume.shutdown('quit');
  assert.deepEqual(quit.keeps().at(-1), []);

  const processObject = new EventEmitter();
  processObject.on('SIGTERM', () => {}); // Pi's own handler
  const signalled = setup({ processObject });
  await signalled.resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  processObject.emit('SIGTERM');
  await signalled.resume.shutdown('quit');
  assert.equal(signalled.keeps().length, 1, 'a shutdown signal keeps it for the coming loss');
});

test('a chat that quits during startup clears recovery after the foreground report arrives', async () => {
  const recover = [];
  let reads = 0;
  const core = async (method, params) => {
    if (method === 'hello') return {};
    if (method === 'terminal.get') {
      return { pid: 1, keep: true, foreground: ++reads === 1 ? null : { pid: 42 } };
    }
    recover.push(params.recover);
  };
  const resume = createResume({
    pid: 42, env, argv: ['/node', '/pi/cli.js'], execPath: '/node',
    processObject: new EventEmitter(), core, shellHosted: true, debounceMs: 0,
  });
  const ready = resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  await Promise.all([ready, resume.shutdown('quit')]);
  assert.equal(reads, 2);
  assert.deepEqual(recover[0].slice(4), ['/node', '/pi/cli.js', '--session', '/s/a.jsonl', '--herdr-shell-hosted']);
  assert.deepEqual(recover[1], []);
});

test('a resumed chat can forget its own inherited recovery before the first update', async () => {
  const launch = resumeArgv({
    execPath: '/node', script: '/pi/cli.js', sessionFile: '/s/a.jsonl', shellHosted: true,
  });
  const commands = [];
  let reads = 0;
  const core = async (method, params) => {
    if (method === 'hello') return {};
    if (method === 'terminal.get') {
      return { pid: 1, keep: true, recover: launch, foreground: ++reads === 1 ? null : { pid: 42 } };
    }
    commands.push(params.recover);
  };
  const make = argv => createResume({
    pid: 42, env, argv, execPath: '/node',
    processObject: new EventEmitter(), core, shellHosted: true, debounceMs: 0,
  });
  await make(['/node', '/pi/cli.js', '--session', '/s/other.jsonl', '--herdr-shell-hosted']).shutdown('quit');
  assert.deepEqual(commands, [], 'must not erase recovery for another launch');
  await make(launch.slice(4)).shutdown('quit');
  assert.deepEqual(commands, [[]]);
});

test('alone, the signal listener lets the signal end the process', () => {
  const processObject = new EventEmitter();
  const killed = [];
  processObject.pid = 9; processObject.kill = (pid, signal) => killed.push([pid, signal]);
  setup({ processObject });
  processObject.emit('SIGHUP');
  assert.deepEqual(killed, [[9, 'SIGHUP']]);
  assert.equal(processObject.listenerCount('SIGHUP'), 0);
});

test('outside a Herdr terminal it does nothing', async () => {
  const calls = [];
  const resume = createResume({ env: {}, processObject: new EventEmitter(), core: async (...args) => { calls.push(args); }, debounceMs: 0 });
  await resume.update({ sessionFile: '/s/a.jsonl', flags: {} });
  await resume.shutdown('quit');
  assert.deepEqual(calls, []);
});
// The durable record (herdr-core `recovery_record`).
const state = (extra = {}) => ({ sessionFile: '/s/a.jsonl', flags: {}, started: true, model: 'p/m', thinking: 'high', folder: '/work/a', ...extra });
const command = (file = '/s/a.jsonl', model = 'p/m', thinking = 'high') =>
  ['/node', '/pi/cli.js', '--session', file, '--model', model, '--thinking', thinking, '--herdr-workflow-recovery'];

const interactiveEnv = {
  HERDR_PI_LOGIN_EXEC: "/agent/a 'quoted' revision/login-exec.sh", HERDR_PI_LOGIN_SHELL: '/bin/bash',
  LPT_LOGIN_ONLY: 'from-profile', PI_OFFLINE: '1',
};
const interactiveOwner = {
  pid: 42, keep: true, argv: ['/bin/sh', interactiveEnv.HERDR_PI_LOGIN_EXEC, '/bin/bash', '/node', '/pi/cli.js'],
  exit_fallback: { argv: ['/bin/bash', '-li'], env_policy: 'login' },
};

const readinessFeatures = ['recovery_record', 'exit_fallback', 'exit_fallback_ready', 'exit_fallback_fenced_recovery'];
const scopedLogin = { ...interactiveEnv, HC_SCOPE: 'this-launch' };

test('fresh resume uses the entry point’s recovery policy even if Node cached the old policy file', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'herdr-resume-cache-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const name of ['client.mjs', 'interrupted-turn.mjs', 'recovery.mjs', 'resume.mjs', 'workflow-prompt.mjs']) {
    await copyFile(new URL(`../${name}`, import.meta.url), join(dir, name));
  }
  const policyFile = join(dir, 'recovery-record.mjs');
  await writeFile(policyFile, 'export const launchEnv = () => ({});');
  const policyUrl = pathToFileURL(policyFile).href;
  await import(policyUrl);
  await copyFile(new URL('../recovery-record.mjs', import.meta.url), policyFile);

  const resumeUrl = pathToFileURL(join(dir, 'resume.mjs'));
  resumeUrl.searchParams.set('load', 'fresh');
  const fresh = await import(resumeUrl.href);
  const core = recordCore({ owner: interactiveOwner, features: readinessFeatures });
  const session = fresh.createResume(recoveryRecord, {
    pid: 42, env: { ...env, ...scopedLogin }, argv: ['/node', '/pi/cli.js'], execPath: '/node',
    processObject: new EventEmitter(), core: core.core, debounceMs: 0,
  });
  await session.update(state());
  await session.initialized();
  assert.deepEqual(core.recovery.command, ['/bin/sh', interactiveEnv.HERDR_PI_LOGIN_EXEC, '/bin/bash', ...command()]);
  assert.deepEqual(core.recovery.env, { PI_OFFLINE: '1' });
  assert.ok(core.calls.some(([method]) => method === 'terminal.recovery_ready'));
});

test('a readiness-only Core gets the original recovery command even when Pi already has a shell fallback', async () => {
  const core = recordCore({ owner: interactiveOwner, features: readinessFeatures.slice(0, -1) });
  await recorded(core, { env: scopedLogin }).update(state());
  assert.deepEqual(core.recovery.command, command());
  assert.ok(core.calls.every(([method]) => method !== 'terminal.exit_fallback'));
});

test('an unconfirmed login wrapper is not recorded, but the owning Pi can still mark its fallback ready', async () => {
  const core = recordCore({ owner: interactiveOwner, features: readinessFeatures });
  const resume = recorded(core, { env: { ...scopedLogin, HERDR_PI_LOGIN_SHELL: '/bin/zsh' } });
  await resume.update(state());
  await resume.initialized();
  assert.deepEqual(core.recovery.command, command());
  assert.ok(core.calls.every(([method]) => method !== 'terminal.exit_fallback'));
  assert.ok(core.calls.some(([method]) => method === 'terminal.recovery_ready'));
});

test('a recovery revision retry cannot carry a direct command to a replacement Core connection', {
  skip: process.platform === 'win32' && 'the isolated hc fixture uses a Unix executable',
}, async t => {
  const dir = await mkdtemp(join(tmpdir(), 'herdr-resume-peer-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const hc = join(dir, 'fixture-hc.mjs');
  const log = join(dir, 'keeps.jsonl');
  await writeFile(hc, `#!/usr/bin/env node
import { appendFileSync, existsSync, writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
const owner = ${JSON.stringify(interactiveOwner)};
const features = ${JSON.stringify(readinessFeatures)};
const log = ${JSON.stringify(log)};
if (process.argv[2] === 'get') {
  console.log(JSON.stringify(owner));
  process.exit();
}
if (process.argv[2] !== 'connect') process.exit(1);
const started = ${JSON.stringify(join(dir, 'started'))};
const complete = !existsSync(started);
if (complete) writeFileSync(started, '');
let retiring = false;
createInterface({ input: process.stdin }).on('line', line => {
  if (retiring) return;
  const { id, method, params } = JSON.parse(line);
  const reply = (result, done) => process.stdout.write(JSON.stringify({ id, result }) + '\\n', done);
  if (method === 'hello') return reply({ features: complete ? features : features.slice(0, -1) });
  if (method === 'terminal.get') return reply(owner);
  if (method === 'terminal.exit_fallback') return reply({ exit_fallback: owner.exit_fallback });
  if (method !== 'terminal.keep') process.exit(1);
  appendFileSync(log, JSON.stringify({ complete, command: params.recover.command }) + '\\n');
  if (complete) {
    retiring = true;
    const error = { message: 'revision changed', data: { kind: 'conflict' } };
    process.stdout.write(JSON.stringify({ id, error }) + '\\n', () => process.exit());
  } else {
    reply({ keep: true }, () => process.exit());
  }
});
`, { mode: 0o700 });
  const previous = process.env.HC_BIN;
  process.env.HC_BIN = hc;
  t.after(() => {
    if (previous === undefined) delete process.env.HC_BIN;
    else process.env.HC_BIN = previous;
  });
  const resume = createResume({
    pid: 42, env: { ...env, ...scopedLogin, HC_BIN: hc }, argv: ['/node', '/pi/cli.js'], execPath: '/node',
    processObject: new EventEmitter(), debounceMs: 0, retryBaseMs: 1, retryCapMs: 4,
  });
  const writes = async () => (await readFile(log, 'utf8')).trim().split('\n').map(line => JSON.parse(line));
  await resume.update(state());
  for (let waited = 0; (await writes()).length < 2 && waited < 2000; waited += 10) await delay(10);
  assert.deepEqual(await writes(), [
    { complete: true, command: ['/bin/sh', interactiveEnv.HERDR_PI_LOGIN_EXEC, '/bin/bash', ...command()] },
    { complete: false, command: command() },
  ]);
});

test('after moving a login-exec Pi, cold recovery sources its profile and quit only refreshes the shell cwd', async () => {
  const core = recordCore({ owner: interactiveOwner, features: readinessFeatures });
  const resume = recorded(core, { env: interactiveEnv });
  const first = state();
  const moved = state({ sessionFile: '/new/session.jsonl', folder: '/new' });
  await resume.update(first);
  await resume.update(moved);
  await resume.update(moved);
  await resume.shutdown('reload');
  const armed = core.calls.filter(([method]) => method === 'terminal.exit_fallback');
  assert.equal(armed.length, 2, 'one refresh for each cwd and none for reload');
  assert.deepEqual(core.recovery, {
    command: ['/bin/sh', interactiveEnv.HERDR_PI_LOGIN_EXEC, '/bin/bash', ...command(moved.sessionFile)],
    folder: '/new', env: { PI_OFFLINE: '1' }, revision: 2,
  });

  // Even when Stereo's saved TUI record is still in effect and the session
  // has not offered a new record, a deliberate exit refreshes the live folder.
  await recorded(core, { env: interactiveEnv }).shutdown('quit');
  assert.deepEqual(core.calls.at(-1), ['terminal.exit_fallback', { terminal: 't7' }]);
  assert.equal(core.keeps.length, 2, 'Core will consume its armed record on exit');
});

test('a recovered direct Pi confirms readiness after its durable record and never clears the fallback by hand', async () => {
  const core = recordCore({ owner: interactiveOwner, features: readinessFeatures });
  const resume = recorded(core, { env: scopedLogin });
  await resume.update(state());
  assert.ok(core.calls.every(([method]) => method !== 'terminal.recovery_ready'), 'initializing Pi can still be retried');
  await resume.initialized();
  await resume.update(state({ folder: '/other' }));
  await resume.shutdown('quit');
  assert.deepEqual(core.calls.filter(([method]) => method === 'terminal.recovery_ready'),
    [['terminal.recovery_ready', { terminal: 't7', pid: 42, scope: 'this-launch' }]]);
  const methods = core.calls.map(([method]) => method);
  assert.ok(methods.indexOf('terminal.keep') < methods.indexOf('terminal.recovery_ready'));
  assert.ok(core.recovery, 'the holder consumes recovery and starts the shell on exit');
});

test('quit before the first session update confirms the current root first, without erasing its recovery', async () => {
  const owner = interactiveOwner;
  const recovery = { command: command(), folder: '/work', revision: 1 };
  for (const rejectReady of [false, true]) {
    const core = recordCore({ owner, recovery, features: readinessFeatures, rejectReady });
    const resume = recorded(core, { env: scopedLogin });
    if (rejectReady) await assert.rejects(resume.shutdown('quit'), /no longer current/);
    else await resume.shutdown('quit');
    const methods = core.calls.map(([method]) => method);
    assert.deepEqual(methods, ['terminal.get', 'hello', 'terminal.recovery_ready',
      ...(!rejectReady ? ['terminal.exit_fallback'] : [])]);
    assert.deepEqual(core.recovery, recovery);
  }
});

test('inherited login markers cannot claim the fallback of another root', async () => {
  const core = recordCore({ owner: { ...interactiveOwner, pid: 1, foreground: { pid: 42 } } });
  const resume = recorded(core, { env: interactiveEnv });
  await resume.update(state());
  assert.deepEqual(core.recovery.command, command());
  assert.ok(core.calls.every(([method]) => method !== 'terminal.exit_fallback'));
});

test('with the feature, the record holds the command, folder and launch environment, and no task message', async () => {
  const core = recordCore();
  const resume = recorded(core, { env: {
    PI_CODING_AGENT_DIR: '/agent', PI_OFFLINE: '1', PATH: '/bin', OPENAI_API_KEY: 'sk-secret',
    PI_HERDR_RPC_OWNER: '9', PI_HERDR_PANE_RECOVERY: '1', HERDR_PLANNOTATOR_TOKEN: 'tok', HERDR_PLANNOTATOR_SOCKET: '/s',
  } });
  await resume.update(state({ flags: { 'herdr-workflow-model': 'p/m', 'herdr-depth': '1', 'herdr-workflow-prompt': 'append:' + 'a'.repeat(32) } }));
  assert.equal(core.keeps.length, 1);
  const [{ terminal, recover, expect_revision: revision }] = core.keeps;
  assert.equal(terminal, 't7');
  assert.equal(revision, 0);
  assert.deepEqual(recover.command, [...command(), '--herdr-workflow-model', 'p/m', '--herdr-depth', '1', '--herdr-workflow-prompt', `append:${'a'.repeat(32)}`]);
  assert.equal(recover.folder, '/work/a');
  assert.deepEqual(recover.env, { PI_CODING_AGENT_DIR: '/agent', PI_OFFLINE: '1' });
  assert.ok(!JSON.stringify(recover).includes('sk-secret'));
});

test('the record never carries a per-process or secret value, whatever the environment holds', async () => {
  const { NEVER_STORED_ENV } = await import('../recovery-record.mjs');
  const core = recordCore();
  const loaded = Object.fromEntries([...NEVER_STORED_ENV, 'MY_API_KEY', 'GITHUB_TOKEN', 'AWS_SECRET_ACCESS_KEY', 'DB_PASSWORD', 'PATH', 'XDG_RUNTIME_DIR', 'WSL_INTEROP', 'SSH_AUTH_SOCK', 'HC_TERMINAL_ID'].map(name => [name, 'value']));
  loaded.PI_SKIP_VERSION_CHECK = '1';
  await recorded(core, { env: loaded }).update(state());
  assert.deepEqual(core.keeps[0].recover.env, { PI_SKIP_VERSION_CHECK: '1' });
});

test('the launch environment list and the never-stored list do not overlap and hold no credential name', async () => {
  const { LAUNCH_ENV, NEVER_STORED_ENV, mayStoreEnv } = await import('../recovery-record.mjs');
  for (const name of LAUNCH_ENV) {
    assert.ok(!NEVER_STORED_ENV.includes(name), name);
    assert.ok(mayStoreEnv(name), name);
    assert.doesNotMatch(name, /KEY|TOKEN|SECRET|PASSW|CREDENTIAL|AUTH/i);
  }
});

test('the record follows each change of session, folder, model and thinking, and waits for the revision it saw', async () => {
  const core = recordCore();
  const resume = recorded(core);
  await resume.update(state());
  await resume.update(state());
  await resume.update(state({ folder: '/work/b' }));
  await resume.update(state({ folder: '/work/b', model: 'p/n' }));
  await resume.update(state({ folder: '/work/b', model: 'p/n', thinking: 'low' }));
  await resume.update(state({ sessionFile: '/s/b.jsonl', folder: '/work/b', model: 'p/n', thinking: 'low' }));
  assert.deepEqual(core.keeps.map(keep => [keep.expect_revision, keep.recover.folder, keep.recover.command[3], keep.recover.command[5], keep.recover.command[7]]), [
    [0, '/work/a', '/s/a.jsonl', 'p/m', 'high'],
    [1, '/work/b', '/s/a.jsonl', 'p/m', 'high'],
    [2, '/work/b', '/s/a.jsonl', 'p/n', 'high'],
    [3, '/work/b', '/s/a.jsonl', 'p/n', 'low'],
    [4, '/work/b', '/s/b.jsonl', 'p/n', 'low'],
  ]);
});

test('a record the core already holds is not written again, so the revision does not move', async () => {
  const recovery = { command: command(), folder: '/work/a', env: {}, revision: 7 };
  const core = recordCore({ recovery });
  await recorded(core).update(state());
  assert.deepEqual(core.keeps, []);
});

test('changes within 300 ms become one write of the last state; the first write is immediate', async () => {
  const core = recordCore();
  const resume = recorded(core, { debounceMs: 300 });
  const started = Date.now();
  await resume.update(state());
  assert.ok(Date.now() - started < 250, 'the first record is not delayed');
  const burst = [state({ model: 'p/a' }), state({ model: 'p/b' }), state({ model: 'p/c' })].map(item => resume.update(item));
  await Promise.all(burst);
  assert.deepEqual(core.keeps.map(keep => keep.recover.command[5]), ['p/m', 'p/c']);
});

test('settled sends what is pending at once, before a model call', async () => {
  const core = recordCore();
  const resume = recorded(core, { debounceMs: 5000 });
  await resume.update(state());
  void resume.update(state({ model: 'p/z' }));
  await resume.settled();
  assert.deepEqual(core.keeps.map(keep => keep.recover.command[5]), ['p/m', 'p/z']);
});

test('a stale revision is read again and retried, and another writer\'s identical record is accepted', async () => {
  const core = recordCore({ recovery: { command: ['x'], folder: '/old', env: {}, revision: 3 } });
  const real = core.core;
  let raced = false;
  core.core = async (method, params) => {
    // The App or GUI v2 changes the record between our read and our write.
    if (method === 'terminal.keep' && !raced) { raced = true; core.recovery = { ...core.recovery, revision: 4 }; }
    return real(method, params);
  };
  await recorded(core).update(state());
  assert.deepEqual(core.keeps.map(keep => keep.expect_revision), [4]);
  assert.equal(core.recovery.revision, 5);
});

test('an unreachable core is retried with backoff until the record is set, without giving up after one attempt', async () => {
  const down = () => Object.assign(new Error('Core connection closed'), { code: 'unavailable' });
  const core = recordCore({ failures: [down(), down(), down()] });
  const reports = [];
  const resume = recorded(core, { report: (error, count) => reports.push(count) });
  await resume.update(state());
  assert.deepEqual(core.keeps, [], 'the first attempt failed');
  for (let waited = 0; core.keeps.length === 0 && waited < 2000; waited += 5) await delay(5);
  assert.equal(core.keeps.length, 1);
  assert.deepEqual(reports, [1, 2, 3]);
});

test('a newer state replaces a retry that is still waiting', async () => {
  const down = () => new Error('Core connection closed');
  const core = recordCore({ failures: [down()] });
  const resume = recorded(core);
  await resume.update(state());
  await resume.update(state({ model: 'p/new' }));
  await delay(30);
  assert.deepEqual(core.keeps.map(keep => keep.recover.command[5]), ['p/new']);
});

test('a retry of a Pi that was reloaded does not overwrite what the next Pi set', async () => {
  const core = recordCore({ failures: [new Error('Core connection closed')] });
  const resume = recorded(core);
  const pending = resume.update(state());
  // The shutdown sends the waiting state, which fails; the retry it schedules must not outlive it.
  await resume.shutdown('reload').catch(() => {}); // The caller of a shutdown ignores a failure.
  await pending;
  const next = recorded(core);
  await next.update(state({ model: 'p/next' }));
  await delay(30);
  assert.deepEqual(core.keeps.map(keep => keep.recover.command[5]), ['p/next']);
});

test('a deliberate quit clears the record; a signal, a reload and a session switch keep it', async () => {
  for (const reason of ['reload', 'new', 'resume', 'fork']) {
    const core = recordCore();
    const resume = recorded(core);
    await resume.update(state());
    await resume.shutdown(reason);
    assert.equal(core.keeps.length, 1, reason);
    assert.ok(core.recovery, reason);
  }
  const quit = recordCore();
  const resume = recorded(quit);
  await resume.update(state());
  await resume.shutdown('quit');
  assert.equal(quit.recovery, undefined);
  assert.deepEqual(quit.keeps.at(-1).recover, { command: [] });
  assert.equal(quit.keeps.at(-1).expect_revision, undefined, 'a quit clears whatever is there');

  const processObject = Object.assign(new EventEmitter(), { pid: 42, kill() {} });
  processObject.on('SIGHUP', () => {});
  const hungUp = recordCore();
  const hung = recorded(hungUp, { processObject });
  await hung.update(state());
  processObject.emit('SIGHUP');
  await hung.shutdown('quit');
  assert.ok(hungUp.recovery, 'a hang-up from a lost terminal keeps it for the coming loss');
});

test('a quit sends a state that is still waiting before it clears', async () => {
  const core = recordCore();
  const resume = recorded(core, { debounceMs: 5000 });
  void resume.update(state());
  await resume.shutdown('quit');
  assert.equal(core.keeps.length, 2);
  assert.equal(core.recovery, undefined);
});

test('a nested Pi or a terminal the App does not keep leaves the record alone', async () => {
  for (const owner of [{ pid: 1, foreground: { pid: 2 }, keep: true }, { pid: 42, keep: false }]) {
    const core = recordCore({ owner });
    await recorded(core).update(state());
    assert.deepEqual(core.keeps, []);
  }
});

test('a shell-hosted chat keeps its wrapper in the record, and a quit clears the record while the shell stays', async () => {
  const core = recordCore();
  const resume = createResume({ pid: 42, env, argv: ['/node', '/pi/cli.js'], execPath: '/node', shellHosted: true,
    processObject: Object.assign(new EventEmitter(), { pid: 42, kill() {} }), core: core.core, debounceMs: 0, retryBaseMs: 1 });
  await resume.update(state());
  const { command: wrapped } = core.keeps[0].recover;
  assert.deepEqual(wrapped.slice(0, 2), ['sh', '-c']);
  assert.deepEqual(wrapped.slice(4, 8), ['/node', '/pi/cli.js', '--session', '/s/a.jsonl']);
  assert.equal(wrapped.at(-1), '--herdr-shell-hosted');
  await resume.shutdown('quit');
  assert.equal(core.recovery, undefined);
});

test('a core without the feature gets the old one-shot argv and a plain empty clear', async () => {
  const core = recordCore({ features: ['terminal_get_fields'] });
  const resume = recorded(core);
  await resume.update(state({ started: false, flags: { 'herdr-workflow-model': 'p/m' } }));
  await resume.shutdown('quit');
  const keeps = core.calls.filter(([method]) => method === 'terminal.keep').map(([, params]) => params);
  assert.ok(Array.isArray(keeps[0].recover), 'an argv, not a record');
  assert.equal(keeps[0].expect_revision, undefined);
  assert.deepEqual(keeps[0].recover, ['/node', '/pi/cli.js', '--session', '/s/a.jsonl', '--model', 'p/m', '--herdr-workflow-recovery', '--herdr-workflow-model', 'p/m']);
  assert.deepEqual(keeps[1].recover, []);
});

test('a legacy core that fails still reports the failure to the caller, as before', async () => {
  const core = recordCore({ features: [], failures: [new Error('boom')] });
  await assert.rejects(recorded(core).update(state()), /boom/);
});

test('the record command names model and thinking, and the recovery flag', () => {
  assert.deepEqual(resumeArgv({ execPath: '/node', script: '/pi/cli.js', sessionFile: '/s/a.jsonl', model: 'p/n', thinking: 'low', record: true, started: true }),
    command('/s/a.jsonl', 'p/n', 'low'));
  assert.deepEqual(resumeArgv({ execPath: '/node', script: '/pi/cli.js', sessionFile: '/s/a.jsonl', record: true }),
    ['/node', '/pi/cli.js', '--session', '/s/a.jsonl', '--herdr-workflow-recovery']);
});
