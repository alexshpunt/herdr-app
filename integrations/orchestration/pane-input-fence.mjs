import { randomBytes } from 'node:crypto';
import { CoreRpc } from './client.mjs';
import { loginLaunchPrefix, supportsLoginFallback } from './recovery-record.mjs';

const TIMEOUT = 2500;
const INPUT_FENCE = 'terminal_input_fence';

/** A pane fence belongs to the terminal's own Core, not a discovery route. */
function terminalCore() {
  const terminalSocket = process.env.HC_TERMINAL_SOCKET;
  if (!terminalSocket) throw new Error('GUI v2 needs a Pi started from the Herdr App.');
  return new CoreRpc({ terminalSocket, helloTimeout: TIMEOUT });
}

function fenceUpdate(core, scope, nonce, operation, recover) {
  return core.call('terminal.input_fence', { ...scope, nonce, operation, recover }, TIMEOUT);
}

function paneScope() {
  return { terminal: process.env.HC_TERMINAL_ID, scope: process.env.HC_SCOPE, pid: process.pid };
}

export async function supportsPaneInputFence() {
  const core = terminalCore();
  try { return (await core.ready).features?.includes(INPUT_FENCE) === true; }
  finally { core.close(); }
}

export async function acknowledgePaneInput(nonce) {
  const core = terminalCore();
  try { return await fenceUpdate(core, paneScope(), nonce, 'ready'); }
  finally { core.close(); }
}

function watchMarker(ui, nonce) {
  let unsubscribe, timer;
  const received = new Promise((resolve, reject) => {
    unsubscribe = ui.onTerminalInput(data => {
      if (data !== `\x1b]7578;${nonce}\x07`) return;
      resolve(undefined);
      return { consume: true };
    });
    timer = setTimeout(() => reject(new Error('Pi did not receive the ordered terminal input marker.')), TIMEOUT);
  });
  return { received, finish() {
    clearTimeout(timer);
    // A slow holder might still forward the marker just after refusal. It is
    // never user input, so consume that exact nonce until the new attempt.
    const expiry = setTimeout(() => unsubscribe?.(), TIMEOUT * 2);
    expiry.unref();
  } };
}

export function paneInputFence(ui) {
  const nonce = randomBytes(16).toString('hex');
  const scope = paneScope();
  const core = terminalCore();
  const prefix = loginLaunchPrefix(process.env);
  let mayHaveReservation = false, prepared = false;
  const update = (operation, recover) => fenceUpdate(core, scope, nonce, operation, recover);
  async function owner() {
    const record = await core.call('terminal.get', { terminal: scope.terminal }, TIMEOUT);
    if (record?.address !== scope.terminal || record?.pid !== scope.pid || record?.state !== 'live' || record?.keep !== true) {
      throw new Error('Only the managed Pi at the root of this kept pane can switch modes.');
    }
    return record;
  }
  return {
    nonce,
    async prepare() {
      if (!(await core.ready).features?.includes(INPUT_FENCE)) throw new Error('GUI v2 needs a newer Herdr Core with ordered terminal input.');
      await owner();
      const marker = watchMarker(ui, nonce);
      mayHaveReservation = true;
      try {
        await Promise.all([update('prepare'), marker.received]);
        prepared = true;
      } finally { marker.finish(); }
    },
    async commit(recover) {
      if (!prepared) throw new Error('Core did not prepare the pane input fence.');
      // Do not carry authorization to another Core after Prepare. Check the
      // current kept root and its policy again on the same connection.
      const { features } = await core.ready;
      const record = await owner();
      const login = prefix && supportsLoginFallback(features) && record.exit_fallback?.env_policy === 'login';
      return update('commit', login ? [...prefix, ...recover] : recover);
    },
    cancel() { return mayHaveReservation ? update('cancel') : undefined; },
    close() { core.close(); },
  };
}
