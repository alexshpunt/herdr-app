// Opt-in: use only an App/Core/Pi that passed the fixture preflight.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { verifyLiveFixture } from './live-preflight.mjs';

const config = JSON.parse(await readFile(process.argv[2], 'utf8'));
const env = verifyLiveFixture(config);
assert.equal(homedir(), config.home, 'Start this runner with the fixture home');
assert.equal(process.env.PI_CODING_AGENT_DIR, config.piAgentDir);
const { getCurrentSystemPrompt, getCurrentSystemMessage, getCurrentTools } =
  await import(pathToFileURL(process.argv[3]).href);
const stamp = Date.now().toString(36);
const marker = 'ROLE_SNAPSHOT_FIXTURE_INPUT';
const body = `\t  ${marker} • 雪\r\n--not-a-flag "C:\\literal\\path"\n$HOME \${NOT_EXPANDED}\n  `;
const edited = 'EDITED_WORKFLOW_ROLE_FIXTURE';
const roleFile = path.join(config.appHome, 'workflow.json');
const reports = [];
function run(exe, args, expectError = false) {
  const result = spawnSync(exe, args, { env, encoding: 'utf8', timeout: 105000 });
  assert.ifError(result.error);
  assert.equal(result.status === 0, !expectError, `${args[0]} ${args[1]}: ${result.stderr}\n${result.stdout}`);
  return result.stdout.trim();
}
function app(name, args, expectError = false) {
  return JSON.parse(run(config.exe, ['do', name, JSON.stringify(args ?? {})], expectError));
}
function hc(...args) { return run(config.hc, args); }
async function trace() {
  const source = await readFile(config.trace, 'utf8').catch(error => {
    if (error.code === 'ENOENT') return '';
    throw error;
  });
  return source.split('\n').slice(0, -1).filter(Boolean).map(line => JSON.parse(line));
}
async function waitFor(probe, description, ms = 50000) {
  const until = Date.now() + ms;
  do { const value = await probe(); if (value) return value; await delay(150); } while (Date.now() < until);
  throw new Error(`Fixture did not reach ${description}`);
}
async function step(name, result) {
  reports.push({ name, ...result });
  await writeFile(config.results, JSON.stringify({ platform: process.platform, reports }, null, 2));
  console.log(`PASS ${name}`);
}
const inspect = terminal => app('agent.inspect', { terminal, lines: 0, screen: false });
const text = message => typeof message?.content === 'string' ? message.content : (message?.content ?? []).filter(part => part.type === 'text').map(part => part.text).join('\n');
const lastUser = entry => [...entry.context.messages].reverse().find(message => message.role === 'user');
const target = ({ terminal, pid, session }) => ({ terminal, pid, session });
const send = (agent, message) => app('agent.send', { ...target(agent), message });
function assertRequest(entry, mode, task, expected = body) {
  assert.equal(text(lastUser(entry)), task);
  const messages = entry.context.messages;
  const prompt = getCurrentSystemPrompt(messages);
  assert.equal(prompt.includes('WORKFLOW_FIXTURE_BASE_INSTRUCTIONS'), mode !== 'replace');
  for (const context of ['WORKFLOW_FIXTURE_DISCOVERED_ADDENDUM', 'WORKFLOW_FIXTURE_PROJECT_INSTRUCTIONS',
    'WORKFLOW_FIXTURE_SKILL', 'Your Herdr terminal is']) assert.ok(prompt.includes(context), `Missing ${context}`);
  assert.ok(getCurrentTools(messages).some(tool => tool.name === 'read'));
  if (mode === 'replace') assert.equal(getCurrentSystemMessage(messages).sections.preamble, expected);
  if (mode === 'append') assert.equal(prompt.split(expected).length - 1, 1);
  assert.equal(prompt.split(marker).length - 1, mode !== 'none' && expected === body ? 1 : 0);
}
async function profile(mode, systemPrompt = body, model = 'success', fallbackModel = null) {
  const tab = { id: 'fixture', name: 'Workflow verification', model: `herdr-fixture/${model}`, thinking: 'off',
    ...(fallbackModel ? { fallbackModel: `herdr-fixture/${fallbackModel}` } : {}),
    ...(mode === 'legacy' ? {} : {systemPromptMode: mode, systemPrompt}) };
  // Seed the isolated App's saved value; the editor's Save is tested on its own surface.
  await writeFile(roleFile, JSON.stringify({ version: 1, profiles: [tab] }, null, 2));
  const safe = app('workflow.get').profiles;
  assert.equal(safe[0].id, 'fixture');
  assert.equal(safe[0].model, tab.model);
  assert.ok(!JSON.stringify(safe).includes('systemPrompt'));
  assert.ok(!JSON.stringify(safe).includes(marker));
}
const startedController = app('space.new', { name: 'Workflow test controller', folder: config.folder,
  argv: ['pi', '--provider', 'herdr-fixture', '--model', 'controller', '--thinking', 'off'],
  task: JSON.stringify({ name: 'read', arguments: { path: 'AGENTS.md' } }), focus: false });
const controllerTerm = startedController.terminal;
await waitFor(() => {
  try { const controller = inspect(controllerTerm); return controller.identityCurrent && controller.startup === 'started'; }
  catch { return false; }
}, 'a verified controller');
async function launch(tool, mode, caseName, { machine, folder = config.folder, expected = body } = {}) {
  const name = `Workflow ${caseName} ${stamp}`;
  const task = `Fixture task: ${caseName} ${stamp}`;
  const args = { profile: 'fixture', folder, name, requestId: name, ...(machine ? { machine } : {}),
    ...(tool === 'agent' ? { message: task } : { task }) };
  const caller = inspect(controllerTerm);
  const sent = send(caller, JSON.stringify({ name: tool, arguments: args }));
  assert.equal(sent.outcome, 'submitted');
  const entry = await waitFor(async () => (await trace()).slice().reverse().find(entry => entry.pid === caller.pid
    && entry.model === 'controller' && entry.context.messages.at(-1)?.toolName === tool
    && text(lastUser(entry)).includes(name)), `${caseName} tool result`);
  const result = entry.context.messages.at(-1);
  assert.notEqual(result.isError, true, text(result));
  assert.ok(!JSON.stringify(result).includes(marker));
  const reply = text(result);
  let terminal;
  if (tool === 'agent') {
    // The human-facing result names the ready terminal; only the structured
    // sub-agent bridge result is a launch receipt here.
    terminal = /herdr:([a-z0-9_/-]+)/i.exec(reply)?.[1];
    assert.ok(terminal, reply);
  } else {
    const receipt = JSON.parse(reply);
    assert.equal(receipt.outcome, 'started');
    terminal = receipt.terminal;
  }
  const agent = await waitFor(() => {
    const value = inspect(terminal);
    return value.startup === 'started' && value;
  }, 'a started profiled Pi');
  const request = await waitFor(async () => (await trace()).find(entry => entry.pid === agent.pid
    && entry.model === 'success' && text(lastUser(entry)) === task), 'the profiled provider request');
  assertRequest(request, mode, task, expected);
  const core = JSON.parse(hc('get', terminal, '--json'));
  assert.ok(!JSON.stringify(core.argv).includes(marker));
  assert.ok(!JSON.stringify(core.labels).includes(marker));
  assert.equal(JSON.stringify(core.argv).includes('--herdr-workflow-prompt'), mode !== 'none');
  await step(caseName, { tool, mode, terminal, pid: agent.pid, session: agent.session, systemPrompt: getCurrentSystemPrompt(request.context.messages) });
  return { ...agent, task };
}

await profile('legacy');
await launch('agent', 'none', 'legacy role');
for (const mode of ['none', 'append', 'replace']) {
  await profile(mode);
  for (const tool of ['agent', 'fixture_subagent']) await launch(tool, mode, `${tool} ${mode}`);
}
await profile('append', body, 'primary-error', 'success');
const fallback = await launch('fixture_subagent', 'append', 'fallback');
const attempts = (await trace()).filter(entry => text(lastUser(entry)) === fallback.task);
// Pi may retry a provider request inside the same primary process.
const attemptPids = [...new Map(attempts.map(entry => [entry.pid, entry.model])).values()];
assert.deepEqual(attemptPids, ['primary-error', 'success']);
for (const attempt of attempts) assertRequest(attempt, 'append', fallback.task);
await step('fallback uses one new process and the same prompt', { attemptPids, providerRequests: attempts.length });
const snapshots = path.join(config.piAgentDir, 'herdr-workflow-prompts');
const beforeEdit = (await readdir(snapshots)).length;
await profile('append', edited);
const newSession = await launch('agent', 'append', 'after edit', { expected: edited });
assert.notEqual(newSession.session, fallback.session);
const afterEdit = (await readdir(snapshots)).length;
assert.equal(afterEdit, beforeEdit + 1);
async function followup(agent, title, mode, expected) {
  assert.equal(send(agent, title).outcome, 'submitted');
  const request = await waitFor(async () => (await trace()).find(entry => entry.pid === agent.pid && text(lastUser(entry)) === title), title);
  assertRequest(request, mode, title, expected);
  await step(title, { terminal: agent.terminal, pid: agent.pid, session: agent.session, systemPrompt: getCurrentSystemPrompt(request.context.messages) });
}
await followup(fallback, `Existing session after role edit ${stamp}`, 'append', body);
const keys = ['/', ...'reload', 'enter'];
hc('keys', fallback.terminal, ...keys);
await delay(2000);
await followup(inspect(fallback.terminal), `Existing session after /reload ${stamp}`, 'append', body);

if (process.platform !== 'win32') {
  // Kill just this known fixture Pi and let Core restore its kept terminal.
  const before = inspect(fallback.terminal);
  const core = JSON.parse(hc('get', fallback.terminal, '--json'));
  assert.equal(core.pid, before.pid);
  assert.equal(core.keep, true);
  process.kill(before.pid, 'SIGKILL');
  const restored = await waitFor(() => {
    const candidate = inspect(before.terminal);
    return candidate.identityCurrent && candidate.pid !== before.pid && candidate.session === before.session && candidate;
  }, 'Core crash recovery');
  await followup(restored, `Existing session after crashing its Pi ${stamp}`, 'append', body);
}
