import { readFileSync } from 'node:fs';
import path from 'node:path';

export const PROMPT_FLAG = 'herdr-workflow-prompt';
export const PROMPT_ENTRY = 'herdr:workflow-prompt';
export const HERDR_SESSION_FLAGS = ['herdr-workflow-model', 'herdr-workflow-thinking', 'herdr-depth', PROMPT_FLAG];

/** Resolve only a target-local snapshot. Neither flag nor session entry is a path. */
export function readWorkflowPrompt(reference, agentDir) {
  const match = typeof reference === 'string' && /^(append|replace):([a-f0-9]{32})$/.exec(reference);
  if (!match) throw new Error('Invalid workflow prompt reference');
  const bytes = readFileSync(path.join(agentDir, 'herdr-workflow-prompts', match[2]));
  const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  if (/^[\s\u0085]*$/u.test(text)) throw new Error('Empty workflow prompt snapshot');
  return { mode: match[1], text };
}
