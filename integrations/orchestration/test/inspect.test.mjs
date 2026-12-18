import assert from 'node:assert/strict';
import test from 'node:test';
import { createInspection, launchAssignmentLabel } from '../inspect.mjs';
import { collectPending } from '../pending.mjs';

const entry = (role, content, extra = {}, at = '2026-01-01T00:00:00Z') => ({ type: 'message', timestamp: at, message: { role, content, ...extra } });
const text = value => ({ type: 'text', text: value });
const call = (id, args = { command: 'echo fixture\nsecond line' }) => ({ type: 'toolCall', id, name: 'bash', arguments: args });
const setup = branch => createInspection({ isIdle: () => true, sessionManager: { getBranch: () => branch } });

test('inspection identifies only the abort on the current turn', () => {
  const abort = { ...entry('assistant', [], { stopReason: 'aborted' }), id: 'abort' };
  const branch = [entry('user', [text('Start')]), abort];
  const inspection = setup(branch);
  assert.equal(inspection.timeline().aborted, true);
  assert.equal(inspection.timeline().abortSource, undefined);
  branch.push({ type: 'custom', customType: 'herdr:abort-source', data: { messageId: 'abort', source: 'shutdown' } });
  assert.equal(inspection.timeline().abortSource, 'shutdown');
  inspection.event({ type: 'before_agent_start' });
  assert.equal(inspection.timeline().aborted, false);
  assert.equal(inspection.timeline().abortSource, undefined);
  branch.push(entry('user', [text('Different turn')]), { ...abort, id: 'second' });
  const reopened = setup(branch);
  assert.equal(reopened.timeline().aborted, true);
  assert.equal(reopened.timeline().abortSource, undefined);
  branch.push({ type: 'custom', customType: 'herdr:abort-source', data: { messageId: 'second', source: 'user' } });
  assert.equal(reopened.timeline().abortSource, 'user');
});

test('a launch task stays bound to its first Pi session through reload and replacement', () => {
  const labels = { 'herdr.launch-assignment': 'Build the fixture' };
  const withPi = (session, extra) => ({ ...labels, 'herdr.pi': JSON.stringify({ version: 1, session, ...extra }) });
  const first = { launchSession: 'first', launchAssignment: 'Build the fixture' };
  assert.deepEqual(launchAssignmentLabel('first', labels), first);
  assert.deepEqual(launchAssignmentLabel('first', withPi('first')), first);
  assert.deepEqual(launchAssignmentLabel('second', withPi('first')), { launchSession: 'first' });
  assert.deepEqual(launchAssignmentLabel('third', withPi('second', { launchSession: 'first' })), { launchSession: 'first' });
  assert.deepEqual(launchAssignmentLabel('second', { ...labels, 'herdr.pi': '{bad json' }), { launchSession: '' });
});

test('private ownership inspection returns a bounded initial user assignment only on request', () => {
  const branch = [
    entry('user', [text('<hc from="t3">Private follow-up</hc>')]),
    entry('user', [text(`Build the fixture\n${'x'.repeat(1600)}\nDo not publish.`)]),
    entry('user', [text('Later prompt')]),
  ];
  const inspection = setup(branch);
  assert.equal(inspection.timeline().assignment, undefined);
  const { assignment } = inspection.timeline({ assignment: true });
  assert.match(assignment, /^Build the fixture\n/u);
  assert.match(assignment, /Do not publish\.$/u);
  assert.ok(assignment.length <= 1024);
});

test('inspection collects pending items from extensions for every snapshot', () => {
  const ctx = { isIdle: () => true, sessionManager: { getBranch: () => [] } };
  let pending = [{ kind: 'shell', summary: 'fixture command', state: 'running', wakes: true, startedAt: 123 }];
  const inspection = createInspection(ctx, () => ({ items: pending, omitted: 0 }));
  assert.deepEqual(inspection.timeline().pending, pending);
  pending = [];
  assert.deepEqual(inspection.timeline().pending, []);
});

test('keeps a waking item when a heavily escaped reply exceeds the transport budget', () => {
  const item = { kind: 'shell', summary: 'fixture-build', state: 'running', wakes: true, startedAt: 1 };
  const ctx = { isIdle: () => true, sessionManager: { getBranch: () => [entry('assistant', [text('\u0000'.repeat(12000))])] } };
  const result = createInspection(ctx, () => ({ items: [item], omitted: 0 })).timeline();
  assert.ok(Buffer.byteLength(JSON.stringify(result)) <= 48 * 1024);
  assert.deepEqual(result.pending, [item]);
});

test('pending items removed to fit transport are counted without exceeding the limit', () => {
  const items = Array.from({ length: 40 }, (_, i) => ({ kind: 'shell', summary: '\u0000'.repeat(500), state: 'running', wakes: true, startedAt: i }));
  const ctx = { isIdle: () => true, sessionManager: { getBranch: () => [] } };
  const result = createInspection(ctx, () => ({ items, omitted: 5 })).timeline();
  assert.ok(Buffer.byteLength(JSON.stringify(result)) <= 48 * 1024);
  assert.ok(result.pendingOmitted > 5);
  assert.equal(result.pending.length + result.pendingOmitted, 45);
});

test('timeline starts at the last reply part and preserves subsequent steps in order', () => {
  const branch = [entry('assistant', [text('old'), call('old')]), entry('assistant', [{ type: 'thinking', thinking: 'before reply' }, text('latest\nreply'), { type: 'thinking', thinking: 'next step' }, call('failed'), call('running'), call('done')]), entry('toolResult', [text('fixture failure')], { toolCallId: 'failed', isError: true })];
  const inspection = setup(branch);
  inspection.event({ type: 'tool_execution_start', toolCallId: 'running', toolName: 'bash', args: {} });
  const result = inspection.timeline();
  assert.deepEqual(result.events.map(event => event.kind), ['reply', 'reasoning', 'call', 'call', 'call']);
  assert.equal(result.events[0].text, 'latest\nreply');
  assert.equal(result.events[1].text, 'next step');
  assert.deepEqual(result.events.slice(2).map(event => event.state), ['failed', 'running', 'done']);
  assert.equal(result.events[2].summary, 'echo fixture');
  assert.equal(result.events[0].at, branch[1].timestamp);
  assert.equal(result.lastError, 'fixture failure');
});

test('timeline identifies codemode calls without including their script', () => {
  const inspection = setup([entry('assistant', [
    { type: 'toolCall', id: 'script', name: 'codemode', arguments: { code: 'await tools.read({path: "fixture-private-script"});' } },
    call('shell', { command: 'fixture-shell-command' }),
  ])]);
  const events = inspection.timeline().events;
  assert.deepEqual(events.map(event => [event.tool, event.summary]), [['codemode', ''], ['bash', 'fixture-shell-command']]);
  assert.equal(inspection.history({}).items[0].text.includes('fixture-private-script'), true);
});
test('timeline without a reply keeps only the newest five calls and three reasoning parts', () => {
  const parts = Array.from({ length: 9 }, (_, i) => [{ type: 'thinking', thinking: `reason ${i}` }, call(String(i), { path: `file-${i}` })]).flat();
  const result = setup([entry('assistant', parts)]).timeline();
  assert.deepEqual(result.omitted, { calls: 4, reasoning: 6 });
  assert.equal(result.events.length, 8);
  assert.deepEqual(result.events.filter(event => event.kind === 'call').map(event => event.summary), ['file-4', 'file-5', 'file-6', 'file-7', 'file-8']);
});

test('timeline bounds escaped unicode transport while retaining both ends of a reply', () => {
  const result = setup([entry('assistant', [text('opening ' + '\u0000💡'.repeat(15000) + ' final result'), { type: 'thinking', thinking: 'x'.repeat(1000) }, call('one', { query: 'y'.repeat(1000) })])]).timeline();
  assert.ok(Buffer.byteLength(JSON.stringify(result)) <= 48 * 1024);
  const reply = result.events[0].text;
  assert.ok(reply.length <= 12000 && reply.isWellFormed());
  assert.ok(reply.startsWith('opening ') && reply.endsWith(' final result'));
  assert.ok(result.events[1].text.length <= 600);
  assert.ok(result.events[2].summary.length <= 160);
});

test('live question and error tracking survives the new timeline contract', () => {
  const inspection = setup([]);
  inspection.event({ type: 'tool_execution_start', toolCallId: 'one', toolName: 'ask_user', args: { questions: [{ prompt: 'fixture choice', options: [{ label: 'fixture option' }] }] } });
  inspection.event({ type: 'ui_prompt_start', title: 'fixture choice' });
  for (const value of ['fixture choice', 'fixture option']) assert.ok(inspection.timeline().pendingQuestion.includes(value));
  inspection.event({ type: 'ui_prompt_end' });
  inspection.event({ type: 'tool_execution_end', toolCallId: 'one' });
  assert.equal(inspection.timeline().pendingQuestion, undefined);
  inspection.event({ type: 'message_end', message: { role: 'assistant', stopReason: 'error', errorMessage: 'fixture quota' } });
  assert.equal(inspection.timeline().failed, true);
  assert.equal(inspection.timeline().lastError, 'fixture quota');
  inspection.event({ type: 'before_agent_start' });
  assert.equal(inspection.timeline().failed, false);
  assert.equal(inspection.timeline().lastError, undefined);
});

test('a background question does not mark the agent as waiting, but an active foreground question does', () => {
  const pending = { items: [{ kind: 'question', summary: 'background choice', state: 'awaiting answer', wakes: true, startedAt: 1 }], omitted: 0 };
  const ctx = { isIdle: () => false, sessionManager: { getBranch: () => [] } };
  const inspection = createInspection(ctx, () => pending);
  inspection.event({ type: 'tool_execution_start', toolCallId: 'bg', toolName: 'ask_user', args: { background: true, questions: [{ prompt: 'background choice' }] } });
  inspection.event({ type: 'ui_prompt_start', kind: 'custom' });
  inspection.event({ type: 'tool_execution_end', toolCallId: 'bg' });
  assert.equal(inspection.timeline().pendingQuestion, undefined);
  inspection.event({ type: 'tool_execution_start', toolCallId: 'fg', toolName: 'ask_user', args: { questions: [{ prompt: 'foreground choice' }] } });
  assert.match(inspection.timeline().pendingQuestion, /foreground choice/);
  inspection.event({ type: 'tool_execution_end', toolCallId: 'fg' });
  assert.equal(inspection.timeline().pendingQuestion, undefined);
});

test('handoff attribution comes from the same timeline emission, without leaking into inspection', () => {
  const generation = '11111111-1111-4111-8111-111111111111';
  let emissions = 0, unrelated = false;
  const events = { emit(_event, request) {
    emissions++;
    const base = { summary: 'fixture', state: 'open', wakes: true, startedAt: 1 };
    request.add({ ...base, kind: 'question' });
    request.add({ ...base, kind: 'review', ...(request.purpose === 'pane-handoff' && { paneHandoffCause: { type: 'review', token: generation } }) });
    if (unrelated) request.add({ ...base, kind: 'other' });
  } };
  const inspection = createInspection({ isIdle: () => false, sessionManager: { getBranch: () => [] } }, options => collectPending(events, options));
  inspection.event({ type: 'tool_execution_start', toolCallId: 'foreground', toolName: 'ask_user', args: { questions: [{ prompt: 'Pick one' }] } });
  let captured;
  const timeline = inspection.timeline({ onHandoff: causes => { captured = causes; } });
  assert.equal(emissions, 1);
  assert.match(timeline.pendingQuestion, /Pick one/);
  assert.deepEqual(captured, [{ type: 'question' }, { type: 'review', token: generation }]);
  assert.doesNotMatch(JSON.stringify(timeline), new RegExp(generation));
  unrelated = true;
  captured = undefined;
  assert.ok(inspection.timeline({ onHandoff: causes => { captured = causes; } }).pendingQuestion);
  assert.equal(captured, undefined);
  inspection.event({ type: 'tool_execution_end', toolCallId: 'foreground' });
  unrelated = false;
  assert.equal(inspection.timeline({ onHandoff: causes => { captured = causes; } }).pendingQuestion, undefined);
  assert.equal(captured, undefined);
});

test('an unrelated tool with question-shaped arguments cannot attribute a queued question and review to the refusal', () => {
  const generation = '11111111-1111-4111-8111-111111111111';
  const events = { emit(_event, request) {
    const base = { summary: 'fixture', state: 'open', wakes: true, startedAt: 1 };
    request.add({ ...base, kind: 'question' });
    request.add({ ...base, kind: 'review', paneHandoffCause: { type: 'review', token: generation } });
  } };
  const inspection = createInspection({ isIdle: () => false, sessionManager: { getBranch: () => [] } }, options => collectPending(events, options));
  inspection.event({ type: 'tool_execution_start', toolCallId: 'other', toolName: 'unrelated_tool', args: { questions: [{ prompt: 'Not a form' }] } });
  let captured;
  const timeline = inspection.timeline({ onHandoff: causes => { captured = causes; } });
  assert.ok(timeline.pendingQuestion);
  assert.equal(captured, undefined);
});

test('a foreground question remains a wait without a Pi prompt event', () => {
  const inspection = createInspection({ isIdle: () => false, sessionManager: { getBranch: () => [] } });
  inspection.event({ type: 'tool_execution_start', toolCallId: 'foreground', toolName: 'ask_user', args: { questions: [{ prompt: 'Pick one', options: [{ label: 'Stable' }] }] } });
  assert.match(inspection.timeline().pendingQuestion, /Pick one.*Stable/);
});

test('inspection tracks user aborts across reloads and subsequent runs', () => {
  const aborted = entry('assistant', [text('partial')], { stopReason: 'aborted' });
  const inspection = setup([entry('user', 'work'), aborted]);
  assert.equal(inspection.timeline().aborted, true);
  inspection.event({ type: 'before_agent_start' });
  assert.equal(inspection.timeline().aborted, false);
  inspection.event({ type: 'message_end', message: { role: 'assistant', stopReason: 'stop' } });
  assert.equal(inspection.timeline().aborted, false);
  assert.equal(setup([aborted, entry('user', 'again')]).timeline().aborted, false);
});

test('history indexes all branch parts and pages exclusively before the requested index', () => {
  const branch = [entry('user', [text('request')]), entry('assistant', [{ type: 'thinking', thinking: 'plan' }, call('one', { path: 'fixture' }), text('reply')]), entry('toolResult', [text('result')], { toolName: 'bash', toolCallId: 'one' })];
  const inspection = setup(branch);
  assert.deepEqual(inspection.history({}).items.map(item => [item.index, item.kind]), [[0, 'user'], [1, 'reasoning'], [2, 'call'], [3, 'reply'], [4, 'result']]);
  assert.deepEqual(inspection.history({ before: 4, limit: 2 }).items.map(item => item.index), [2, 3]);
  assert.equal(inspection.history({ before: 0 }).items.length, 0);
  assert.equal(inspection.history({}).items[2].text, 'bash {"path":"fixture"}');
});

test('case-insensitive history snippets use original Unicode offsets and literal punctuation', () => {
  const inspection = setup([entry('toolResult', [text('İ'.repeat(1000) + 'literal.[fixture]' + 'y'.repeat(1000))], { toolName: 'read' })]);
  const result = inspection.history({ query: 'LITERAL.[FIXTURE]' });
  assert.equal(result.matches.length, 1);
  assert.ok(result.matches[0].text.includes('literal.[fixture]'));
  assert.equal(inspection.history({ query: 'literalxfixture' }).matches.length, 0);
});
test('history searches full text, including cut-away tool results, newest first', () => {
  const branch = [entry('user', [text('Needle older')]), entry('toolResult', [text('x'.repeat(6000) + 'needle' + 'y'.repeat(6000))], { toolName: 'read' })];
  const inspection = setup(branch);
  const result = inspection.history({ query: 'NEEDLE' });
  assert.deepEqual(result.matches.map(item => item.index), [1, 0]);
  assert.ok(result.matches[0].text.includes('needle'));
  assert.ok(result.matches[0].text.length <= 430);
  assert.equal(inspection.history({ query: 'NEEDLE', caseSensitive: true }).matches.length, 0);
  assert.ok(inspection.history({}).items[1].text.length <= 4000);
  assert.ok(Buffer.byteLength(JSON.stringify(inspection.history({ limit: 50 }))) <= 120 * 1024);
});
