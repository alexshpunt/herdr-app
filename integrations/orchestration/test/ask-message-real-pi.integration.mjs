// Run with HERDR_ASK_EXTENSION=/absolute/path/to/pi-agent-ask/src/index.ts.
// This uses a real Pi and its real orchestration IPC, with isolated Core and GUI peers.
import assert from 'node:assert/strict';
import { copyFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { PiIntegrationTest, assistantMessage, getToolExecution, getToolExecutionDetails, text, toolCall } from 'pi-coding-agent-test';

const here = path.dirname(fileURLToPath(import.meta.url));
const ask = process.env.HERDR_ASK_EXTENSION;
const call = (id, name, args) => assistantMessage([toolCall({ id, name, arguments: args })], { stopReason: 'toolUse' });

for (const transport of ['tui', 'rpc']) for (const background of [true, false]) {
  test(`real ${transport} Pi accepts an agent message with a ${background ? 'background' : 'foreground'} ask form open`, {
    timeout: 90000,
    skip: !ask ? 'Set HERDR_ASK_EXTENSION to a pi-agent-ask checkout' : transport === 'rpc' && process.platform !== 'linux' ? 'GUI v2 broker ownership requires Linux' : false,
  }, async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'h2600-'));
    try {
      await copyFile(path.join(here, 'fixtures/ask-message-core.cjs'), path.join(root, 'connect'));
      const run = await new PiIntegrationTest({
        testName: `ask-message-${transport}-${background ? 'background' : 'foreground'}`,
        cwd: root, artifactsDir: path.resolve(here, '../.tmp/test-runs'), isolateUserResources: true,
        transport, rawMode: false, tuiSize: { cols: 80, rows: 24 },
        extensions: [path.join(here, 'fixtures/ask-message-driver.ts'), path.resolve(here, '../index.ts'), ask],
        tools: ['ask_user', 'ask_message_prepare', 'ask_message_result', 'ask_message_finish'],
        environment: { HC_TERMINAL_ID: 't1', HC_TERMINAL_SOCKET: '/unused-fixture-socket', HC_BIN: process.execPath,
          ASK_FIXTURE_RPC: transport === 'rpc' ? '1' : '0', ASK_FIXTURE_BACKGROUND: background ? '1' : '0',
          ASK_FIXTURE_GUI_SOCKET: path.join(root, 'gui.sock') },
        conversation: [
          call('prepare', 'ask_message_prepare', {}),
          call('form', 'ask_user', { background, title: 'Color choice', questions: [{ id: 'color', prompt: 'Choose a color', options: [{ value: 'blue', label: 'Blue' }] }] }),
          call('result', 'ask_message_result', {}),
          ...(transport === 'rpc' ? [assistantMessage([text('Waiting for the follow-up.')])] : []),
          call('finish', 'ask_message_finish', {}),
          assistantMessage([text('Fixture complete.')]),
        ],
      }).run('Open the color form, then continue with the other agent’s message.');
      for (const id of ['prepare', 'form', 'result', 'finish']) assert.equal(getToolExecution(run, id).isError, false, id);
      const observed = getToolExecutionDetails(getToolExecution(run, 'result'));
      assert.deepEqual(observed.reply, { outcome: 'submitted' });
      assert.match(observed.before, /Choose a color/);
      assert.equal(observed.before, observed.after, 'Message changed the open form');
      assert.ok(!observed.after.includes('message from another agent'));
      if (background) assert.equal(observed.inspected.snapshot.pendingQuestion, undefined);
      else assert.equal(observed.receivedBeforeAnswer, false, 'A waiting agent consumed a message before the answer');
      assert.deepEqual(observed.ownershipReply, { state: 'observed' });
      assert.equal(observed.ownershipEvents.length, 1);
      assert.equal(observed.ownershipEvents[0].report.wake, true);
      const messageRequest = run.traceEvents.findIndex(event => event.type === 'provider_request' && JSON.stringify(event.messages).includes('message from another agent'));
      const answerTool = run.traceEvents.findIndex(event => event.type === 'tool_execution_start' && event.event.toolCallId === 'finish');
      assert.ok(messageRequest >= 0, 'Pi did not deliver the message to the model');
      if (background) assert.ok(answerTool >= 0 && messageRequest < answerTool, 'The model received the message only after the form answer');
      else {
        const formEnd = run.traceEvents.findIndex(event => event.type === 'tool_execution_end' && event.event.toolCallId === 'form');
        assert.ok(formEnd >= 0 && messageRequest > formEnd, 'The model received the message before the foreground answer');
      }
      if (!background) {
        const form = getToolExecutionDetails(getToolExecution(run, 'form'));
        assert.deepEqual(form.answers.color.values, ['blue']);
        assert.equal(form.cancelled, false);
      }
    } finally { await rm(root, { recursive: true, force: true }); }
  });
}
