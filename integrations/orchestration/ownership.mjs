import { createHash } from 'node:crypto';

const identity = value => value && typeof value === 'object' && typeof value.terminal === 'string' && value.terminal && typeof value.session === 'string' && value.session;
const error = (code, message, effect = 'not-applied') => Object.assign(new Error(message), { code, effect });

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
  const on = match[1];
  const name = `ho.${createHash('sha256').update(match[2]).digest('hex').slice(0, 28)}`;
  const args = on ? { name, on } : { name };
  async function target() {
    const record = await core.call('terminal.get', { terminal });
    let pi;
    try { pi = JSON.parse(record?.labels?.['herdr.pi'] ?? 'null'); } catch { /* Refuse a malformed label. */ }
    const live = record?.state === 'live' && (record.pid === pi?.pid || record.foreground?.pid === pi?.pid);
    const finished = action === 'read' && record?.state === 'finished';
    const early = finished && expected === undefined && pi === null;
    const unobserved = finished && expected === undefined && pi?.version === 1 && Number.isSafeInteger(pi.pid) && pi.pid > 0 && typeof pi.session === 'string' && pi.session;
    if (!early && !unobserved && ((!live && !finished) || pi?.version !== 1 || pi.pid !== expected?.pid || pi.session !== expected?.session))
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
    return { initial, early, targetSession };
  }
  for (let attempt = 0; attempt < 16; attempt++) {
    const { initial, early, targetSession } = await target();
    const current = await core.call('doc.get', args);
    if (!Number.isSafeInteger(current?.version) || current.version < 0)
      throw error('HERDR_OWNERSHIP_INVALID', 'The ownership document has no valid version');
    if (early && (current.version !== 0 || current.value !== null)) throw error('HERDR_OWNERSHIP_STALE', 'The finished terminal has prior ownership state');
    const stored = current.value;
    if (stored !== null && (!stored || stored.version !== 1 || typeof stored.targetSession !== 'string' || !(stored.owner === null || identity(stored.owner))))
      throw error('HERDR_OWNERSHIP_INVALID', 'The ownership document is invalid');
    // A document for an earlier Pi session cannot confer ownership of its replacement.
    // The next claim replaces it using the same CAS revision.
    const owner = stored ? (stored.targetSession === targetSession ? stored.owner : null) : initial;
    if (action === 'read') return { owner, revision: current.version };
    if (action === 'claim' && owner?.session === caller.session) return { owner, revision: current.version };
    if (action === 'claim' && owner) throw error('HERDR_OWNERSHIP_BUSY', 'Another agent owns this agent; its owner must release it first');
    if (action === 'release' && owner?.session !== caller.session)
      throw error('HERDR_OWNERSHIP_NOT_OWNER', 'Only the current owner can release this agent');
    if (action === 'release' && revision !== current.version)
      throw error('HERDR_OWNERSHIP_STALE', 'Ownership changed; inspect it before releasing the agent');
    // Recheck just before the CAS. A second check after the CAS detects a target change
    // during the write; the resulting ownership stays bound to the old Pi session.
    await target();
    const next = { version: 1, targetSession: expected.session, owner: action === 'claim' ? caller : null, relation: action === 'claim' ? 'tamed' : null };
    let written;
    try {
      written = await core.call('doc.set', { ...args, version: current.version, value: next });
    } catch (cause) {
      if (cause?.code === 'conflict') continue;
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'The ownership change may have applied; inspect it before retrying', 'unknown');
    }
    try { await target(); } catch {
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'Ownership changed but the target Pi could not be confirmed; inspect it before retrying', 'unknown');
    }
    if (!Number.isSafeInteger(written?.version) || written.version <= current.version)
      throw error('HERDR_OWNERSHIP_UNKNOWN', 'The ownership change was sent but its revision is invalid; inspect it before retrying', 'unknown');
    return { owner: next.owner, revision: written.version };
  }
  throw error('HERDR_OWNERSHIP_CONFLICT', 'Ownership is changing concurrently; inspect it and retry');
}
