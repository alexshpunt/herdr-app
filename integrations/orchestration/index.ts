import { getAgentDir, type ExtensionAPI, type ExtensionContext } from '@earendil-works/pi-coding-agent';
import { Type, type TSchema, type Static } from 'typebox';
import { Text } from '@earendil-works/pi-tui';
import { stripVTControlCharacters } from 'node:util';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { readFileSync, statSync, writeSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { importFresh } from './client.mjs';
import { ABORT_SOURCE_ENTRY, abortSourceOf, awaitingResponse, interruptedTurn, lastTurnMessage, RESUME_TURN_PROMPT, watchShutdownSignals } from './interrupted-turn.mjs';
import { collectPending } from './pending.mjs';
import { PaneHandoffRefusal, paneHandoffBusySnapshot, paneHandoffComponentRefusal, paneHandoffSupport, preparePaneHandoff, waitForPaneHandoff } from './pane-handoff.mjs';
import { createPaneSwitchCauses } from './pane-switch-causes.mjs';
import { paneSwitchRequest } from './pane-switch-request.mjs';
import { acknowledgePaneInput, paneInputFence } from './pane-input-fence.mjs';
import * as recoveryRecord from './recovery-record.mjs';
import { HERDR_SESSION_FLAGS, PROMPT_ENTRY, PROMPT_FLAG, readWorkflowPrompt } from './workflow-prompt.mjs';

/** Commands pi-agent-herdr may send through the bridge. Launches go only through replicate and subagent. */
const BRIDGE_COMMANDS = ['agent.list', 'agent.inspect', 'agent.descendants', 'agent.history', 'agent.send', 'agent.remove', 'agent.park', 'agent.restore', 'agent.parked', 'agent.parked.forget', 'agent.replicate', 'agent.subagent', 'agent.ownership', 'agent.helper-locate', 'machine.list', 'workflow.get'];
type Service = InstanceType<typeof import('./orchestration.mjs').Orchestrator>;
/** Placement needed by agents to address their terminal and open links in their space. */
export function formatOrigin(origin: { terminal: string; space: string }): string {
  return `Your Herdr terminal is ${origin.terminal}, in space ${origin.space}.`;
}

/** The mark of a headless agent (LPT-2654): env in its Pi, label on its Core terminal. The App sets both. */
export const HEADLESS_ENV = 'HERDR_HEADLESS';
export const HEADLESS_LABEL = 'herdr.headless';

/** Tools that reach the user: questions, Plannotator (browser reviews, the Inbox) and showing a file or diff. */
export function reachesUser(name: string): boolean {
  return ['agent', 'ask_user', 'wait_for_answers', 'show_to_user', 'show_diff_to_user'].includes(name)
    || name.startsWith('plannotator')
    || (name.startsWith('mcp__') && name.includes('plannotator'));
}

/**
 * A headless Pi has no tool that reaches the user. The tools stay registered by their own extensions, so
 * the gate leaves them out of the active set (not declared to the model, not callable from codemode,
 * not found by `tool_search`) each time something could have added them, and refuses a direct call.
 * Nothing else is touched: `write` to `herdr:` addresses stays.
 */
export function installHeadlessGate(pi: ExtensionAPI, headless: () => boolean): void {
  const strip = () => {
    if (!headless()) return;
    const active = pi.getActiveTools();
    const kept = active.filter(name => !reachesUser(name));
    if (kept.length !== active.length) pi.setActiveTools(kept);
  };
  // Other extensions activate their tools at session start, and tool_search can add more later.
  pi.on('session_start', strip);
  pi.on('before_agent_start', strip);
  pi.on('turn_start', strip);
  pi.on('tool_call', event => {
    if (headless() && reachesUser(event.toolName)) {
      return { block: true, reason: `${event.toolName} is not available: this agent is headless and cannot reach the user. Report to the agent that started you instead.` };
    }
  });
}

/** Present only the launch outcome and the next safe action to the calling agent. */
export function formatAgentOutcome(value: unknown): string {
  const data = value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
  const clean = (value: unknown) => typeof value === 'string' ? stripVTControlCharacters(value).trim() : '';
  const name = clean(data.name);
  const terminal = clean(data.terminal);
  const target = terminal ? `herdr:${terminal}` : 'herdr:';
  const agent = name ? `Agent ${name}` : 'The agent';
  const retained = data.retainedPrimary && typeof data.retainedPrimary === 'object' ? clean((data.retainedPrimary as Record<string, unknown>).terminal) : '';
  const retainedText = retained ? ` Primary terminal: herdr:${retained}.` : '';
  const fallback = data.fallbackUsed === true ? ' A fallback was used.' : '';
  const existing = data.reused === true ? `Existing ${name ? `agent ${name}` : 'agent'}` : agent;
  // Receipt details can contain arbitrary model errors, structured data, or terminal screens.
  // Keep those in structuredContent; direct callers can inspect the agent's timeline instead.
  switch (data.outcome) {
    case 'started': return terminal ? `${existing} started in ${target}.${fallback}${retainedText}` : `${existing} started. Inspect herdr: for its location.${fallback}${retainedText}`;
    case 'blocked': return `${agent} in ${target} is waiting for the user. Read ${target} and tell the user what it needs.${retainedText}`;
    case 'interrupted': return `${agent} in ${target} was interrupted during startup. Inspect its recovered session before resuming or closing it.${retainedText}`;
    case 'model-failed': return `${agent} in ${target} failed during startup. Read ${target} for the cause before deciding what to do.${retainedText}`;
    case 'exited': return `${agent} in ${target} exited during startup. Read ${target} for the cause; inspect herdr: if the terminal is no longer available.${retainedText}`;
    case 'pending': case 'still_working': return `${agent} in ${target} may still be starting. Read ${target} before retrying.${retainedText}`;
    default: return `The agent launch outcome is unknown. Inspect ${target} before retrying; reuse the same request ID.${retainedText}`;
  }
}

/** A sub-agent is a workflow-profile launch in a dedicated space with startup fallback. */
export async function startSubagent(service: Service | undefined, args: Record<string, unknown>, depth: number) {
  if (!service) throw new Error('agent.subagent is unavailable until this Pi finishes connecting to Herdr; retry shortly');
  for (const key of ['requestId', 'name', 'folder', 'profile', 'task'])
    if (typeof args[key] !== 'string' || !(args[key] as string).trim()) throw new Error(`agent.subagent needs a non-empty ${key}`);
  for (const key of ['model', 'thinking'])
    if (args[key] !== undefined && (typeof args[key] !== 'string' || !(args[key] as string).trim())) throw new Error(`agent.subagent needs a non-empty ${key}`);
  if (args.machine !== undefined && typeof args.machine !== 'string') throw new Error('agent.subagent needs a string machine');
  if (args.askUser !== undefined && typeof args.askUser !== 'boolean') throw new Error('agent.subagent needs askUser to be true or false');
  if (args.guest !== undefined && typeof args.guest !== 'boolean') throw new Error('agent.subagent needs guest to be true or false');
  if (args.fallbackModel !== undefined && args.fallbackModel !== null && (typeof args.fallbackModel !== 'string' || !args.fallbackModel.trim())) throw new Error('agent.subagent needs a non-empty fallbackModel or null');
  if (args.thinking !== undefined && !['off', 'minimal', 'low', 'medium', 'high', 'xhigh'].includes(args.thinking as string)) throw new Error('agent.subagent got an unknown thinking level');
  const input = { requestId: args.requestId as string, name: args.name as string, folder: args.folder as string, profile: args.profile as string, message: args.task as string, ...(args.machine !== undefined ? { machine: args.machine as string } : {}), ...(args.askUser !== undefined ? { askUser: args.askUser as boolean } : {}), ...(args.guest !== undefined ? { guest: args.guest as boolean } : {}), ...(args.model !== undefined ? { model: args.model as string } : {}), ...(args.thinking !== undefined ? { thinking: args.thinking as string } : {}), ...(args.fallbackModel !== undefined ? { fallbackModel: args.fallbackModel as string | null } : {}) };
  try { return await service.create(input, undefined, undefined, { depth }); }
  catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    const fields = error && typeof error === 'object' ? error as { code?: string; effect?: string; requestId?: string } : {};
    throw Object.assign(new Error(`agent.subagent refused: ${reason}`), fields);
  }
}

const herdrPlacement = (origin: { terminal: string; space: string }) =>
  `${formatOrigin(origin)}\nYour replicas and sub-agents are yours to steer and close. Agents started with the Herdr agent tool belong to the user: do not supervise, message or close them as your helpers unless the user asks.`;
const missingPlacement = 'Herdr placement is unavailable. Discover the Herdr agent tools only when the user asks to manage agents; inspect and resolve their context error before changing anything.';

function hasStarted(ctx: ExtensionContext): boolean {
  return ctx.sessionManager.getBranch().some(entry => entry.type === 'message'
    && entry.message.role === 'assistant' && entry.message.stopReason !== 'error' && entry.message.stopReason !== 'aborted');
}

export default function herdrOrchestration(pi: ExtensionAPI): void {
  // Pi exits on a long option no extension registered. Herdr's launch flags stay known even
  // while Workflow is turned off, so a replica or agent started just before still runs.
  pi.registerFlag('herdr-workflow-model', { type: 'string', description: 'Exact model requested by a Herdr workflow launch' });
  pi.registerFlag('herdr-workflow-thinking', { type: 'string', description: 'Exact thinking level requested by a Herdr workflow launch' });
  pi.registerFlag('herdr-workflow-recovery', { type: 'boolean', description: 'Herdr recovered a workflow Pi that had not completed startup' });
  pi.registerFlag('herdr-depth', { type: 'string', description: 'Nesting depth of a Herdr replica or sub-agent; set by the launch' });
  pi.registerFlag('herdr-guest', { type: 'boolean', description: 'This session is a guest in its caller’s folder' });
  pi.registerFlag('herdr-shell-hosted', { type: 'boolean', description: 'Herdr launched Pi in a shell that stays open after Pi exits' });
  pi.registerFlag(PROMPT_FLAG, { type: 'string', description: 'Opaque Herdr workflow system prompt snapshot' });
  // The env is set by the launch; the Core label is the fallback for a Pi restarted without it.
  let headlessLabel = false;
  installHeadlessGate(pi, () => process.env[HEADLESS_ENV] === '1' || headlessLabel);
  let promptReference: string | undefined;
  let rolePrompt: ReturnType<typeof readWorkflowPrompt> | undefined;
  pi.on('session_start', (event, ctx) => {
    const saved = ctx.sessionManager.getEntries().find(entry => entry.type === 'custom' && entry.customType === PROMPT_ENTRY);
    const flag = event.reason === 'startup' ? pi.getFlag(PROMPT_FLAG) : undefined;
    const reference = saved?.type === 'custom' ? saved.data : flag;
    promptReference = undefined;
    rolePrompt = undefined;
    if (!saved && reference === undefined) return;
    try {
      if (flag !== undefined && flag !== reference) throw new Error('Snapshot differs from saved session');
      if (typeof reference !== 'string') throw new Error('Invalid snapshot reference');
      rolePrompt = readWorkflowPrompt(reference, getAgentDir());
      promptReference = reference;
      if (!saved) pi.appendEntry(PROMPT_ENTRY, reference);
    } catch {
      // Session hooks report exceptions and continue. Fail closed before Pi
      // can make its first request, including in RPC and on recovery.
      try { writeSync(2, 'Herdr: Cannot read this session’s workflow system prompt snapshot. Restore it on this machine or start a new session.\n'); }
      finally { process.exit(1); }
    }
  });
  pi.on('before_agent_start', event => {
    if (rolePrompt?.mode === 'append') event.systemPromptOptions.sections.workflow_role = rolePrompt.text;
    else if (rolePrompt?.mode === 'replace') event.systemPromptOptions.customPrompt = rolePrompt.text;
  });
  // After a reboot or a lost holder, the core reopens this session in the terminal
  // instead of a bare shell. This works whether or not Workflow is turned on.
  let resume: Promise<ReturnType<typeof import('./resume.mjs').createResume>> | undefined;
  const loadResume = async () => {
    const url = new URL('./resume.mjs', import.meta.url); url.searchParams.set('load', randomUUID());
    const { createResume } = await importFresh(url.href) as typeof import('./resume.mjs');
    // Pass static dependencies in from this graph: a fresh module can still see an older cached import.
    // A core that is not reachable is retried; say so only when it keeps failing.
    return createResume(recoveryRecord, { shellHosted: pi.getFlag('herdr-shell-hosted') === true, report: (value: unknown, count: number) => {
      if (count >= 3) warnResume(value);
    } });
  };
  let resumeWarned = false;
  let followContext: ExtensionContext | undefined;
  const warnResume = (value: unknown) => {
    if (resumeWarned) return;
    resumeWarned = true;
    followContext?.ui.notify(`Herdr agents: this session will not reopen by itself after a reboot: ${value instanceof Error ? value.message : String(value)}`, 'warning');
  };
  let handoffReserved = false;
  let rpcReturn: { token: string; until: number } | undefined;
  const switchingPane = () => handoffReserved || (rpcReturn !== undefined && performance.now() < rpcReturn.until);
  let handoffSupport: Awaited<ReturnType<typeof paneHandoffSupport>>;
  let handoffRefusal: string | undefined;
  let protectedSession: string | undefined;
  let openPrompt = false;
  const paneSwitchCauses = createPaneSwitchCauses();
  const managedRpc = (ctx: ExtensionContext) => ctx.mode === 'rpc' && Number(process.env.PI_HERDR_RPC_OWNER) === process.ppid;
  const keepRpcSession = (_event: unknown, ctx: ExtensionContext) => {
    if (!managedRpc(ctx)) return;
    ctx.ui.notify('Switch to GUI v1 or TUI before opening another Pi session.', 'warning');
    return { cancel: true };
  };
  pi.on('session_before_switch', keepRpcSession);
  pi.on('session_before_fork', keepRpcSession);
  pi.on('session_before_tree', (_event, ctx) => {
    if (managedRpc(ctx) && switchingPane()) return { cancel: true };
  });
  // This RPC command is used by the local broker to fence Herdr sends before
  // closing its stdin. The broker does not forward it from the composer.
  pi.registerCommand('herdr-rpc-fence', { description: 'Reserve a managed Pi for a pane mode transition', handler: async (args, ctx) => {
    if (!managedRpc(ctx)) throw new Error('No managed GUI v2 owner.');
    const match = /^(reserve|cancel) ([a-f0-9-]{36})$/.exec(args);
    if (!match) throw new Error('Invalid pane switch reservation.');
    const [, action, token] = match;
    if (action === 'cancel') {
      if (rpcReturn?.token === token) rpcReturn = undefined;
      return;
    }
    paneSwitchCauses.forget(token);
    const snapshot = switchingPane() ? { code: 'switching', causes: [] } : openPrompt ? { code: 'dialog', causes: [] } : paneHandoffBusySnapshot(pi, ctx);
    const blocked = snapshot.code;
    if (blocked) {
      paneSwitchCauses.remember(ctx.sessionManager.getSessionId(), token, snapshot.causes);
      // Keep the original reservation status for older brokers.
      ctx.ui.setStatus('herdr-rpc-fence-reason', `${token}:${blocked}`);
      ctx.ui.setStatus('herdr-rpc-fence', `refused:${token}`);
      return;
    }
    if (ctx.sessionManager.getLeafId() !== (ctx.sessionManager.getEntries().at(-1)?.id ?? null)) {
      ctx.ui.setStatus('herdr-rpc-fence', `branch:${token}`);
      return;
    }
    // A lost response or broker task must not bar sends for the rest of the session.
    rpcReturn = { token, until: performance.now() + 15_000 };
    ctx.ui.setStatus('herdr-rpc-fence', `reserved:${token}`);
  } });
  const followSession = async (ctx: ExtensionContext) => {
    // A print-mode run (`pi -p`) ends by itself: there is no conversation to reopen.
    if (!process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET || !ctx.hasUI) return;
    // The local handoff installs a fenced recovery launcher. Don't overwrite
    // it with a plain Pi command while an RPC writer could still exist.
    if (ctx.mode === 'rpc' && process.env.PI_HERDR_RPC_OWNER) return;
    if (process.env.PI_HERDR_PANE_RECOVERY) {
      const session = ctx.sessionManager.getSessionId();
      protectedSession ??= session;
      if (session === protectedSession) return;
      delete process.env.PI_HERDR_PANE_RECOVERY;
    }
    followContext = ctx;
    try {
      const tracker = await (resume ??= loadResume());
      const flags = Object.fromEntries([...HERDR_SESSION_FLAGS, 'herdr-guest'].map(name => [name, name === PROMPT_FLAG ? promptReference : pi.getFlag(name)]));
      await tracker.update({
        sessionFile: ctx.sessionManager.getSessionFile(), flags, started: hasStarted(ctx),
        // What the recovered Pi must be: the same model, thinking level and folder it has now.
        model: ctx.model ? `${ctx.model.provider}/${ctx.model.id}` : undefined, thinking: pi.getThinkingLevel(), folder: ctx.cwd,
      });
    } catch (value) {
      warnResume(value);
    }
  };
  // Not awaited: a slow core must not hold up Pi's start or the end of a turn. The record is
  // sent at once here, before any model call (see before_agent_start below), and again on every
  // change. The core keeps it durably, so nothing needs re-sending on each turn: an unchanged
  // state costs no call. A Pi started from a shell becomes the terminal's foreground a moment
  // after it starts, so the end of a turn is a second chance to set it.
  pi.on('session_start', async (_event, ctx) => { void followSession(ctx); });
  // Pi emits this after all session-start hooks. A recovered root that fails
  // before then still belongs to Core's startup retry path.
  pi.on('resources_discover', (_event, ctx) => {
    if (ctx.mode !== 'tui' || !process.env.HERDR_PI_LOGIN_EXEC) return;
    void (resume ??= loadResume()).then(tracker => tracker.initialized()).catch(() => {
      // The next record update retries; a deliberate quit also confirms readiness.
    });
  });
  pi.on('agent_end', async (_event, ctx) => { void followSession(ctx); });
  pi.on('model_select', async (_event, ctx) => { void followSession(ctx); });
  pi.on('thinking_level_select', async (_event, ctx) => { void followSession(ctx); });
  // The record exists before the first model call of a started Pi, so a loss during that call is covered.
  pi.on('before_agent_start', async () => {
    try { await (await resume)?.settled(2000); }
    catch { /* The record is retried in the background. */ }
  });
  const signals = process.env.HC_TERMINAL_ID ? watchShutdownSignals() : undefined;
  const shuttingDown = (ctx: ExtensionContext) => signals?.signalled || (managedRpc(ctx) && process.stdin.readableEnded);
  let streamAbort: { message: unknown; source: 'shutdown' | 'user' } | undefined;

  pi.on('message_end', (event, ctx) => {
    if (event.message.role !== 'assistant' || event.message.stopReason !== 'aborted') return;
    // A user stop may have produced its abort before a later shutdown signal.
    streamAbort = { message: event.message, source: shuttingDown(ctx) ? 'shutdown' : 'user' };
  });
  pi.on('agent_settled', (event, ctx) => {
    const abort = streamAbort;
    streamAbort = undefined;
    if (!signals || !ctx.hasUI || !event.aborted || switchingPane()) return;
    const branch = ctx.sessionManager.getBranch();
    const last = lastTurnMessage(branch);
    if (!last || abortSourceOf(branch)) return;
    // message_end runs before the transcript append. By settlement the message
    // has an ID, and shutdown still awaits session.abort() before losing the writer.
    const source = abort?.message === last.message ? abort?.source
      : awaitingResponse(last.message) ? (shuttingDown(ctx) ? 'shutdown' : 'user') : undefined;
    if (source) pi.appendEntry(ABORT_SOURCE_ENTRY, { messageId: last.id, source });
  });

  // Preserve the first-task guard for crash or ambiguous transcripts. A saved
  // shutdown abort is direct evidence that even a first task was already sent.
  const canContinue = (ctx: ExtensionContext) => {
    const branch = ctx.sessionManager.getBranch();
    return interruptedTurn(branch) && (hasStarted(ctx) || abortSourceOf(branch) === 'shutdown');
  };
  let recoveryTimer: ReturnType<typeof setTimeout> | undefined;
  let recoveryScheduled = false;
  pi.on('session_start', async (event, ctx) => {
    // The GUI v2 broker adds the flag only on recovery; switching to it does not.
    if (event.reason !== 'startup' || recoveryScheduled || !pi.getFlag('herdr-workflow-recovery')
      || !process.env.HC_TERMINAL_ID || !ctx.hasUI || !canContinue(ctx)) return;
    recoveryScheduled = true;
    const leaf = ctx.sessionManager.getLeafId();
    // Let Pi finish starting first. Do not send if the user already changed the turn.
    recoveryTimer = setTimeout(() => {
      recoveryTimer = undefined;
      if (shuttingDown(ctx) || !ctx.isIdle() || ctx.sessionManager.getLeafId() !== leaf) return;
      try { pi.sendUserMessage(RESUME_TURN_PROMPT); }
      catch (value) { ctx.ui.notify(`Herdr agents: could not continue the interrupted turn: ${value instanceof Error ? value.message : String(value)}`, 'warning'); }
    }, 500).unref();
  });
  pi.on('session_shutdown', async (event, ctx) => {
    clearTimeout(recoveryTimer);
    if (switchingPane() || ctx.mode === 'rpc') return;
    try {
      // A TUI returned by Stereo may still be using its recovery record.
      // Refresh its shell cwd on quit, even before a new record is needed.
      if (event.reason === 'quit' && process.env.HERDR_PI_LOGIN_EXEC) resume ??= loadResume();
      await (await resume)?.shutdown(event.reason);
    } catch { /* Core still has its last known folder and fallback. */ }
  });
  // Pending-work publishers change independently of Pi turns, so reconcile while
  // idle too. Hold before a turn starts, closing the gap before its first snapshot.
  let sleepHold: ReturnType<typeof import('./sleep-hold.mjs').createSleepHold> | undefined;
  let sleepTimer: ReturnType<typeof setInterval> | undefined;
  let sleepWarned = false;
  pi.on('session_start', async (_event, ctx) => {
    if (!process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET || !ctx.hasUI) return;
    const url = new URL('./sleep-hold.mjs', import.meta.url); url.searchParams.set('load', randomUUID());
    const { createSleepHold } = await importFresh(url.href) as typeof import('./sleep-hold.mjs');
    sleepHold = createSleepHold({ events: pi.events, terminal: process.env.HC_TERMINAL_ID, rpc: ctx.mode === 'rpc', report: (error: unknown) => {
      if (sleepWarned) return;
      sleepWarned = true;
      ctx.ui.notify(`Herdr sleep hold failed: ${error instanceof Error ? error.message : String(error)}`, 'warning');
    } });
    await sleepHold.update();
    sleepTimer = setInterval(() => { void sleepHold?.update(); }, 1000);
    sleepTimer.unref();
  });
  pi.on('before_agent_start', async () => { await sleepHold?.working(); });
  pi.on('agent_settled', async () => { await sleepHold?.settled(); });
  pi.on('session_shutdown', async () => {
    if (sleepTimer) clearInterval(sleepTimer);
    await sleepHold?.shutdown();
    sleepHold = undefined;
  });
  // Read on every reload, not through a cached helper module.
  let workflowEnabled = true;
  try {
    const features = JSON.parse(readFileSync(path.join(getAgentDir(), 'herdr-features.json'), 'utf8'));
    workflowEnabled = features.version === 1 && features.workflow === true;
  } catch (error) {
    workflowEnabled = (error as NodeJS.ErrnoException).code === 'ENOENT';
  }
  if (!workflowEnabled) {
    // No orchestration tools or bridge when disabled, but an existing profiled
    // session still gets its snapshot and Herdr placement on resume.
    pi.on('before_agent_start', async (event, ctx) => {
      if (!rolePrompt || !process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET) return;
      const { AppClient } = await import('./client.mjs');
      const { bindPlacement } = await import('./orchestration.mjs');
      const placement = new AppClient(bindPlacement, process.pid, ctx.sessionManager.getSessionId(), { rpc: ctx.mode === 'rpc' });
      try { event.systemPromptOptions.sections.herdr = herdrPlacement(await placement.context()); }
      catch { event.systemPromptOptions.sections.herdr = missingPlacement; }
      finally { placement.close(); }
    });
    return;
  }
  // Agents the user starts are depth 0. Each replica or sub-agent is one level deeper than its caller.
  const depth = () => { const value = Number(pi.getFlag('herdr-depth') ?? 0); return Number.isSafeInteger(value) && value > 0 ? value : 0; };
  let selectionError: ((ctx: ExtensionContext) => string | undefined) | undefined;
  let client: InstanceType<typeof import('./client.mjs').AppClient> | undefined;
  let service: InstanceType<typeof import('./orchestration.mjs').Orchestrator> | undefined;
  let ipc: Awaited<ReturnType<typeof import('./ipc.mjs').startAgentIpc>> | undefined;
  let inspection: ReturnType<typeof import('./inspect.mjs').createInspection> | undefined;
  let startup: 'pending' | 'started' | 'failed' | 'interrupted' = 'pending';
  let error: string | undefined;
  let ownerSession: string | undefined;
  let helperSession: string | undefined;
  let launchAssignment: ReturnType<typeof import('./inspect.mjs').launchAssignmentLabel> = {};
  let publishing = Promise.resolve();
  let lastPublication = '';
  let activeContext: ExtensionContext | undefined;
  type OwnershipReceiver = { version: 1; root?: 1; receive(event: import('./ipc.mjs').OwnershipEvent): unknown };
  function ownershipReceiver(): OwnershipReceiver | undefined {
    let count = 0, receiver: OwnershipReceiver | undefined;
    pi.events.emit('herdr:ownership-event', { provide(api: unknown) {
      count++;
      if (api && typeof api === 'object' && 'version' in api && api.version === 1 && 'receive' in api && typeof api.receive === 'function') {
        receiver = api as OwnershipReceiver;
      }
    } });
    return count === 1 ? receiver : undefined;
  }
  pi.events.on('herdr:bridge', (request: unknown) => {
    if (!client || !request || typeof request !== 'object') return;
    const provide = (request as { provide?: unknown }).provide;
    if (typeof provide !== 'function') return;
    const current = client, orchestrator = service;
    // Local checks refuse before anything is recorded or sent, so a refusal keeps its own reason
    // instead of becoming a tracked request with an unknown outcome.
    const prepare = (name: string, args: Record<string, unknown>) => {
      if (!BRIDGE_COMMANDS.includes(name)) throw new Error('Unsupported Herdr bridge command');
      if (client !== current) throw new Error('Herdr bridge changed; reload or retry the read');
      if (name === 'agent.ownership') return () => current.ownership(args);
      if (name === 'agent.helper-locate') return () => current.helperLocate(args);
      if (name !== 'agent.replicate' && name !== 'agent.subagent') return () => current.command(name, args);
      const child = depth() + 1;
      if (name === 'agent.replicate') return () => current.replicate({ ...args, depth: child });
      return () => startSubagent(orchestrator, args, child);
    };
    const invoke = (name: string, args: Record<string, unknown>) => prepare(name, args)();
    const ensureCurrent = () => { if (client !== current) throw new Error('Herdr bridge changed; reacquire it for the current session'); };
    provide({ version: 1, command: invoke,
      origin() { ensureCurrent(); return current.context(); },
      ownershipReport(args: Parameters<typeof current.ownershipReport>[0]) {
        ensureCurrent();
        return current.ownershipReport(args);
      },
      commandTracked(name: string, args: Record<string, unknown>, options: { toolCallId?: string | null } = {}) {
        ensureCurrent();
        if (options.toolCallId != null && (typeof options.toolCallId !== 'string' || !options.toolCallId)) throw new Error('Invalid tool call ID');
        const run = prepare(name, args);
        return current.tracked(name, options.toolCallId, run);
      },
      recovery: {
        list() { ensureCurrent(); return current.recoveryList(); },
        ack(input: { items: { id: string; revision: string }[] }) { ensureCurrent(); return current.recoveryAck(input); },
      },
    });
  });
  pi.events.on('herdr:teleport-ownership', (request: unknown) => {
    if (!client || !request || typeof request !== 'object') return;
    const provide = (request as { provide?: unknown }).provide;
    if (typeof provide !== 'function') return;
    const current = client;
    provide({ version: 1, command(action: string, args: Record<string, unknown>) {
      if (client !== current) throw new Error('Herdr bridge changed; reacquire it for the current session');
      if (!['prepare', 'abort', 'arrive'].includes(action)) throw new Error('Invalid helper handoff action');
      return current.teleportOwnership(action, args);
    } });
  });
  const report = (ctx: ExtensionContext, value: unknown) => ctx.ui.notify(`Herdr agents: ${value instanceof Error ? value.message : String(value)}`, 'warning');
  const publish = (ctx: ExtensionContext) => {
    publishing = publishing.catch(() => {}).then(async () => {
      const session = ctx.sessionManager.getSessionId();
      if (!client || !activeContext || ownerSession !== session) return;
      const available = ctx.scopedModels.length ? ctx.scopedModels.map(item => item.model) : ctx.modelRegistry.getAvailable();
      const models = [...new Map(available.map(model => [`${model.provider}/${model.id}`, { id: `${model.provider}/${model.id}`, name: model.name }])).values()];
      const hc = client.hc;
      const route = ipc ? { inspect: 1, deadline: 1, handoffLiveness: 1, socket: ipc.socket, token: ipc.token, node: process.execPath, request: fileURLToPath(new URL('./request.mjs', import.meta.url)), hc } : {};
      const receiver = ipc && ownershipReceiver();
      const ownership = receiver ? { ownershipEvents: 1, ...(receiver.root === 1 ? { ownershipRoot: 1 } : {}) } : {};
      const naming = ipc && typeof pi.setSessionName === 'function'
        ? { rename: 1, sessionName: ctx.sessionManager.getSessionName() ?? null } : {};
      const rpcOwner = ctx.mode === 'rpc' && Number(process.env.PI_HERDR_RPC_OWNER) === process.ppid ? process.ppid : undefined;
      const file = ctx.sessionManager.getSessionFile();
      const refusal = handoffRefusal ?? (handoffSupport ? paneHandoffComponentRefusal(pi) : undefined);
      const paneSwitch = handoffSupport && !refusal ? {
        rpcCapable: 1, rpcSaved: Boolean(file && statSync(file, { throwIfNoEntry: false })?.isFile()),
        ...(openPrompt ? { rpcDialog: true } : {}),
      } : {};
      const label = { version: 1, pid: process.pid, session, models, startup, ...route, ...naming, ...ownership, ...launchAssignment,
        ...paneSwitch, ...(refusal ? { rpcRefusal: refusal } : {}),
        ...(rpcOwner ? { rpcOwner, ...(ipc ? { rpcSend: 1 } : {}) } : {}),
        ...(helperSession ? { helperSession } : {}), ...(error ? { error } : {}) };
      const serialized = JSON.stringify(label);
      if (serialized === lastPublication) return;
      await client.publish(label);
      lastPublication = serialized;
    });
    return publishing;
  };
  // The IDE receiver may finish session initialization after the managed extension.
  pi.events.on('herdr:ownership-event-ready', async () => {
    const ctx = activeContext;
    if (ctx) try { await publish(ctx); } catch (value) { report(ctx, value); }
  });
  // Stereo mounts asynchronously and may initialize after orchestration.
  // Refresh the label when its non-mutating readiness probe can answer.
  pi.events.on('herdr:rpc-pane-support-changed', async () => {
    const ctx = activeContext;
    if (ctx && handoffSupport) try { await publish(ctx); } catch (value) { report(ctx, value); }
  });
  const loadIpcModules = () => {
    const generation = randomUUID();
    const load = (file: string) => {
      const url = new URL(file, import.meta.url);
      url.searchParams.set('load', generation);
      return importFresh(url.href);
    };
    return Promise.all([
      load('./client.mjs') as Promise<typeof import('./client.mjs')>,
      load('./orchestration.mjs') as Promise<typeof import('./orchestration.mjs')>,
      load('./ipc.mjs') as Promise<typeof import('./ipc.mjs')>,
      load('./inspect.mjs') as Promise<typeof import('./inspect.mjs')>,
    ]);
  };
  let ipcModules: ReturnType<typeof loadIpcModules> | undefined;
  let importWarned = false;
  let createInspection: typeof import('./inspect.mjs').createInspection | undefined;
  const initialize = async (ctx: ExtensionContext) => {
    if (!process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET) return;
    let modules;
    try { modules = await (ipcModules ??= loadIpcModules()); }
    catch {
      if (!importWarned) {
        importWarned = true;
        ctx.ui.notify('Herdr messaging could not load. Run /reload after the App reinstalls the extension.', 'warning');
      }
      return;
    }
    const [{ AppClient, ownsTerminal, workflowSelectionError }, { Orchestrator, bindPlacement },
      { startAgentIpc }, inspectionModule] = modules;
    createInspection = inspectionModule.createInspection;
    activeContext = undefined;
    await publishing.catch(() => {});
    await ipc?.stop(); ipc = undefined;
    client?.close();
    client = undefined; service = undefined; inspection = undefined; selectionError = undefined; lastPublication = '';
    const session = ctx.sessionManager.getSessionId();
    if (session !== ownerSession) { paneSwitchCauses.clear(); startup = 'pending'; error = undefined; ownerSession = session; }
    const rpc = ctx.mode === 'rpc';
    const candidate = new AppClient(bindPlacement, process.pid, session, { recoveryRoot: path.join(getAgentDir(), 'herdr-orchestration', 'recovery'), rpc });
    const owner = await candidate.terminal(undefined, rpc ? ['keep'] : ['keep', 'argv'])
      .catch((error: unknown) => { candidate.close(); throw error; });
    // A nested Pi, such as a replicate copy behind a wrapper shell, does not own
    // the terminal it inherited. It stays inactive instead of warning on every publication.
    if (!ownsTerminal(owner, process.pid, rpc)) { candidate.close(); return; }
    client = candidate;
    headlessLabel = owner.labels?.[HEADLESS_LABEL] === 'true';
    handoffSupport = undefined;
    handoffRefusal = undefined;
    if (ctx.mode === 'tui' && pi.getFlag('herdr-shell-hosted') === true) {
      if (owner.labels?.['herdr.launch-target'] === 'ssh') {
        handoffRefusal = 'SSH chats still run inside a shell and cannot use GUI v2. Use TUI.';
      } else if (process.platform === 'linux' && owner.labels?.['herdr.launch-target'] === 'local') {
        handoffRefusal = 'This Pi is running inside a shell. Update the local Herdr Core before quitting and reopening it from Previous sessions.';
      } else {
        // Older panes may not have a target label. The App can give more
        // specific migration advice using the terminal's qualified address.
        handoffRefusal = process.platform === 'linux'
          ? 'This Pi is running inside a shell and cannot use GUI v2. Use TUI.'
          : 'GUI v2 needs a Linux Pi host. Use GUI v1 or TUI on this machine.';
      }
    } else if (ctx.mode === 'tui' && owner.pid === process.pid) {
      try { handoffSupport = await paneHandoffSupport(pi, ctx, owner, promptReference); }
      catch (value) {
        const message = value instanceof Error ? value.message : '';
        handoffRefusal = message.startsWith('GUI v2 ') || message.startsWith('This Pi ') ? message : 'GUI v2 could not verify this Pi launch. Reopen the saved session and try again.';
      }
    }
    selectionError = ctx => workflowSelectionError(pi.getFlag('herdr-workflow-model'), pi.getFlag('herdr-workflow-thinking'), ctx.model, pi.getThinkingLevel());
    // /reload must never reopen the fallback window of an already-started agent.
    // Session history also proves success when publishing the label was interrupted.
    if (hasStarted(ctx)) startup = 'started';
    helperSession = owner.labels?.['herdr.helper-owner'] ? session : undefined;
    try {
      const previous = JSON.parse(owner.labels?.['herdr.pi'] ?? '{}');
      if (helperSession && previous.version === 1) {
        const first = previous.helperSession ?? previous.session;
        if (typeof first === 'string' && first) helperSession = first;
      }
      if (previous.pid === process.pid && previous.session === session && previous.startup === 'started') startup = 'started';
    } catch { /* An unrelated/malformed label cannot establish successful startup. */ }
    const currentClient = candidate;
    launchAssignment = inspectionModule.launchAssignmentLabel(session, owner.labels);
    inspection = createInspection(ctx, options => collectPending(pi.events, options));
    const currentSession = () => {
      if (ownerSession !== session || ctx.sessionManager.getSessionId() !== session) throw new Error('The Pi session changed; inspect the agent again');
    };
    ipc = await startAgentIpc({ pid: process.pid, session, terminal: process.env.HC_TERMINAL_ID,
      handoffRefusalCode: (error: unknown) => error instanceof PaneHandoffRefusal ? error.code : undefined,
      paneSwitch: (proof, generation, cancelled) => paneSwitchRequest({
        store: paneSwitchCauses, events: pi.events, session, proof, generation, cancelled,
        verify: async () => {
          const owner = await currentClient.owner();
          return owner.state === 'live' && client === currentClient && activeContext === ctx && ownerSession === session && ctx.sessionManager.getSessionId() === session;
        },
      }),
      prepareOwnership: async event => {
        const owner = await currentClient.owner();
        return cancelled => {
          if (owner.state !== 'live' || owner.address !== process.env.HC_TERMINAL_ID || client !== currentClient || activeContext !== ctx
              || ctx.sessionManager.getSessionId() !== session || switchingPane()) {
            return { state: 'refused', reason: 'The recipient Pi session changed' };
          }
          const receiver = ownershipReceiver();
          if (!receiver) return { state: 'refused', reason: 'The ownership receiver is unavailable; reload Pi' };
          if (cancelled()) return { state: 'refused', reason: 'The ownership event expired before delivery' };
          if (event.kind === 'probe') return { state: 'ready', ...(receiver.root === 1 ? { root: 1 } : {}) };
          if ((event.kind === 'loss' || event.kind === 'moved') && event.newOwner === null && receiver.root !== 1) {
            return { state: 'refused', reason: 'The Pi receiver does not support independent agents; reload Pi' };
          }
          return cancelled()
            ? { state: 'refused', reason: 'The ownership event expired before delivery' }
            : receiver.receive(event);
        };
      },
      validate: async () => {
        await currentClient.owner();
        if (switchingPane()) throw new Error('Pi is switching view modes; inspect it again before sending.');
        if (ownerSession !== session || ctx.sessionManager.getSessionId() !== session) throw new Error('The Pi session changed; inspect the agent again');
        if (startup !== 'started') throw new Error('The Pi agent has not completed startup');
      },
      inspect: async (params: Parameters<NonNullable<typeof inspection>['timeline']>[0]) => {
        await currentClient.owner(); currentSession();
        return inspection!.timeline(params);
      },
      history: async (params: Parameters<NonNullable<typeof inspection>['history']>[0]) => {
        await currentClient.owner(); currentSession();
        return inspection!.history(params);
      },
      validateRename: async () => {
        const current = await currentClient.owner();
        if (current.state !== 'live') throw new Error('This Pi is no longer running; the session was not renamed');
      },
      rename: (name: string) => {
        currentSession();
        const file = ctx.sessionManager.getSessionFile();
        // Pi keeps brand-new sessions in memory until a conversation exists.
        if (!file || !statSync(file, { throwIfNoEntry: false })?.isFile()) {
          throw new Error('Pi has not saved this session yet. Rename it after the first exchange.');
        }
        if (ctx.sessionManager.getSessionName() !== name) pi.setSessionName(name);
        const actual = ctx.sessionManager.getSessionName();
        if (actual !== name) throw new Error('Pi did not confirm the requested session name');
        return actual;
      },
      submit: (message: string) => {
        if (switchingPane()) throw new Error('Pi is switching view modes; inspect it again before sending.');
        pi.sendUserMessage(message, { deliverAs: 'steer' });
      },
      submitFollowUp: managedRpc(ctx) ? (message: string) => {
        if (switchingPane()) throw new Error('Pi is switching view modes; inspect it again before sending.');
        pi.sendUserMessage(message, { deliverAs: 'followUp' });
      } : undefined,
      handoff: async (disconnected: () => boolean, attempt: string | undefined, setStage: (stage: string) => void) => {
        setStage('owner');
        const owner = await currentClient.owner();
        currentSession();
        if (owner.pid !== process.pid) throw new PaneHandoffRefusal('unavailable');
        if (handoffReserved) throw new PaneHandoffRefusal('switching');
        if (attempt) paneSwitchCauses.forget(attempt);
        const check = () => {
          currentSession();
          if (disconnected()) throw new Error('The pane stopped waiting for the mode switch.');
          if (openPrompt) throw new PaneHandoffRefusal('dialog');
          let causes: Array<{type: string, token?: string}> = [];
          if (inspection?.timeline({ onHandoff: snapshot => { causes = snapshot; } }).pendingQuestion) {
            const refusal = new PaneHandoffRefusal('dialog');
            refusal.causes = causes;
            throw refusal;
          }
          return preparePaneHandoff(pi, ctx, handoffSupport);
        };
        const before = owner.labels?.['herdr.view'] === 'gui' ? 'gui' : 'tui';
        handoffReserved = true;
        let fence: ReturnType<typeof paneInputFence> | undefined;
        try {
          // A broker failure belongs to the previous switch. Do not leave it
          // visible alongside this attempt's own refusal, even before a commit.
          if (ctx.mode === 'tui' && owner.labels?.['herdr.rpc.error']) {
            await currentClient.labels({ 'herdr.rpc.error': '' }).catch(() => { /* Keep this attempt's own result. */ });
          }
          setStage('readiness');
          await waitForPaneHandoff(pi, check);
          setStage('fence-prepare');
          fence = paneInputFence(ctx.ui);
          await fence.prepare();
          setStage('readiness');
          const { stereo, ...plan } = check();
          setStage('stereo-stage');
          const staged = stereo({ ...plan, ...(attempt && { attempt }) }, getAgentDir(), currentClient.hc, before, fence.nonce);
          setStage('fence-commit');
          await fence.commit(staged.recover);
          setStage('readiness');
          check();
          setStage('shutdown');
          process.once('exit', code => { if (code === 0) staged.start(); });
          ctx.shutdown();
        } catch (error) {
          try { await fence?.cancel(); }
          catch {
            setStage('cleanup');
            throw new Error('Core did not release its input reservation. The original Pi is still running.', { cause: error });
          }
          finally { handoffReserved = false; }
          if (error instanceof PaneHandoffRefusal && attempt && client === currentClient && ownerSession === session && ctx.sessionManager.getSessionId() === session) {
            paneSwitchCauses.remember(session, attempt, error.causes);
          }
          throw error;
        } finally {
          try { fence?.close(); }
          catch (error) { setStage('cleanup'); throw error; }
        }
      },
      report: (value: unknown) => report(ctx, value),
    });
    service = new Orchestrator(client, path.join(getAgentDir(), 'herdr-orchestration', 'requests'));
    if (startup !== 'started' && pi.getFlag('herdr-workflow-recovery') && abortSourceOf(ctx.sessionManager.getBranch()) !== 'shutdown') {
      // The first task may not have been saved. Do not silently replay it or
      // launch a fallback after the original process was lost.
      startup = 'interrupted';
      error = selectionError(ctx) ?? 'Pi was recovered before its first successful response. Inspect the recovered session before resuming the task or closing this agent.';
      ctx.ui.notify(error, 'warning');
    } else if (startup !== 'started' && selectionError(ctx)) {
      startup = 'failed'; error = selectionError(ctx);
      ctx.ui.notify(error!, 'error');
    }
    activeContext = ctx;
    await publish(ctx);
    const fence = process.env.PI_HERDR_PANE_FENCE;
    if (ctx.mode === 'tui' && fence && owner.pid === process.pid) {
      await acknowledgePaneInput(fence);
      await currentClient.labels({
        'herdr.view': process.env.PI_HERDR_PANE_VIEW === 'gui' ? 'gui' : 'tui',
        'herdr.rpc.transition': '', 'herdr.rpc.error': process.env.PI_HERDR_PANE_ERROR ?? '',
      });
      delete process.env.PI_HERDR_PANE_FENCE;
      delete process.env.PI_HERDR_PANE_VIEW;
      delete process.env.PI_HERDR_PANE_ERROR;
    }
  };
  pi.on('session_start', async (_event, ctx) => { try { await initialize(ctx); } catch (value) { report(ctx, value); } });
  pi.on('before_agent_start', async event => { inspection?.event(event); });
  pi.on('message_end', async event => { inspection?.event(event); });
  pi.on('tool_execution_start', async event => { inspection?.event(event); });
  pi.on('tool_execution_end', async event => { inspection?.event(event); });
  const publishDialog = async (event: Parameters<NonNullable<typeof inspection>['event']>[0], ctx: ExtensionContext) => {
    openPrompt = event.type === 'ui_prompt_start';
    inspection?.event(event);
    if (handoffSupport && activeContext) try { await publish(ctx); } catch (value) { report(ctx, value); }
  };
  pi.on('ui_prompt_start', publishDialog);
  pi.on('ui_prompt_end', publishDialog);
  pi.on('agent_settled', async event => { inspection?.event(event); });
  const restoreInspection = (_event: unknown, ctx: ExtensionContext) => {
    if (inspection && createInspection) inspection = createInspection(ctx, options => collectPending(pi.events, options));
  };
  pi.on('session_tree', restoreInspection);
  pi.on('session_compact', restoreInspection);
  pi.on('input', async (_event, ctx) => {
    if (startup === 'started' || !selectionError) return;
    const failure = selectionError(ctx);
    if (!failure) return;
    startup = 'failed'; error = failure;
    ctx.ui.notify(failure, 'error');
    try { await publish(ctx); } catch (value) { report(ctx, value); }
    return { action: 'handled' };
  });
  pi.on('session_info_changed', async (_event, ctx) => { try { await publish(ctx); } catch (value) { report(ctx, value); } });
  pi.on('model_select', async (_event, ctx) => { try { await publish(ctx); } catch (value) { report(ctx, value); } });
  pi.on('before_agent_start', async (event, ctx) => {
    if (!process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET) return;
    try {
      if (!client || !service) await initialize(ctx);
      // A nested Pi has no Herdr placement of its own and gets no Herdr prompt section.
      if (!client) return;
      const origin = await client.context();
      await publish(ctx);
      event.systemPromptOptions.sections.herdr = herdrPlacement(origin);
    } catch (value) {
      event.systemPromptOptions.sections.herdr = missingPlacement;
    }
  });
  pi.on('message_end', async (event, ctx) => {
    if (event.message.role !== 'assistant' || !client) return;
    const message = event.message;
    if (message.stopReason === 'error') { if (startup !== 'started') error = message.errorMessage ?? 'The first model response failed'; return; }
    if (message.stopReason === 'aborted') return;
    startup = 'started'; error = undefined;
    try { await publish(ctx); } catch (value) { report(ctx, value); }
  });
  pi.on('agent_settled', async (event, ctx) => {
    if (!client || startup === 'started' || startup === 'interrupted' || event.aborted || !error) return;
    startup = 'failed';
    try { await publish(ctx); } catch (value) { report(ctx, value); }
  });
  // Keep the last label after exit: the app rejects its stale PID for catalogs and
  // mutations, while the startup observer can distinguish success from early exit.
  pi.on('session_shutdown', async () => { activeContext = undefined; await publishing.catch(() => {}); await ipc?.stop(); ipc = undefined; client?.close(); client = undefined; service = undefined; });

  const namespace = { name: 'Herdr', description: 'Start and wait for the user’s independent agents in Herdr App', instructions: 'Start independent agents for the user only at the user’s request or as the orchestrator of a series of tasks the user gave you. For your own work use replicate or subagent. Keep user-owned agents running after your task ends.' };
  const outputSchema = Type.Object({}, { additionalProperties: true });
  function register<T extends TSchema>(name: string, description: string, promptGuidelines: string[], parameters: T, execute: (args: Static<T>, signal?: AbortSignal, update?: (data: unknown) => void) => Promise<unknown>) {
    pi.registerTool({
      name, label: name === 'agent' ? 'Herdr agent' : name.replaceAll('_', ' '), description, promptGuidelines, parameters, outputSchema,
      // Deferred tools remain searchable and callable even when inactive. Project the
      // headless mark into exposure too, including a label learned at session start.
      get exposure() { return name === 'agent' && (process.env[HEADLESS_ENV] === '1' || headlessLabel) ? 'hidden' : 'deferred'; },
      namespace, executionMode: 'sequential',
      renderCall(args, theme) {
        const identity = (args as Record<string, unknown>).name ?? (args as Record<string, unknown>).terminal ?? '';
        return new Text(theme.fg('toolTitle', `${name === 'agent' ? 'Herdr agent' : name}${identity ? ` · ${stripVTControlCharacters(String(identity))}` : ''}`), 0, 0);
      },
      renderResult(result, options, theme, context) {
        if (context.isError && (!result.details || typeof result.details !== 'object' || Object.keys(result.details).length === 0)) return new Text(theme.fg('error', result.content.filter(item => item.type === 'text').map(item => stripVTControlCharacters(item.text)).join('\n')), 0, 0);
        const data = (result.details ?? {}) as Record<string, any>;
        const clean = (value: unknown) => stripVTControlCharacters(String(value ?? ''));
        const lines = [clean(data.outcome ?? data.status ?? data.state ?? 'Applied') + (data.model ? ` · ${clean(data.model)}` : '')];
        if (data.terminal) lines.push(clean(data.terminal));
        if (data.detail || data.message || data.error || data.startupError) lines.push(clean(data.detail ?? data.error ?? data.startupError ?? data.message));
        if (data.retainedPrimary?.terminal) lines.push(`Primary retained: ${clean(data.retainedPrimary.terminal)}`);
        if (options.expanded) {
          if (data.pid) lines.push(`Pi PID ${clean(data.pid)} · session ${clean(data.session)}`);
          if (data.space) lines.push(`Space ${clean(data.space)}`);
        }
        return new Text(theme.fg(context.isError ? 'error' : 'toolOutput', lines.join('\n')), 0, 0);
      },
      annotations: { readOnlyHint: false, destructiveHint: false, openWorldHint: true, idempotentHint: true },
      async execute(_call, args, signal, onUpdate) {
        if (!client || !service) throw new Error('Herdr agent context is unavailable. Run this Pi as the foreground process of a Herdr App terminal and reload Pi.');
        const data = await execute(args, signal, value => onUpdate?.({ content: [{ type: 'text', text: formatAgentOutcome(value) }], details: value }));
        const outcome = data && typeof data === 'object' && 'outcome' in data ? data.outcome : undefined;
        const isError = ['unknown', 'interrupted', 'model-failed', 'exited', 'still_working', 'unconfirmed'].includes(String(outcome));
        return { content: [{ type: 'text', text: formatAgentOutcome(data) }], details: data, structuredContent: JSON.parse(JSON.stringify(data)), isError };
      },
    });
  }
  register('agent', 'Use agent to start a separate, independent agent when the user explicitly asks for one. It starts in a new Herdr space and belongs to the user. The first message is submitted at launch; a profile\'s fallback model is used only when startup fails before the first successful response.', [
    'Use agent only when the user explicitly asks for a separate, independent agent. For work whose result you need, use subagent or replicate.',
    'Read herdr:profiles before choosing a profile, and choose the profile whose description fits the task, or the one the user names. Use an explicit model override only when the user names a model.',
    'Choose a stable unique requestId, such as the issue ID when the task has one. After an interruption, reuse the same requestId and inputs; never retry an unconfirmed launch under a new key.',
    'Tell the user where each agent is and report a launch that did not start, with its reason. Do not supervise, message or close the user\'s agents unless the user asks.',
  ], Type.Object({
    requestId: Type.String({ minLength: 1, description: 'Stable unique task key, such as its issue ID. Reuse the same key and inputs after interruption; do not choose a new key to retry an unknown launch.' }),
    name: Type.String({ minLength: 1, description: 'Visible agent name; it also names the agent’s new space and tab.' }),
    message: Type.String({ minLength: 1, description: 'First task message. Include its accepted task link when it has one.' }),
    folder: Type.String({ minLength: 1, description: 'Absolute repository folder on the target machine.' }),
    profile: Type.String({ minLength: 1, description: 'Workflow profile ID; read herdr:profiles for the current profiles and what each is for.' }),
    machine: Type.Optional(Type.String({ description: 'Configured machine for the agent’s new space; default this Pi’s machine. Empty string selects the app’s local machine.' })),
    model: Type.Optional(Type.String({ minLength: 1, description: 'Explicit provider/model override. Default the profile’s primary model.' })),
    fallbackModel: Type.Optional(Type.Union([Type.String({ minLength: 1 }), Type.Null()], { description: 'Startup-only provider/model override. Null disables fallback; omitted uses the profile.' })),
    thinking: Type.Optional(Type.Union(['off', 'minimal', 'low', 'medium', 'high', 'xhigh'].map(value => Type.Literal(value)), { description: 'Thinking override. Default the profile’s level.' })),
  }), (args, signal, update) => service!.create(args, signal, update));

}
