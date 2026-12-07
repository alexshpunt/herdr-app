import { test, expect } from "bun:test";
import { HostError } from "../defaults/frame/settings/pi-host.js";
import {
  KeysModel, statusOf, rowsOf, filterRows, isConnected, errorText, monogram, storedSource, sourceLines, removedText, savedText, KEYS_OPERATIONS,
} from "../defaults/frame/settings/account-keys-model.js";

const SECRET = "FAKE-secret-key-0123456789abcdef";

const file = (over = {}) => ({ id: "global-file", kind: "file", label: "websearch.json in the agent directory", present: false, active: false, writable: true, ...over });
const env = (over = {}) => ({ id: "environment", kind: "environment", label: "SERPER_API_KEY", present: false, active: false, writable: false, observedIn: "pi-process-start", ...over });
const project = (over = {}) => ({ id: "project-file", kind: "project-file", label: "websearch.json in the project's .pi folder", present: false, active: false, writable: false, ...over });

function credential(id: string, label: string, sources: object[], over: Record<string, unknown> = {}) {
  const effective = (sources as any[]).find(source => source.active);
  return {
    id, label, kind: "key", description: `${label} key.`, revision: `r1:${id}`,
    store: { scope: "agent-dir", location: "<agentDir>/websearch.json" },
    methods: [{ id: "key", label: `${label} API key`, kind: "secret", adds: "replace", fields: [{ id: "key", label: `${label} API key`, secret: true, maxLength: 512, pattern: "^\\S+$" }] }],
    validation: { mode: "none", description: "Cannot be checked without a side effect." },
    remove: { modes: ["forget"] },
    state: { configured: Boolean(effective), validation: "unverified", ...(effective ? { effective: effective.id } : {}), sources },
    ...over,
  };
}
const extension = (credentials: object[]) => ({ id: "pi-web-search", title: "Web Search", package: { name: "pi-web-search" }, credentials });

test("status: a saved key shows its masked end, an outside source says where it comes from, nothing says so", () => {
  expect(statusOf(credential("serper", "Serper", [env(), file({ present: true, active: true, suffix: "7K2P" }), project()]))).toMatchObject({ kind: "saved", label: "Key saved", mask: "•••• 7K2P" });
  expect(statusOf(credential("catbox", "Catbox", [env(), file({ present: true, active: true })]))).toMatchObject({ kind: "saved", mask: null });
  expect(statusOf(credential("serper", "Serper", [env({ present: true, active: true }), file({ present: true, suffix: "7K2P" })]))).toMatchObject({ kind: "external", label: "From SERPER_API_KEY" });
  expect(statusOf(credential("serper", "Serper", [env(), file(), project({ present: true, active: true })]))).toMatchObject({ kind: "external", label: "From the project file" });
  expect(statusOf(credential("serper", "Serper", [env(), file({ present: true }), project()]))).toMatchObject({ kind: "idle", label: "Saved, not in use" });
  expect(statusOf(credential("serper", "Serper", [env(), file(), project()]))).toMatchObject({ kind: "none", label: "Not connected" });
  expect(statusOf(credential("serper", "Serper", [], { unavailable: { code: "STORE_INVALID", message: "x" } }))).toMatchObject({ kind: "unavailable" });
});

test("rows, search and the status filter", () => {
  const rows = rowsOf([extension([
    credential("serper", "Serper", [env(), file({ present: true, active: true, suffix: "7K2P" })]),
    credential("catbox", "Catbox", [env(), file()], { description: "Image uploads." }),
    credential("exa", "Exa", [env({ present: true, active: true }), file()]),
  ])]);
  expect(rows.map(row => row.key)).toEqual(["pi-web-search:serper", "pi-web-search:catbox", "pi-web-search:exa"]);
  const ids = (list: { credential: { id: string } }[]) => list.map(row => row.credential.id);
  expect(ids(filterRows(rows, "", "all"))).toEqual(["serper", "catbox", "exa"]);
  expect(ids(filterRows(rows, "", "connected"))).toEqual(["serper", "exa"]);
  expect(ids(filterRows(rows, "", "available"))).toEqual(["catbox"]);
  expect(ids(filterRows(rows, "upload", "all"))).toEqual(["catbox"]);
  expect(ids(filterRows(rows, "WEB search", "available"))).toEqual(["catbox"]);
  expect(ids(filterRows(rows, "nothing like it", "all"))).toEqual([]);
  expect(monogram("Serper")).toBe("S");
  expect(monogram("Brave Search")).toBe("BS");
});

test("a connections credential (Linear) is one row that summarizes its connections", () => {
  const connection = (name: string, state = "connected") => ({ connectionId: `acct-${name}`, name, state, method: "key" });
  const linear = (connections: object[]) => ({ id: "pi-linear", title: "Linear", package: { name: "pi-agent-linear" },
    credentials: [credential("connections", "Linear", [], { kind: "connections", connections })] });
  const rows = rowsOf([extension([credential("serper", "Serper", [env(), file({ present: true, active: true })])]), linear([connection("Work")])]);
  expect(rows.map(row => row.key)).toEqual(["pi-web-search:serper", "pi-linear:connections"]);
  const status = (connections: object[]) => rowsOf([linear(connections)])[0].status;
  expect(status([])).toMatchObject({ kind: "none", label: "Not connected" });
  expect(status([connection("Work")])).toMatchObject({ kind: "connected", label: "Connected", mask: null });
  expect(status([connection("Work"), connection("Home")])).toMatchObject({ kind: "connected", label: "2 connections" });
  expect(status([connection("Work"), connection("Home", "expired")])).toMatchObject({ kind: "attention", tone: "warn", label: "2 connections, 1 needs attention", working: true });
  expect(status([connection("Work", "expired"), connection("Home", "signed-out"), connection("Away")])).toMatchObject({ kind: "attention", tone: "warn", label: "3 connections, 2 need attention" });
  expect(status([connection("Work"), connection("Home", "error")])).toMatchObject({ kind: "attention", tone: "error", label: "2 connections, 1 needs attention" });
  expect(status([connection("Work", "expired")])).toMatchObject({ kind: "attention", tone: "warn", label: "Sign-in expired" });
  expect(status([connection("Work", "error")])).toMatchObject({ kind: "attention", tone: "error", label: "Needs attention" });
  expect(status([connection("Work"), connection("Home")]).tone).toBeUndefined();
  expect(isConnected(status([connection("Work")]))).toBe(true);
  expect(isConnected(status([]))).toBe(false);
  expect(filterRows(rows, "", "connected").map(row => row.credential.id)).toEqual(["serper", "connections"]);
  expect(filterRows(rows, "linear", "all").map(row => row.credential.id)).toEqual(["connections"]);
});

test("error texts name what happened and never repeat a key", () => {
  for (const reason of ["required", "format", "too-long", "control-characters"]) {
    const text = errorText({ code: "INVALID_VALUE", details: { reason, fieldId: "key" } });
    expect(text.length).toBeGreaterThan(5);
  }
  expect(errorText({ code: "STALE_REVISION" })).toContain("nothing was saved");
  expect(errorText({ code: "WRITE_FAILED" }, "save")).toContain("previous key is kept");
  expect(errorText({ code: "WRITE_FAILED" }, "remove")).toContain("nothing was removed");
  expect(errorText({ code: "STORE_INVALID", message: "Serper is disabled in websearch.json; enable it there first. Nothing was changed." })).toContain("enable it there first");
  expect(errorText({ code: "TIMEOUT" })).toContain("may or may not be saved");
  expect(errorText({ code: "SOMETHING_NEW", message: SECRET })).not.toContain(SECRET);
});

test("what is shown after a change is honest about what is left", () => {
  const serper = credential("serper", "Serper", [env(), file()]);
  expect(removedText(serper, { stillConfigured: true, remainingSources: ["environment"] })).toContain("still configured through an environment variable");
  expect(removedText(serper, { stillConfigured: false, remainingSources: [] })).toContain("no longer configured");
  expect(savedText(serper, { replaced: true, validation: { result: "unverified" } })).toContain("not verified");
  expect(savedText(serper, { replaced: false, validation: { result: "verified" } })).toContain("accepted");
  expect(storedSource(credential("serper", "Serper", [env({ present: true, active: true }), file()]))).toBeNull();
  expect(storedSource(credential("serper", "Serper", [env(), file({ present: true })]))?.id).toBe("global-file");
  expect(sourceLines(credential("serper", "Serper", [env({ present: true, active: true }), file({ present: true, suffix: "7K2P" }), project()])).map(line => line.state))
    .toEqual(["Set · in use · read-only", "Set · ends in 7K2P", "Not set"]);
  expect(KEYS_OPERATIONS).toContain("account.extensions.submit");
});

// A scripted settings service: it keeps the credentials, answers like the real host, and records every request.
function service(initial: object[]) {
  const state = {
    credentials: structuredClone(initial) as any[],
    seen: [] as any[],
    fail: {} as Record<string, { code: string; details?: object }>,
    silent: false,
    revision: 1,
    opened: null as any, // the credential the last begin was for: submit names only an operation
  };
  const view = () => state.credentials.map(item => structuredClone(item));
  const client = {
    async call(op: string, params: any) {
      state.seen.push({ op, params: structuredClone(params) });
      if (state.fail[op]) { const { code, details } = state.fail[op]; throw new HostError(code, `${code} from the service`, { details }); }
      if (op === "account.extensions.list") return { target: {}, extensions: [{ ...extension(view()) }], problems: [] };
      const item = state.credentials.find(candidate => candidate.id === params.credentialId);
      if (op === "account.extensions.begin") {
        if (params.expectedRevision !== item.revision) throw new HostError("STALE_REVISION", "stale", { details: { currentRevision: item.revision } });
        state.opened = item;
        return { operationId: "op1:0000000000000001", expiresAt: "2030-01-01T00:00:00Z", method: item.methods[0], revision: item.revision };
      }
      if (op === "account.extensions.submit") {
        const item = state.opened;
        const file = item.state.sources.find((source: any) => source.id === "global-file");
        const replaced = file.present;
        file.present = true; file.active = true; file.suffix = String(params.values.key).slice(-4);
        item.state.configured = true; item.state.effective = "global-file";
        item.revision = `r1:${++state.revision}`;
        return { operationId: params.operationId, status: "done", credential: structuredClone(item), replaced, validation: { result: "unverified" } };
      }
      if (op === "account.extensions.remove") {
        const file = item.state.sources.find((source: any) => source.id === "global-file");
        file.present = false; file.active = false; delete file.suffix;
        const others = item.state.sources.filter((source: any) => source.present);
        item.state.configured = others.length > 0;
        item.revision = `r1:${++state.revision}`;
        return { credential: structuredClone(item), removed: { kind: "key", present: true }, remote: "not-attempted", effects: { stillConfigured: others.length > 0, remainingSources: others.map((source: any) => source.id) } };
      }
      throw new Error(`unexpected ${op}`);
    },
  };
  return { state, host: { client, target: { agentDir: "/a" } } };
}

const serperSaved = () => credential("serper", "Serper", [env(), file({ present: true, active: true, suffix: "7K2P" })]);
const serperNew = () => credential("serper", "Serper", [env(), file()]);

test("load lists the credentials; opening a connected one manages it, a new one goes straight to the form", async () => {
  const s = service([serperSaved(), credential("catbox", "Catbox", [env(), file()])]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  expect(model.phase).toBe("ready");
  expect(model.rows().length).toBe(2);
  model.open("pi-web-search:serper");
  expect(model.flow).toMatchObject({ step: "manage" });
  model.close();
  model.open("pi-web-search:catbox");
  expect(model.flow).toMatchObject({ step: "form" });
  expect(s.state.seen.map(entry => entry.op)).toEqual(["account.extensions.list"]);
});

test("a failed list says so, and a later one recovers", async () => {
  const s = service([serperSaved()]);
  const model = new KeysModel({ changed: () => {} });
  s.state.fail["account.extensions.list"] = { code: "HOST_UNAVAILABLE" };
  await model.load(s.host);
  expect(model.phase).toBe("failed");
  expect(model.error?.message).toContain("stopped");
  delete s.state.fail["account.extensions.list"];
  await model.load(s.host);
  expect(model.phase).toBe("ready");
});

test("saving a key: begin at the listed revision, one submit, the fresh credential shown, the key kept nowhere", async () => {
  const s = service([serperSaved()]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  model.open("pi-web-search:serper");
  model.to("form");
  const outcome = await model.save(s.host, { key: SECRET });
  expect(outcome.error).toBeUndefined();
  expect(outcome.ok).toBe(true);
  const [, begin, submit] = s.state.seen;
  expect(begin.op).toBe("account.extensions.begin");
  expect(begin.params).toMatchObject({ extensionId: "pi-web-search", credentialId: "serper", methodId: "key", expectedRevision: "r1:serper" });
  expect(submit.params.values).toEqual({ key: SECRET });
  expect(model.flow).toBeNull();
  expect(model.row("pi-web-search:serper")!.credential.state.sources.find((source: any) => source.id === "global-file").suffix).toBe(SECRET.slice(-4));
  expect(model.notice?.text).toContain("replaced");
  expect(JSON.stringify({ ...model, changed: undefined })).not.toContain(SECRET);
  expect(JSON.stringify(s.state.seen.filter(entry => entry.op !== "account.extensions.submit"))).not.toContain(SECRET);
});

test("an empty key is refused before anything is sent", async () => {
  const s = service([serperNew()]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  model.open("pi-web-search:serper");
  const outcome = await model.save(s.host, { key: "   " });
  expect(outcome.ok).toBe(false);
  expect(model.flow).toMatchObject({ step: "form" });
  expect(model.flow?.error).toBe("Paste a key first.");
  expect(s.state.seen.map(entry => entry.op)).toEqual(["account.extensions.list"]);
});

test("a refused key keeps the old one: the form stays open with the reason and the list is unchanged", async () => {
  const s = service([serperSaved()]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  model.open("pi-web-search:serper");
  model.to("form");
  s.state.fail["account.extensions.submit"] = { code: "INVALID_VALUE", details: { fieldId: "key", reason: "format" } };
  const outcome = await model.save(s.host, { key: `${SECRET} ${SECRET}` });
  expect(outcome.ok).toBe(false);
  expect(model.flow).toMatchObject({ step: "form" });
  expect(model.flow?.error).toContain("space");
  expect(model.row("pi-web-search:serper")!.credential.state.sources.find((source: any) => source.id === "global-file").suffix).toBe("7K2P");
  expect(model.notice).toBeNull();
  expect(JSON.stringify(model.flow)).not.toContain(SECRET);
});

test("a stale revision or an unknown outcome reads the credentials again so the page shows what is saved", async () => {
  for (const code of ["STALE_REVISION", "TIMEOUT"]) {
    const s = service([serperSaved()]);
    const model = new KeysModel({ changed: () => {} });
    await model.load(s.host);
    model.open("pi-web-search:serper");
    model.to("form");
    s.state.fail["account.extensions.submit"] = { code };
    await model.save(s.host, { key: SECRET });
    expect(model.flow).toMatchObject({ step: "form" });
    expect(s.state.seen.at(-1).op, code).toBe("account.extensions.list");
  }
});

test("removing a key says what is left; cancelling the confirmation removes nothing", async () => {
  const s = service([credential("serper", "Serper", [env({ present: true }), file({ present: true, active: true, suffix: "7K2P" })])]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  model.open("pi-web-search:serper");
  model.to("remove");
  model.to("manage");
  expect(s.state.seen.map(entry => entry.op)).toEqual(["account.extensions.list"]);
  model.to("remove");
  const outcome = await model.remove(s.host);
  expect(outcome.ok).toBe(true);
  expect(s.state.seen.at(-1)).toMatchObject({ op: "account.extensions.remove", params: { expectedRevision: "r1:serper" } });
  expect(s.state.seen.at(-1).params.connectionId).toBeUndefined();
  expect(model.notice?.text).toContain("still configured through an environment variable");
  expect(model.flow).toBeNull();
});

test("a failed removal keeps the key and the confirmation open", async () => {
  const s = service([serperSaved()]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  model.open("pi-web-search:serper");
  model.to("remove");
  s.state.fail["account.extensions.remove"] = { code: "WRITE_FAILED" };
  const outcome = await model.remove(s.host);
  expect(outcome.ok).toBe(false);
  expect(model.flow).toMatchObject({ step: "remove" });
  expect(model.flow?.error).toContain("nothing was removed");
  expect(model.row("pi-web-search:serper")!.status.kind).toBe("saved");
});

test("a sheet cannot be closed while a change is on its way, and a new host forgets everything", async () => {
  const s = service([serperSaved()]);
  const model = new KeysModel({ changed: () => {} });
  await model.load(s.host);
  model.open("pi-web-search:serper");
  model.to("form");
  const pending = model.save(s.host, { key: SECRET });
  expect(model.flow?.step).toBe("saving");
  expect(model.close()).toBe(false);
  expect(model.flow?.step).toBe("saving");
  model.reset(); // another Pi was chosen meanwhile
  const outcome = await pending;
  expect(outcome.ok).toBe(false);
  expect(model.flow).toBeNull();
  expect(model.rows()).toEqual([]);
  expect(model.notice).toBeNull();
});
