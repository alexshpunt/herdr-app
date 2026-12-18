import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import { rpcChildOf } from './rpc-owner.mjs';

const identity = value => value && typeof value === 'object' && typeof value.terminal === 'string' && value.terminal && typeof value.session === 'string' && value.session;
const error = (code, message, effect = 'not-applied') => Object.assign(new Error(message), { code, effect });
const address = value => typeof value === 'string' && /^(?:[^/\s]+\/)?t[a-zA-Z0-9]+$/.test(value);
const machine = value => {
  const match = /^([^/\s]+)\/t[a-zA-Z0-9]+$/.exec(value ?? '');
  return match ? match[1] : null;
};
// Only two qualified, different App machines ask the target for its own /proc proof.
// Local, unqualified and same-machine addresses keep the existing local /proc route.
const same = (a, b) => a?.terminal === b?.terminal && a?.session === b?.session;
const rootArgs = terminal => {
  const match = /^(?:([^/\s]+)\/)?(t[a-zA-Z0-9]+)$/.exec(terminal ?? '');
  if (!match) throw error('HERDR_OWNERSHIP_INVALID', 'Invalid root terminal');
  return { name: `ho.${createHash('sha256').update(match[2]).digest('hex').slice(0, 28)}`, ...(match[1] ? { on: match[1] } : {}) };
};
const label = record => {
  const raw = record?.labels?.['herdr.helper-root'];
  if (raw === undefined) return null;
  let value;
  try { value = JSON.parse(raw); } catch { throw error('HERDR_OWNERSHIP_INVALID', 'Invalid helper lineage'); }
  if (!address(value?.root) || typeof value.session !== 'string' || !value.session || typeof value.operationId !== 'string' || !value.operationId)
    throw error('HERDR_OWNERSHIP_INVALID', 'Invalid helper lineage');
  return value;
};
const digest = token => createHash('sha256').update(token).digest('hex');
const hashValid = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
const proof = (hash, token) => hashValid(hash) && typeof token === 'string' && /^[a-f0-9]{64}$/.test(token) && timingSafeEqual(Buffer.from(hash, 'hex'), Buffer.from(digest(token), 'hex'));
const validV2 = value => value?.version === 2 && typeof value.targetSession === 'string' && value.targetSession && (value.owner === null || identity(value.owner)) && address(value.active) && Number.isSafeInteger(value.ownerRevision) && value.ownerRevision >= 0 && (value.pending === null || (value.pending && typeof value.pending.operationId === 'string' && value.pending.operationId && address(value.pending.source) && hashValid(value.pending.tokenHash))) && (value.arrival === null || (value.arrival && typeof value.arrival.operationId === 'string' && address(value.arrival.terminal) && hashValid(value.arrival.tokenHash)));

/**
 * Whether a recorded owner is provably gone: its terminal no longer exists or finished, or its Pi exited
 * and left the terminal to another process. A sleeping or waking owner is alive, and anything that cannot
 * be told (a failed read, a Pi still starting, a replaced session) counts as alive.
 */
async function ownerGone(core, owner) {
  let record;
  try { record = await core.call('terminal.get', { terminal: owner.terminal }); }
  catch (cause) { return cause?.code === 'not_found'; }
  if (record?.state === 'finished') return true;
  if (record?.state !== 'live') return false;
  let pi;
  try { pi = JSON.parse(record.labels?.['herdr.pi'] ?? 'null'); } catch { return false; }
  if (pi?.version !== 1 || !Number.isSafeInteger(pi.pid) || typeof pi.session !== 'string' || !pi.session || pi.session !== owner.session) return false;
  if (record.pid === pi.pid || record.foreground?.pid === pi.pid || rpcChildOf(record, pi, pi.pid, pi.session)) return false;
  const crash = record._herdr_pi_crash;
  if (Number.isInteger(crash?.signal) && crash.pid === pi.pid && crash.session === pi.session) return true;
  // The terminal's own process is in the foreground again: the shell the Pi was started from.
  return Number.isSafeInteger(record.pid) && record.foreground?.pid === record.pid;
}

function identityProof(value, terminal) {
  if (!value || typeof value !== 'object' || typeof value.state !== 'string')
    throw error('HERDR_OWNERSHIP_UNAVAILABLE', 'The target machine returned an invalid identity proof; retry');
  if (value.state === 'unavailable')
    throw error('HERDR_OWNERSHIP_UNAVAILABLE', 'Could not verify the target Pi on its machine; retry after it reconnects');
  if (value.state === 'not-live') {
    if (!['state', 'label', 'mismatch', 'child', 'missing'].includes(value.reason))
      throw error('HERDR_OWNERSHIP_UNAVAILABLE', 'The target machine returned an invalid identity proof; retry');
    return null;
  }
  if (value.state !== 'live' || value.terminal !== terminal || !Number.isSafeInteger(value.pid) || value.pid <= 0 || typeof value.session !== 'string' || !value.session || !Number.isSafeInteger(value.brokerPid) || value.brokerPid <= 0)
    throw error('HERDR_OWNERSHIP_UNAVAILABLE', 'The target machine returned an invalid identity proof; retry');
  return value;
}

/**
 * Persist ownership on the target core. The immutable launch label supplies the
 * first owner before any document exists; a released document must remain explicit.
 * `caller` is authenticated by the bridge, and `expected` is an inspected Pi identity.
 */
export async function ownership(core, { action, terminal, caller, expected, revision }) {
  if (!['read', 'claim', 'release'].includes(action)) throw error('HERDR_OWNERSHIP_INVALID', 'Invalid ownership action');
  const match = /^(?:([^/\s]+)\/)?(t[a-zA-Z0-9]+)$/.exec(terminal ?? '');
  const validExpected = Number.isSafeInteger(expected?.pid) && expected.pid > 0 && typeof expected.session === 'string' && expected.session;
  if (!match || !identity(caller) || (!validExpected && !(action === 'read' && expected === undefined)))
    throw error('HERDR_OWNERSHIP_INVALID', 'A terminal, authenticated caller and inspected Pi identity are required');
  const originalArgs = rootArgs(terminal);
  async function target() {
    const callerMachine = machine(caller.terminal);
    const targetMachine = machine(terminal);
    const remoteRead = action === 'read' && callerMachine !== null && targetMachine !== null && callerMachine !== targetMachine;
    const record = await core.call('terminal.get', { terminal, ...(remoteRead && { identity: true }) });
    let pi;
    try { pi = JSON.parse(record?.labels?.['herdr.pi'] ?? 'null'); } catch { /* Refuse a malformed label. */ }
    // A GUI v2 pane's terminal process is its broker; the Pi is the broker's child.
    // Local, unqualified and same-machine addresses keep their existing local /proc validation.
    // Only a cross-machine read may fold the target /proc proof into the required terminal.get;
    // claim/release keep their existing validation and never request the proof.
    let live = false;
    if (record?.state === 'live') {
      if (record.pid === pi?.pid || record.foreground?.pid === pi?.pid) live = true;
      else if (!remoteRead)
        live = rpcChildOf(record, pi, pi?.pid, pi?.session);
      else if (pi?.version === 1 && Number.isSafeInteger(pi.rpcOwner) && pi.rpcOwner === record.pid) {
        const proof = identityProof(record.ownershipIdentity, terminal);
        live = proof !== null && proof.terminal === terminal && proof.pid === pi.pid && proof.session === pi.session && proof.brokerPid === record.pid;
      }
    }
    // A sleeping terminal retains the last Pi identity in its label.
    const sleeping = record?.state === 'asleep' || record?.state === 'waking';
    const crash = record?._herdr_pi_crash;
    const finished = action === 'read' && (record?.state === 'finished'
      || (!live && Number.isInteger(crash?.signal) && crash.pid === pi?.pid && crash.session === pi?.session));
    const early = finished && expected === undefined && pi === null;
    const unobserved = finished && expected === undefined && pi?.version === 1 && Number.isSafeInteger(pi.pid) && pi.pid > 0 && typeof pi.session === 'string' && pi.session;
    if (!early && !unobserved && ((!live && !sleeping && !finished) || pi?.version !== 1 || pi.pid !== expected?.pid || pi.session !== expected?.session))
      throw error('HERDR_OWNERSHIP_STALE', 'The target Pi changed; inspect it again before changing ownership');
    let initial = null;
    const raw = record.labels?.['herdr.helper-owner'];
    if (raw !== undefined) {
      try { initial = JSON.parse(raw); } catch { throw error('HERDR_OWNERSHIP_INVALID', 'The initial helper owner is invalid'); }
      if (!identity(initial)) throw error('HERDR_OWNERSHIP_INVALID', 'The initial helper owner is invalid');
    }
    if (early && !initial) throw error('HERDR_OWNERSHIP_STALE', 'The finished terminal has no initial helper owner');
    const targetSession = expected?.session ?? pi?.session;
    if (initial && typeof pi?.helperSession === 'string' && pi.helperSession !== targetSession) initial = null;
    const parsedLineage = label(record);
    // A replacement Pi does not inherit the previous session's route.
    const lineage = parsedLineage?.session === targetSession ? parsedLineage : null;
    return { initial, early, targetSession, lineage };
  }
  for (let attempt = 0; attempt < 16; attempt++) {
    const { initial, early, targetSession, lineage } = await target();
    const args = lineage ? rootArgs(lineage.root) : originalArgs;
    const current = await core.call('doc.get', args);
    if (!Number.isSafeInteger(current?.version) || current.version < 0)
      throw error('HERDR_OWNERSHIP_INVALID', 'The ownership document has no valid version');
    if (early && (current.version !== 0 || current.value !== null)) throw error('HERDR_OWNERSHIP_STALE', 'The finished terminal has prior ownership state');
    const stored = current.value;
    if (stored !== null && !(validV2(stored) || (stored?.version === 1 && typeof stored.targetSession === 'string' && (stored.owner === null || identity(stored.owner)))))
      throw error('HERDR_OWNERSHIP_INVALID', 'The ownership document is invalid');
    if (lineage && (!validV2(stored) || stored.active !== terminal || stored.targetSession !== targetSession || stored.arrival?.operationId !== lineage.operationId || stored.arrival?.terminal !== terminal))
      throw error('HERDR_OWNERSHIP_STALE', 'Helper lineage is not the committed active route');
    if (!lineage && validV2(stored) && stored.active !== terminal)
      throw error('HERDR_OWNERSHIP_STALE', 'The helper moved to another terminal');
    const logicalRevision = validV2(stored) ? stored.ownerRevision : current.version;
    // A document for an earlier Pi session cannot confer ownership of its replacement.
    // The next claim replaces it using the same CAS revision.
    const owner = stored ? (stored.targetSession === targetSession ? stored.owner : null) : initial;
    if (action === 'read') return { owner, revision: logicalRevision };
    // An owner that no longer exists cannot release or answer for its agents; anyone may take over or
    // release them, still under the revision check below.
    const departed = !!owner && owner.session !== caller.session && await ownerGone(core, owner);
    if (action === 'claim' && owner?.session === caller.session) return { owner, revision: logicalRevision };
    if (action === 'claim' && owner && !departed) throw error('HERDR_OWNERSHIP_BUSY', 'Another agent owns this agent; its owner must release it first');
    if (action === 'release' && owner?.session !== caller.session && !departed)
      throw error('HERDR_OWNERSHIP_NOT_OWNER', 'Only the current owner can release this agent');
    if (action === 'release' && revision !== logicalRevision)
      throw error('HERDR_OWNERSHIP_STALE', 'Ownership changed; inspect it before releasing the agent');
    // Recheck just before the CAS. A second check after the CAS detects a target change
    // during the write; the resulting ownership stays bound to the old Pi session.
    await target();
    const next = validV2(stored)
      ? { ...stored, targetSession: expected.session, owner: action === 'claim' ? caller : null, relation: action === 'claim' ? 'tamed' : null, ownerRevision: logicalRevision + 1, ...(stored.targetSession !== expected.session ? { pending: null, arrival: null } : {}) }
      : { version: 1, targetSession: expected.session, owner: action === 'claim' ? caller : null, relation: action === 'claim' ? 'tamed' : null, ...(stored?.ownershipDeliveries ? { ownershipDeliveries: stored.ownershipDeliveries } : {}) };
    let written;
    try {
      written = await core.call('doc.set', { ...args, version: current.version, value: next, ownershipTarget: terminal });
    } catch (cause) {
      if (cause?.code === 'conflict') continue;
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'The ownership change may have applied; inspect it before retrying', 'unknown');
    }
    try { await target(); } catch {
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'Ownership changed but the target Pi could not be confirmed; inspect it before retrying', 'unknown');
    }
    if (!Number.isSafeInteger(written?.version) || written.version <= current.version)
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'The ownership change was sent but its revision is invalid; inspect it before retrying', 'unknown');
    return { owner: next.owner, revision: validV2(next) ? next.ownerRevision : written.version };
  }
  throw error('HERDR_OWNERSHIP_CONFLICT', 'Ownership is changing concurrently; inspect it and retry');
}

// The active Pi alone may prepare its own route. Only a staged terminal carrying
// the operation binding can commit it; every CAS preserves the latest owner.
export async function teleportOwnership(core, { action, operationId, token, caller, pid }) {
  if (!['prepare', 'abort', 'arrive'].includes(action) || !identity(caller) || !address(caller.terminal) || !Number.isSafeInteger(pid) || pid <= 0 || typeof operationId !== 'string' || !operationId || operationId.length > 256)
    throw error('HERDR_OWNERSHIP_INVALID', 'Invalid handoff request');
  const record = await core.call('terminal.get', { terminal: caller.terminal });
  let published;
  try { published = JSON.parse(record?.labels?.['herdr.pi'] ?? 'null'); } catch { /* A malformed label proves nothing. */ }
  if (record?.state !== 'live' || (record.pid !== pid && record.foreground?.pid !== pid && !rpcChildOf(record, published, pid, caller.session))) throw error('HERDR_OWNERSHIP_STALE', 'The handoff Pi is not the terminal process');
  const parsedLineage = label(record);
  const lineage = parsedLineage?.session === caller.session ? parsedLineage : null;
  if (action === 'arrive' && (!lineage || lineage.operationId !== operationId)) throw error('HERDR_OWNERSHIP_STALE', 'Missing arrival binding');
  const root = lineage?.root ?? caller.terminal;
  const args = rootArgs(root);
  let initial = null;
  if (!lineage && record.labels?.['herdr.helper-owner'] !== undefined) {
    try { initial = JSON.parse(record.labels['herdr.helper-owner']); } catch { throw error('HERDR_OWNERSHIP_INVALID', 'Invalid initial owner'); }
    if (!identity(initial)) throw error('HERDR_OWNERSHIP_INVALID', 'Invalid initial owner');
    let pi;
    try { pi = JSON.parse(record.labels['herdr.pi'] ?? 'null'); } catch { /* No implicit owner for malformed Pi label. */ }
    if (pi?.helperSession && pi.helperSession !== caller.session) initial = null;
  }
  const arrivalToken = action === 'prepare' ? randomBytes(32).toString('hex') : undefined;
  for (let attempt = 0; attempt < 16; attempt++) {
    const current = await core.call('doc.get', args);
    if (!Number.isSafeInteger(current?.version) || current.version < 0) throw error('HERDR_OWNERSHIP_INVALID', 'Invalid document revision');
    const value = current.value;
    if (value !== null && !(validV2(value) || (value?.version === 1 && typeof value.targetSession === 'string' && (value.owner === null || identity(value.owner))))) throw error('HERDR_OWNERSHIP_INVALID', 'Invalid ownership document');
    if (lineage && !validV2(value)) throw error('HERDR_OWNERSHIP_STALE', 'Unrecognized helper lineage');
    if (value && value.targetSession !== caller.session) {
      if (action === 'prepare' && !lineage) return null;
      throw error('HERDR_OWNERSHIP_STALE', 'Helper session changed');
    }
    let next;
    if (action === 'prepare') {
      if (validV2(value) && (value.active !== caller.terminal || (lineage && (value.arrival?.terminal !== caller.terminal || value.arrival?.operationId !== lineage.operationId)))) throw error('HERDR_OWNERSHIP_STALE', 'Source is not the active helper');
      if (!value && !initial) return null;
      if (value?.version === 1 && !value.owner) return null;
      if (validV2(value) && value.pending) {
        if (value.pending.operationId === operationId && value.pending.source === caller.terminal) throw error('HERDR_OWNERSHIP_UNKNOWN', 'Handoff is already prepared; its private token cannot be recovered', 'unknown');
        throw error('HERDR_OWNERSHIP_BUSY', 'Another helper handoff is pending');
      }
      next = validV2(value) ? { ...value } : { version: 2, targetSession: caller.session, owner: value ? value.owner : initial, relation: value?.relation ?? null, active: caller.terminal, ownerRevision: current.version, pending: null, arrival: null, launchRelation: record.labels?.['herdr.relation'] ?? null, ...(value?.ownershipDeliveries ? { ownershipDeliveries: value.ownershipDeliveries } : {}) };
      next.pending = { operationId, source: caller.terminal, tokenHash: digest(arrivalToken) };
    } else if (action === 'abort') {
      if (!validV2(value) || value.active !== caller.terminal) throw error('HERDR_OWNERSHIP_STALE', 'Source is not the active helper');
      if (!value.pending) return null;
      if (value.pending.operationId !== operationId || value.pending.source !== caller.terminal) throw error('HERDR_OWNERSHIP_STALE', 'Another handoff is pending');
      next = { ...value, pending: null };
    } else {
      if (!validV2(value)) throw error('HERDR_OWNERSHIP_STALE', 'No prepared helper handoff');
      if (value.active === caller.terminal && value.arrival?.terminal === caller.terminal && value.arrival?.operationId === operationId && proof(value.arrival.tokenHash, token)) return { root };
      if (!value.pending || value.pending.operationId !== operationId || value.pending.source !== value.active || value.active === caller.terminal || !proof(value.pending.tokenHash, token)) throw error('HERDR_OWNERSHIP_STALE', 'No matching prepared helper handoff');
      next = { ...value, active: caller.terminal, pending: null, arrival: { operationId, terminal: caller.terminal, tokenHash: value.pending.tokenHash } };
    }
    try {
      const written = await core.call('doc.set', { ...args, version: current.version, value: next, ownershipTarget: caller.terminal });
      if (!Number.isSafeInteger(written?.version) || written.version <= current.version) throw error('HERDR_OWNERSHIP_UNKNOWN', 'Handoff revision not confirmed', 'unknown');
      return action === 'abort' ? null : action === 'prepare' ? { root, token: arrivalToken } : { root };
    } catch (cause) {
      if (cause?.code === 'conflict') continue;
      if (cause?.effect === 'unknown') throw cause;
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'Handoff may have applied; inspect before retrying', 'unknown');
    }
  }
  throw error('HERDR_OWNERSHIP_CONFLICT', 'Handoff is changing concurrently');
}

// Read the root document first: the original terminal can already be gone.
export async function helperLocate(core, { terminal, session, caller }) {
  if (!address(terminal) || typeof session !== 'string' || !session || !identity(caller)) throw error('HERDR_OWNERSHIP_INVALID', 'Invalid helper lookup');
  let root = terminal, current = await core.call('doc.get', rootArgs(root));
  if (!validV2(current.value)) {
    let record;
    try { record = await core.call('terminal.get', { terminal }); }
    catch (cause) { if (cause?.code === 'not_found') return null; throw cause; }
    const lineage = label(record);
    if (!lineage || lineage.session !== session) return null;
    root = lineage.root;
    current = await core.call('doc.get', rootArgs(root));
    if (!validV2(current.value) || current.value.active !== terminal || current.value.arrival?.operationId !== lineage.operationId || current.value.arrival?.terminal !== terminal) return null;
  }
  const value = current.value;
  if (value.targetSession !== session || !same(value.owner, caller)) return null;
  return { terminal: value.active, root, revision: value.ownerRevision };
}
