import { accessSync, constants, readFileSync, realpathSync, statSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { paneHandoffBlocker } from './pending.mjs';
import { supportsPaneInputFence } from './pane-input-fence.mjs';

import { HERDR_SESSION_FLAGS, PROMPT_FLAG } from './workflow-prompt.mjs';

function guiV2Versions() {
  const policy = JSON.parse(readFileSync(new URL('./pi-compatibility.json', import.meta.url), 'utf8'));
  if (policy.version !== 1 || !Array.isArray(policy.guiV2Versions) || !policy.guiV2Versions.length ||
      policy.guiV2Versions.some(version => typeof version !== 'string' || !/^\d+\.\d+\.\d+$/.test(version))) {
    throw new Error('Invalid GUI v2 Pi compatibility policy.');
  }
  return policy.guiV2Versions;
}
const HANDLED_FLAGS = [...HERDR_SESSION_FLAGS, 'herdr-workflow-recovery'];
const CONTINUED_VALUE_FLAGS = new Set(['--session-dir', '--tui-mode', '--use-theme', '--agent-dir']);
const MODE_VALUE_FLAGS = new Set(['--model', '--provider', '--thinking', '--name', '-n', '--session', '--session-id', '--fork']);
const MODE_FLAGS = new Set(['-c', '--continue', '-r', '--resume']);

export async function piArguments(argv) {
  const entry = realpathSync(argv[1]);
  const dist = path.join(path.dirname(entry), '..');
  const metadata = JSON.parse(readFileSync(path.join(dist, '..', 'package.json'), 'utf8'));
  const supported = guiV2Versions();
  if (metadata.name !== '@earendil-works/pi-coding-agent' || !supported.includes(metadata.version) || entry !== path.join(dist, 'bundle', 'cli.js')) {
    throw new Error(`GUI v2 needs a supported Herdr-managed npm build of Pi (${supported.join(', ')}).`);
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

const REFUSALS = {
  'busy': 'Wait for Pi to finish its turn before switching.',
  'queued': 'Wait for Pi to process its queued messages before switching.',
  'draft': 'Send or clear the current draft before switching.',
  'dialog': 'Answer or close Pi’s open dialog before switching.',
  'switching': 'Wait for the current pane switch to finish.',
  'terminal-starting': 'Wait for the remote terminal to start before switching.',
  'terminal-running': 'Stop the background terminal or wait for it to finish before switching.',
  'terminal-delivering': 'Wait for Pi to receive the background terminal’s completion before switching.',
  'background-wait': 'Wait for the background agent wait to finish before switching.',
  'web-search': 'Wait for the background web search to finish before switching.',
  'pending-work': 'Wait for background work to finish before switching.',
  'unavailable': 'Reload this pane with compatible GUI v2 extensions before switching.',
  'unsaved-session': 'Send a message before switching an unsaved session.',
  'session-folder': 'Reopen the saved session in its own working directory before switching.',
  'branch': 'Continue the branch or switch to its latest saved entry first.',
  'model': 'Select a model before switching this Pi to GUI v2.',
};

export class PaneHandoffRefusal extends Error {
  constructor(code, message = REFUSALS[code]) {
    super(message ?? REFUSALS['pending-work']);
    this.code = code;
  }
}

export function paneHandoffBusyCode(pi, ctx) {
  // A published terminal hazard is more informative than the turn it is part of.
  return paneHandoffBlocker(pi.events) ?? (!ctx.isIdle() ? 'busy' : ctx.hasPendingMessages() ? 'queued' : undefined);
}

/** @typedef {(plan: { sessionId: string, sessionFile: string, leafId: string|null, attempt?: string, model: string, thinking: string, entry: string, args: string[] }, agentDir: string, hc: string, view: string, fence: string) => { recover: string[], start(): never }} StagePane */
function paneHandoffComponents(pi, probe) {
  /** @type {{ stereo?: StagePane, incompatibleStereo?: boolean, paste?: true, refusal?: string }} */
  const replies = {};
  const request = {
    version: 1, probe,
    // A compatible Stereo returns plain argv. Only the pinned Core fence
    // transaction may add the freshly authorized login wrapper.
    setStereo(value, plainRecovery) {
      if (plainRecovery === 1 && typeof value === 'function') replies.stereo = value;
      else replies.incompatibleStereo = true;
    },
    setPaste() { replies.paste = true; },
    refuse(reason) { replies.refusal ??= reason; },
  };
  pi.events.emit('herdr:prepare-rpc-pane', request);
  if (!probe && replies.refusal) throw new PaneHandoffRefusal('dialog', replies.refusal);
  if (!replies.stereo && replies.incompatibleStereo) throw new PaneHandoffRefusal('unavailable', 'Stereo View cannot prepare this GUI v2 switch.');
  // The supported Paste Composer reports a current draft refusal instead of
  // setPaste(). The probe must distinguish that from an absent extension.
  if (!replies.paste && !(probe && replies.refusal)) {
    throw new PaneHandoffRefusal('unavailable', 'GUI v2 needs a compatible Paste Composer. Update it and reload Pi.');
  }
  if (!probe && !replies.stereo) throw new StereoNotReady();
  return replies.stereo;
}

class StereoNotReady extends PaneHandoffRefusal {
  constructor() { super('unavailable', 'Stereo View is not ready for GUI v2. Try again later.'); }
}

// Subscribe before the first check so a readiness notification cannot be lost.
// Every retry repeats all admission checks before any input is fenced.
export function waitForPaneHandoff(pi, check, timeoutMs = 5000) {
  return new Promise((resolve, reject) => {
    let timer;
    const finish = (error, value) => {
      clearTimeout(timer);
      unsubscribe();
      if (error) reject(error); else resolve(value);
    };
    const retry = () => {
      try { finish(undefined, check()); }
      catch (error) { if (!(error instanceof StereoNotReady)) finish(error); }
    };
    const unsubscribe = pi.events.on('herdr:rpc-pane-support-changed', retry);
    timer = setTimeout(() => {
      try { finish(undefined, check()); }
      catch (error) { finish(error); }
    }, timeoutMs);
    retry();
  });
}

export function paneHandoffComponentRefusal(pi) {
  try { paneHandoffComponents(pi, true); }
  catch (error) { return error instanceof Error ? error.message : 'GUI v2 could not verify its companion extensions. Reload Pi.'; }
}

export function preparePaneHandoff(pi, ctx, launch) {
  if (!launch || ctx.mode !== 'tui') throw new PaneHandoffRefusal('unavailable', 'This launch does not support GUI v2.');
  const busy = paneHandoffBusyCode(pi, ctx);
  if (busy) throw new PaneHandoffRefusal(busy);
  if (ctx.ui.getEditorText()) throw new PaneHandoffRefusal('draft');
  const sessionFile = ctx.sessionManager.getSessionFile();
  const sessionId = ctx.sessionManager.getSessionId();
  if (!sessionFile || !statSync(sessionFile, { throwIfNoEntry: false })?.isFile()) throw new PaneHandoffRefusal('unsaved-session');
  if (path.resolve(ctx.cwd) !== process.cwd()) throw new PaneHandoffRefusal('session-folder');
  const leafId = ctx.sessionManager.getLeafEntry()?.id ?? null;
  if (leafId !== (ctx.sessionManager.getEntries().at(-1)?.id ?? null)) {
    throw new PaneHandoffRefusal('branch');
  }
  const stereo = paneHandoffComponents(pi, false);
  if (!stereo) throw new StereoNotReady();
  const model = ctx.model && `${ctx.model.provider}/${ctx.model.id}`;
  if (!model) throw new PaneHandoffRefusal('model');
  const thinking = pi.getThinkingLevel();
  return { stereo, sessionId, sessionFile, leafId, model, thinking, entry: launch.entry,
    args: ['--session', sessionFile, ...launch.options, '--model', model, '--thinking', thinking] };
}
