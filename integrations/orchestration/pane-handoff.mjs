import { accessSync, constants, realpathSync, statSync } from 'node:fs';
import path from 'node:path';
import { paneHandoffSnapshot } from './pending.mjs';
import { supportsPaneInputFence } from './pane-input-fence.mjs';
import { probePi } from './pi-capability-probe.mjs';

import { HERDR_SESSION_FLAGS, PROMPT_FLAG } from './workflow-prompt.mjs';

// Preserve only documented Pi options whose effects must survive reopening.
// Unknown flags fail closed: dropping one could change tools or instructions.
const KEEP_VALUE_FLAGS = new Set(['--tools', '-t', '--exclude-tools', '-xt', '--extension', '-e', '--skill',
  '--prompt-template', '--theme', '--system-prompt', '--append-system-prompt', '--models',
  '--session-dir', '--tui-mode', '--use-theme', '--agent-dir']);
const KEEP_FLAGS = new Set(['--no-tools', '-nt', '--no-builtin-tools', '-nbt', '--no-extensions', '-ne',
  '--no-mcp', '--no-skills', '-ns', '--no-prompt-templates', '-np', '--no-themes', '--no-context-files',
  '-nc', '--approve', '-a', '--no-approve', '-na', '--offline', '--verbose']);
const REPLACED_VALUE_FLAGS = new Set(['--model', '--provider', '--thinking', '--name', '-n', '--session', '--session-id', '--fork',
  ...HERDR_SESSION_FLAGS.map(name => `--${name}`)]);
const REPLACED_FLAGS = new Set(['-c', '--continue', '-r', '--resume', '--herdr-workflow-recovery', '--herdr-shell-hosted', '--herdr-guest']);

export async function piArguments(argv) {
  // Reuse the actual entry of this running Pi, without depending on its package layout.
  const entry = realpathSync(argv[1]);
  const kept = [];
  for (let i = 2; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--') break;
    if (HERDR_SESSION_FLAGS.some(name => arg.startsWith(`--${name}=`)) ||
        arg === '--herdr-workflow-recovery=true' || arg === '--herdr-shell-hosted=true' || arg === '--herdr-guest=true') continue;
    if (arg === '--api-key' || arg.startsWith('--api-key=')) {
      throw new Error('GUI v2 cannot safely resume a launch with --api-key. Configure the credential in Pi and reopen the saved session.');
    }
    if (KEEP_VALUE_FLAGS.has(arg) || REPLACED_VALUE_FLAGS.has(arg)) {
      const value = argv[++i];
      if (value === undefined || value.startsWith('-')) throw new Error('This Pi was launched with options GUI v2 cannot safely reproduce.');
      if (KEEP_VALUE_FLAGS.has(arg)) kept.push(arg, value);
    } else if (KEEP_FLAGS.has(arg)) kept.push(arg);
    else if (REPLACED_FLAGS.has(arg) || !arg.startsWith('-')) continue;
    else {
      const flag = /^--?[a-zA-Z0-9][a-zA-Z0-9-]*/.exec(arg)?.[0] ?? 'an unrecognized option';
      throw new Error(`This Pi was launched with ${flag}, which GUI v2 cannot safely reproduce. Reopen the saved session using a normal Herdr Pi launch.`);
    }
  }
  return { entry, options: kept };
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
  await probePi(launch.entry);
  return { ...launch, options: [...launch.options, ...handoffSessionOptions(pi, promptReference)] };
}

export function handoffSessionOptions(pi, promptReference) {
  const workflow = HERDR_SESSION_FLAGS.flatMap(name => {
    const value = name === PROMPT_FLAG ? promptReference : pi.getFlag(name);
    return typeof value === 'string' && value ? [`--${name}`, value] : [];
  });
  return [...workflow, ...(pi.getFlag('herdr-guest') === true ? ['--herdr-guest'] : [])];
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
    /** @type {Array<{type: string, token?: string}>} */
    this.causes = [];
  }
}

export function paneHandoffBusySnapshot(pi, ctx) {
  // A published terminal hazard is more informative than the turn it is part of.
  const snapshot = paneHandoffSnapshot(pi.events);
  return snapshot.code ? snapshot : { code: !ctx.isIdle() ? 'busy' : ctx.hasPendingMessages() ? 'queued' : undefined, causes: [] };
}

export function paneHandoffBusyCode(pi, ctx) {
  return paneHandoffBusySnapshot(pi, ctx).code;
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
  const busy = paneHandoffBusySnapshot(pi, ctx);
  if (busy.code) {
    const refusal = new PaneHandoffRefusal(busy.code);
    refusal.causes = busy.causes;
    throw refusal;
  }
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
