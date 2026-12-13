import { spawn } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const PROBE_TIMEOUT_MS = 10_000;
const MAX_OUTPUT = 1024 * 1024;

/** Check the RPC capabilities used when starting a GUI pane, without using the user's profile. */
export async function probePi(entry, { tempRoot = os.tmpdir(), timeoutMs = PROBE_TIMEOUT_MS, signal } = {}) {
  const dir = await mkdtemp(path.join(tempRoot, 'herdr-pi-probe-'));
  try {
    await new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [entry, '--mode', 'rpc', '--no-session', '--no-extensions'], {
        cwd: dir,
        env: { PATH: process.env.PATH ?? '/usr/bin:/bin', HOME: dir, PI_CODING_AGENT_DIR: path.join(dir, 'agent'),
          XDG_CONFIG_HOME: path.join(dir, 'config'), XDG_CACHE_HOME: path.join(dir, 'cache'), XDG_DATA_HOME: path.join(dir, 'data') },
        stdio: ['pipe', 'pipe', 'ignore'],
      });
      let output = '';
      let failure;
      let complete = false;
      const received = new Set();
      const finish = error => {
        if (failure || complete) return;
        failure = error;
        complete = !error;
        child.kill('SIGKILL');
      };
      const timeout = setTimeout(() => finish(new Error('Pi RPC capability check timed out')), timeoutMs);
      const abort = () => finish(new Error('Pi RPC capability check interrupted'));
      signal?.addEventListener('abort', abort, { once: true });
      if (signal?.aborted) abort();
      child.on('error', error => finish(error));
      child.stdin.on('error', () => {});
      child.stdout.setEncoding('utf8');
      child.stdout.on('data', chunk => {
        output += chunk;
        if (output.length > MAX_OUTPUT) return finish(new Error('Pi RPC capability check exceeded output limit'));
        let newline;
        while ((newline = output.indexOf('\n')) !== -1) {
          const line = output.slice(0, newline);
          output = output.slice(newline + 1);
          let record;
          try { record = JSON.parse(line); } catch { return finish(new Error('Invalid Pi RPC response')); }
          if (record?.type !== 'response' || !['state', 'messages'].includes(record.id)) continue;
          const expected = record.id === 'state' ? 'get_state' : 'get_messages';
          const validData = record.id === 'state' ? typeof record.data?.sessionId === 'string' : Array.isArray(record.data?.messages);
          if (record.command !== expected || record.success !== true || !validData) return finish(new Error('Pi lacks required RPC capabilities'));
          received.add(record.id);
          if (received.size === 2) return finish();
        }
      });
      child.on('close', () => {
        clearTimeout(timeout);
        signal?.removeEventListener('abort', abort);
        if (complete) resolve();
        else reject(failure ?? new Error('Pi exited before completing the RPC capability check'));
      });
      child.stdin.write('{"id":"state","type":"get_state"}\n{"id":"messages","type":"get_messages"}\n');
    });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const controller = new AbortController();
  process.once('SIGINT', () => controller.abort());
  process.once('SIGTERM', () => controller.abort());
  try {
    if (!process.argv[2]) throw new Error('Pi executable is required');
    await probePi(process.argv[2], { signal: controller.signal });
  } catch (error) {
    console.error(error instanceof Error ? error.message : 'Pi RPC capability check failed');
    process.exitCode = 1;
  }
}
