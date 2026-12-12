// Opt-in: a real Pi with the user's installed extensions (the entry files named in HERDR_INSTALLED_EXTENSIONS,
// separated like PATH: pi-agent-ask, the Plannotator packages, pi-show-to-user) plus this orchestration
// extension, with and without HERDR_HEADLESS=1.
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { PiIntegrationTest, assistantMessage, getToolExecution, getToolExecutionDetails, text, toolCall } from 'pi-coding-agent-test';
import { reachesUser } from '../index.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
const call = (id, name, args = {}) => assistantMessage([toolCall({ id, name, arguments: args })], { stopReason: 'toolUse' });
const direct = ['ask_user', 'wait_for_answers', 'show_to_user', 'plannotator'];
const installed = (process.env.HERDR_INSTALLED_EXTENSIONS ?? '').split(path.delimiter).filter(Boolean);

// Without the mark the calls would open real dialogs, so only the headless run attempts them.
async function run(name, environment, attempt) {
  const root = await mkdtemp(path.join(tmpdir(), 'h2654-'));
  try {
    return await new PiIntegrationTest({
      testName: `headless-installed-${name}`, cwd: root, artifactsDir: path.resolve(here, '../.tmp/test-runs'),
      isolateUserResources: false, timeoutMs: 90000, rawMode: true,
      extensions: [path.join(here, 'fixtures/active-tools.ts'), ...installed, path.resolve(here, '../index.ts')],
      environment,
      conversation: [
        call('probe', 'active_tools_probe'),
        ...(attempt ? direct.map(tool => call(`call-${tool}`, tool, tool === 'ask_user' ? { title: 't', questions: [{ id: 'q', prompt: 'p', options: [{ value: 'a', label: 'A' }] }] } : {})) : []),
        assistantMessage([text('done')]),
      ],
    }).run('List the tools, then try to reach the user.');
  } finally { await rm(root, { recursive: true, force: true }); }
}

const skip = installed.length ? false : 'Set HERDR_INSTALLED_EXTENSIONS to the installed extension entry files';

test('with the installed extensions, a headless Pi declares no tool that reaches the user', { skip, timeout: 120000 }, async () => {
  const result = await run('marked', { HERDR_HEADLESS: '1' }, true);
  const { active, all } = getToolExecutionDetails(getToolExecution(result, 'probe'));
  console.log('registered:', all.filter(reachesUser).join(', '), '| active:', active.length, 'tools');
  assert.deepEqual(active.filter(reachesUser), [], 'active tools reach the user');
  // The extensions are really installed: their tools are registered but never active.
  for (const tool of ['ask_user', 'wait_for_answers']) assert.ok(all.includes(tool), `${tool} is not installed in this profile`);
  for (const tool of direct) assert.equal(getToolExecution(result, `call-${tool}`).isError, true, `${tool} was callable`);
  if (all.includes('write')) assert.ok(active.includes('write'), 'write to herdr: addresses must stay');
});

test('with the installed extensions, an unmarked Pi keeps every tool', { skip, timeout: 120000 }, async () => {
  const result = await run('visible', { HERDR_HEADLESS: '' }, false);
  const { active } = getToolExecutionDetails(getToolExecution(result, 'probe'));
  for (const tool of ['ask_user', 'wait_for_answers']) assert.ok(active.includes(tool), `${tool} is missing without the mark`);
});
