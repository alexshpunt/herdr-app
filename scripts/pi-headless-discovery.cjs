'use strict';

// Resolve the current managed pin, not a path published by a running Pi.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

function selectedRuntime({ env, cwd, home, platform, major, execve, agentDir, cwdKnown }) {
  if (platform !== 'linux' || major < 24 || !execve) {
    throw new Error('Headless Pi requires Linux and Node 24 with process replacement.');
  }
  let configured = agentDir || env.PI_CODING_AGENT_DIR;
  if (configured === '~') configured = home;
  else if (configured?.startsWith('~/')) configured = path.join(home, configured.slice(2));
  if (configured && !path.isAbsolute(configured) && !cwdKnown) {
    throw new Error('A relative Pi agent directory needs a known launch folder.');
  }
  const agent = configured ? path.resolve(cwd, configured) : path.join(home, '.pi', 'agent');
  const root = path.join(agent, 'pierdr-packages', 'pi-stereo-view');
  let selected;
  try {
    const pin = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).pierdrManaged;
    if (pin?.owner !== 'pierdr/curated-package-v1' || typeof pin.revision !== 'string' || !/^[a-f0-9]{40}$/.test(pin.revision)) throw new Error();
    selected = path.join(root, 'revisions', pin.revision, 'src');
    if (JSON.parse(fs.readFileSync(path.join(selected, 'rpc-switch-contract.json'), 'utf8')).version !== 1) throw new Error();
    // The contract predates headless launch; this file distinguishes a pin
    // that implements the launch entry from an older transition-only pin.
    for (const name of ['rpc-pane-runtime.ts', 'rpc-headless-launch.ts', 'rpc-pane-supervisor.mjs', 'rpc-pane-writer-watchdog.mjs']) {
      const file = path.join(selected, name);
      if (!fs.statSync(file).isFile()) throw new Error();
      fs.accessSync(file, fs.constants.R_OK);
    }
  } catch {
    throw new Error('The installed Stereo View pin cannot start a headless Pi; update the managed Stereo package and try again.');
  }
  return path.join(selected, 'rpc-pane-runtime.ts');
}

{
  try {
    const runtime = selectedRuntime({ env: process.env, cwd: process.cwd(), home: os.homedir(), platform: process.platform,
      major: Number(process.versions.node.split('.')[0]), execve: typeof process.execve === 'function',
      agentDir: process.argv[2], cwdKnown: process.argv[3] === '1' });
    process.stdout.write('herdr-headless-runtime:' + JSON.stringify({ runtime }) + '\n');
  } catch (error) {
    process.stderr.write((error instanceof Error ? error.message : 'Headless Pi discovery failed.') + '\n');
    process.exitCode = 1;
  }
}

