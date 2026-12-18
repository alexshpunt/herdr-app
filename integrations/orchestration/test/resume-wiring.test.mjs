import assert from 'node:assert/strict';
import test from 'node:test';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { createAgentSession, createEventBus, DefaultResourceLoader, SessionManager, SettingsManager } from '@earendil-works/pi-coding-agent';
import { RESUME_TURN_PROMPT } from '../interrupted-turn.mjs';

// The real extension in a real Pi session, with a recording stand-in for the core and for resume.mjs: it shows
// WHEN the extension tells the core about the session, and which recovered Pi continues a turn.
const here = path.dirname(fileURLToPath(import.meta.url));
const client = `export { workflowSelectionError } from ${JSON.stringify(new URL('../client.mjs', import.meta.url).href)};
export function importFresh(url){return import(url)}
export function ownsTerminal(terminal,pid){return terminal.pid===pid}
export class CoreRpc { close(){} }
export class AppClient {
 close(){}
 async terminal(){return {pid:process.pid,labels:{}}}
 async owner(){return this.terminal()}
 async context(){return {pid:process.pid,session:'s',terminal:'m/t1',machine:'m',space:'m/sp1'}}
 async publish(){}
 async labels(){}
}
`;
const resume = log => `import { appendFileSync } from 'node:fs';
const write = (...entry) => appendFileSync(${JSON.stringify(log)}, JSON.stringify(entry) + '\\n');
export function createResume(recoveryRecord, options) {
  write('create', { shellHosted: options.shellHosted, report: typeof options.report,
    fallbackReady: recoveryRecord.FALLBACK_READY, launchEnv: typeof recoveryRecord.launchEnv,
    loginLaunchPrefix: typeof recoveryRecord.loginLaunchPrefix, supportsLoginFallback: typeof recoveryRecord.supportsLoginFallback });
  return {
    update(state) { write('update', state); return Promise.resolve(); },
    settled(ms) { write('settled', ms); return Promise.resolve(); },
    shutdown(reason) { write('shutdown', reason); return Promise.resolve(); },
  };
}
`;
// Records every input and handles it, so nothing reaches a model.
const probe = log => `import { appendFileSync } from 'node:fs';
export default function (pi) {
  pi.on('input', async event => {
    appendFileSync(${JSON.stringify(log)}, JSON.stringify(['input', event.text ?? null, event.source ?? null]) + '\\n');
    return { action: 'handled' };
  });
}
`;

const user = text => ({ role: 'user', content: text, timestamp: Date.now() });
const assistant = (stopReason, content = [{ type: 'text', text: 'Done.' }]) => ({
  role: 'assistant', content, api: 'openai-completions', provider: 'fixture', model: 'fixture', stopReason, timestamp: Date.now(),
  usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
});
const ui = notices => ({
  notify: (message, kind) => notices.push([kind, message]),
  ...Object.fromEntries(['select', 'confirm', 'input', 'onTerminalInput', 'setStatus', 'setWorkingMessage', 'setWidget', 'setFooter', 'setHeader', 'setTitle', 'setEditorText', 'setEditorComponent', 'custom'].map(name => [name, () => undefined])),
});

async function run(messages, { recovered, mode, abortSource }) {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-resume-wiring-'));
  const log = path.join(root, 'events.jsonl');
  const prior = new Map(['HC_TERMINAL_ID', 'HC_TERMINAL_SOCKET', 'PI_CODING_AGENT_DIR'].map(key => [key, process.env[key]]));
  let session;
  const notices = [], errors = [];
  const entries = async () => (await readFile(log, 'utf8').catch(() => '')).split('\n').filter(Boolean).map(line => JSON.parse(line));
  const cleanup = async () => {
    if (session) { await session.extensionRunner.emit({ type: 'session_shutdown', reason: 'quit' }); session.dispose(); }
    for (const [key, value] of prior) { if (value === undefined) delete process.env[key]; else process.env[key] = value; }
    await rm(root, { recursive: true, force: true });
  };
  try {
    for (const file of ['index.ts', 'orchestration.mjs', 'ipc.mjs', 'pi-watchdog.mjs', 'inspect.mjs', 'pending.mjs', 'sleep-hold.mjs', 'workflow-prompt.mjs', 'interrupted-turn.mjs', 'pane-handoff.mjs', 'pane-switch-causes.mjs', 'pane-switch-request.mjs', 'pi-capability-probe.mjs', 'pane-input-fence.mjs', 'recovery-record.mjs']) {
      await copyFile(path.join(here, '..', file), path.join(root, file));
    }
    await writeFile(path.join(root, 'client.mjs'), client);
    await writeFile(path.join(root, 'resume.mjs'), resume(log));
    await writeFile(path.join(root, 'probe.ts'), probe(log));
    await writeFile(path.join(root, 'herdr-features.json'), JSON.stringify({ version: 1, workflow: false, usage: false, usageSince: 0 }));
    Object.assign(process.env, { HC_TERMINAL_ID: 'fixture', HC_TERMINAL_SOCKET: 'fixture', PI_CODING_AGENT_DIR: root });
    const bus = createEventBus(), settings = SettingsManager.inMemory();
    const loader = new DefaultResourceLoader({ cwd: root, agentDir: root, settingsManager: settings, eventBus: bus,
      additionalExtensionPaths: [path.join(root, 'index.ts'), path.join(root, 'probe.ts')], noSkills: true, noPromptTemplates: true, noThemes: true, noContextFiles: true });
    await loader.reload();
    const sessionManager = SessionManager.inMemory();
    for (const message of messages) sessionManager.appendMessage(message);
    if (abortSource) sessionManager.appendCustomEntry('herdr:abort-source', { messageId: sessionManager.getLeafId(), source: abortSource });
    ({ session } = await createAgentSession({ cwd: root, agentDir: root, resourceLoader: loader, settingsManager: settings, sessionManager }));
    if (recovered) session.extensionRunner.setFlagValue('herdr-workflow-recovery', true);
    await session.bindExtensions({ uiContext: ui(notices), onError: error => errors.push(error), ...(mode ? { mode } : {}) });
    return { root, entries, notices, errors, session, cleanup };
  } catch (error) { await cleanup(); throw error; }
}

test('the extension tells the core at session start, again on a model or thinking change, and before a model call', { timeout: 30000 }, async () => {
  const wiring = await run([user('Start'), assistant('stop')], { recovered: false });
  try {
    await delay(50);
    assert.deepEqual(wiring.errors, [], 'no extension handler failed while the session ran');
    assert.deepEqual((await wiring.entries()).find(([name]) => name === 'create'), ['create', {
      shellHosted: false, report: 'function', fallbackReady: 'exit_fallback_ready', launchEnv: 'function',
      loginLaunchPrefix: 'function', supportsLoginFallback: 'function',
    }]);
    let seen = (await wiring.entries()).filter(([name]) => name === 'update');
    assert.equal(seen.length, 1, 'one update when the session starts');
    assert.equal(seen[0][1].folder, wiring.root, 'the folder is the session\'s working folder');
    assert.equal(seen[0][1].started, true);
    assert.equal(typeof seen[0][1].thinking, 'string');
    for (const event of [{ type: 'model_select', model: { provider: 'p', id: 'n' }, source: 'set' }, { type: 'thinking_level_select', level: 'low', previousLevel: 'high' }, { type: 'agent_end', messages: [] }]) {
      await wiring.session.extensionRunner.emit(event);
    }
    await delay(50);
    seen = (await wiring.entries()).filter(([name]) => name === 'update');
    assert.equal(seen.length, 4, 'a model change, a thinking change and a turn end each offer the state again');
    await wiring.session.extensionRunner.emit({ type: 'before_agent_start', prompt: 'x', systemPrompt: '', systemPromptOptions: { sections: {} } });
    assert.ok((await wiring.entries()).some(([name]) => name === 'settled'), 'the record is settled before the model is called');
    assert.deepEqual((await wiring.entries()).filter(([name]) => name === 'input'), [], 'an idle recovered or ordinary Pi sends nothing to the model');
  } finally { await wiring.cleanup(); }
});

const INTERRUPTED = [
  ['an unanswered prompt', [user('First'), assistant('stop'), user('Second')]],
  ['an unanswered tool result', [user('First'), assistant('stop'), user('Run it'), assistant('toolUse', [{ type: 'toolCall', id: 'c1', name: 'bash', arguments: {} }]), { role: 'toolResult', toolCallId: 'c1', toolName: 'bash', content: [{ type: 'text', text: 'ok' }], isError: false, timestamp: Date.now() }]],
];
const inputsOf = async wiring => (await wiring.entries()).filter(([name]) => name === 'input');

// The terminal and the GUI v2 child (`pi --mode rpc` behind the Stereo broker) are gated the same way (LPT-2249).
test('a recovered Pi continues the turn that was cut off, once, in the terminal and as the GUI v2 child', { timeout: 60000 }, async () => {
  for (const mode of ['tui', 'rpc']) for (const [label, messages] of INTERRUPTED) {
    const wiring = await run(messages, { recovered: true, mode });
    try {
      for (let waited = 0; waited < 3000 && !(await inputsOf(wiring)).length; waited += 50) await delay(50);
      await delay(700);
      const inputs = await inputsOf(wiring);
      assert.equal(inputs.length, 1, `${mode}: ${label}`);
      assert.equal(inputs[0][1], RESUME_TURN_PROMPT, `${mode}: ${label}`);
    } finally { await wiring.cleanup(); }
  }
});

test('a proven first-turn shutdown continues without sending the original launch task again', { timeout: 30000 }, async () => {
  for (const mode of ['tui', 'rpc']) {
    const task = 'Fixture launch task';
    const wiring = await run([user(task), assistant('aborted')], { recovered: true, mode, abortSource: 'shutdown' });
    try {
      for (let waited = 0; waited < 3000 && !(await inputsOf(wiring)).length; waited += 50) await delay(50);
      assert.deepEqual((await inputsOf(wiring)).map(([, text]) => text), [RESUME_TURN_PROMPT]);
      const tasks = wiring.session.sessionManager.getBranch().filter(entry => entry.type === 'message' && entry.message.role === 'user');
      assert.deepEqual(tasks.map(entry => entry.message.content), [task]);
    } finally { await wiring.cleanup(); }
  }
});

test('switching or reloading while recovery is scheduled cancels its continuation', { timeout: 30000 }, async () => {
  for (const reason of ['reload', 'new', 'resume']) {
    const wiring = await run([user('First'), assistant('aborted')], { recovered: true, abortSource: 'shutdown' });
    try {
      await wiring.session.extensionRunner.emit({ type: 'session_shutdown', reason });
      await wiring.session.extensionRunner.emit({ type: 'session_start', reason });
      await delay(700);
      assert.deepEqual(await inputsOf(wiring), [], reason);
    } finally { await wiring.cleanup(); }
  }
});

test('an RPC Pi that Herdr did not recover is never told to continue', { timeout: 30000 }, async () => {
  // A headless RPC helper, a fresh GUI v2 switch (the broker passes no recovery flag) and a plain GUI v2 start.
  for (const [label, messages] of INTERRUPTED) {
    const wiring = await run(messages, { recovered: false, mode: 'rpc' });
    try {
      await delay(900);
      assert.deepEqual(await inputsOf(wiring), [], label);
    } finally { await wiring.cleanup(); }
  }
});

test('a reload or a later session start does not repeat the prompt', { timeout: 30000 }, async () => {
  for (const mode of ['tui', 'rpc']) {
    const wiring = await run(INTERRUPTED[0][1], { recovered: true, mode });
    try {
      for (let waited = 0; waited < 3000 && !(await inputsOf(wiring)).length; waited += 50) await delay(50);
      for (const reason of ['reload', 'new', 'resume']) await wiring.session.extensionRunner.emit({ type: 'session_start', reason });
      await delay(900);
      assert.equal((await inputsOf(wiring)).length, 1, mode);
    } finally { await wiring.cleanup(); }
  }
});

test('a recovered Pi that was idle, or whose turn failed or was aborted, waits for the user', { timeout: 30000 }, async () => {
  for (const messages of [
    [user('First'), assistant('stop')],
    [user('First'), assistant('stop'), user('Second'), assistant('error')],
    [user('First'), assistant('stop'), user('Second'), assistant('aborted')],
    // A session that never got a first answer keeps its own startup handling, not a replay of its task.
    [user('First task')],
  ]) {
    const wiring = await run(messages, { recovered: true });
    try {
      await delay(900);
      assert.deepEqual((await wiring.entries()).filter(([name]) => name === 'input'), []);
    } finally { await wiring.cleanup(); }
  }
});

test('an ordinary Pi with an interrupted session is not told to continue: only a recovered one is', { timeout: 30000 }, async () => {
  const wiring = await run([user('First'), assistant('stop'), user('Second')], { recovered: false });
  try {
    await delay(900);
    assert.deepEqual((await wiring.entries()).filter(([name]) => name === 'input'), []);
  } finally { await wiring.cleanup(); }
});
