// Run with STEREO_ROOT pointing at a built pi-stereo-view checkout on Linux:
// STEREO_ROOT=/path/to/pi-stereo-view node --test tests/headless_broker_live.test.mjs
// This exercises the App's actual embedded client against Stereo's real broker,
// with a deterministic Pi RPC child and a minimal Core socket.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const stereo = process.env.STEREO_ROOT;
const supported = process.platform === 'linux' && !!stereo;

test('App client sends literal text once through the real Stereo broker', { skip: !supported, timeout: 60000 }, async () => {
  const root = resolve(stereo);
  const appSource = readFileSync(new URL('../src/agents.rs', import.meta.url), 'utf8');
  const client = appSource.match(/const HEADLESS_SEND_CLIENT: &str = r#"\n([\s\S]*?)\n"#;/)?.[1];
  assert.ok(client, 'App embedded broker client must exist');
  const dir = mkdtempSync(join(tmpdir(), 'app-broker-test-'));
  const stateFile = join(dir, 'core.json');
  const work = join(dir, 'work'), bin = join(dir, 'bin'), pkg = join(dir, 'pi-package/dist/bundle');
  const hc = join(dir, 'hc.cjs'), coreSocket = join(dir, 'core.sock');
  for (const path of [work, bin, pkg]) mkdirSync(path, { recursive: true });
  symlinkSync(join(root, 'node_modules'), join(dir, 'node_modules'), 'dir');
  writeFileSync(join(dir, 'pi-package/package.json'), JSON.stringify({ name: '@earendil-works/pi-coding-agent', type: 'module' }));
  writeFileSync(join(dir, 'pi-package/dist/index.js'), `export * from ${JSON.stringify(pathToFileURL(join(root, 'node_modules/@earendil-works/pi-coding-agent/dist/index.js')).href)};\n`);
  let fixture = readFileSync(join(root, 'test/fixtures/rpc-pane-switch-pi.js'), 'utf8');
  const replace = (before, after) => {
    assert.ok(fixture.includes(before), `Stereo fixture changed: ${before}`);
    fixture = fixture.replace(before, after);
  };
  replace('import { readFileSync, renameSync, statSync, writeFileSync } from "node:fs";',
    'import { appendFileSync, existsSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";');
  replace('  lines.on("line", line => {', `  const handle = line => {
    const request = JSON.parse(line);
    if (request.type === "get_state" && !existsSync(CASE_FILE + ".ready")) {
      const timer = setInterval(() => { if (existsSync(CASE_FILE + ".ready")) { clearInterval(timer); handle(line); } }, 10);
      return;
    }
    if (request.type === "bash" || (request.type === "prompt" && !request.message.startsWith("/herdr-stereo-history-checkpoint "))) {
      appendFileSync(CASE_FILE + ".prompts", JSON.stringify(request) + "\\n");
      if (request.type === "prompt") console.log(JSON.stringify({ type: "agent_start" }));
      if (request.message === "reject-me") {
        console.log(JSON.stringify({ type: "response", id: request.id, success: false, error: "fixture rejection" }));
        return;
      }
    }`);
  replace('  });\n  // An RPC Pi that never exits', '  };\n  lines.on("line", handle);\n  // An RPC Pi that never exits');
  writeFileSync(join(pkg, 'cli.js'), fixture);
  chmodSync(join(pkg, 'cli.js'), 0o755);
  symlinkSync(join(pkg, 'cli.js'), join(bin, 'pi'));
  writeFileSync(hc, `#!${process.execPath}
const fs = require('node:fs');
const path = process.env.CASE_FILE;
const record = JSON.parse(fs.readFileSync(path));
const [operation, terminal, , ...fields] = process.argv.slice(2);
if (terminal !== record.terminal) process.exit(2);
if (operation === 'label') {
  for (const field of fields) { const i = field.indexOf('='); record.labels[field.slice(0, i)] = field.slice(i + 1); }
  fs.writeFileSync(path + '.next', JSON.stringify(record)); fs.renameSync(path + '.next', path);
}
console.log(JSON.stringify(record));
`, { mode: 0o700 });
  const state = () => JSON.parse(readFileSync(stateFile, 'utf8'));
  const core = createServer(socket => {
    let input = '';
    socket.setEncoding('utf8');
    socket.on('error', () => {});
    socket.on('data', chunk => {
      input += chunk;
      let end;
      while ((end = input.indexOf('\n')) >= 0) {
        const { method, id } = JSON.parse(input.slice(0, end));
        input = input.slice(end + 1);
        const result = method === 'hello' ? { features: ['recovery_record'] }
          : method === 'terminal.get' ? { ...state(), keep: true, recovery: { revision: 1 } } : {};
        socket.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\n');
      }
    });
  });
  let pane, stderr = '', stdout = '';
  try {
    core.listen(coreSocket);
    await once(core, 'listening');
    const env = { ...process.env, PATH: `${bin}:/usr/bin:/bin`, HOME: dir, CASE_FILE: stateFile, HC_BIN: hc,
      HC_TERMINAL_ID: 't9', HC_TERMINAL_SOCKET: coreSocket, HC_SCOPE: 'scope',
      PI_CODING_AGENT_DIR: join(dir, 'agent'), PI_OFFLINE: '1', HERDR_HEADLESS: '1' };
    pane = spawn(process.execPath, [join(root, 'src/rpc-pane-runtime.ts'), 'launch', '--no-tools', '--model', 'offline/fixture', '--thinking', 'off'], { cwd: work, env, detached: true });
    pane.stderr.on('data', data => { stderr += data; });
    pane.stdout.on('data', data => { stdout += data; });
    writeFileSync(stateFile, JSON.stringify({ pid: pane.pid, terminal: 't9', keep: true, state: 'live', labels: {} }));
    const until = async check => {
      const deadline = Date.now() + 38000;
      while (Date.now() < deadline) {
        const value = check();
        if (value) return value;
        if (pane.exitCode !== null || pane.signalCode !== null) {
          await sleep(50);
          throw new Error(`broker exited ${pane.exitCode}/${pane.signalCode}: ${stdout}\n${stderr}\nlabels: ${JSON.stringify(state().labels)}`);
        }
        await sleep(20);
      }
      throw new Error(`broker timed out: ${stderr}`);
    };
    const route = await until(() => {
      const label = state().labels['herdr.rpc'];
      return label && JSON.parse(label);
    });
    const prompts = () => existsSync(stateFile + '.prompts')
      ? readFileSync(stateFile + '.prompts', 'utf8').trim().split('\n').map(line => JSON.parse(line)) : [];
    const send = (text, deadline) => new Promise((resolve, reject) => {
      const child = spawn(process.execPath, ['-e', client], { stdio: ['pipe', 'pipe', 'pipe'] });
      let out = '', err = '';
      child.stdout.on('data', data => { out += data; });
      child.stderr.on('data', data => { err += data; });
      child.on('error', reject);
      child.on('close', code => {
        if (code !== 0) return reject(new Error(`client exited ${code}: ${err}`));
        try { resolve(JSON.parse(out)); } catch (error) { reject(error); }
      });
      child.stdin.end(JSON.stringify({ socket: route.socket, text, deadline }));
    });
    // The broker publishes its route before Pi finishes startup. The App must
    // poll status, not send a second prompt while waiting for the queue.
    const first = send('!ls\nplain text 🎉', Date.now() + 15000);
    await sleep(300);
    assert.deepEqual(prompts(), []);
    writeFileSync(stateFile + '.ready', 'ready');
    assert.equal((await first).outcome, 'submitted');
    assert.equal((await send('second', Date.now() + 10000)).outcome, 'submitted');
    assert.equal((await send('reject-me', Date.now() + 10000)).outcome, 'failed');
    const actual = prompts();
    assert.deepEqual(actual.map(({ type, message }) => ({ type, message })), [
      { type: 'prompt', message: '!ls\nplain text 🎉' },
      { type: 'prompt', message: 'second' },
      { type: 'prompt', message: 'reject-me' },
    ]);
    assert.equal(actual[1].streamingBehavior, 'steer');
  } finally {
    if (pane?.pid) {
      const exited = pane.exitCode === null && pane.signalCode === null ? once(pane, 'exit') : undefined;
      // The fixture Pi deliberately never exits; stop the whole private process group.
      try { process.kill(-pane.pid, 'SIGKILL'); }
      catch (error) { if (error.code !== 'ESRCH') throw error; }
      if (exited) await exited;
    }
    if (core.listening) await new Promise(resolve => core.close(resolve));
    rmSync(dir, { recursive: true, force: true });
  }
});
