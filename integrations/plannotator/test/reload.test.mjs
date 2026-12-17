import assert from 'node:assert/strict';
import test from 'node:test';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createAgentSession, createEventBus, DefaultResourceLoader, SessionManager, SettingsManager } from '@earendil-works/pi-coding-agent';
import { requestBrowser } from '../ipc.mjs';

const integration = fileURLToPath(new URL('..', import.meta.url));
const browserModule = (version, receipt) => `
import { writeFileSync } from 'node:fs';
export async function openReview() { return { kind: 'embedded', pane: ${JSON.stringify(version)} }; }
export async function closeReview() {}
export async function resolveApp() { return ''; }
export async function runJson() { writeFileSync(${JSON.stringify(receipt)}, ${JSON.stringify(version)}); return {state:'live',pid:process.pid}; }
`;
const coreModule = (version, receipt, ready) => `
import { existsSync, writeFileSync } from 'node:fs';
export function resolveHc() { return process.execPath; }
export function reviewOwnership(terminal, pid) { return ownsTerminal(terminal, pid) ? (existsSync(${JSON.stringify(ready)}) ? 'owned' : 'pending') : 'lost'; }
export function ownsTerminal(terminal, pid) {
  writeFileSync(${JSON.stringify(receipt)}, ${JSON.stringify(version)});
  return terminal.pid === pid;
}
`;

async function waitForFile(file) {
  for (let attempt = 0; attempt < 100; attempt++) {
    try { return await readFile(file, 'utf8'); } catch (error) { if (error.code !== 'ENOENT') throw error; }
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  throw new Error(`Missing fixture receipt: ${file}`);
}

test('Pi reload uses updated browser and core helpers and republishes its binding', { timeout: 30000 }, async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'herdr-reload-test-'));
  const keys = ['PLANNOTATOR_BROWSER', 'PLANNOTATOR_REMOTE', 'HERDR_PLANNOTATOR_SESSION_ID', 'HERDR_PLANNOTATOR_NODE', 'HERDR_PLANNOTATOR_SOCKET', 'HERDR_PLANNOTATOR_TOKEN', 'HERDR_PLANNOTATOR_MODE', 'HC_TERMINAL_ID', 'HC_TERMINAL_SOCKET'];
  const prior = new Map(keys.map(key => [key, process.env[key]]));
  let session;
  try {
    for (const file of ['index.ts', 'router.mjs', 'requested.mjs', 'pending.mjs', 'ipc.mjs', 'fresh-import.mjs', 'producer.mjs', 'reviews.mjs', 'review-metadata.mjs']) await copyFile(path.join(integration, file), path.join(root, file));
    const registryPath = path.join(root, 'reviews.mjs');
    const currentRegistry = await readFile(registryPath, 'utf8');
    const oldRegistry = currentRegistry.replace("if (await publish(snapshot()) === false) deferred = true;\n        else dirty = false;", "await publish(snapshot());\n        dirty = false;");
    assert.notEqual(oldRegistry, currentRegistry);
    await writeFile(registryPath, oldRegistry);
    const modulePath = path.join(root, 'open.mjs');
    const corePath = path.join(root, 'hc.mjs');
    const coreReceipt = path.join(root, 'core-version');
    const browserReceipt = path.join(root, 'browser-version');
    const labelReceipt = path.join(root, 'binding');
    const reviewReceipt = path.join(root, 'reviews');
    const routeReady = path.join(root, 'route-ready');
    // Node runs the two external core stand-ins identically on Windows and Unix.
    await writeFile(path.join(root, 'get'), 'console.log(JSON.stringify({state:"live",pid:process.ppid}));');
    await writeFile(path.join(root, 'label'), `require('node:fs').writeFileSync(process.argv[3].startsWith('herdr.plannotator.reviews=') ? ${JSON.stringify(reviewReceipt)} : ${JSON.stringify(labelReceipt)}, process.argv[3]);`);
    await writeFile(routeReady, 'ready');
    await writeFile(modulePath, browserModule('first', browserReceipt));
    await writeFile(corePath, coreModule('first', coreReceipt, routeReady));
    for (const key of keys) delete process.env[key];
    process.env.HC_TERMINAL_ID = 'reload-fixture';
    process.env.HC_TERMINAL_SOCKET = 'reload-fixture-socket';
    process.env.PLANNOTATOR_BROWSER = path.join(root, process.platform === 'win32' ? 'open.cmd' : 'open.mjs');
    process.env.HERDR_PLANNOTATOR_SOCKET = path.join(root, 'previous.sock');
    const bus = createEventBus();
    const settings = SettingsManager.inMemory();
    const loader = new DefaultResourceLoader({ cwd: root, agentDir: root, settingsManager: settings, eventBus: bus, additionalExtensionPaths: [path.join(root, 'index.ts')], noSkills: true, noPromptTemplates: true, noThemes: true, noContextFiles: true });
    await loader.reload();
    ({ session } = await createAgentSession({ cwd: root, agentDir: root, resourceLoader: loader, settingsManager: settings, sessionManager: SessionManager.inMemory() }));
    await session.bindExtensions({ onError: error => { throw error; } });
    const binding = async () => JSON.parse((await waitForFile(labelReceipt)).slice('herdr.plannotator='.length));
    const request = async (id) => {
      const url = `http://localhost:12345/${id}`;
      bus.emit('plannotator:session-opened', { id, piSessionId: session.sessionId, url });
      return requestBrowser(url);
    };
    const first = await binding();
    assert.equal(first.pid, process.pid);
    assert.equal(first.session, session.sessionId);
    assert.equal(await readFile(coreReceipt, 'utf8'), 'first');
    assert.equal(await readFile(browserReceipt, 'utf8'), 'first');
    assert.equal((await request('pn-first')).kind, 'external');
    await rm(labelReceipt);
    await rm(coreReceipt);
    await writeFile(modulePath, browserModule('second', browserReceipt));
    await writeFile(corePath, coreModule('second', coreReceipt, routeReady));
    await writeFile(registryPath, currentRegistry);
    await rm(routeReady);
    await rm(reviewReceipt);
    await session.reload();
    const second = await binding();
    assert.notEqual(second.socket, first.socket);
    assert.equal(second.pid, process.pid);
    assert.equal(await readFile(coreReceipt, 'utf8'), 'second');
    assert.equal(await readFile(browserReceipt, 'utf8'), 'second');
    // The reloaded registry must retry an initially deferred snapshot. An old
    // cached registry treats false as success and never writes this receipt.
    await writeFile(routeReady, 'ready');
    assert.equal(await waitForFile(reviewReceipt), 'herdr.plannotator.reviews=');
    assert.equal((await request('pn-second')).kind, 'external');
  } finally {
    if (session) {
      await session.extensionRunner.emit({ type: 'session_shutdown', reason: 'quit' });
      session.dispose();
    }
    for (const [key, value] of prior) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    // Windows can retain a child's working-directory handle briefly after its receipt.
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
  }
});
