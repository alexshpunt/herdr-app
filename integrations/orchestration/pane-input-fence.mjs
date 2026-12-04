import { randomBytes } from 'node:crypto';
import { createConnection } from 'node:net';

const TIMEOUT = 2500;

/** Talk to the terminal's own Core. No remote routing or terminal text matching. */
function coreCall(method, params) {
  return new Promise((resolve, reject) => {
    const socket = createConnection(process.env.HC_TERMINAL_SOCKET);
    let response = '';
    function finish(error, result) {
      socket.destroy();
      if (error) reject(error); else resolve(result);
    }
    socket.setEncoding('utf8');
    socket.setTimeout(TIMEOUT, () => finish(new Error('Core did not confirm the input fence.')));
    socket.once('error', () => finish(new Error('The pane lost its Core input connection.')));
    socket.once('close', () => reject(new Error('The pane lost its Core input connection.')));
    socket.once('connect', () => socket.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }) + '\n'));
    socket.on('data', chunk => {
      response += chunk;
      if (response.length > 65536) return finish(new Error('Invalid Core input fence reply.'));
      const end = response.indexOf('\n');
      if (end < 0) return;
      try {
        const packet = JSON.parse(response.slice(0, end));
        if (packet.id !== 1) throw new Error('Invalid Core input fence reply.');
        if (packet.error || !packet.result) throw new Error(packet.error?.message ?? 'Core refused the input fence.');
        finish(undefined, packet.result);
      } catch (error) { finish(error); }
    });
  });
}

function update(nonce, operation, recover) {
  return coreCall('terminal.input_fence', {
    terminal: process.env.HC_TERMINAL_ID, scope: process.env.HC_SCOPE, pid: process.pid, nonce, operation, recover,
  });
}

export async function supportsPaneInputFence() {
  const hello = await coreCall('hello', {});
  return hello.features?.includes('terminal_input_fence') === true;
}

export function acknowledgePaneInput(nonce) {
  return update(nonce, 'ready');
}

export function paneInputFence(ui) {
  const nonce = randomBytes(16).toString('hex');
  let unsubscribe;
  let timer;
  const marker = new Promise((resolve, reject) => {
    unsubscribe = ui.onTerminalInput(data => {
      if (data !== `\x1b]7578;${nonce}\x07`) return;
      resolve(undefined);
      return { consume: true };
    });
    timer = setTimeout(() => reject(new Error('Pi did not receive the ordered terminal input marker.')), TIMEOUT);
  });
  const consumeExpiredMarker = () => {
    clearTimeout(timer);
    // A slow holder might still forward the marker just after refusal. It is
    // never user input, so consume that exact nonce until the new attempt.
    const expiry = setTimeout(() => unsubscribe?.(), TIMEOUT * 2);
    expiry.unref();
  };
  return {
    nonce,
    async prepare() {
      try { await Promise.all([update(nonce, 'prepare'), marker]); }
      finally { consumeExpiredMarker(); }
    },
    commit(recover) { return update(nonce, 'commit', recover); },
    cancel() { return update(nonce, 'cancel'); },
  };
}
