// Causal proof is process-local and belongs to one Pi session. It is never a
// selector exposed to a mod; eviction only removes an optional action.
export function createPaneSwitchCauses() {
  const snapshots = new Map();
  return {
    remember(session, attempt, causes) {
      if (typeof session !== 'string' || !session || typeof attempt !== 'string' || !/^[a-z0-9-]{1,64}$/.test(attempt) || !Array.isArray(causes) || !causes.length) return;
      snapshots.delete(attempt);
      snapshots.set(attempt, { session, causes: structuredClone(causes) });
      if (snapshots.size > 64) snapshots.delete(snapshots.keys().next().value);
    },
    get(session, attempt) {
      const snapshot = snapshots.get(attempt);
      return snapshot?.session === session ? structuredClone(snapshot.causes) : undefined;
    },
    capture(session, attempt) {
      const snapshot = snapshots.get(attempt);
      if (!snapshot || snapshot.session !== session) return;
      return { causes: structuredClone(snapshot.causes), isCurrent: () => snapshots.get(attempt) === snapshot };
    },
    forget(attempt) { snapshots.delete(attempt); },
    clear() { snapshots.clear(); },
  };
}
