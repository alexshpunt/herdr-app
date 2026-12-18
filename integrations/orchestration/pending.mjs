// Sleep and handoff need the full publisher stream, not the bounded timeline.
function unfinishedWork(events, read, purpose) {
  events.emit('agent:pending-work', { version: 1, ...(purpose && { purpose }), add(item) {
    if (item && typeof item === 'object' && item.endedAt == null) read(item);
  } });
}

export function hasPendingWork(events) {
  let pending = false;
  unfinishedWork(events, item => {
    // A task binding survives in the session but cannot wake it.
    if (item.kind !== 'task' || item.wakes !== false) pending = true;
  });
  return pending;
}

const MAX_PENDING_ITEMS = 40;
const OPAQUE_CAUSE_TOKEN = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

// A token is only an attribution hint. Its producer must still validate its
// owner and lifetime before any action; this collector cannot authorize one.
function handoffCause(item) {
  try {
    if (item.kind === 'question') return { type: 'question' };
    const cause = item.paneHandoffCause;
    if (!cause || typeof cause !== 'object') return;
    if (item.kind !== 'review' || cause.type !== 'review') return;
    if (typeof cause.token !== 'string' || !OPAQUE_CAUSE_TOKEN.test(cause.token)) return;
    return { type: cause.type, token: cause.token };
  } catch {
    // Optional publisher metadata must never change the handoff guard.
  }
}

function handoffCollector() {
  let code, incomplete = false;
  const causes = [];
  const reviewTokens = new Set();
  return {
    add(item) {
      if (!item || typeof item !== 'object' || item.endedAt != null) return;
      // Older entries and unknown marker values still block.
      if (item.paneHandoff === 'restore-from-session') return;
      if (item.kind === 'shell') {
        code = item.state === 'starting' ? 'terminal-starting' : item.state === 'delivering'
          ? 'terminal-delivering' : 'terminal-running';
      } else if (item.kind === 'agent wait') {
        code ??= 'background-wait';
        incomplete = true;
      } else if (item.kind === 'web search') {
        code ??= 'web-search';
        incomplete = true;
      } else {
        code ??= 'pending-work';
        const cause = handoffCause(item);
        if (!cause || causes.length === MAX_PENDING_ITEMS || (cause.type === 'review' && reviewTokens.has(cause.token))) {
          incomplete = true;
        } else {
          if (cause.type === 'review') reviewTokens.add(cause.token);
          causes.push(cause);
        }
      }
    },
    invalidate() { incomplete = true; },
    snapshot() { return { code, causes: code === 'pending-work' && !incomplete ? causes : [] }; },
  };
}

/** Snapshot the existing guard and its completely attributed pending-work causes. */
export function paneHandoffSnapshot(events) {
  const collector = handoffCollector();
  unfinishedWork(events, collector.add, 'pane-handoff');
  return collector.snapshot();
}

/** Map publisher state to codes, not user content such as commands or questions. */
export function paneHandoffBlocker(events) {
  return paneHandoffSnapshot(events).code;
}

// Each publisher contributes a fresh snapshot synchronously. Keep only the
// highest-priority items so a noisy publisher cannot exhaust the IPC budget.
export function collectPending(events, { handoff = false } = {}) {
  const items = [];
  const collector = handoff ? handoffCollector() : undefined;
  let count = 0;
  events.emit('agent:pending-work', { version: 1, ...(handoff && { purpose: 'pane-handoff' }), add(value) {
    if (collector) { try { collector.add(value); } catch { collector.invalidate(); } }
    if (!value || typeof value !== 'object' || typeof value.kind !== 'string' || typeof value.summary !== 'string' || typeof value.state !== 'string' || (typeof value.wakes !== 'boolean' && value.wakes !== null) || typeof value.startedAt !== 'number' || !Number.isFinite(value.startedAt)) return;
    count++;
    items.push({ kind: value.kind.slice(0, 64).toWellFormed(), summary: value.summary.slice(0, 500).toWellFormed(), state: value.state.slice(0, 64).toWellFormed(), wakes: value.wakes, ...(typeof value.wakeOn === 'string' ? { wakeOn: value.wakeOn.slice(0, 200).toWellFormed() } : {}), startedAt: value.startedAt, ...(typeof value.endedAt === 'number' && Number.isFinite(value.endedAt) ? { endedAt: value.endedAt } : {}) });
    items.sort((a, b) => (b.wakes === true ? 2 : b.wakes === null ? 1 : 0) - (a.wakes === true ? 2 : a.wakes === null ? 1 : 0) || b.startedAt - a.startedAt);
    if (items.length > MAX_PENDING_ITEMS) items.pop();
  } });
  return { items, omitted: count - items.length, ...(collector && { handoff: collector.snapshot() }) };
}
