// Run before starting the fixture App or any fixture Pi.
import { spawnSync } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';

export function verifyLiveFixture(config) {
  const { hc, coreSession, appHome, piAgentDir } = config;
  if (typeof coreSession !== 'string' || !/^test-[a-z0-9_-]+$/i.test(coreSession)) {
    throw new Error('Fixture coreSession must be a dedicated test-* session');
  }
  for (const [key, value] of Object.entries({ hc, appHome, piAgentDir })) {
    if (typeof value !== 'string' || !isAbsolute(value)) {
      throw new Error(`Fixture ${key} must be an absolute path`);
    }
  }
  if (process.env.HC_SOCKET) {
    throw new Error('Unset HC_SOCKET before using an isolated fixture session');
  }

  const env = { ...process.env, HC_SESSION: coreSession, HERDR_APP_HOME: appHome };
  // Do not let the probe's launcher environment supply the value being checked.
  const probeEnv = Object.fromEntries(
    Object.entries(env).filter(([key]) => key.toUpperCase() !== 'PI_CODING_AGENT_DIR'),
  );
  function runHc(args) {
    const result = spawnSync(hc, args, { env: probeEnv, encoding: 'utf8', timeout: 20000 });
    if (result.status !== 0) {
      const detail = result.error?.message ?? (result.stderr.trim() || result.stdout.trim());
      throw new Error(`hc ${args[0]} failed: ${detail}`);
    }
    return JSON.parse(result.stdout);
  }

  // On Windows status checks an existing Core without auto-starting it.
  if (process.platform === 'win32') runHc(['server', 'status', '--json']);

  const { machines } = runHc(['machine', 'ls', '--json']);
  if (!Array.isArray(machines) || machines.length !== 0) {
    throw new Error(`Fixture Core ${coreSession} must have an empty machine registry`);
  }

  const actual = runHc([
    'exec', '--timeout', '10', '--', process.execPath, '-e',
    'process.stdout.write(JSON.stringify(process.env.PI_CODING_AGENT_DIR ?? null))',
  ]);
  if (actual !== piAgentDir) {
    throw new Error(
      `Fixture Core ${coreSession} reports PI_CODING_AGENT_DIR=${JSON.stringify(actual)}; ` +
      `expected ${JSON.stringify(piAgentDir)}. Stop this test Core, set PI_CODING_AGENT_DIR, ` +
      'run hc server start explicitly, and repeat preflight before starting App or Pi.',
    );
  }
  return env;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const path = process.argv[2];
    if (!path) throw new Error('Usage: node test/live-preflight.mjs <fixture.json>');
    const config = JSON.parse(await readFile(path, 'utf8'));
    verifyLiveFixture(config);
    console.log(`PASS: Fixture Core ${config.coreSession} has no remote machines and uses the scratch Pi profile`);
  } catch (error) {
    console.error(`Fixture preflight failed: ${error.message}`);
    process.exitCode = 1;
  }
}
