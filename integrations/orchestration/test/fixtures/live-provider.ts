// Opt-in deterministic provider for manual tests against a real Herdr App/core.
// Copy into the isolated test project's .pi/extensions directory, never user settings.
import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';
import { createAssistantMessageEventStream } from '@earendil-works/pi-ai';
import { appendFileSync } from 'node:fs';
import { Type } from 'typebox';
import { setTimeout as delay } from 'node:timers/promises';

export default function fixture(pi: ExtensionAPI) {
  const ids = ['controller', 'success', 'primary-error', 'fallback-error', 'late-error', 'slow', 'thinking-success', 'inspect-work', 'inspect-question'];
  pi.registerTool({ name: 'fixture_wait', label: 'Fixture wait', description: 'Wait for inspection.', parameters: Type.Object({}),
    async execute(_id, _args, signal) { await delay(60000, undefined, { signal }); return { content: [{ type: 'text', text: 'Fixture work completed' }], details: {} }; } });
  pi.registerTool({ name: 'fixture_question', label: 'Fixture question', description: 'Ask the fixture question.', parameters: Type.Object({ questions: Type.Array(Type.Object({ prompt: Type.String(), options: Type.Array(Type.Object({ label: Type.String() })) })) }),
    async execute(_id, args, _signal, _update, ctx) {
      const answer = await ctx.ui.select(args.questions[0].prompt, args.questions[0].options.map(option => option.label));
      return { content: [{ type: 'text', text: answer ?? 'Cancelled' }], details: {} };
    } });
  pi.on('before_agent_start', async () => {
    pi.setActiveTools([...new Set([...pi.getActiveTools(), ...pi.getAllTools().filter(tool => tool.name === 'agent').map(tool => tool.name)])]);
  });
  pi.registerTool({
    name: 'fixture_subagent', label: 'Fixture sub-agent', description: 'Exercise the public sub-agent bridge.',
    parameters: Type.Object({ requestId: Type.String(), name: Type.String(), profile: Type.String(),
      task: Type.String(), folder: Type.String(), machine: Type.Optional(Type.String()) }),
    async execute(_id, args) {
      type Bridge = { command(name: string, args: unknown): Promise<unknown> };
      let bridge: Bridge | undefined;
      pi.events.emit('herdr:bridge', { provide(api: Bridge) { bridge = api; } });
      if (!bridge) throw new Error('Herdr bridge is unavailable in this fixture pane');
      const value = await bridge.command('agent.subagent', args);
      return { content: [{ type: 'text', text: JSON.stringify(value) }], details: {} };
    },
  });
  pi.registerProvider('herdr-fixture', {
    name: 'Herdr live verification fixture', baseUrl: 'http://herdr-fixture.invalid', apiKey: 'fixture', api: 'openai-completions',
    models: ids.map(id => ({ id, name: `Herdr fixture: ${id}`, reasoning: id === 'thinking-success', thinkingLevelMap: id === 'thinking-success' ? { xhigh: 'high' } : undefined, input: ['text'], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 128000, maxTokens: 4096 })),
    streamSimple(model, context, options) {
      const stream = createAssistantMessageEventStream();
      const output: any = { role: 'assistant', api: model.api, provider: model.provider, model: model.id, content: [], usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } }, stopReason: 'stop', timestamp: Date.now() };
      const last = context.messages.at(-1);
      const successful = context.messages.some(message => message.role === 'assistant' && message.stopReason !== 'error' && message.stopReason !== 'aborted');
      const text = (message: any) => typeof message?.content === 'string' ? message.content : (message?.content ?? []).filter((part: any) => part.type === 'text').map((part: any) => part.text).join('\n');
      if (process.env.HERDR_FIXTURE_LOG) appendFileSync(process.env.HERDR_FIXTURE_LOG, `${JSON.stringify({ pid: process.pid, model: model.id, context })}\n`);
      void (async () => {
        if (model.id === 'slow' && successful) await new Promise<void>(resolve => {
          const timer = setTimeout(resolve, 30000);
          options?.signal?.addEventListener('abort', () => { clearTimeout(timer); resolve(); }, { once: true });
        });
        const fail = model.id.endsWith('-error') && (model.id !== 'late-error' || successful);
        if (options?.signal?.aborted || fail) {
          output.stopReason = options?.signal?.aborted ? 'aborted' : 'error';
          output.errorMessage = options?.signal?.aborted ? 'Fixture aborted' : 'Intentional fixture model failure (not a network error)';
          stream.push({ type: 'error', reason: output.stopReason, error: output });
        } else if (model.id.startsWith('inspect-') && last?.role === 'user') {
          output.content = [{ type: 'toolCall', id: `fixture-${Date.now()}`, name: model.id === 'inspect-work' ? 'fixture_wait' : 'fixture_question', arguments: model.id === 'inspect-work' ? {} : { questions: [{ prompt: 'Which release should ship?', options: [{ label: 'Stable' }, { label: 'Preview' }] }] } }];
          output.stopReason = 'toolUse';
          stream.push({ type: 'done', reason: 'toolUse', message: output });
        } else if (model.id === 'controller' && last?.role === 'user') {
          // Other installed extensions can prefix the message, such as with a
          // `[timestamp]`; the request is the JSON object from the first brace.
          const message = text(last);
          const request = JSON.parse(message.slice(message.indexOf('{')));
          output.content = [{ type: 'toolCall', id: `fixture-${Date.now()}`, name: request.name, arguments: request.arguments }];
          output.stopReason = 'toolUse';
          stream.push({ type: 'done', reason: 'toolUse', message: output });
        } else {
          output.content = [{ type: 'text', text: model.id === 'controller' ? 'Fixture call completed' : `Fixture ready: ${model.id}; ${text(last)}` }];
          stream.push({ type: 'done', reason: 'stop', message: output });
        }
        stream.end();
      })().catch(error => { output.stopReason = 'error'; output.errorMessage = String(error); stream.push({ type: 'error', reason: 'error', error: output }); stream.end(); });
      return stream;
    },
  });
}
