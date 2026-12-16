import path from 'node:path';

const ANNOTATE_MODES = new Set(['annotate', 'annotate-last', 'annotate-folder', 'annotate-bundle', 'annotate-app']);
const LOOPBACK_HOSTS = new Set(['localhost', '127.0.0.1', '[::1]']);
const REQUEST_TIMEOUT_MS = 3000;

// Browser hook input can be any URL. Never follow it to a remote host or a
// redirect: these requests read an unauthenticated local server's contents.
function endpointUrl(url, endpoint) {
    try {
        const parsed = new URL(url);
        if (!['http:', 'https:'].includes(parsed.protocol) || !LOOPBACK_HOSTS.has(parsed.hostname)
            || parsed.username || parsed.password || parsed.pathname !== '/') return null;
        return new URL(endpoint, parsed.origin);
    } catch {
        return null;
    }
}

async function readEndpoint(url, endpoint, checkingAlive = false) {
    const target = endpointUrl(url, endpoint);
    if (!target) return null;
    try {
        const response = await fetch(target, { redirect: 'error', signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) });
        if (!response.ok || !response.headers.get('content-type')?.toLowerCase().includes('application/json')) {
            throw new Error('Review server returned an invalid response');
        }
        const payload = await response.json();
        if (!payload || typeof payload !== 'object' || Array.isArray(payload)
            || typeof payload.serverSession !== 'string' || !payload.serverSession) {
            throw new Error('Review server returned invalid identity');
        }
        return payload;
    } catch (error) {
        // A server can close an existing connection while shutting down.
        // Timeouts and malformed responses remain inconclusive.
        const disconnected = ['ECONNREFUSED', 'ECONNRESET', 'UND_ERR_SOCKET'].includes(error?.cause?.code);
        if (checkingAlive && !disconnected) throw error;
        return null;
    }
}

function nameFromPath(value) {
    if (typeof value !== 'string' || !value.trim()) return null;
    // win32.basename handles both separators, including Windows paths on WSL.
    return path.win32.basename(value) || null;
}

function label(payload, fallback, filePath) {
    return (typeof payload.title === 'string' && payload.title.trim()) || nameFromPath(filePath) || fallback;
}

function annotationMetadata(payload) {
    if (!ANNOTATE_MODES.has(payload.mode) || typeof payload.plan !== 'string') return null;
    let fileCount = null;
    if (payload.mode === 'annotate' && typeof payload.filePath === 'string') fileCount = 1;
    if (payload.mode === 'annotate-bundle' && Array.isArray(payload.bundle)) fileCount = payload.bundle.length;
    return {
        title: label(payload, payload.mode === 'annotate-last' ? 'Last message' : 'Annotation', payload.filePath),
        fileCount,
        waitsFor: payload.gate === true ? 'approve' : 'feedback',
        serverSession: payload.serverSession,
        endpoint: '/api/plan',
    };
}

function planMetadata(payload) {
    if (payload.mode === 'archive' || typeof payload.plan !== 'string') return null;
    return {
        title: label(payload, 'Plan review', payload.planFilePath ?? payload.planPath),
        fileCount: typeof (payload.planFilePath ?? payload.planPath) === 'string' ? 1 : null,
        waitsFor: 'approve',
        serverSession: payload.serverSession,
        endpoint: '/api/plan',
    };
}

function diffMetadata(payload) {
    if (typeof payload.rawPatch !== 'string') return null;
    return {
        title: label(payload, 'Code review'),
        fileCount: (payload.rawPatch.match(/^diff --git /gm) ?? []).length,
        waitsFor: 'feedback',
        serverSession: payload.serverSession,
        endpoint: '/api/diff',
    };
}

/** Read metadata from a local Plannotator review. Without a Pi action, only
 * standalone annotations qualify; an archive or unrelated browser hook does not. */
export async function readReviewMetadata(url, action) {
    const endpoint = action === 'code-review' ? '/api/diff' : '/api/plan';
    const payload = await readEndpoint(url, endpoint);
    if (!payload) return null;
    if (action === 'code-review') return diffMetadata(payload);
    if (action === 'plan-review') return planMetadata(payload);
    if (action === undefined || action === 'annotate' || action === 'annotate-last') return annotationMetadata(payload);
    return null;
}

/** A port can be reused: only the nonce of the original review counts as live. */
export async function checkReviewAlive(url, review) {
    if (review.endpoint !== '/api/plan' && review.endpoint !== '/api/diff') return false;
    const payload = await readEndpoint(url, review.endpoint, true);
    return payload !== null && payload.serverSession === review.serverSession;
}
