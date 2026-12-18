import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { getCurrentSystemMessage, getCurrentSystemPrompt, getCurrentTools } from '@earendil-works/pi-ai';

const ownPath = relative => fileURLToPath(new URL(relative, import.meta.url));
const cli = process.env.HERDR_FIXTURE_PI_CLI ?? fileURLToPath(new URL('bundle/cli.js', import.meta.resolve('@earendil-works/pi-coding-agent')));
const extensions = ['../index.ts', './fixtures/live-provider.ts', './fixtures/workflow-prompt-lifecycle.ts'];
const role = '\t  Workflow fixture role • проверка\r\n--not-a-flag "C:\\literal\\path"\n$HOME ${NOT_EXPANDED}\n  ';
const base = 'Workflow fixture base instructions';
const append = 'Workflow fixture discovered addendum';
const project = 'Workflow fixture project instructions';
const skill = 'Workflow fixture skill description';
const marker = 'Workflow fixture role';
const model = 'success';
const testTimeout = 60_000;

async function records(file) {
  try { return (await readFile(file, 'utf8')).split('\n').slice(0, -1).filter(Boolean).map(line => JSON.parse(line)); }
  catch (error) { if (error.code === 'ENOENT') return []; throw error; }
}

async function fixture(t) {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-workflow-prompt-live-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const cwd = path.join(root, 'project');
  const agentDir = path.join(root, 'agent');
  const skillDir = path.join(agentDir, 'skills', 'workflow-fixture');
  const trace = path.join(root, 'provider.jsonl');
  const lifecycle = path.join(root, 'lifecycle.jsonl');
  await Promise.all(['project', 'appdata', 'localappdata', 'xdg'].map(dir => mkdir(path.join(root, dir))));
  await mkdir(skillDir, { recursive: true });
  await Promise.all([
    writeFile(path.join(cwd, 'AGENTS.md'), `${project}\n`),
    writeFile(path.join(agentDir, 'SYSTEM.md'), `${base}\n`),
    writeFile(path.join(agentDir, 'APPEND_SYSTEM.md'), `${append}\n`),
    writeFile(path.join(skillDir, 'SKILL.md'), `---\nname: workflow-fixture\ndescription: ${skill}\n---\nUse the workflow fixture.\n`),
  ]);
  // Inherit only process essentials. The fixture cannot see the caller's Pi
  // resources, Core socket, credentials, or provider selection.
  const essentials = new Set(['PATH', 'LANG', 'LC_ALL', 'SYSTEMROOT', 'WINDIR', 'COMSPEC', 'SYSTEMDRIVE', 'PATHEXT']);
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => essentials.has(key.toUpperCase())));
  Object.assign(env, {
    HOME: root, USERPROFILE: root, TEMP: root, TMP: root, TMPDIR: root, TERM: 'xterm-256color',
    APPDATA: path.join(root, 'appdata'), LOCALAPPDATA: path.join(root, 'localappdata'), XDG_CONFIG_HOME: path.join(root, 'xdg'),
    // Keep the isolated fixture offline so startup never waits on downloading
    // optional fd/ripgrep binaries before the local provider can open.
    PI_CODING_AGENT_DIR: agentDir, PI_SKIP_VERSION_CHECK: '1', PI_OFFLINE: '1',
    HERDR_FIXTURE_LOG: trace, HERDR_FIXTURE_LIFECYCLE: lifecycle,
  });
  const args = ['--provider', 'herdr-fixture', '--model', model, '--thinking', 'off', '--no-extensions', '--no-themes',
    ...extensions.flatMap(file => ['-e', ownPath(file)])];
  const snapshot = (text = role) => {
    const staged = spawnSync(process.execPath, [ownPath('../../../scripts/stage-workflow-prompt.cjs')], { cwd, env, input: text, encoding: 'utf8', timeout: 5000 });
    assert.ifError(staged.error);
    assert.equal(staged.status, 0, staged.stderr);
    assert.match(staged.stdout, /^[a-f0-9]{32}$/);
    return { id: staged.stdout, file: path.join(agentDir, 'herdr-workflow-prompts', staged.stdout) };
  };
  const printRequest = (extra, task) => spawnSync(process.execPath, [cli, ...args, '--mode', 'json', ...extra, task], { cwd, env, encoding: 'utf8', timeout: 12_000 });
  const disableWorkflow = () => writeFile(path.join(agentDir, 'herdr-features.json'), JSON.stringify({ version: 1, workflow: false }));
  return { cwd, env, args, snapshot, printRequest, disableWorkflow, requests: () => records(trace), lifecycle: () => records(lifecycle) };
}

function assertRequest(request, mode, task) {
  assert.equal(request.model, model);
  const { messages } = request.context;
  const user = messages.at(-1);
  const text = typeof user.content === 'string' ? user.content : user.content.filter(part => part.type === 'text').map(part => part.text).join('\n');
  assert.equal(user.role, 'user');
  assert.equal(text, task);
  const prompt = getCurrentSystemPrompt(messages);
  assert.equal(prompt.includes(base), mode !== 'replace');
  for (const context of [append, project, skill]) assert.ok(prompt.includes(context), `Missing instructions: ${context}`);
  assert.ok(getCurrentTools(messages).some(tool => tool.name === 'read'), 'The provider should still receive tools');
  const occurrences = mode === 'none' ? 0 : 1;
  assert.equal(prompt.split(marker).length - 1, occurrences);
  assert.equal(JSON.stringify(messages.filter(message => message.role === 'system')).split(marker).length - 1, occurrences);
  if (mode === 'replace') assert.equal(getCurrentSystemMessage(messages).sections.preamble, role);
  if (mode === 'append') assert.ok(prompt.includes(role), 'Append should preserve exact role text');
}

function assertRun(result, status = 0) {
  assert.ifError(result.error);
  assert.equal(result.status, status, result.stderr || result.stdout);
}

async function waitFor(probe, diagnostic) {
  const deadline = Date.now() + 8_000;
  do {
    const value = await probe();
    if (value) return value;
    await delay(25);
  } while (Date.now() < deadline);
  assert.fail(diagnostic());
}

async function resumeAndStartFreshInRpc(fixture, session) {
  const child = spawn(process.execPath, [cli, ...fixture.args, '--mode', 'rpc', '--session', session], {
    cwd: fixture.cwd, env: fixture.env, stdio: ['pipe', 'pipe', 'pipe'],
  });
  const done = once(child, 'close');
  let stderr = '', rest = '', settled = 0, switchResponse;
  const send = command => child.stdin.write(`${JSON.stringify(command)}\n`);
  child.stderr.setEncoding('utf8').on('data', data => { stderr += data; });
  child.stdout.setEncoding('utf8').on('data', data => {
    const lines = (rest + data).split('\n');
    rest = lines.pop();
    for (const line of lines) {
      const record = JSON.parse(line);
      if (record.type === 'agent_settled') {
        if (++settled === 1) send({ type: 'new_session', id: 'fresh' });
        else child.stdin.end();
      } else if (record.type === 'response' && record.id === 'fresh') {
        switchResponse = record;
        if (record.success && !record.data.cancelled) send({ type: 'prompt', message: 'RPC request from fresh session' });
        else child.stdin.end();
      }
    }
  });
  const timeout = setTimeout(() => child.kill('SIGKILL'), 10_000);
  try {
    send({ type: 'prompt', message: 'RPC request from saved session' });
    const [exit] = await done;
    assert.equal(exit, 0, stderr);
    assert.deepEqual(switchResponse?.data, { cancelled: false });
    assert.equal(settled, 2);
  } finally { clearTimeout(timeout); }
}

test('real Pi sends None, Append and Replace on the first provider request', { timeout: testTimeout }, async t => {
  const run = await fixture(t);
  const staged = run.snapshot();
  assert.equal(await readFile(staged.file, 'utf8'), role);
  if (process.platform !== 'win32') {
    assert.equal((await stat(staged.file)).mode & 0o777, 0o600);
    assert.equal((await stat(path.dirname(staged.file))).mode & 0o777, 0o700);
  }
  for (const mode of ['none', 'append', 'replace']) {
    const task = `First request: ${mode}`;
    const flag = mode === 'none' ? [] : ['--herdr-workflow-prompt', `${mode}:${staged.id}`];
    assertRun(run.printRequest(['--no-session', ...flag], task));
  }
  const requests = await run.requests();
  assert.equal(requests.length, 3);
  ['none', 'append', 'replace'].forEach((mode, index) => assertRequest(requests[index], mode, `First request: ${mode}`));
});

test('the same snapshot is sent after TUI /reload and reopening the session in RPC', {
  timeout: testTimeout,
  skip: process.platform === 'win32' && 'LPT-2570: Windows ConPTY teardown can hang',
}, async t => {
  const run = await fixture(t);
  const { id, file } = run.snapshot();
  // Reuse the native PTY dependency already used by the real Pi test harness.
  const { spawn: spawnPty } = createRequire(import.meta.resolve('pi-coding-agent-test'))('node-pty');
  const terminal = spawnPty(process.execPath, [cli, ...run.args, '--herdr-workflow-prompt', `append:${id}`], {
    cwd: run.cwd, env: run.env, name: 'xterm-256color', cols: 120, rows: 30,
  });
  let screen = '';
  terminal.onData(chunk => { screen = (screen + chunk).slice(-6000); });
  let exit;
  const ended = new Promise(resolve => terminal.onExit(event => { exit = event; resolve(event); }));
  try {
    await waitFor(async () => (await run.lifecycle()).some(entry => entry.mode === 'tui'), () => screen);
    terminal.write('TUI first request\r');
    await waitFor(() => screen.includes('Fixture ready: success; TUI first request'), () => screen);
    await run.disableWorkflow();
    terminal.write('/reload\r');
    const reloaded = await waitFor(async () => (await run.lifecycle()).find(entry => entry.reason === 'reload'), () => screen);
    assert.equal(reloaded.mode, 'tui');
    terminal.write('TUI request after reload\r');
    await waitFor(() => screen.includes('Fixture ready: success; TUI request after reload'), () => screen);
    terminal.write('\x04');
    await waitFor(() => exit, () => screen);
    assert.equal(exit.exitCode, 0, screen);

    const session = reloaded.session;
    const saved = (await records(session)).filter(entry => entry.type === 'custom' && entry.customType === 'herdr:workflow-prompt');
    assert.deepEqual(saved.map(entry => entry.data), [`append:${id}`]);
    await resumeAndStartFreshInRpc(run, session);
    const requests = await run.requests();
    assert.equal(requests.length, 4);
    assertRequest(requests[0], 'append', 'TUI first request');
    assertRequest(requests[1], 'append', 'TUI request after reload');
    assertRequest(requests[2], 'append', 'RPC request from saved session');
    assertRequest(requests[3], 'none', 'RPC request from fresh session');
    assert.ok((await run.lifecycle()).some(entry => entry.mode === 'rpc' && entry.session === session));

    await rm(file);
    const missing = run.printRequest(['--session', session], 'Never send this request');
    assertRun(missing, 1);
    assert.ok(missing.stderr.trim());
    assert.equal((await run.requests()).length, 4);
  } finally {
    if (!exit) terminal.kill('SIGKILL');
    await Promise.race([
      ended,
      delay(testTimeout, undefined, { ref: false }).then(() => { throw new Error('Pi PTY did not exit after termination'); }),
    ]);
  }
});

test('an unreadable or invalid snapshot fails before any provider request', { timeout: testTimeout }, async t => {
  const run = await fixture(t);
  const { id, file } = run.snapshot();
  await writeFile(file, Buffer.from([0xff]));
  const blank = run.snapshot('\t\u0085\uFEFF');
  const references = [`append:${id}`, `replace:${blank.id}`, `replace:${'0'.repeat(32)}`, 'append:../../AGENTS.md'];
  for (const reference of references) {
    const result = run.printRequest(['--no-session', '--herdr-workflow-prompt', reference], 'Never send this request');
    assertRun(result, 1);
    assert.ok(result.stderr.trim());
    assert.ok(!result.stderr.includes(reference));
  }
  assert.deepEqual(await run.requests(), []);
});
