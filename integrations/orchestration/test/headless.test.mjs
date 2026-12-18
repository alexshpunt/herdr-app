import assert from 'node:assert/strict';
import test from 'node:test';
import { copyFile, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createAgentSession, createEventBus, DefaultResourceLoader, SessionManager, SettingsManager } from '@earendil-works/pi-coding-agent';

const here = path.dirname(fileURLToPath(import.meta.url));
const FILES = ['index.ts', 'orchestration.mjs', 'ipc.mjs', 'pi-watchdog.mjs', 'inspect.mjs', 'pending.mjs', 'sleep-hold.mjs', 'workflow-prompt.mjs', 'interrupted-turn.mjs', 'pane-handoff.mjs', 'pane-switch-causes.mjs', 'pane-switch-request.mjs', 'pi-capability-probe.mjs', 'pane-input-fence.mjs', 'recovery-record.mjs'];
const REACHING = ['ask_user', 'wait_for_answers', 'show_to_user', 'show_diff_to_user', 'plannotator', 'plannotator_inbox', 'plannotator_submit_plan', 'mcp__plannotator-inbox__send_message'];
const KEPT = ['herdr_write', 'subagent', 'replicate', 'read'];

// The user's tools that reach the user, as the installed extensions register them: direct tools, one
// model-only, and the Inbox, which is registered inactive and activated at session start.
const fixtureExtension = `export default function (pi) {
  const tool = (name, extra = {}) => pi.registerTool({ name, label: name, description: name, parameters: { type: 'object', properties: {} },
    async execute() { return { content: [{ type: 'text', text: 'ran ' + name }], details: {} }; }, ...extra });
  for (const name of ${JSON.stringify(REACHING)}) tool(name, name === 'wait_for_answers' ? { exposure: 'model-only' } : name === 'plannotator_inbox' ? { defaultActive: false } : {});
  for (const name of ['herdr_write', 'subagent', 'replicate']) tool(name);
  pi.on('session_start', () => pi.setActiveTools([...pi.getActiveTools(), 'plannotator_inbox']));
}
`;
// Reports a terminal that carries the headless label, as Core returns it after a restart without the env.
const stubClient = labels => `export { CoreRpc, workflowSelectionError } from ${JSON.stringify(new URL('../client.mjs', import.meta.url).href)};
export function importFresh(url) { return import(url); }
export function ownsTerminal(terminal, pid) { return terminal.pid === pid; }
export class AppClient {
  close() {}
  async terminal() { return { pid: process.pid, labels: ${JSON.stringify(labels)} }; }
  async owner() { return this.terminal(); }
  async context() { return { pid: process.pid, session: 's', terminal: 'm/t1', machine: 'm', space: 'm/sp1' }; }
  async publish() {}
  async labels() {}
}
`;

async function open({ env = {}, labels } = {}) {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-headless-'));
  const names = ['HERDR_HEADLESS', 'HC_TERMINAL_ID', 'HC_TERMINAL_SOCKET', 'PI_CODING_AGENT_DIR'];
  const prior = new Map(names.map(name => [name, process.env[name]]));
  for (const name of names) delete process.env[name];
  Object.assign(process.env, { PI_CODING_AGENT_DIR: root, ...env });
  const extension = path.join(root, 'index.ts');
  if (labels) {
    for (const file of FILES) await copyFile(path.join(here, '..', file), path.join(root, file));
    await writeFile(path.join(root, 'client.mjs'), stubClient(labels));
    Object.assign(process.env, { HC_TERMINAL_ID: 'fixture', HC_TERMINAL_SOCKET: 'fixture' });
  }
  const fixture = path.join(root, 'fixture.mjs');
  await writeFile(fixture, fixtureExtension);
  const settings = SettingsManager.inMemory();
  const loader = new DefaultResourceLoader({ cwd: root, agentDir: root, settingsManager: settings, eventBus: createEventBus(),
    additionalExtensionPaths: [labels ? extension : path.join(here, '..', 'index.ts'), fixture], noSkills: true, noPromptTemplates: true, noThemes: true, noContextFiles: true });
  await loader.reload();
  const { session } = await createAgentSession({ cwd: root, agentDir: root, resourceLoader: loader, settingsManager: settings, sessionManager: SessionManager.inMemory() });
  await session.bindExtensions({ mode: 'tui', onError: error => { throw error; } });
  // Each prompt reaches before_agent_start before its first request.
  await session.extensionRunner.emit({ type: 'before_agent_start', prompt: 'x', systemPrompt: '', systemPromptOptions: { sections: {} } });
  const close = async () => {
    await session.extensionRunner.emit({ type: 'session_shutdown', reason: 'quit' });
    session.dispose();
    for (const [name, value] of prior) { if (value === undefined) delete process.env[name]; else process.env[name] = value; }
    await rm(root, { recursive: true, force: true });
  };
  return { session, close };
}
const refused = (session, toolName) => session.extensionRunner.emitToolCall({ type: 'tool_call', toolName, toolCallId: 'c1', input: {} });

async function assertGateOff(session) {
  const active = session.getActiveToolNames();
  for (const name of REACHING.filter(name => name !== 'wait_for_answers')) assert.ok(active.includes(name), `${name} is declared without the mark`);
  for (const name of REACHING) assert.equal(await refused(session, name), undefined, `${name} is not refused without the mark`);
}

async function assertGateOn(session) {
  const active = session.getActiveToolNames(), callable = session.getCallableToolNames();
  assert.ok(!active.includes('agent') && !callable.includes('agent'));
  assert.equal(session.getAllTools().find(tool => tool.name === 'agent')?.exposure, 'hidden');
  assert.equal((await refused(session, 'agent'))?.block, true);
  for (const name of REACHING) {
    assert.ok(!active.includes(name), `${name} is not declared`);
    assert.ok(!callable.includes(name), `${name} is not callable from codemode`);
    assert.equal((await refused(session, name))?.block, true, `${name} is refused when called`);
  }
  // Only the listed tools go: the rest of the active set, `write` to herdr: addresses included, stays.
  for (const name of KEPT.filter(name => name !== 'herdr_write')) assert.ok(active.includes(name), `${name} stays declared`);
  for (const name of ['herdr_write', 'subagent', 'replicate']) {
    assert.ok(active.includes(name) && callable.includes(name));
    assert.equal(await refused(session, name), undefined);
  }
  // Nothing searchable reaches the user: tool_search finds only codemode and deferred tools.
  assert.deepEqual(session.getAllTools().filter(tool => ['codemode', 'deferred'].includes(tool.exposure) && REACHING.includes(tool.name)), []);
}

test('without the mark every tool is declared and callable', { timeout: 30000 }, async () => {
  const { session, close } = await open();
  try { await assertGateOff(session); } finally { await close(); }
});

test('HERDR_HEADLESS=1 removes the tools that reach the user and refuses their calls', { timeout: 30000 }, async () => {
  const { session, close } = await open({ env: { HERDR_HEADLESS: '1' } });
  try {
    await assertGateOn(session);
    // Something activates them again, as the Inbox does at session start or tool_search could later.
    session.setActiveToolsByName([...session.getActiveToolNames(), 'ask_user', 'plannotator_inbox']);
    await session.extensionRunner.emit({ type: 'turn_start', turnIndex: 1, timestamp: 0 });
    await assertGateOn(session);
  } finally { await close(); }
});

test('only the value 1 marks a Pi through the environment', { timeout: 30000 }, async () => {
  const { session, close } = await open({ env: { HERDR_HEADLESS: '0' } });
  try { await assertGateOff(session); } finally { await close(); }
});

test('the Core label marks a Pi that restarted without the variable', { timeout: 30000 }, async () => {
  const { session, close } = await open({ labels: { 'herdr.headless': 'true' } });
  try { await assertGateOn(session); } finally { await close(); }
  const visible = await open({ labels: {} });
  try { await assertGateOff(visible.session); } finally { await visible.close(); }
});
