import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';

/** Managed RPC children initialize before the broker publishes its route.
 * Only actual review writes use the stronger, current-route check.
 * @param {{ session?: string, managed?: boolean, startup?: boolean }} [options]
 */
export function ownsTerminal(terminal, pid, options = {}) {
    const { session, managed = false, startup = false } = options;
    if (!Number.isSafeInteger(pid) || pid <= 0 || (terminal?.state !== undefined && terminal.state !== 'live')) return false;
    if (!managed) return terminal?.pid === pid || terminal?.foreground?.pid === pid;
    if (process.platform !== 'linux' || pid !== process.pid || terminal?.state !== 'live' || terminal.keep !== true
        || terminal.address !== process.env.HC_TERMINAL_ID || terminal.pid !== process.ppid
        || String(process.ppid) !== process.env.PI_HERDR_RPC_OWNER) return false;
    if (startup) return true;
    const labels = terminal.labels;
    if (!session || labels?.['herdr.view'] !== 'gui-v2' || labels['herdr.rpc.transition']) return false;
    try {
        const route = JSON.parse(labels['herdr.rpc']);
        const pi = JSON.parse(labels['herdr.pi']);
        return route?.version === 1 && route.owner === terminal.pid && route.pid === pid && route.session === session
            && typeof route.socket === 'string' && /^\/tmp\/pi-rpc-preview-[a-zA-Z0-9]{6}\/s$/.test(route.socket)
            && pi?.version === 1 && pi.inspect === 1 && pi.rpcOwner === terminal.pid && pi.pid === pid && pi.session === session;
    } catch { return false; }
}

/** Distinguish initial route setup from loss of ownership after publication. */
export function reviewOwnership(terminal, pid, { session, managed, routeSeen }) {
    if (ownsTerminal(terminal, pid, { session, managed })) return 'owned';
    if (!managed || routeSeen || !ownsTerminal(terminal, pid, { session, managed, startup: true })) return 'lost';
    const transition = terminal.labels?.['herdr.rpc.transition'];
    const raw = terminal.labels?.['herdr.rpc'];
    if ((raw === undefined || raw === '') && (transition === undefined || transition === '' || transition === 'Opening GUI v2…')) return 'pending';
    // Cold recovery leaves the previous route in place while the new child starts.
    if (transition === 'Opening GUI v2…' && typeof raw === 'string' && raw !== '') {
        try {
            const route = JSON.parse(raw);
            if (route?.version === 1 && Number.isSafeInteger(route.owner) && route.owner > 0 && route.owner !== terminal.pid
                && Number.isSafeInteger(route.pid) && route.pid > 0 && route.pid !== route.owner
                && route.pid !== pid && route.session === session
                && typeof route.socket === 'string' && /^\/tmp\/pi-rpc-preview-[a-zA-Z0-9]{6}\/s$/.test(route.socket)) return 'pending';
        } catch { /* A malformed route is not evidence of cold recovery. */ }
    }
    return 'lost';
}

// hc's path. A Pi started without a login shell (Herdr's `tab.new {argv}` in
// WSL) has no ~/.local/bin on PATH: look in hc's standard install folders too.
export function resolveHc({ env = process.env, home = homedir(), platform = process.platform, exists = existsSync } = {}) {
    if (env.HC_BIN) return env.HC_BIN;
    const paths = platform === 'win32' ? path.win32 : path.posix;
    const name = platform === 'win32' ? 'hc.exe' : 'hc';
    const directories = [
        ...(env.PATH ?? '').split(platform === 'win32' ? ';' : ':'),
        paths.join(home, '.local', 'bin'),
        ...(platform === 'win32' ? [paths.join(env.LOCALAPPDATA || paths.join(home, 'AppData', 'Local'), 'Programs', 'herdr-core')] : []),
    ];
    return directories.filter(Boolean).map(directory => paths.join(directory, name)).find(file => exists(file)) ?? 'hc';
}
