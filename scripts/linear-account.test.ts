import { test, expect } from "bun:test";
import { HostError } from "../defaults/frame/settings/pi-host.js";
import { LinearModel, connectionsOf, describeConnection, summaryLine, errorText, removalNotice, LINEAR_EXTENSION, CONNECTIONS } from "../defaults/frame/settings/linear-model.js";

const ADA = { name: "Ada", email: "ada@example.com", workspace: { id: "o1", slug: "acme", name: "Acme" } };
const row = (id: string, extra: object = {}) => ({ connectionId: id, name: `Name ${id}`, method: "api-key", state: "connected", default: false, identity: ADA, capabilities: { native: true, mcp: false, storage: true, refresh: false, revoke: false }, ...extra });
const slot = (rows: object[], revision = "r1:a") => ({ id: CONNECTIONS, kind: "connections", revision, connections: rows, state: { configured: rows.length > 0, validation: "verified", sources: [] } });
const listing = (rows: object[], revision?: string) => ({ extensions: [{ id: LINEAR_EXTENSION, title: "Linear", package: { name: "pi-agent-linear" }, credentials: [slot(rows, revision)] }], problems: [] });

/** A scripted settings service: records every call, answers from `script`, and can hold an answer back. */
function service(initial: object[]) {
  const state = {
    rows: initial, revision: 1, calls: [] as { op: string; params: any; options: any }[],
    script: new Map<string, (params: any) => any>(),
    held: new Map<string, { resolve: (value: unknown) => void; reject: (error: unknown) => void }>(),
  };
  const credential = () => slot(state.rows, `r1:${state.revision}`);
  const client = {
    call(op: string, params: any, options?: any) {
      state.calls.push({ op, params, options });
      const script = state.script.get(op);
      if (script) {
        const answer = script(params);
        if (answer instanceof Promise) return answer;
        if (answer instanceof Error) return Promise.reject(answer);
        return Promise.resolve(answer);
      }
      if (op === "account.extensions.list") return Promise.resolve({ target: {}, extensions: [{ id: LINEAR_EXTENSION, title: "Linear", package: { name: "pi-agent-linear" }, credentials: [credential()] }], problems: [] });
      return Promise.reject(new HostError("INTERNAL", `unscripted ${op}`));
    },
  };
  const model = new LinearModel({ host: () => ({ client: client as any, target: { agentDir: "/a" } }), changed: () => {}, now: () => 1000 });
  return { state, model, credential, client };
}
const holdOne = <T>() => { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; };
const hostError = (code: string, details?: object) => new HostError(code, `${code} message`, { details });

test("connectionsOf: ready, missing, broken and unavailable", () => {
  expect(connectionsOf(listing([row("a")])).status).toBe("ready");
  expect(connectionsOf({ extensions: [], problems: [] }).status).toBe("missing");
  expect(connectionsOf({ extensions: [], problems: [{ package: "pi-agent-linear", code: "ADAPTER_INCOMPATIBLE", message: "no" }] })).toMatchObject({ status: "broken", problem: { code: "ADAPTER_INCOMPATIBLE" } });
  const unavailable = listing([]);
  (unavailable.extensions[0].credentials[0] as any).unavailable = { code: "STORE_INVALID", message: "x" };
  expect(connectionsOf(unavailable)).toMatchObject({ status: "unavailable", problem: { code: "STORE_INVALID" } });
});

test("describeConnection: identity, method, state and capabilities in plain words", () => {
  const c = describeConnection(row("a", { method: "user-oauth", state: "expired", default: true, capabilities: { native: true, revoke: true, refresh: true } }));
  expect(c).toMatchObject({ id: "a", isDefault: true, stateLabel: "Expired", tone: "warn", person: "Ada · ada@example.com", workspace: "Acme (acme)", method: "Signed in with Linear", canRevoke: true });
  expect(c.capabilities.filter(item => item.on).map(item => item.key)).toEqual(["native", "refresh", "revoke"]);
  expect(summaryLine(c)).toBe("Ada · ada@example.com · Acme (acme) · Signed in with Linear");
  expect(describeConnection(row("b", { identity: undefined, state: "weird" }))).toMatchObject({ person: null, workspace: null, stateLabel: "Needs attention" });
});
test("a broken connection gets its own status words and tone for the row's chip, a working one the green Connected chip", () => {
  const status = (state: string) => { const c = describeConnection(row("a", { state })); return [c.state, c.stateLabel, c.tone]; };
  expect(status("connected")).toEqual(["connected", "Connected", "good"]);
  expect(status("expired")).toEqual(["expired", "Expired", "warn"]);
  expect(status("error")).toEqual(["error", "Needs attention", "error"]);
  expect(status("signed-out")).toEqual(["signed-out", "Signed out", "dim"]);
  expect(status("something-new")).toEqual(["something-new", "Needs attention", "error"]);
});

test("errorText never repeats a value and names what to do", () => {
  expect(errorText(hostError("CREDENTIAL_REJECTED", { reason: "invalid" }))).toContain("nothing was saved");
  expect(errorText(hostError("CREDENTIAL_REJECTED", { reason: "denied" }))).toContain("did not authorize");
  expect(errorText(hostError("VALIDATION_UNAVAILABLE"))).toContain("try again");
  expect(errorText(hostError("NAME_EXISTS"))).toContain("another name");
  expect(errorText(hostError("METHOD_UNAVAILABLE"), "remove")).toContain("only be removed here");
  expect(errorText(hostError("WHATEVER"))).toBe("WHATEVER message");
});

test("load: the connections of the chosen Pi; a missing extension and a failing service are different states", async () => {
  const s = service([row("a"), row("b", { default: true })]);
  await s.model.load();
  expect(s.model.phase).toBe("ready");
  expect(s.model.connections.map(c => [c.id, c.isDefault])).toEqual([["a", false], ["b", true]]);
  expect(s.state.calls[0]).toMatchObject({ op: "account.extensions.list", params: { target: { agentDir: "/a" } } });

  s.state.script.set("account.extensions.list", () => ({ target: {}, extensions: [], problems: [] }));
  await s.model.load();
  expect(s.model.phase).toBe("missing");

  s.state.script.set("account.extensions.list", () => hostError("TIMEOUT"));
  await s.model.load();
  expect(s.model.phase).toBe("failed");
  expect(s.model.problem?.message).toContain("did not answer");
});

test("a personal key: begin with the listed revision, submit the key once, close the sheet, never keep the key", async () => {
  const s = service([row("a")]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("key");
  s.state.script.set("account.extensions.begin", () => ({ operationId: "op1:0000000000000001", expiresAt: "x", method: {}, revision: "r1:1" }));
  s.state.script.set("account.extensions.submit", params => {
    s.state.rows = [...s.state.rows, row("n", { name: params.values.name })];
    s.state.revision++;
    return { operationId: params.operationId, status: "done", credential: s.credential(), replaced: false, connectionId: "n", validation: { result: "verified" } };
  });
  const secret = "SECRET-KEY-0123456789";
  await s.model.submitKey({ name: " Work ", key: secret });
  const [begin, submit] = s.state.calls.filter(call => call.op.endsWith("begin") || call.op.endsWith("submit"));
  expect(begin.params).toMatchObject({ extensionId: LINEAR_EXTENSION, credentialId: CONNECTIONS, methodId: "personal-key", expectedRevision: "r1:1" });
  expect(JSON.stringify(begin.params)).not.toContain(secret);
  expect(submit.params.values).toEqual({ key: secret, name: "Work" });
  expect(s.model.flow).toBeNull();
  expect(s.model.notice).toMatchObject({ tone: "ok" });
  expect(s.model.notice?.text).toContain("Added “Work”");
  expect(s.model.connections.map(c => c.id)).toEqual(["a", "n"]);
  expect(JSON.stringify(s.model)).not.toContain(secret);
});

test("a rejected key keeps the sheet and the existing connections, and says so", async () => {
  const s = service([row("a")]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("key");
  s.state.script.set("account.extensions.begin", () => ({ operationId: "op1:0000000000000001", expiresAt: "x", method: {}, revision: "r1:1" }));
  s.state.script.set("account.extensions.submit", () => hostError("CREDENTIAL_REJECTED", { reason: "invalid" }));
  await s.model.submitKey({ name: "", key: "BAD-KEY-0123456789" });
  expect(s.model.flow).toMatchObject({ kind: "add", step: "key", busy: false });
  expect(s.model.flow.error).toContain("rejected");
  expect(s.model.connections.map(c => c.id)).toEqual(["a"]);
  expect(JSON.stringify(s.model)).not.toContain("BAD-KEY");
  // an empty paste never reaches the service
  const before = s.state.calls.length;
  await s.model.submitKey({ name: "", key: "   " });
  expect(s.state.calls.length).toBe(before);
  expect(s.model.flow.error).toBe("Paste the key first.");
});

test("a stale list is refreshed after STALE_REVISION and the person is told to try again", async () => {
  const s = service([row("a")]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("key");
  s.state.rows = [row("a"), row("elsewhere")];
  s.state.revision = 2;
  s.state.script.set("account.extensions.begin", () => hostError("STALE_REVISION", { currentRevision: "r1:2" }));
  await s.model.submitKey({ name: "", key: "KEY-0123456789-0123" });
  expect(s.model.flow.error).toContain("changed while you were working");
  expect(s.model.connections.map(c => c.id)).toEqual(["a", "elsewhere"]);
  expect(s.model.revision).toBe("r1:2");
});

test("browser sign-in: the name goes with begin, the waiting submit gets the long limit, the return completes it", async () => {
  const s = service([row("a")]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("browser");
  s.state.script.set("account.extensions.begin", () => ({ operationId: "op1:0000000000000002", expiresAt: "x", method: {}, revision: "r1:1", authorization: { url: "https://linear.app/oauth/authorize?state=s", manual: true, automatic: true } }));
  const waiting = holdOne<any>();
  s.state.script.set("account.extensions.submit", () => waiting.promise);
  const url = await s.model.startBrowser({ name: "Browser login" });
  expect(url).toBe("https://linear.app/oauth/authorize?state=s");
  expect(s.state.calls.find(call => call.op.endsWith("begin"))?.params.values).toEqual({ name: "Browser login" });
  expect(s.model.flow).toMatchObject({ step: "waiting", automatic: true, url });
  const submit = s.state.calls.find(call => call.op.endsWith("submit"))!;
  expect(submit.params.values).toEqual({});
  expect(submit.options.timeoutMs).toBeGreaterThan(10 * 60_000);
  s.state.rows = [...s.state.rows, row("o", { name: "Browser login", method: "user-oauth" })];
  s.state.revision++;
  waiting.resolve({ operationId: "op1:0000000000000002", status: "done", credential: s.credential(), replaced: false, connectionId: "o", validation: { result: "verified" } });
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(s.model.flow).toBeNull();
  expect(s.model.notice?.text).toContain("Added “Browser login”");
  expect(s.model.connections.map(c => c.id)).toEqual(["a", "o"]);
});

test("pasting the callback address while the listener waits completes the sign-in once; a bad paste keeps waiting", async () => {
  const s = service([]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("browser");
  s.state.script.set("account.extensions.begin", () => ({ operationId: "op1:0000000000000003", expiresAt: "x", method: {}, revision: "r1:1", authorization: { url: "https://linear.app/x", manual: true, automatic: true } }));
  const waiting = holdOne<any>();
  let pastes = 0;
  s.state.script.set("account.extensions.submit", params => {
    if (!params.values.callbackUrl) return waiting.promise;
    pastes++;
    if (pastes === 1) return hostError("CREDENTIAL_REJECTED", { reason: "mismatch" });
    s.state.rows = [row("p")]; s.state.revision++;
    const done = { operationId: params.operationId, status: "done", credential: s.credential(), replaced: false, connectionId: "p", validation: { result: "verified" } };
    waiting.resolve(done);
    return done;
  });
  await s.model.startBrowser({ name: "" });
  await s.model.pasteCallback("http://127.0.0.1:1/oauth/callback?code=c&state=wrong");
  expect(s.model.flow).toMatchObject({ step: "waiting", pasting: false });
  expect(s.model.flow.error).toContain("does not belong to this sign-in");
  await s.model.pasteCallback("http://127.0.0.1:1/oauth/callback?code=c&state=right");
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(s.model.flow).toBeNull();
  expect(s.model.connections.map(c => c.id)).toEqual(["p"]);
  expect(JSON.stringify(s.model)).not.toContain("state=right");
});

test("a sign-in without a listener is paste-only: a failed paste ends it and offers a fresh start", async () => {
  const s = service([row("a")]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("browser");
  s.state.script.set("account.extensions.begin", () => ({ operationId: "op1:0000000000000004", expiresAt: "x", method: {}, revision: "r1:1", authorization: { url: "https://linear.app/x", manual: true, automatic: false } }));
  s.state.script.set("account.extensions.submit", () => hostError("CREDENTIAL_REJECTED", { reason: "mismatch" }));
  await s.model.startBrowser({ name: "" });
  expect(s.state.calls.filter(call => call.op.endsWith("submit")).length).toBe(0); // nothing waits for a listener that does not exist
  await s.model.pasteCallback("http://127.0.0.1:1/oauth/callback?code=c&state=wrong");
  expect(s.model.flow).toMatchObject({ step: "failed" });
  expect(s.model.flow.error).toContain("does not belong");
  expect(s.model.connections.map(c => c.id)).toEqual(["a"]);
  s.model.tryAgain();
  expect(s.model.flow).toMatchObject({ step: "browser" });
});

test("closing a waiting sign-in cancels it at the service; a denied or expired sign-in shows why and keeps the list", async () => {
  const s = service([row("a")]);
  await s.model.load();
  s.model.openAdd();
  s.model.chooseMethod("browser");
  s.state.script.set("account.extensions.begin", () => ({ operationId: "op1:0000000000000005", expiresAt: "x", method: {}, revision: "r1:1", authorization: { url: "https://linear.app/x", manual: true, automatic: true } }));
  const waiting = holdOne<any>();
  s.state.script.set("account.extensions.submit", () => waiting.promise);
  s.state.script.set("account.extensions.cancel", () => ({ operationId: "op1:0000000000000005", status: "cancelled" }));
  await s.model.startBrowser({ name: "" });
  s.model.closeFlow();
  expect(s.state.calls.some(call => call.op.endsWith("cancel") && call.params.operationId === "op1:0000000000000005")).toBe(true);
  expect(s.model.flow).toBeNull();
  waiting.reject(hostError("CANCELLED")); // the waiting submit answers CANCELLED: nothing to show, the sheet is gone
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(s.model.notice).toBeNull();

  s.model.openAdd();
  s.model.chooseMethod("browser");
  const denied = holdOne<any>();
  s.state.script.set("account.extensions.submit", () => denied.promise);
  await s.model.startBrowser({ name: "" });
  denied.reject(hostError("CREDENTIAL_REJECTED", { reason: "denied" }));
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(s.model.flow).toMatchObject({ step: "failed" });
  expect(s.model.flow.error).toContain("did not authorize");
  expect(s.model.connections.map(c => c.id)).toEqual(["a"]);
});

test("removing: the connection ID goes with the call; the notice names the default and the sessions; revoke outcomes are honest", async () => {
  const s = service([row("a", { default: true }), row("o", { method: "user-oauth", capabilities: { native: true, revoke: true } })]);
  await s.model.load();
  s.model.askRemove("a");
  expect(s.model.flow).toMatchObject({ kind: "remove", mode: "forget" });
  s.model.setRemoveMode("revoke"); // a personal key cannot be revoked: the mode stays
  expect(s.model.flow.mode).toBe("forget");
  s.state.script.set("account.extensions.remove", params => {
    s.state.rows = s.state.rows.filter((item: any) => item.connectionId !== params.connectionId); s.state.revision++;
    return { credential: s.credential(), removed: { kind: "connection", connectionId: params.connectionId }, remote: "not-attempted", effects: { defaultCleared: true, otherSessionsMayLoseAccess: true, stillConfigured: true } };
  });
  await s.model.confirmRemove();
  expect(s.state.calls.find(call => call.op.endsWith("remove"))?.params).toMatchObject({ connectionId: "a", mode: "forget", expectedRevision: "r1:1" });
  expect(s.model.flow).toBeNull();
  expect(s.model.notice?.text).toContain("Removed “Name a” from this machine.");
  expect(s.model.notice?.text).toContain("no default now");
  expect(s.model.notice?.text).toContain("none is switched for it");
  expect(s.model.connections.map(c => c.id)).toEqual(["o"]);

  s.model.askRemove("o");
  s.model.setRemoveMode("revoke");
  expect(s.model.flow.mode).toBe("revoke");
  s.state.script.set("account.extensions.remove", params => ({ credential: slot([]), removed: { kind: "connection", connectionId: params.connectionId }, remote: "unknown", effects: {} }));
  await s.model.confirmRemove();
  expect(s.model.notice).toMatchObject({ tone: "warn" });
  expect(s.model.notice?.text).toContain("did not answer");
});

test("removal outcomes: revoked, refused, unknown and plain forget", () => {
  expect(removalNotice("W", { remote: "revoked", effects: {} }, "revoke")).toMatchObject({ tone: "ok" });
  expect(removalNotice("W", { remote: "failed", effects: {} }, "revoke")).toMatchObject({ tone: "warn" });
  expect(removalNotice("W", { remote: "not-attempted", effects: {} }, "forget").text).toContain("not revoked");
});

test("a removal that fails keeps the sheet and the list; a connection that vanished closes it", async () => {
  const s = service([row("a"), row("b")]);
  await s.model.load();
  s.model.askRemove("a");
  s.state.script.set("account.extensions.remove", () => hostError("LOCKED"));
  await s.model.confirmRemove();
  expect(s.model.flow).toMatchObject({ kind: "remove", busy: false });
  expect(s.model.flow.error).toContain("Another program");
  expect(s.model.connections.map(c => c.id)).toEqual(["a", "b"]);

  s.state.rows = [row("b")]; s.state.revision = 2; // removed by another program meanwhile
  s.state.script.set("account.extensions.remove", () => hostError("CONNECTION_NOT_FOUND"));
  await s.model.confirmRemove();
  expect(s.model.flow).toBeNull();
  expect(s.model.notice?.text).toContain("no longer on this machine");
  expect(s.model.connections.map(c => c.id)).toEqual(["b"]);
});

test("forget drops everything about the old host; late answers of the old host are ignored", async () => {
  const s = service([row("a")]);
  const slow = holdOne<any>();
  s.state.script.set("account.extensions.list", () => slow.promise);
  const loading = s.model.load();
  s.model.forget();
  slow.resolve(listing([row("old")]));
  await loading;
  expect(s.model.phase).toBe("idle");
  expect(s.model.connections).toEqual([]);
});
