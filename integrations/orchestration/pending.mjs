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

/** Map publisher state to codes, not user content such as commands or questions. */
export function paneHandoffBlocker(events) {
  let code;
  unfinishedWork(events, item => {
    // Older entries and unknown marker values still block.
    if (item.paneHandoff === 'restore-from-session') return;
    if (item.kind === 'shell') {
      code = item.state === 'starting' ? 'terminal-starting' : item.state === 'delivering'
        ? 'terminal-delivering' : 'terminal-running';
    } else if (item.kind === 'agent wait') {
      code ??= 'background-wait';
    } else if (item.kind === 'web search') {
      code ??= 'web-search';
    } else {
      code ??= 'pending-work';
    }
  }, 'pane-handoff');
  return code;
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
