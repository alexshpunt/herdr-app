import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';
import { appendFileSync } from 'node:fs';

export default function lifecycle(pi: ExtensionAPI) {
  pi.on('session_start', (event, ctx) => {
    appendFileSync(process.env.HERDR_FIXTURE_LIFECYCLE!, `${JSON.stringify({
      reason: event.reason,
      mode: ctx.mode,
      session: ctx.sessionManager.getSessionFile(),
    })}\n`);
  });
}
