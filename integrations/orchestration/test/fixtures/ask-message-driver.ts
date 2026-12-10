// Test-only peer: a tiny Core and GUI broker leave the real Pi, ask extension,
// orchestration extension and authenticated agent IPC in the path under test.
import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';
import { writeFileSync, readFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { stripVTControlCharacters } from 'node:util';
import { Type } from 'typebox';
import { requestAgentMessage } from '../../ipc.mjs';

const tick = () => new Promise(resolve => setTimeout(resolve, 25));
async function until<T>(probe: () => T, message: string): Promise<NonNullable<T>> {
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) { const result = probe(); if (result) return result as NonNullable<T>; await tick(); }
  throw new Error(message);
}
const labels = () => { try { return JSON.parse(readFileSync('ask-fixture-labels.json', 'utf8')); } catch { return {}; } };
const delivered = 'message from another agent — must not enter the form';

export default function askMessageDriver(pi: ExtensionAPI) {
  const rpc = process.env.ASK_FIXTURE_RPC === '1';
  if (rpc) process.env.PI_HERDR_RPC_OWNER = String(process.ppid);
  writeFileSync('ask-fixture-identity.json', JSON.stringify({ pid: process.pid, parent: process.ppid, rpc }));
  let guiConnected = false, guiFlow: any, component: any, formEnded = false;
  let result: any, failure: unknown, resolveDone: (() => void) | undefined;
  const done = new Promise<void>(resolve => { resolveDone = resolve; });
  const seen: string[] = [];
  const ownershipEvents: unknown[] = [];
  pi.events.on('herdr:ownership-event', (request: any) => request.provide({ version: 1, receive(event: unknown) {
    ownershipEvents.push(event);
    return { state: 'observed' };
  } }));
  let server: ReturnType<typeof createServer> | undefined;
  if (rpc) {
    const socket = process.env.ASK_FIXTURE_GUI_SOCKET!;
    process.env.PI_AGENT_ASK_BRIDGE = socket;
    process.env.PI_AGENT_ASK_BRIDGE_TOKEN = 'fixture-token';
    server = createServer(client => {
      let pending = '';
      client.setEncoding('utf8');
      client.on('data', chunk => {
        pending += chunk;
        let end: number;
        while ((end = pending.indexOf('\n')) >= 0) {
          const record = JSON.parse(pending.slice(0, end)); pending = pending.slice(end + 1);
          if (record.type === 'hello') guiConnected = record.token === 'fixture-token';
          if (record.type === 'flow') guiFlow = record.flow;
          if (record.type === 'snapshot' && record.flows?.length) guiFlow = record.flows[0];
        }
      });
    });
    server.listen(socket);
  }
  pi.on('session_start', (_event, ctx) => {
    if (rpc) return;
    const original = ctx.ui.custom.bind(ctx.ui);
    ctx.ui.custom = ((factory: any, options: any) => original((...args: any[]) => {
      const built = factory(...args);
      if (built?.render && !options?.overlay) component = built;
      return built;
    }, options)) as typeof ctx.ui.custom;
    const setWidget = ctx.ui.setWidget.bind(ctx.ui);
    ctx.ui.setWidget = ((key: string, value: any, options: any) => {
      if (key === 'ask:active-surface' && typeof value === 'function') {
        return setWidget(key, (tui: any, theme: any) => { component = value(tui, theme); return component; }, options);
      }
      return setWidget(key, value, options);
    }) as typeof ctx.ui.setWidget;
  });
  pi.on('message_start', event => { if (event.message.role === 'user') seen.push(JSON.stringify(event.message.content)); });
  pi.on('tool_execution_end', event => { if (event.toolCallId === 'form') formEnded = true; });
  pi.events.on('pi-agent-ask:started', (raw: unknown) => {
    const flow = raw as { flowId: string; questions: { id: string }[] };
    void (async () => {
      const background = process.env.ASK_FIXTURE_BACKGROUND === '1';
      if (background) await until(() => formEnded, 'Background tool did not finish');
      const route = await until(() => { const raw = labels()['herdr.pi']; if (!raw) return; const value = JSON.parse(raw); return value.startup === 'started' && value.socket ? value : undefined; }, 'Pi IPC route was not published');
      if (rpc) await until(() => guiFlow?.flowId === flow.flowId, 'GUI broker did not receive form');
      else {
        await until(() => component?.render?.(80)?.join('\n').includes('Choose a color'), 'Native form did not render');
        // Move to the custom-answer editor and leave a draft in the focused form.
        process.stdin.emit('data', '\u001b[B');
        await tick();
        process.stdin.emit('data', '\u001b[200~saved-form-draft\u001b[201~');
        await until(() => component?.render?.(80)?.join('\n').includes('saved-form-draft'), 'The form did not retain the fixture draft');
      }
      const snapshot = () => rpc ? JSON.stringify(guiFlow) : stripVTControlCharacters(component.render(80).join('\n'));
      const before = snapshot();
      const base = { pid: route.pid, session: route.session };
      const inspected = await requestAgentMessage(route, { ...base, action: 'inspect' });
      const reply = await requestAgentMessage(route, { ...base, id: 'fixture-send', message: delivered, deadline: Date.now() + 10000, ...(rpc ? { action: 'rpc-send' } : {}) });
      const event = { version: 1, kind: 'report', id: 'fixture-ownership', recipient: { terminal: 't1', session: route.session },
        target: { terminal: 't2', session: 'helper', root: 't2' }, revision: 1,
        report: { customType: 'replica', content: 'Fixture report', details: {}, wake: true } };
      const ownershipReply = await requestAgentMessage(route, { op: 'ownership-event', ...base, address: 't1', deadline: Date.now() + 10000, event });
      const after = snapshot();
      const receivedBeforeAnswer = seen.some(value => value.includes(delivered));
      result = { before, after, inspected, reply, receivedBeforeAnswer, ownershipReply, ownershipEvents };
      if (!background) pi.events.emit('pi-agent-ask:submit', { version: 1, flowId: flow.flowId, requestId: 'fixture-answer', response: { kind: 'answer', answers: { color: { values: ['blue'] } } } });
      else result.flowId = flow.flowId;
    })().catch(error => { failure = error; }).finally(() => resolveDone?.());
  });
  pi.on('session_shutdown', () => { server?.close(); });
  pi.registerTool({ name: 'ask_message_prepare', label: 'Prepare fixture', description: 'Wait for the isolated GUI fixture.', parameters: Type.Object({}),
    async execute() { if (rpc) await until(() => guiConnected, 'GUI broker was not connected'); return { content: [{ type: 'text', text: 'Ready' }], details: {} }; } });
  pi.registerTool({ name: 'ask_message_finish', label: 'Finish fixture', description: 'Answer the background form after the next model request.', parameters: Type.Object({}),
    async execute() {
      await done;
      if (failure) throw failure;
      if (result.flowId) {
        if (!seen.some(value => value.includes(delivered))) throw new Error('Message was not delivered before the background answer');
        pi.events.emit('pi-agent-ask:submit', { version: 1, flowId: result.flowId, requestId: 'fixture-answer', response: { kind: 'answer', answers: { color: { values: ['blue'] } } } });
      }
      return { content: [{ type: 'text', text: 'Answered' }], details: {} };
    } });
  pi.registerTool({ name: 'ask_message_result', label: 'Collect fixture', description: 'Collect the message and form observations.', parameters: Type.Object({}),
    async execute() { await done; if (failure) throw failure; return { content: [{ type: 'text', text: 'Observed' }], details: result }; } });
}
