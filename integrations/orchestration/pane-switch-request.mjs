const proofPattern = /^[a-z0-9-]{1,64}$/;
const generationPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

// The proof selects a guard snapshot, not an arbitrary review. Check the same
// snapshot and live terminal on both sides of any asynchronous probe.
export async function paneSwitchRequest({ store, events, session, proof, generation, verify, cancelled }) {
  if (typeof proof !== 'string' || !proofPattern.test(proof)) return;
  if (generation !== undefined && (typeof generation !== 'string' || !generationPattern.test(generation))) return;
  const snapshot = store.capture(session, proof);
  if (!snapshot) return;
  const current = async () => !cancelled() && snapshot.isCurrent() && await verify() && !cancelled() && snapshot.isCurrent();
  if (!await current()) return;
  if (generation === undefined) return { causes: snapshot.causes };
  if (snapshot.causes.filter(cause => cause.type === 'review' && cause.token === generation).length !== 1) return;
  const replies = [];
  events.emit('herdr:resolve-pane-review', { session, generation, provide: result => replies.push(Promise.resolve(result).catch(() => undefined)) });
  if (replies.length !== 1) return;
  let result;
  try { result = await replies[0]; } catch { return; }
  const review = result?.review;
  if (!review || review.session !== session || review.generation !== generation || typeof review.id !== 'string' || typeof review.url !== 'string' || typeof result.current !== 'function') return;
  if (!await current() || replies.length !== 1 || !result.current()) return;
  return { review: { id: review.id, url: review.url, session, generation } };
}
