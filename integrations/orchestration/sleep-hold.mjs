import { CoreRpc, ownsTerminal } from './client.mjs';

// Snapshot the full publisher stream, not the bounded timeline: omitted work can
// still require a hold, and retained completed entries do not.
export function hasPendingWork(events) {
  let pending = false;
  events.emit('agent:pending-work', { version: 1, add(item) {
    if (item && typeof item === 'object' && item.endedAt == null) pending = true;
  } });
  return pending;
}

/**
 * Reconcile the terminal's durable hold with this Pi's current work.
 * @param {{events: {emit: Function}, terminal: string, pid?: number, rpc?: boolean, coreFactory?: Function, report?: (error: unknown) => void}} options
 */
export function createSleepHold({ events, terminal, pid = process.pid, rpc = false, coreFactory = () => new CoreRpc(), report = (_error) => {} }) {
  let busy = false, closed = false, current, queue = Promise.resolve();
  const update = () => {
    queue = queue.catch(() => {}).then(async () => {
      if (closed) return;
      let wanted = busy;
      if (!wanted) {
        // An unavailable snapshot is not evidence that the Pi is idle.
        try { wanted = hasPendingWork(events); }
        catch (error) { report(error); wanted = true; }
      }
      if (wanted === current) return;
      const core = coreFactory();
      try {
        const record = await core.call('terminal.get', { terminal });
        if (!ownsTerminal(record, pid, rpc)) return;
        await core.call('terminal.sleep_options', { terminal, hold: wanted });
        current = wanted;
      } finally { core.close(); }
    }).catch(error => { current = undefined; report(error); });
    return queue;
  };
  return {
    update,
    working() { busy = true; return update(); },
    settled() { busy = false; return update(); },
    async shutdown() {
      closed = true;
      await queue;
      const core = coreFactory();
      try {
        const record = await core.call('terminal.get', { terminal });
        if (ownsTerminal(record, pid, rpc)) await core.call('terminal.sleep_options', { terminal, hold: false });
      } catch (error) { report(error); }
      finally { core.close(); }
    },
  };
}
