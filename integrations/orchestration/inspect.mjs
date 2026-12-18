// Read-only session facts. No Usage extension, model call or terminal rendering.
import { stripVTControlCharacters } from 'node:util';
import { abortSourceOf } from './interrupted-turn.mjs';

const clean = text => stripVTControlCharacters(String(text ?? '')).replace(/\s+/gu, ' ').trim();
const textOf = message => typeof message?.content === 'string' ? message.content : (message?.content ?? []).filter(part => part.type === 'text').map(part => part.text).join('\n');
const clip = (text, limit) => {
  if (text.length <= limit) return text;
  const marker = ' [… cut …] ';
  const head = text.slice(0, Math.ceil((limit - marker.length) / 2)).replace(/[\uD800-\uDBFF]$/u, '');
  const tail = text.slice(-Math.floor((limit - marker.length) / 2)).replace(/^[\uDC00-\uDFFF]/u, '');
  return `${head}${marker}${tail}`;
};

/** Bind the App's launch task to the first Pi session that occupied this terminal. */
export function launchAssignmentLabel(session, labels) {
  const rawTask = labels?.['herdr.launch-assignment'];
  const task = typeof rawTask === 'string' ? stripVTControlCharacters(rawTask).trim() : '';
  if (!task) return {};
  let launchSession = session;
  const raw = labels?.['herdr.pi'];
  if (raw) {
    // An unreadable prior binding must not attribute an old task to this session.
    launchSession = '';
    try {
      const previous = JSON.parse(raw);
      if (previous?.version === 1 && typeof previous.session === 'string' && previous.session) {
        const first = previous.launchSession ?? previous.session;
        if (typeof first === 'string') launchSession = first;
      }
    } catch { /* Leave the binding unknown. */ }
  }
  return {
    launchSession,
    ...(launchSession === session ? { launchAssignment: clip(task, 1024) } : {}),
  };
}

function initialAssignment(branch) {
  for (const entry of branch) {
    if (entry.type !== 'message' || entry.message.role !== 'user') continue;
    const text = stripVTControlCharacters(textOf(entry.message)).trim();
    if (text && !/^<hc(?:\s|>)/iu.test(text)) return clip(text, 1024);
  }
  return undefined;
}

export function validateHistoryParams(params = {}) {
  if (!params || typeof params !== 'object' || Array.isArray(params)) throw new Error('Invalid history parameters');
  const { query, caseSensitive, before, limit } = params;
  if (query !== undefined && (typeof query !== 'string' || query.length > 200)) throw new Error('History query must be a string of at most 200 characters');
  if (caseSensitive !== undefined && typeof caseSensitive !== 'boolean') throw new Error('History caseSensitive must be a boolean');
  if (before !== undefined && (!Number.isSafeInteger(before) || before < 0)) throw new Error('History before must be a non-negative integer');
  if (limit !== undefined && (!Number.isSafeInteger(limit) || limit < 1 || limit > 50)) throw new Error('History limit must be 1–50');
  return { query, caseSensitive: caseSensitive ?? false, before, limit: limit ?? 20 };
}

function* branchItems(branch) {
  let index = 0;
  for (const entry of branch) {
    if (entry.type !== 'message') continue;
    const { message } = entry;
    const at = entry.timestamp;
    if (message.role === 'user' || message.role === 'toolResult') {
      yield { index: index++, at, kind: message.role === 'user' ? 'user' : 'result', ...(message.toolName ? { tool: message.toolName } : {}), text: textOf(message) };
    } else if (message.role === 'assistant') {
      for (const part of message.content ?? []) {
        if (part.type === 'text') yield { index: index++, at, kind: 'reply', text: part.text };
        else if (part.type === 'thinking') yield { index: index++, at, kind: 'reasoning', text: part.thinking };
        else if (part.type === 'toolCall') yield { index: index++, at, kind: 'call', tool: part.name, text: `${part.name} ${JSON.stringify(part.arguments)}` };
      }
    }
  }
}

function callSummary(tool, args = {}) {
  if (tool === 'codemode') return '';
  const value = [args.command, args.path, args.file, args.query, args.url, args.pattern, args.prompt, args.questions?.[0]?.prompt, args.code, ...Object.values(args)].find(value => typeof value === 'string');
  return clip(clean(value?.split(/\r?\n/u)[0]), 160);
}

// Escaped control characters can make JSON much larger than its source strings.
function boundTimeline(value) {
  while (Buffer.byteLength(JSON.stringify(value)) > 48 * 1024) {
    const candidates = [...value.events.filter(event => event.text?.length > 32).map(event => [event, 'text']), ...['pendingQuestion', 'lastError', 'assignment'].filter(key => value[key]?.length > 32).map(key => [value, key])];
    candidates.sort(([a, ak], [b, bk]) => b[bk].length - a[ak].length);
    if (candidates.length) {
      const [target, key] = candidates[0];
      target[key] = clip(target[key], Math.max(32, Math.floor(target[key].length * 0.75)));
    } else if (value.pending.length) {
      value.pending.pop();
      value.pendingOmitted = (value.pendingOmitted ?? 0) + 1;
    } else {
      break;
    }
  }
  return value;
}

/** @param {(options?: {handoff?: boolean}) => {items: {kind: string, summary: string, state: string, wakes: boolean | null, startedAt: number, endedAt?: number}[], omitted: number, handoff?: {code?: string, causes: {type: string, token?: string}[]}}} collectPending */
export function createInspection(ctx, collectPending = () => ({ items: [], omitted: 0 })) {
  let lastError, prompt, failed = false, aborted = false, startingTurn = false;
  const tools = new Map();
  const foregroundQuestions = () => [...tools.values()].flatMap(tool =>
    tool.args?.background !== true && Array.isArray(tool.args?.questions) ? tool.args.questions : []);
  const questionWait = () => [...tools.values()].some(tool => tool.name === 'wait_for_answers');
  // A persistent ask is a custom UI with an outstanding question but no tool
  // waiting on it. Other native dialogs remain modal even if a question is queued.
  const backgroundQuestion = pending => (!prompt || prompt.kind === 'custom')
    && pending.some(item => item.kind === 'question' && item.endedAt == null)
    && !foregroundQuestions().length && !questionWait();
  const currentQuestion = pending => {
    const questions = foregroundQuestions();
    if (!prompt && !questionWait() && !questions.length) return undefined;
    if (backgroundQuestion(pending)) return undefined;
    const title = clean(prompt?.title);
    const heading = questions.some(question => clean(question.prompt) === title) ? undefined : title;
    return clean([heading, ...questions.map(question => [question.prompt, ...(question.options ?? []).map(option => option.label)].filter(Boolean).join(' | '))].filter(Boolean).join(' | ')) || 'Answer the open Pi dialog.';
  };
  const message = value => {
    if (value.role === 'assistant') {
      failed = value.stopReason === 'error';
      aborted = value.stopReason === 'aborted';
      if (failed) lastError = clean(value.errorMessage) || 'Model response failed';
    } else if (value.role === 'user') { lastError = undefined; failed = false; aborted = false; }
    else if (value.role === 'toolResult' && value.isError) lastError = clean(textOf(value));
  };
  for (const entry of ctx.sessionManager.getBranch()) if (entry.type === 'message') message(entry.message);
  return {
    event(event) {
      switch (event.type) {
        case 'before_agent_start': lastError = undefined; failed = false; aborted = false; startingTurn = true; break;
        case 'message_end': message(event.message); break;
        case 'tool_execution_start': tools.set(event.toolCallId, { name: event.toolName, args: event.args }); break;
        case 'tool_execution_end':
          tools.delete(event.toolCallId);
          if (event.isError) lastError = clean(textOf(event.result)) || 'Tool execution failed';
          break;
        case 'ui_prompt_start': prompt = event; break;
        case 'ui_prompt_end': prompt = undefined; break;
        case 'agent_settled': tools.clear(); startingTurn = false; break;
      }
    },
    timeline({ assignment: includeAssignment = false, onHandoff = /** @type {((causes: {type: string, token?: string}[]) => void) | undefined} */ (undefined) } = {}) {
      const branch = ctx.sessionManager.getBranch();
      const results = new Map(branch.filter(entry => entry.type === 'message' && entry.message.role === 'toolResult').map(entry => [entry.message.toolCallId, entry.message.isError]));
      const reversed = [];
      const omitted = { calls: 0, reasoning: 0 };
      let calls = 0, reasoning = 0, foundReply = false;
      for (let i = branch.length - 1; i >= 0 && !foundReply; i--) {
        const entry = branch[i];
        if (entry.type !== 'message' || entry.message.role !== 'assistant') continue;
        const parts = entry.message.content ?? [];
        for (let j = parts.length - 1; j >= 0; j--) {
          const part = parts[j], at = entry.timestamp;
          if (part.type === 'text') {
            reversed.push({ kind: 'reply', at, text: clip(part.text, 12000) });
            foundReply = true;
            break;
          }
          if (part.type === 'thinking') {
            if (++reasoning <= 3) reversed.push({ kind: 'reasoning', at, text: clip(part.thinking, 600) });
            else omitted.reasoning++;
          } else if (part.type === 'toolCall') {
            if (++calls <= 5) reversed.push({ kind: 'call', at, tool: clip(part.name, 160), summary: callSummary(part.name, part.arguments), state: tools.has(part.id) ? 'running' : results.get(part.id) ? 'failed' : 'done' });
            else omitted.calls++;
          }
        }
      }
      const { items: pending, omitted: pendingOmitted, handoff } = collectPending(onHandoff ? { handoff: true } : undefined);
      const pendingQuestion = currentQuestion(pending);
      // The guard also treats other question-shaped tool arguments as dialogs.
      // They cannot establish that a separately published question caused it.
      const askWait = [...tools.values()].some(tool => tool.name === 'ask_user' && tool.args?.background !== true && Array.isArray(tool.args?.questions) && tool.args.questions.length > 0) || questionWait();
      if (pendingQuestion && askWait && handoff?.causes.some(cause => cause.type === 'question')) onHandoff?.(handoff.causes);
      const assignment = includeAssignment ? initialAssignment(branch) : undefined;
      const abortSource = startingTurn ? undefined : abortSourceOf(branch);
      return boundTimeline({ busy: !ctx.isIdle(), failed, aborted: aborted || !!abortSource, ...(abortSource && { abortSource }), pending, pendingOmitted, ...(assignment ? { assignment } : {}), ...(pendingQuestion ? { pendingQuestion: clip(pendingQuestion, 4000) } : {}), ...(lastError ? { lastError: clip(lastError, 4000) } : {}), omitted, events: reversed.reverse() });
    },
    history(params = {}) {
      const { query, caseSensitive, before, limit } = validateHistoryParams(params);
      const all = [...branchItems(ctx.sessionManager.getBranch())];
      const eligible = before === undefined ? all : all.filter(item => item.index < before);
      let selected, key;
      if (query === undefined) {
        key = 'items';
        selected = eligible.slice(-limit).map(item => ({ ...item, text: clip(item.text, 4000) }));
      } else {
        key = 'matches';
        selected = [];
        // Match on the original string: Unicode lowercasing can change its length.
        const needle = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&'), caseSensitive ? 'u' : 'iu');
        for (let i = eligible.length - 1; i >= 0 && selected.length < limit; i--) {
          const item = eligible[i];
          const position = needle.exec(item.text)?.index ?? -1;
          if (position < 0) continue;
          selected.push({ ...item, text: item.text.slice(Math.max(0, position - 200), position + query.length + 200).toWellFormed() });
        }
      }
      const value = { [key]: selected };
      // Keep the requested page and its indexes even for heavily escaped text.
      while (Buffer.byteLength(JSON.stringify(value)) > 120 * 1024) {
        const longest = selected.reduce((a, b) => a.text.length > b.text.length ? a : b);
        longest.text = clip(longest.text, Math.floor(longest.text.length * 0.75));
      }
      return value;
    },
  };
}
