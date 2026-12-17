import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { release } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { randomUUID } from "node:crypto";
import { importFresh } from "./fresh-import.mjs";
import { createReviewRouter } from "./router.mjs";
import { createRequestNamer } from "./requested.mjs";
import { createPendingReviews } from "./pending.mjs";
import type { startBrowserIpc } from "./ipc.mjs";

/** Route Plannotator's supported browser hook without changing its Ask AI bridge. */
export default function herdrPlannotator(pi: ExtensionAPI): void {
  // Native module loaders can replace the extension on /reload while the
  // review server stays in this process. Keep only the review identities.
  const processState = globalThis as typeof globalThis & { __herdrPlannotatorReviews_v1?: Map<string, { url: string; startedAt: number; generation?: string }> };
  const reviews = processState.__herdrPlannotatorReviews_v1 ??= new Map();
  const pendingReviews = createPendingReviews(pi.events, { reviews });
  let context: ExtensionContext | undefined;
  let router: ReturnType<typeof createReviewRouter> | undefined;
  let ipc: Awaited<ReturnType<typeof startBrowserIpc>> | undefined;
  let producer: ReturnType<typeof import("./producer.mjs").createReviewProducer> | undefined;
  const keys = ["PLANNOTATOR_BROWSER", "PLANNOTATOR_REMOTE", "HERDR_PLANNOTATOR_SESSION_ID", "HERDR_PLANNOTATOR_NODE", "HERDR_PLANNOTATOR_SOCKET", "HERDR_PLANNOTATOR_TOKEN"];
  const prior = new Map(keys.map(key => [key, process.env[key]]));
  const helper = path.join(path.dirname(fileURLToPath(import.meta.url)), process.platform === "win32" ? "open.cmd" : "open.mjs");
  const report = (error: unknown) => {
    console.error(error);
    context?.ui.notify(`Plannotator browser: ${error instanceof Error ? error.message : String(error)}`, "warning");
  };
  const requestScript = path.join(path.dirname(fileURLToPath(import.meta.url)), "request.mjs");

  // Herdr's tab bar asks for these: as if the person typed the command here.
  // Pi runs extension commands at once, even while the agent works.
  const requests = createRequestNamer();
  const runCommand = async (command: string) => {
    const name = command === "review" ? "plannotator-review" : "plannotator-last";
    if (!pi.getCommands().some(entry => entry.name === name)) throw new Error("Plannotator is not loaded in this Pi");
    requests.expect(command);
    void Promise.resolve(pi.sendUserMessage(`/${name}`, { expandPromptTemplates: true })).catch(report);
  };

  // The terminal label tells Herdr how to reach this Pi: request.mjs, run on
  // this machine, reads it back and checks that this Pi still runs there.
  const publish = async (session: string, server: { socket: string; token: string }) => {
    const terminal = process.env.HC_TERMINAL_ID;
    if (!terminal || !process.env.HC_TERMINAL_SOCKET) return;
    try {
      // Core helpers can gain exports while this Pi stays alive across /reload.
      const module = new URL("./hc.mjs", import.meta.url);
      module.searchParams.set("load", randomUUID());
      const { ownsTerminal, resolveHc } = await importFresh(module.href) as typeof import("./hc.mjs");
      // Herdr runs request.mjs without this shell's PATH: name hc by its path.
      const hc = resolveHc();
      const owner = await pi.exec(hc, ["get", terminal, "--json"], { timeout: 3000 });
      if (owner.code !== 0) throw new Error(owner.stderr.trim() || `${hc} get failed`);
      // Nested Pi processes inherit HC_*: only the terminal's own Pi publishes.
      if (!ownsTerminal(JSON.parse(owner.stdout), process.pid)) return;
      const label = { pid: process.pid, session, socket: server.socket, token: server.token, node: process.execPath, request: requestScript, hc };
      const result = await pi.exec(hc, ["label", terminal, `herdr.plannotator=${JSON.stringify(label)}`], { timeout: 3000 });
      if (result.code !== 0) throw new Error(result.stderr.trim() || "hc label failed");
    } catch (error) {
      report(new Error(`Herdr cannot reach this session for annotations: ${error instanceof Error ? error.message : String(error)}`));
    }
  };

  const start = async (ctx: ExtensionContext) => {
    pendingReviews.session(ctx.sessionManager.getSessionId());
    void pendingReviews.reconcile();
    const browser = prior.get("PLANNOTATOR_BROWSER");
    const ownHook = browser === helper && prior.get("HERDR_PLANNOTATOR_SOCKET") !== undefined;
    if (process.env.HERDR_PLANNOTATOR_MODE === "disabled" || (browser !== undefined && !ownHook)) return;
    // Node retains native ESM imports across Pi reloads; load the current browser hook.
    const module = new URL("./open.mjs", import.meta.url);
    module.searchParams.set("load", randomUUID());
    const { resolveApp, runJson } = await importFresh(module.href) as typeof import("./open.mjs");
    const ipcModule = new URL("./ipc.mjs", import.meta.url);
    ipcModule.searchParams.set("load", randomUUID());
    const { startBrowserIpc } = await importFresh(ipcModule.href) as typeof import("./ipc.mjs");
    context = ctx;
    const session = ctx.sessionManager.getSessionId();
    const { ownsTerminal, reviewOwnership, resolveHc } = await importFresh(new URL(`./hc.mjs?load=${randomUUID()}`, import.meta.url).href) as typeof import("./hc.mjs");
    const { createReviewProducer } = await importFresh(new URL(`./producer.mjs?load=${randomUUID()}`, import.meta.url).href) as typeof import("./producer.mjs");
    const { createReviewRegistry } = await importFresh(new URL(`./reviews.mjs?load=${randomUUID()}`, import.meta.url).href) as typeof import("./reviews.mjs");
    const { readReviewMetadata, checkReviewAlive } = await importFresh(new URL(`./review-metadata.mjs?load=${randomUUID()}`, import.meta.url).href) as typeof import("./review-metadata.mjs");
    const terminal = process.env.HC_TERMINAL_ID;
    const hc = resolveHc();
    const managed = ctx.mode === "rpc" && Boolean(process.env.PI_HERDR_RPC_OWNER);
    let enabled = false;
    if (terminal && process.env.HC_TERMINAL_SOCKET && process.env.HERDR_PLANNOTATOR_MODE !== "external") {
      try { enabled = ownsTerminal(await runJson(hc, ["get", terminal, "--json"]), process.pid, { session, managed, startup: true }); }
      catch (error) { report(error); }
    }
    let routeSeen = false;
    const publishReviews = async (reviews: unknown[]) => {
      if (!terminal) return;
      const record = await runJson(hc, ["get", terminal, "--json"]);
      // session_start precedes the broker route. Retry a pending snapshot silently;
      // a known replacement must never receive this process's snapshot.
      const ownership = reviewOwnership(record, process.pid, { session, managed, routeSeen });
      if (ownership === "pending") return false;
      if (ownership !== "owned") throw new Error("This Pi no longer owns the terminal or its GUI route is not ready");
      routeSeen = true;
      const value = reviews.length ? JSON.stringify({ version: 1, reviews }) : "";
      const result = await pi.exec(hc, ["label", terminal, `herdr.plannotator.reviews=${value}`], { timeout: 3000 });
      if (result.code !== 0) throw new Error(result.stderr.trim() || "hc label failed");
    };
    producer = createReviewProducer({ session, enabled, publish: publishReviews, metadata: readReviewMetadata, alive: checkReviewAlive, report, registryFactory: createReviewRegistry });
    try { await producer.start(); } catch (error) { report(error); }
    router = createReviewRouter(session, { open: producer.open, close: producer.close, standalone: producer.standalone });
    ipc = await startBrowserIpc(session, router, report, runCommand);
    await publish(session, ipc);
    process.env.HERDR_PLANNOTATOR_SESSION_ID = session;
    process.env.HERDR_PLANNOTATOR_NODE = process.execPath;
    process.env.HERDR_PLANNOTATOR_SOCKET = ipc.socket;
    process.env.HERDR_PLANNOTATOR_TOKEN = ipc.token;
    process.env.PLANNOTATOR_BROWSER = helper;
    // WSL and its Windows host share localhost. An SSH transport into that WSL
    // core must not disable Plannotator's in-process Ask this session provider.
    if (prior.get("PLANNOTATOR_REMOTE") === undefined && process.env.HC_TERMINAL_ID && /microsoft/i.test(release())) {
      try {
        const api = await runJson(await resolveApp(), ["--browser-api"]);
        if (api.version === 1) process.env.PLANNOTATOR_REMOTE = "0";
      } catch { /* An unmodified/missing app keeps Plannotator's remote policy. */ }
    }
  };

  pi.on("session_start", async (_event, ctx) => { await stop(); await start(ctx); });

  // Only the orchestration guard may ask about an already captured opening.
  // The pending opening and producer must remain current across the nonce probe.
  pi.events.on("herdr:resolve-pane-review", (event: unknown) => {
    if (!event || typeof event !== "object") return;
    const request = event as { session?: unknown, generation?: unknown, provide?: unknown };
    if (typeof request.session !== "string" || typeof request.generation !== "string" || typeof request.provide !== "function") return;
    const { session, generation, provide } = request as { session: string, generation: string, provide: (result: Promise<unknown>) => void };
    const source = producer;
    const sourceContext = context;
    if (!source || !sourceContext || sourceContext.sessionManager.getSessionId() !== session) return;
    const isCurrent = (review: { session: string, id: string, url: string }) =>
      producer === source && context === sourceContext && sourceContext.sessionManager.getSessionId() === session &&
      pendingReviews.generation({ piSessionId: review.session, id: review.id, url: review.url }) === generation;
    provide(source.resolve(generation, isCurrent).then(review => review && ({
      review, current: () => source.current(generation, review, isCurrent),
    })));
  });

  pi.events.on("plannotator:session-opened", event => {
    const generation = pendingReviews.generation(event);
    router?.opened({ ...requests.name(event), ...(generation && { generation }) });
  });
  pi.events.on("plannotator:session-closed", event => { void router?.closed(event).catch(report); });
  const stop = async () => {
    try { await router?.shutdown(); } catch (error) { report(error); }
    try { await producer?.stop(); } catch (error) { report(error); }
    try { await ipc?.stop(); } catch (error) { report(error); }
    for (const [key, value] of prior) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    router = undefined; ipc = undefined; producer = undefined; context = undefined;
  };
  // The runtime supports session_switch; the pinned Pi 1.5 types predate it.
  const onSessionSwitch = pi.on as unknown as (event: "session_switch", handler: (event: unknown, ctx: ExtensionContext) => Promise<void>) => void;
  try { onSessionSwitch.call(pi, "session_switch", async (_event, ctx) => { await stop(); await start(ctx); }); }
  catch { /* Older Pi versions still clean up on session_start and shutdown. */ }
  pi.on("session_shutdown", async event => {
    pendingReviews.shutdown(event.reason);
    await stop();
  });
}
