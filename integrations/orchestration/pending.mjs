// Sleep and handoff need the full publisher stream, not the bounded timeline.
function hasUnfinishedWork(events, blocks) {
  let pending = false;
  events.emit('agent:pending-work', { version: 1, add(item) {
    if (item && typeof item === 'object' && item.endedAt == null && blocks(item)) pending = true;
  } });
  return pending;
}

export function hasPendingWork(events) {
  return hasUnfinishedWork(events, () => true);
}

export function hasPaneHandoffWork(events) {
  // A publisher may opt in only if the next Pi restores the work from this
  // same saved session. Older entries and unknown values still block.
  return hasUnfinishedWork(events, item => item.paneHandoff !== 'restore-from-session');
}

// Each publisher contributes a fresh snapshot synchronously. Keep only the
// highest-priority items so a noisy publisher cannot exhaust the IPC budget.
export function collectPending(events) {
  const items = [];
  let count = 0;
  events.emit('agent:pending-work', { version: 1, add(value) {
    if (!value || typeof value !== 'object' || typeof value.kind !== 'string' || typeof value.summary !== 'string' || typeof value.state !== 'string' || (typeof value.wakes !== 'boolean' && value.wakes !== null) || typeof value.startedAt !== 'number' || !Number.isFinite(value.startedAt)) return;
    count++;
    items.push({ kind: value.kind.slice(0, 64).toWellFormed(), summary: value.summary.slice(0, 500).toWellFormed(), state: value.state.slice(0, 64).toWellFormed(), wakes: value.wakes, ...(typeof value.wakeOn === 'string' ? { wakeOn: value.wakeOn.slice(0, 200).toWellFormed() } : {}), startedAt: value.startedAt, ...(typeof value.endedAt === 'number' && Number.isFinite(value.endedAt) ? { endedAt: value.endedAt } : {}) });
    items.sort((a, b) => (b.wakes === true ? 2 : b.wakes === null ? 1 : 0) - (a.wakes === true ? 2 : a.wakes === null ? 1 : 0) || b.startedAt - a.startedAt);
    if (items.length > 40) items.pop();
  } });
  return { items, omitted: count - items.length };
}
