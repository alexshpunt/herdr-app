// A Pi that Herdr recovered (`--herdr-workflow-recovery`) continues the turn the
// loss interrupted and otherwise waits for the user (decision of 2026-12-07,
// LPT-2246). Nothing is recorded per turn: the session file already shows it.

/** What a recovered Pi tells itself to continue. A continuing turn is an ordinary prompt, so Pi's own provider retry applies. */
export const RESUME_TURN_PROMPT = 'Herdr restarted this agent while it was working, so your last turn was cut off. Continue that turn from where it stopped. Do not repeat work that is already done.';

/**
 * Whether the session ended in the middle of a turn. That is the case when the last
 * message is the user's prompt that was never answered, a tool result nobody
 * answered, or an assistant message that still asked for tools. A finished answer, a
 * provider error and an abort by the user are not interrupted turns: a turn that was
 * not running is never started.
 */
export function interruptedTurn(entries) {
  for (let index = entries.length - 1; index >= 0; --index) {
    const entry = entries[index];
    if (entry?.type !== 'message') continue; // Labels, model changes, compactions and the like.
    const message = entry.message;
    if (message?.role === 'user' || message?.role === 'toolResult') return true;
    if (message?.role === 'assistant') return message.stopReason === 'toolUse';
    return false; // Shell output, custom and summary messages are not the model's turn.
  }
  return false;
}
