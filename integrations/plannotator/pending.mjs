// Reviews belong to this Pi process, even if its active session changes. Keep
// each accepted review until its matching close or process shutdown.
export function createPendingReviews(events) {
  const reviews = new Map();
  let session;
  let stopped = false;
  const key = event => JSON.stringify([event.piSessionId, event.id]);
  const valid = event => typeof event?.piSessionId === 'string' && typeof event.id === 'string' && !!event.id && typeof event.url === 'string' && !!event.url;

  events.on('plannotator:session-opened', event => {
    if (stopped || !valid(event) || event.piSessionId !== session) return;
    const id = key(event);
    if (!reviews.has(id)) reviews.set(id, { url: event.url, startedAt: Date.now() });
  });
  events.on('plannotator:session-closed', event => {
    if (!valid(event)) return;
    const id = key(event);
    if (reviews.get(id)?.url === event.url) reviews.delete(id);
  });
  events.on('agent:pending-work', request => {
    if (request?.version !== 1 || typeof request.add !== 'function') return;
    for (const review of reviews.values()) request.add({
      kind: 'review', summary: 'Plannotator review', state: 'open', wakes: true,
      wakeOn: "the reviewer's feedback", startedAt: review.startedAt,
    });
  });
  return {
    session(id) { session = id; },
    shutdown() { stopped = true; session = undefined; reviews.clear(); },
  };
}
