// Only Herdr's recovery startup may continue an abandoned turn; the transcript
// distinguishes a shutdown from a deliberate stop and an older ambiguous abort.

/** What a recovered Pi tells itself to continue. A continuing turn is an ordinary prompt, so Pi's own provider retry applies. */
export const RESUME_TURN_PROMPT = 'Herdr restarted this agent while it was working, so your last turn was cut off. Continue that turn from where it stopped. Do not repeat work that is already done.';

export const ABORT_SOURCE_ENTRY = 'herdr:abort-source';

// Pi ends the same way on SIGTERM/SIGHUP as on /quit (session_shutdown with
// reason "quit"). A signal comes from a shutdown or a closed terminal, not from
// the user leaving Pi, so it must not forget the recovery command. Listeners
// stay registered once per process across extension reloads.
const SIGNALLED = Symbol.for('herdr-orchestration.resume.signalled');
export function watchShutdownSignals(processObject = process) {
  if (processObject[SIGNALLED]) return processObject[SIGNALLED];
  const state = { signalled: false };
  processObject[SIGNALLED] = state;
  for (const signal of ['SIGTERM', 'SIGHUP', ...(processObject.platform === 'win32' ? ['SIGBREAK'] : [])]) {
    // First, so the flag is set before Pi's own handler starts its shutdown.
    // Alone, it would swallow the signal: then let the default action end the process.
    const listener = () => {
      state.signalled = true;
      if (processObject.listenerCount(signal) > 1) return;
      processObject.removeListener(signal, listener);
      processObject.kill(processObject.pid, signal);
    };
    try { processObject.prependListener(signal, listener); } catch { /* Not supported on this platform. */ }
  }
  return state;
}

/** The last message on this branch, ignoring session metadata. */
export function lastTurnMessage(entries) {
  return entries.findLast(entry => entry?.type === 'message');
}

/** Stop provenance belongs to one saved message, not every abort in the session. */
export function abortSourceOf(entries) {
  const index = entries.findLastIndex(entry => entry?.type === 'message');
  const message = entries[index]?.message;
  if (!awaitingResponse(message) && (message?.role !== 'assistant' || message.stopReason !== 'aborted')) return;
  for (let cursor = entries.length - 1; cursor > index; --cursor) {
    const entry = entries[cursor];
    if (entry?.type !== 'custom' || entry.customType !== ABORT_SOURCE_ENTRY) continue;
    const { messageId, source } = entry.data ?? {};
    if (typeof messageId === 'string' && entries[index].id === messageId
      && (source === 'shutdown' || source === 'user')) return source;
  }
}

/** Whether the tail still needs a model response, before accounting for stop provenance. */
export function awaitingResponse(message) {
  return message?.role === 'user' || message?.role === 'toolResult'
    || (message?.role === 'assistant' && message.stopReason === 'toolUse');
}

export function interruptedTurn(entries) {
  const source = abortSourceOf(entries);
  if (source) return source === 'shutdown';
  return awaitingResponse(lastTurnMessage(entries)?.message);
}
