import { createHash, randomUUID } from 'node:crypto';
import { mkdir, open, readFile, rename, unlink, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { DatabaseSync } from 'node:sqlite';

// AppClient checks the caller process and session before reading placement.
export function bindPlacement(snapshot, terminal, pid, session) {
  if (terminal.state && terminal.state !== 'live') throw new Error('This Herdr terminal is not live');
  const matches = [];
  const spaceId = terminal.labels?.['herdr.space'];
  for (const space of snapshot.spaces ?? []) {
    if (!spaceId || (space.id !== spaceId && !space.id.endsWith(`/${spaceId}`))) continue;
    for (const tab of space.tabs ?? []) for (const pane of tab.terminals ?? []) {
      if (pane.terminal === terminal.address || pane.terminal?.endsWith(`/${terminal.address}`)) {
        matches.push({ pid, session, terminal: pane.terminal, space: space.id, tab: tab.id, machine: space.machine ?? null });
      }
    }
  }
  const route = terminal.labels?.['herdr.app'];
  for (const entry of snapshot.paneless ?? []) {
    if (route && entry.route === route && (entry.terminal === terminal.address || entry.terminal?.endsWith(`/${terminal.address}`))) {
      matches.push({ pid, session, terminal: entry.terminal, machine: entry.machine ?? null });
    }
  }
  if (matches.length !== 1) throw new Error('This Pi has no unambiguous stable placement in the running Herdr App');
  return matches[0];
}

export function startupOutcome(agent) {
  // A successful assistant response, including a tool call, ends startup forever.
  if (agent.startup === 'started') return 'started';
  if (agent.startup === 'interrupted') return 'interrupted';
  if (agent.startup === 'failed') return 'model-failed';
  if (agent.status === 'blocked') return 'blocked';
  if (agent.state !== 'live' || agent.exited) return 'exited';
  return 'pending';
}
const hash = value => createHash('sha256').update(value).digest('hex');
const nonempty = (value, name) => {
  if (typeof value !== 'string' || !value.trim()) throw new Error(`${name} must be a non-empty string`);
  return value;
};
const aborted = signal => { if (signal?.aborted) throw new Error('Operation aborted; inspect the saved receipt before retrying'); };

/** A write-ahead receipt prevents repeated requests from launching duplicate agents after reload. */
export class Orchestrator {
  constructor(client, root, options = {}) {
    this.client = client;
    this.root = root;
    this.pollMs = options.pollMs ?? 1000;
    this.startupMs = options.startupMs ?? 90000;
  }
  async save(file, data) {
    const temp = `${file}.${randomUUID()}.tmp`;
    try {
      await writeFile(temp, JSON.stringify(data), { mode: 0o600 });
      for (let retries = 0; ; retries++) {
        try {
          await rename(temp, file);
          return;
        } catch (error) {
          // A concurrent receipt reader can briefly block replacement on Windows.
          if (process.platform !== 'win32' || !['EPERM', 'EBUSY'].includes(error.code) || retries >= 10) throw error;
          await delay(50);
        }
      }
    } catch (error) {
      await unlink(temp).catch(() => {});
      throw error;
    }
  }
  /**
   * Launch a workflow agent in a space of its own and observe its startup.
   * `placement.depth` marks a nested agent.
   */
  async create(input, signal, update = (_data) => {}, placement = {}) {
    aborted(signal);
    for (const key of ['requestId', 'name', 'folder', 'message', 'profile']) nonempty(input[key], key);
    if (!/^(\/|[A-Za-z]:[\\/]|\\\\)/.test(input.folder)) throw new Error('folder must be an absolute path on the target machine');
    const origin = await this.client.context();
    const machine = input.machine ?? origin.machine ?? '';
    const key = hash(`${origin.machine ?? ''}\n${input.requestId}`);
    const file = path.join(this.root, `${key}.json`);
    const fingerprint = hash(JSON.stringify(placement.depth === undefined ? input : { input, depth: placement.depth }));
    await mkdir(this.root, { recursive: true, mode: 0o700 });
    let receipt = { version: 1, requestId: input.requestId, fingerprint, name: input.name, outcome: 'unknown', detail: 'Launch intent saved; the effect is not yet confirmed. Inspect Herdr before using another requestId.', attempts: [] };
    try {
      const handle = await open(file, 'wx', 0o600);
      try { await handle.writeFile(JSON.stringify(receipt)); } finally { await handle.close(); }
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
      let saved;
      try { saved = JSON.parse(await readFile(file, 'utf8')); }
      catch { throw new Error(`Request ${input.requestId} is being recorded or has an unreadable receipt; inspect Herdr before retrying`); }
      const reuse = value => {
        if (value.fingerprint !== fingerprint) throw new Error(`Request ${input.requestId} already records different inputs; inspect its agent rather than reusing its key`);
        return { ...value, reused: true };
      };
      // Only explicit first-attempt refusals prove that no launch was submitted.
      const unsent = value => Array.isArray(value.attempts) && value.attempts.length === 0 &&
        !['terminal', 'tab', 'space', 'pid', 'session', 'retainedPrimary'].some(field => field in value) &&
        (value.outcome === 'not-sent' || (value.outcome === 'unknown' && [
          'Core connection is closed; request not sent. Inspect the existing agent before using another requestId.',
          'The Herdr App request mailbox remained busy. This request was not submitted.. Inspect the existing agent before using another requestId.',
          'The Herdr App request queue is full. This request was not submitted.. Inspect the existing agent before using another requestId.',
        ].includes(value.detail)));
      if (!unsent(saved)) return reuse(saved);
      // Keep this lock file: deleting it could split contenders across inodes.
      // SQLite releases its OS lock after a crash, unlike a stale lock marker.
      const lock = new DatabaseSync(`${file}.legacy-lock.sqlite`);
      let held = false;
      try {
        try { lock.exec('PRAGMA busy_timeout=0; BEGIN EXCLUSIVE'); held = true; }
        catch { return reuse(saved); }
        const current = JSON.parse(await readFile(file, 'utf8'));
        if (current.fingerprint !== saved.fingerprint || !unsent(current)) return reuse(current);
        await unlink(file);
        const handle = await open(file, 'wx', 0o600);
        try { await handle.writeFile(JSON.stringify(receipt)); } finally { await handle.close(); }
      } finally {
        if (held) lock.exec('ROLLBACK');
        lock.close();
      }
    }
    // No terminal request has been submitted. An inert staged file, if the
    // response was lost, cannot start a second agent.
    const notSubmitted = async error => {
      try { await unlink(file); } catch {
        throw Object.assign(new Error('The launch was not submitted but its receipt could not be cleared; inspect it before retrying.'), { code: 'HERDR_OUTCOME_UNKNOWN', effect: 'unknown' });
      }
      throw error;
    };
    let profile, model;
    try {
      profile = await this.client.workflowSnapshot(input.profile, machine);
      model = nonempty(input.model ?? profile.model, 'model');
      aborted(signal);
    } catch (error) {
      return notSubmitted(error);
    }
    const fallback = input.fallbackModel === null ? undefined : (input.fallbackModel ?? profile.fallbackModel);
    const thinking = input.thinking ?? profile.thinking ?? 'high';
    let unsubmittedPrimary;
    const launch = async (chosen, space) => {
      aborted(signal);
      // A new attempt has no confirmed identity until its own launch/observation.
      for (const field of ['terminal', 'tab', 'space', 'pid', 'session']) delete receipt[field];
      receipt.model = chosen;
      receipt.outcome = 'unknown';
      receipt.detail = 'Launch intent saved; inspect Herdr before retrying an unconfirmed launch.';
      await this.save(file, receipt);
      let target;
      try { target = await this.client.launch({ ...input, machine, model: chosen, thinking, space, depth: placement.depth, promptRef: profile.promptRef }); }
      catch (error) {
        if (receipt.attempts.length === 0 && error?.code === 'HERDR_NOT_SUBMITTED' && error.effect === 'not-applied') unsubmittedPrimary = error;
        throw error;
      }
      nonempty(target?.terminal, 'launch result terminal');
      // A paneless helper has only a terminal; a pane placement must have both.
      if (target.tab !== undefined || target.space !== undefined) {
        for (const field of ['tab', 'space']) nonempty(target[field], `launch result ${field}`);
      }
      receipt = { ...receipt, ...target, outcome: 'pending', detail: 'Waiting for the first successful assistant response', attempts: [...receipt.attempts, { model: chosen, thinking, ...target }] };
      await this.save(file, receipt);
      update({ ...receipt });
      return target;
    };
    const describe = async (agent, target) => {
      const outcome = startupOutcome(agent);
      let detail = agent.startupError ?? agent.message;
      if (outcome === 'exited') {
        let screen;
        try { screen = (await this.client.inspect(target.terminal, 20, true)).screen; } catch { /* Exit is already verified; screen retrieval must not hide it. */ }
        detail = `Pi exited during startup with model ${receipt.model} and thinking ${thinking}. ${detail ?? screen ?? 'Inspect its retained terminal for the launch error.'}`;
      }
      return { outcome, pid: agent.pid, session: agent.session, detail };
    };
    const recordOutcome = outcome => {
      receipt = { ...receipt, ...outcome };
      Object.assign(receipt.attempts.at(-1), outcome);
    };
    const observe = async target => {
      const deadline = Date.now() + this.startupMs;
      do {
        if (signal?.aborted) return { outcome: 'pending', detail: 'Observation cancelled; the agent is left running. Inspect it before further action.' };
        const agent = await this.client.inspect(target.terminal, 0, false);
        const outcome = startupOutcome(agent);
        if (outcome !== 'pending') return describe(agent, target);
        await delay(this.pollMs, undefined, { signal }).catch(error => { if (!signal?.aborted) throw error; });
      } while (Date.now() < deadline);
      return { outcome: 'pending', detail: 'Startup observation timed out; the agent is left running. Inspect it before retrying.' };
    };
    try {
      // The primary opens a space of its own; a fallback joins it there.
      let target = await launch(model);
      let outcome = await observe(target);
      recordOutcome(outcome);
      await this.save(file, receipt);
      if (fallback && fallback !== model && ['model-failed', 'exited'].includes(outcome.outcome) && !signal?.aborted) {
        // The user may have retried the primary after its first error. Re-read
        // it before launching a replacement; a recovered agent stays primary.
        const current = await this.client.inspect(target.terminal, 0, false);
        outcome = await describe(current, target);
        recordOutcome(outcome);
        await this.save(file, receipt);
        if (['model-failed', 'exited'].includes(outcome.outcome) && !signal?.aborted) {
          const failed = { ...target, pid: outcome.pid, session: outcome.session };
          receipt.retainedPrimary = failed;
          // A fast CLI error can close the primary's last tab and its space.
          // Only a still-live failed primary provides a stable space to join.
          target = await launch(fallback, outcome.outcome === 'exited' ? undefined : target.space);
          receipt.fallbackUsed = true;
          outcome = await observe(target);
          recordOutcome(outcome);
          // Never remove a primary automatically. It is user-owned and may be
          // resumed while fallback starts; retaining it also preserves evidence.
          await this.save(file, receipt);
        }
      }
    } catch (error) {
      if (unsubmittedPrimary && error === unsubmittedPrimary) {
        return notSubmitted(error);
      }
      receipt.detail = `${error.message}. Inspect the existing agent before using another requestId.`;
      // A failed observation is not proof that the launch failed.
      if (receipt.outcome !== 'unknown') receipt.outcome = 'pending';
    }
    await this.save(file, receipt);
    return receipt;
  }
}
