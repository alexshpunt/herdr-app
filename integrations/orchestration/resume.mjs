// A kept Herdr terminal gets a plain shell after its program is lost to a
// reboot, a stopped core or a lost holder, unless the core knows how to reopen
// this Pi's session there. This module tells it.
//
// With the core feature `recovery_record` the command is a durable record
// (`terminal.keep` with `recover: {command, folder, env}`): the core relaunches
// it after every loss, retries a failed relaunch with backoff and never consumes
// it. The record is sent as soon as the session starts and again on every change
// of session, folder, model, thinking level or profile, debounced and as a
// compare-and-set on its revision. A core that is not reachable is retried.
// Without the feature the old one-shot `recover` argv is set exactly as before.
//
// Without a Core-owned exit fallback, a deliberate quit forgets the record.
// A signal, hang-up or reload keeps it.
import { readFileSync } from 'node:fs';
import { posix } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { CoreRpc, runJson, resolveHc, ownsTerminal } from './client.mjs';
import { launchEnv } from './recovery-record.mjs';
import { watchShutdownSignals } from './interrupted-turn.mjs';

import { HERDR_SESSION_FLAGS } from './workflow-prompt.mjs';
const SHELL_HOSTED = '--herdr-shell-hosted';
export const RECOVERY_FEATURE = 'recovery_record';
const FALLBACK_READY = 'exit_fallback_ready';
export function loginLaunchPrefix(env) {
  const script = env.HERDR_PI_LOGIN_EXEC, shell = env.HERDR_PI_LOGIN_SHELL;
  return typeof script === 'string' && posix.isAbsolute(script) && posix.basename(script) === 'login-exec.sh'
    && typeof shell === 'string' && posix.isAbsolute(shell) ? ['/bin/sh', script, shell] : undefined;
}
function inShell(argv) {
  const launcher = readFileSync(new URL('./launch-shell.sh', import.meta.url), 'utf8');
  return ['sh', '-c', launcher, 'sh', ...argv];
}

/**
 * The command that reopens this Pi's session file with Herdr's own launch flags, never a task message.
 * `record`: for the core's durable record, which always names the model and thinking level the Pi
 * has now and carries `--herdr-workflow-recovery`, so the recovered Pi knows it was recovered.
 */
export function resumeArgv({ execPath, script, sessionFile, flags = {}, started = false, shellHosted = false, loginPrefix, model, thinking, record = false }) {
  if (!execPath || !script || !sessionFile) return undefined;
  const herdr = HERDR_SESSION_FLAGS.flatMap(name => typeof flags[name] === 'string' && flags[name] ? [`--${name}`, flags[name]] : []);
  const chosenModel = model || flags['herdr-workflow-model'];
  const chosenThinking = thinking || flags['herdr-workflow-thinking'];
  let startup = [];
  if (record) {
    startup = [...(chosenModel ? ['--model', chosenModel] : []), ...(chosenThinking ? ['--thinking', chosenThinking] : []),
      '--herdr-workflow-recovery'];
  } else if (!started && flags['herdr-workflow-model']) {
    startup = ['--model', flags['herdr-workflow-model'],
      ...(flags['herdr-workflow-thinking'] ? ['--thinking', flags['herdr-workflow-thinking']] : []),
      '--herdr-workflow-recovery'];
  }
  const argv = [execPath, script, '--session', sessionFile, ...startup, ...herdr];
  return shellHosted ? inShell([...argv, SHELL_HOSTED]) : [...(loginPrefix ?? []), ...argv];
}

const sameJson = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const sameEnv = (a = {}, b = {}) => sameJson(Object.entries(a).sort(), Object.entries(b).sort());
/** Whether the core's record already holds what we want; an unset folder means "wherever it was". */
function sameRecord(recovery, wanted) {
  return !!recovery && sameJson(recovery.command, wanted.command) && sameEnv(recovery.env, wanted.env)
    && (wanted.folder === undefined || recovery.folder === wanted.folder);
}
const isConflict = error => error?.code === 'conflict' || /revision/i.test(error?.message ?? '');

/**
 * Keep the core's recovery command in step with the session this Pi shows.
 * `core(method, params)` reaches the terminal's core; tests replace it. It answers `hello`,
 * `terminal.get` and `terminal.keep`.
 */
export function createResume({ pid = process.pid, env = process.env, argv = process.argv, execPath = process.execPath, processObject = process, core, shellHosted = false,
  debounceMs = 300, retryBaseMs = 1500, retryCapMs = 60000, report = /** @type {((error: unknown, failures: number) => void) | undefined} */ (undefined) } = {}) {
  const terminal = env.HC_TERMINAL_ID;
  const loginPrefix = loginLaunchPrefix(env);
  // One connection to the core serves hello and the record; it closes when idle.
  let rpc, rpcIdle;
  const closeRpc = () => { clearTimeout(rpcIdle); rpc?.close(); rpc = undefined; };
  const connection = () => {
    if (!rpc || rpc.closed) rpc = new CoreRpc();
    clearTimeout(rpcIdle);
    rpcIdle = setTimeout(closeRpc, 30000);
    rpcIdle.unref?.();
    return rpc;
  };
  const call = core ?? (async (method, params) => {
    if (method === 'hello') return connection().ready;
    if (method === 'terminal.exit_fallback' || method === 'terminal.recovery_ready') return connection().call(method, params, 5000);
    // The record is not an argv, which `hc keep` cannot carry.
    if (method === 'terminal.keep' && !Array.isArray(params.recover)) return connection().call(method, params, 5000);
    const hc = resolveHc({ env });
    // Short: a deliberate quit waits for the last call.
    const options = { timeout: 5000 };
    if (method === 'terminal.get') return runJson(hc, ['get', params.terminal, '--json'], options);
    const args = ['keep', params.terminal, '--json', ...(params.recover.length ? ['--', ...params.recover] : ['--no-recover'])];
    return runJson(hc, args, options);
  });
  const signals = watchShutdownSignals(processObject);
  // Sleep retains recover while it launches the same command again. Pi can
  // quit before it has published a fresh recovery command for that session.
  const inherited = shellHosted && argv[2] === '--session' && argv.at(-1) === SHELL_HOSTED
    ? JSON.stringify(inShell(argv)) : undefined;
  let current;
  let queue = Promise.resolve();
  const enqueue = work => (queue = queue.catch(() => {}).then(work));
  // 'record', 'legacy', or 'unknown' until the core has answered hello.
  let mode = 'unknown';
  let readySupported;
  const recordSupported = async () => {
    const hello = await call('hello', {});
    const features = Array.isArray(hello?.features) ? hello.features : [];
    readySupported = features.includes(FALLBACK_READY);
    mode = features.includes(RECOVERY_FEATURE) ? 'record' : 'legacy';
    return mode === 'record';
  };
  // Only a terminal the App keeps: setting a recovery command must not make another terminal kept.
  const ownedKeptTerminal = async () => {
    // Core samples Unix foreground jobs. The first session event can beat
    // either that sample or the App's keep update on a newly placed terminal.
    const retries = shellHosted ? 6 : 0;
    for (let attempt = 0; attempt <= retries; ++attempt) {
      const record = await call('terminal.get', { terminal });
      if (record?.keep === true && ownsTerminal(record, pid)) return record;
      if (attempt < retries) await delay(250);
    }
    return undefined;
  };

  async function applyLegacy({ sessionFile, flags, started }) {
    const wanted = resumeArgv({ execPath, script: argv[1], sessionFile, flags, started, shellHosted });
    if (!wanted) return false;
    if (JSON.stringify(wanted) === current) return true;
    await call('terminal.keep', { terminal, recover: wanted });
    current = JSON.stringify(wanted);
    return true;
  }

  const loginRoot = record => loginPrefix && record?.pid === pid && record.exit_fallback?.env_policy === 'login';
  let initialized = false, ready = false;
  async function confirmReady() {
    if (ready || !env.HC_SCOPE) return;
    if (readySupported === undefined) await recordSupported();
    if (!readySupported) return;
    await call('terminal.recovery_ready', { terminal, pid, scope: env.HC_SCOPE });
    ready = true;
  }

  let refreshedFolder;
  async function applyRecord({ sessionFile, flags, started, model, thinking, folder }, owned) {
    const prefix = loginRoot(owned) ? loginPrefix : undefined;
    if (prefix && folder !== refreshedFolder) {
      await call('terminal.exit_fallback', { terminal });
      refreshedFolder = folder;
    }
    const command = resumeArgv({ execPath, script: argv[1], sessionFile, flags, started, shellHosted, loginPrefix: prefix, model, thinking, record: true });
    if (!command) return false;
    const wanted = { command, ...(folder ? { folder } : {}), env: launchEnv(env) };
    if (JSON.stringify(wanted) === current) return true;
    for (let attempt = 0; attempt < 4; ++attempt) {
      if (sameRecord(owned.recovery, wanted)) { current = JSON.stringify(wanted); return true; }
      try {
        await call('terminal.keep', { terminal, recover: wanted, expect_revision: owned.recovery?.revision ?? 0 });
        current = JSON.stringify(wanted);
        return true;
      } catch (error) {
        if (!isConflict(error)) throw error;
        // Somebody else (the App's launch, GUI v2) changed it: compare again against what is there now.
        owned = await ownedKeptTerminal();
        if (!owned) return false;
      }
    }
    throw new Error('The terminal recovery record keeps changing; it was not updated');
  }

  // Ownership first: a nested Pi or a terminal the App does not keep never reaches the core's record.
  const apply = async state => {
    const owned = await ownedKeptTerminal();
    if (!owned) return false;
    if (!await recordSupported()) return applyLegacy(state);
    const applied = await applyRecord(state, owned);
    if (initialized && loginRoot(owned)) await confirmReady();
    return applied;
  };

  // The first update goes at once; later changes wait for a quiet 300 ms. A state the core
  // already holds is not sent again, so every turn's end costs nothing.
  let settledState;
  let timer, latest, waiters = [], sentOnce = false, failures = 0, retryTimer, generation = 0;
  const stopRetry = () => { clearTimeout(retryTimer); retryTimer = undefined; };
  function retryLater(state, mine) {
    failures++;
    const wait = Math.min(retryCapMs, retryBaseMs * 2 ** (failures - 1));
    retryTimer = setTimeout(() => {
      retryTimer = undefined;
      if (mine !== generation) return;
      enqueue(() => apply(state)).then(applied => { failures = 0; if (applied) settledState = JSON.stringify(state); }, error => { report?.(error, failures + 1); retryLater(state, mine); });
    }, wait);
    retryTimer.unref?.();
  }
  function flush() {
    clearTimeout(timer); timer = undefined;
    if (!latest) return;
    const state = latest, done = waiters;
    latest = undefined; waiters = [];
    sentOnce = true;
    const mine = ++generation;
    const key = JSON.stringify(state);
    if (key === settledState) { for (const waiter of done) waiter.resolve(); return; }
    enqueue(() => apply(state)).then(applied => {
      failures = 0;
      settledState = applied ? key : undefined;
      for (const waiter of done) waiter.resolve();
    }, error => {
      if (mode === 'legacy') { for (const waiter of done) waiter.reject(error); return; }
      // The core may be down, or restarting: keep trying instead of giving up after one attempt.
      report?.(error, failures + 1);
      retryLater(state, mine);
      for (const waiter of done) waiter.resolve();
    });
  }

  return {
    /** Point the recovery command at this session; a nested Pi leaves the terminal's own alone. */
    update(state) {
      if (!terminal || !env.HC_TERMINAL_SOCKET) return queue;
      latest = state;
      stopRetry();
      clearTimeout(timer);
      timer = setTimeout(flush, sentOnce ? debounceMs : 0);
      return new Promise((resolve, reject) => { waiters.push({ resolve, reject }); });
    },
    /** All session-start hooks finished. Don't treat a crashing startup as a ready Pi. */
    initialized() {
      if (!terminal || !env.HC_TERMINAL_SOCKET || !loginPrefix || !env.HC_SCOPE) return queue;
      initialized = true;
      flush();
      return enqueue(async () => {
        if (!ready && loginRoot(await ownedKeptTerminal())) await confirmReady();
      });
    },
    /** Send what is pending now and wait for the core, up to `ms`: the record must exist before a model call. */
    async settled(ms = 2000) {
      if (!terminal || !env.HC_TERMINAL_SOCKET) return;
      flush();
      let timeout;
      await Promise.race([queue.catch(() => {}), new Promise(resolve => { timeout = setTimeout(resolve, ms); })]);
      clearTimeout(timeout);
    },
    /** On quit, let Core consume its armed fallback or clear the legacy session record. */
    shutdown(reason) {
      if (!terminal || !env.HC_TERMINAL_SOCKET) return queue;
      stopRetry();
      flush();
      // A retry of this instance must not land after the next instance (a reload, a new session)
      // has set a newer record.
      generation++;
      stopRetry();
      if (reason !== 'quit' || signals.signalled) return queue;
      return enqueue(async () => {
        if (loginPrefix && loginRoot(await ownedKeptTerminal())) {
          if (signals.signalled) return;
          // Quit can overtake the first session update after recovery. Clear
          // the stabilization window, but let Core consume recovery atomically
          // with the handoff. If confirmation failed, recovery is still armed.
          await confirmReady();
          await call('terminal.exit_fallback', { terminal });
          return;
        }
        if (!current) {
          if (!inherited) return;
          const record = await ownedKeptTerminal();
          if (!record || JSON.stringify(record.recover) !== inherited) return;
        }
        if (signals.signalled) return;
        const durable = mode === 'record' || (mode === 'unknown' && await recordSupported());
        await call('terminal.keep', { terminal, recover: durable ? { command: [] } : [] });
        current = undefined;
        settledState = undefined;
      });
    },
  };
}
