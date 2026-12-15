// What a kept Pi terminal's durable recovery record may carry as `env` (the
// herdr-core `recovery_record` feature, LPT-2246 / LPT-2247 contract section 2.0).
// The Core relaunches the record's command with a clean login environment plus
// these overrides, so a launch variable the Pi needs must be listed here, and a
// per-process or secret value must never be. The Core does not filter by value:
// this module is the single place that decides. src/pi_install.rs mirrors the
// list for the App's own terminal.run, and a test keeps the two equal.

import { posix } from 'node:path';

export const FALLBACK_READY = 'exit_fallback_ready';
const LOGIN_FALLBACK_FEATURES = ['exit_fallback', FALLBACK_READY, 'exit_fallback_fenced_recovery'];

export function supportsLoginFallback(features) {
  return Array.isArray(features) && LOGIN_FALLBACK_FEATURES.every(feature => features.includes(feature));
}

export function loginLaunchPrefix(env) {
  const script = env.HERDR_PI_LOGIN_EXEC, shell = env.HERDR_PI_LOGIN_SHELL;
  return typeof script === 'string' && posix.isAbsolute(script) && posix.basename(script) === 'login-exec.sh'
    && typeof shell === 'string' && posix.isAbsolute(shell) ? ['/bin/sh', script, shell] : undefined;
}

/** A login wrapper may be stored only when it matches the kept root's launch. */
export function matchesLoginLaunch(prefix, record) {
  const argv = record?.argv;
  return !!prefix && record?.exit_fallback?.env_policy === 'login'
    && Array.isArray(argv) && prefix.every((part, index) => part === argv[index]);
}

/** Stable, non-secret launch variables the Pi extensions read at start. */
export const LAUNCH_ENV = Object.freeze([
  'PI_CODING_AGENT_DIR',
  'PI_OFFLINE',
  'PI_SKIP_VERSION_CHECK',
  'PI_TELEMETRY',
  'HERDR_APP_BIN',
  'HERDR_WINDOWS_POWERSHELL',
  'HERDR_PLANNOTATOR_MODE',
  // The headless mark (LPT-2654): a recovered Pi must keep its tool gate.
  'HERDR_HEADLESS',
  'HERDR_GUEST',
]);

/**
 * Per-process or secret values the new process makes for itself. Wins over
 * every allow rule, now or in a future edit of LAUNCH_ENV.
 */
export const NEVER_STORED_ENV = Object.freeze([
  'PI_HERDR_RPC_OWNER',
  'PI_HERDR_PANE_FENCE',
  'PI_HERDR_PANE_VIEW',
  'PI_HERDR_PANE_ERROR',
  'PI_HERDR_PANE_RECOVERY',
  'HERDR_PLANNOTATOR_SOCKET',
  'HERDR_PLANNOTATOR_TOKEN',
  'HERDR_PLANNOTATOR_SESSION_ID',
  'HERDR_PLANNOTATOR_NODE',
  // The runtime sets these itself.
  'PI_CODING_AGENT',
  'AI_AGENT',
]);

// Any name that looks like a credential, whatever else it matches.
const CREDENTIAL_NAME = /KEY|TOKEN|SECRET|PASSW|CREDENTIAL|AUTH/i;

/** Whether `name` may go into a recovery record. */
export function mayStoreEnv(name) {
  return LAUNCH_ENV.includes(name) && !NEVER_STORED_ENV.includes(name) && !CREDENTIAL_NAME.test(name);
}

/** The record's `env`: the allow-listed variables present in `env`, in a fixed order. */
export function launchEnv(env = process.env) {
  const result = {};
  for (const name of [...LAUNCH_ENV].sort()) {
    const value = env[name];
    if (typeof value === 'string' && value !== '' && mayStoreEnv(name)) result[name] = value;
  }
  return result;
}
