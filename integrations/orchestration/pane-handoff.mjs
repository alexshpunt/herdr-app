import { accessSync, constants, readFileSync, realpathSync, statSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { hasPaneHandoffWork } from './pending.mjs';
import { supportsPaneInputFence } from './pane-input-fence.mjs';

import { HERDR_SESSION_FLAGS, PROMPT_FLAG } from './workflow-prompt.mjs';

const SUPPORTED_PI = '1.8.0';
const HANDLED_FLAGS = [...HERDR_SESSION_FLAGS, 'herdr-workflow-recovery'];
const CONTINUED_VALUE_FLAGS = new Set(['--session-dir', '--tui-mode', '--use-theme', '--agent-dir']);
const MODE_VALUE_FLAGS = new Set(['--model', '--provider', '--thinking', '--name', '-n', '--session', '--session-id', '--fork']);
const MODE_FLAGS = new Set(['-c', '--continue', '-r', '--resume']);

async function piArguments(argv) {
  const entry = realpathSync(argv[1]);
  const dist = path.join(path.dirname(entry), '..');
  const metadata = JSON.parse(readFileSync(path.join(dist, '..', 'package.json'), 'utf8'));
  if (metadata.name !== '@earendil-works/pi-coding-agent' || metadata.version !== SUPPORTED_PI || entry !== path.join(dist, 'bundle', 'cli.js')) {
    throw new Error(`GUI v2 needs the Herdr-managed npm build of Pi ${SUPPORTED_PI}.`);
  }
  const { parseArgs } = await import(pathToFileURL(path.join(dist, 'cli', 'args.js')).href);
  const original = argv.slice(2);
  const separator = original.indexOf('--');
  const args = separator < 0 ? original : original.slice(0, separator);
  if (args.some(arg => arg === '--api-key' || arg.startsWith('--api-key='))) {
    throw new Error('GUI v2 cannot safely resume a launch with --api-key. Configure the credential in Pi and reopen the saved session.');
  }
  // --agent-dir only sets Pi's already-effective directory. Do not let the parser mutate this process's environment.
  const parsed = parseArgs(args.flatMap((arg, i) => arg === '--agent-dir' || args[i - 1] === '--agent-dir' ? [] : [arg]));
  if (parsed.noSession || parsed.mode || parsed.print || parsed.export || parsed.diagnostics.length ||
    [...parsed.unknownFlags.keys()].some(flag => !HANDLED_FLAGS.includes(flag))) {
    throw new Error('This Pi was launched with options GUI v2 cannot safely reproduce. Reopen the saved session using a normal Herdr Pi launch.');
  }
  const kept = [];
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (CONTINUED_VALUE_FLAGS.has(arg)) kept.push(arg, args[++i]);
    else if (MODE_VALUE_FLAGS.has(arg) || HERDR_SESSION_FLAGS.includes(arg.slice(2))) i++;
    else if (arg === '--offline' || arg === '--verbose') kept.push(arg);
    else if (MODE_FLAGS.has(arg) || arg === '--herdr-workflow-recovery') continue;
  }
  return { entry, options: [...parsed.resumeFlags, ...kept] };
}

/** Probe once per managed foreground Pi. Do not publish argv, env or session paths. */
export async function paneHandoffSupport(pi, ctx, owner, promptReference) {
  if (ctx.mode !== 'tui') return undefined;
  if (process.platform !== 'linux') throw new Error('GUI v2 needs a Linux Pi host. Use GUI v1 or TUI on this machine.');
  if (!process.execve || process.versions.node.split('.')[0] !== '24') {
    throw new Error('GUI v2 needs Node 24 with process replacement support. Update Node on the Pi machine and reopen the saved session.');
  }
  if (process.execArgv.length || process.env.NODE_OPTIONS) {
    throw new Error('GUI v2 cannot safely resume custom Node options. Remove the options and reopen the saved session.');
  }
  if (!process.env.HC_TERMINAL_ID || !process.env.HC_TERMINAL_SOCKET) {
    throw new Error('GUI v2 needs a Pi started from the Herdr App.');
  }
  if (owner.keep !== true) throw new Error('GUI v2 needs a kept Herdr Pi pane.');
  // The committed recovery command replaces the launcher, so an exec'd env
  // wrapper's overrides would not be recreated by Core after sleep or loss.
  if (path.basename(owner.argv?.[0] ?? '') === 'env') {
    throw new Error('GUI v2 cannot safely resume a launch with an environment wrapper. Put environment overrides in Herdr launch settings.');
  }
  try {
    accessSync('/usr/bin/setpriv', constants.X_OK);
    accessSync('/usr/bin/flock', constants.X_OK);
  } catch {
    throw new Error('GUI v2 needs setpriv and flock on the Pi machine. Install both and reload Pi.');
  }
  if (!await supportsPaneInputFence()) throw new Error('GUI v2 needs a newer Herdr Core with ordered terminal input.');
  const launch = await piArguments(process.argv);
  const workflow = HERDR_SESSION_FLAGS.flatMap(name => {
    const value = name === PROMPT_FLAG ? promptReference : pi.getFlag(name);
    return typeof value === 'string' && value ? [`--${name}`, value] : [];
  });
  return { ...launch, options: [...launch.options, ...workflow] };
}

export function isPaneHandoffBusy(pi, ctx) {
  return !ctx.isIdle() || ctx.hasPendingMessages() || hasPaneHandoffWork(pi.events);
}

/** @typedef {(plan: { sessionId: string, sessionFile: string, leafId: string|null, model: string, thinking: string, entry: string, args: string[] }, agentDir: string, hc: string, view: string, fence: string) => { recover: string[], start(): never }} StagePane */
function paneHandoffComponents(pi, probe) {
  /** @type {{ stereo?: StagePane, paste?: true, refusal?: string }} */
  const replies = {};
  const request = {
    version: 1, probe,
    // A compatible Stereo returns plain argv. Only the pinned Core fence
    // transaction may add the freshly authorized login wrapper.
    setStereo(value, plainRecovery) { if (plainRecovery === 1 && typeof value === 'function') replies.stereo = value; },
    setPaste() { replies.paste = true; },
    refuse(reason) { replies.refusal ??= reason; },
  };
  pi.events.emit('herdr:prepare-rpc-pane', request);
  if (!probe && replies.refusal) throw new Error(replies.refusal);
  if (!replies.stereo) throw new Error('GUI v2 needs a compatible Stereo View. Update it and reload Pi.');
  // The supported Paste Composer reports a current draft refusal instead of
  // setPaste(). The probe must distinguish that from an absent extension.
  if (!replies.paste && !(probe && replies.refusal)) {
    throw new Error('GUI v2 needs a compatible Paste Composer. Update it and reload Pi.');
  }
  return replies.stereo;
}

export function paneHandoffComponentRefusal(pi) {
  try { paneHandoffComponents(pi, true); }
  catch (error) { return error instanceof Error ? error.message : 'GUI v2 could not verify its companion extensions. Reload Pi.'; }
}

export function preparePaneHandoff(pi, ctx, launch) {
  if (!launch || ctx.mode !== 'tui') throw new Error('This launch does not support GUI v2.');
  if (isPaneHandoffBusy(pi, ctx)) throw new Error('Wait for Pi and its pending work to finish.');
  if (ctx.ui.getEditorText()) throw new Error('Send or clear the current draft before switching to GUI v2.');
  const sessionFile = ctx.sessionManager.getSessionFile();
  const sessionId = ctx.sessionManager.getSessionId();
  if (!sessionFile || !statSync(sessionFile, { throwIfNoEntry: false })?.isFile()) throw new Error('Send a message before switching an unsaved session.');
  if (path.resolve(ctx.cwd) !== process.cwd()) throw new Error('Reopen the saved session in its own working directory before switching.');
  const leafId = ctx.sessionManager.getLeafEntry()?.id ?? null;
  if (leafId !== (ctx.sessionManager.getEntries().at(-1)?.id ?? null)) {
    throw new Error('Pi has not saved this branch position. Continue the branch or switch to its latest saved entry first.');
  }
  const stereo = paneHandoffComponents(pi, false);
  const model = ctx.model && `${ctx.model.provider}/${ctx.model.id}`;
  if (!model) throw new Error('Select a model before switching this Pi to GUI v2.');
  const thinking = pi.getThinkingLevel();
  return { stereo, sessionId, sessionFile, leafId, model, thinking, entry: launch.entry,
    args: ['--session', sessionFile, ...launch.options, '--model', model, '--thinking', thinking] };
}
