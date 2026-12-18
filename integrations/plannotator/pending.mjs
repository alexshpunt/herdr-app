import http from 'node:http';
import { randomUUID } from 'node:crypto';

// Probe only local HTTP review servers. An advertised remote URL cannot safely
// prove that its Pi-hosted server is gone, so it remains inconclusive.
export function probeReview(url) {
  let parsed;
  try { parsed = new URL(url); } catch { return Promise.resolve('unknown'); }
  if (parsed.protocol !== 'http:' || !['localhost', '127.0.0.1'].includes(parsed.hostname)) return Promise.resolve('unknown');
  return new Promise(resolve => {
    let done = false;
    const finish = result => { if (!done) { done = true; resolve(result); } };
    const target = new URL('/api/plan', parsed);
    // Plannotator's local listener binds IPv4 even if localhost resolves to ::1.
    const request = http.get(target, { hostname: '127.0.0.1', headers: { host: parsed.host } }, response => {
      response.resume();
      finish('unknown'); // Any HTTP response, including errors, is inconclusive.
    });
    request.setTimeout(3000, () => { finish('unknown'); request.destroy(); });
    // A reset or broken pipe can come from a live server; only a refused
    // connection establishes that no listener was accepting on this port.
    request.on('error', error => finish(error.code === 'ECONNREFUSED' ? 'gone' : 'unknown'));
  });
}

// Reviews belong to this Pi process, even if its active session changes. Keep
// each accepted review until its matching close, confirmed server exit, or a
// real shutdown. The caller retains the map across extension reloads.
export function createPendingReviews(events, { reviews = new Map(), probe = probeReview } = {}) {
  let session;
  let stopped = false;
  let timer;
  let checking = false;
  const key = event => JSON.stringify([event.piSessionId, event.id]);
  const valid = event => typeof event?.piSessionId === 'string' && typeof event.id === 'string' && !!event.id && typeof event.url === 'string' && !!event.url;
  const reconcile = async () => {
    if (stopped || checking) return;
    checking = true;
    try {
      await Promise.all([...reviews].map(async ([id, review]) => {
        let result;
        try { result = await probe(review.url); } catch { return; }
        if (!stopped && result === 'gone' && reviews.get(id) === review) reviews.delete(id);
      }));
    } finally { checking = false; }
  };

  events.on('plannotator:session-opened', event => {
    if (stopped || !valid(event) || event.piSessionId !== session) return;
    const id = key(event);
    if (!reviews.has(id)) reviews.set(id, { url: event.url, startedAt: Date.now(), generation: randomUUID() });
  });
  events.on('plannotator:session-closed', event => {
    if (stopped || !valid(event)) return;
    const id = key(event);
    if (reviews.get(id)?.url === event.url) reviews.delete(id);
  });
  events.on('agent:pending-work', request => {
    if (stopped || request?.version !== 1 || typeof request.add !== 'function') return;
    for (const review of reviews.values()) request.add({
      kind: 'review', summary: 'Plannotator review', state: 'open', wakes: true,
      wakeOn: "the reviewer's feedback", startedAt: review.startedAt,
      ...(request.purpose === 'pane-handoff' && review.generation
        ? { paneHandoffCause: { type: 'review', token: review.generation } } : {}),
    });
  });
  return {
    // Read immediately in the open-event handler; a later lookup could see a
    // different opening that reused the same Plannotator id and URL.
    generation(event) {
      if (stopped || !valid(event) || event.piSessionId !== session) return;
      const review = reviews.get(key(event));
      if (review?.url === event.url) return review.generation;
    },
    session(id) {
      session = id;
      if (!timer) { timer = setInterval(() => { void reconcile(); }, 5000); timer.unref(); }
    },
    reconcile,
    shutdown(reason) {
      stopped = true; session = undefined; clearInterval(timer);
      if (reason === 'quit' || reason === undefined) reviews.clear();
    },
  };
}
