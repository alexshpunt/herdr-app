import { readFileSync } from 'node:fs';

/**
 * A GUI v2 pane runs a broker as the terminal's process and the Pi as its RPC child.
 * The Pi's label then names the broker as `rpcOwner`, and the terminal record's pid is the broker's,
 * not the Pi's. True when `pid` is that live child of the record's broker.
 */
export function rpcChildOf(record, label, pid, session) {
  const owner = label?.rpcOwner;
  if (process.platform !== 'linux' || !Number.isSafeInteger(owner) || owner !== record?.pid || label.pid !== pid || label.session !== session) return false;
  try {
    const stat = readFileSync(`/proc/${pid}/stat`, 'utf8');
    const [state, parent] = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    return state !== 'Z' && state !== 'X' && Number(parent) === owner;
  } catch { return false; }
}
