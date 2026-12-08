import { test, expect } from "bun:test";
import { win32 } from "node:path";
import { runInNewContext } from "node:vm";
import { HostClient, HOST_COMMAND } from "../defaults/frame/settings/pi-host.js";
import { PAGE_RESET, PiSettingsModel, errorText, fitsSegmented, projectRemovalSummary } from "../defaults/frame/settings/pi-model.js";
import { locateTarget, candidates, machineOf } from "../defaults/frame/settings/pi-target.js";
import { piNavGroups } from "../defaults/frame/settings/pi-nav.js";
import { describeValue, extensionIcon, fieldText, fitsRow, formatList, neighbour, parseList, reloadSummary, sameList, sectionsInScope, validateSchema } from "../defaults/frame/settings/schema.js";

// A scripted settings service on the other end of a Herdr `Stream`: it answers the way the real host does
// (docs/settings-service/contract-v1.md in the pierdr repository), and tests change what it does next.
const schema = {
  version: 1,
  extension: { id: "demo", title: "Demo", description: "A demo." },
  scopes: ["global", "project"],
  sections: [{ id: "main", title: "Main", rows: [
    { id: "flag", label: "Flag", type: "boolean", default: false, scopes: ["global", "project"] },
    { id: "size", label: "Size", type: "number", integer: true, min: 1, max: 10, default: 3, unit: "rows", scopes: ["global"], reload: "live" },
    { id: "keys", label: "Keys", type: "list", separator: "comma", default: ["tab"], scopes: ["global"], reload: "reload" },
  ] }],
};

function service() {
  const state = {
    stores: { global: { revision: "r1:a", values: { flag: { value: false, origin: "default", overridden: false }, size: { value: 3, origin: "default", overridden: false } } },
      project: { revision: "r1:p", values: { flag: { value: false, origin: "default", overridden: false } } } },
    fail: null as null | { code: string; retryable?: boolean; message?: string; details?: object },
    reload: "live" as string,
    problems: [] as object[],
    extensions: [{ id: "demo", title: "Demo", scopes: ["global", "project"], enabled: true }] as object[],
    silent: false,
    ops: [] as string[],
    schema,
    respond: null as null | ((op: string, params: Record<string, unknown>) => object | undefined),
    seen: [] as any[],
  };
  let lines: (line: string) => void = () => {};
  const exits: ((exit: unknown) => void)[] = [];
  const exit = (report: unknown) => { for (const handler of exits) handler(report); };
  let counter = 0;
  const reply = (id: unknown, body: object) => lines(JSON.stringify({ v: 1, id, ...body }));
  const stream = {
    onLine(handler: (line: string) => void) { lines = handler; return () => {}; },
    onExit(handler: (report: unknown) => void) { exits.push(handler); return () => {}; },
    kill() { exit({ code: null, signal: null, stderr: "", killed: true }); },
    write(text: string) {
      const request = JSON.parse(text);
      state.seen.push(request);
      if (state.silent) return;
      const { id, op, params } = request;
      const scripted = state.respond?.(op, params);
      if (scripted) return reply(id, scripted);
      if (state.fail && op.startsWith("settings.set")) { reply(id, { ok: false, error: { code: state.fail.code, message: state.fail.message ?? "refused", retryable: state.fail.retryable ?? false, details: state.fail.details } }); return; }
      switch (op) {
        case "hello": return reply(id, { ok: true, result: { version: 1, supported: [1], host: { name: "fake" }, ops: state.ops } });
        case "target.resolve": return reply(id, { ok: true, result: { target: { agentDir: "/a", projectRoot: "/p", scopes: ["global", "project"], projectWritable: true }, targetId: "t1:x" } });
        case "settings.list": return reply(id, { ok: true, result: { extensions: state.extensions, problems: state.problems } });
        case "settings.describe": return reply(id, { ok: true, result: { schema: state.schema } });
        case "settings.read": return reply(id, { ok: true, result: { scope: params.scope, ...state.stores[params.scope as "global"] } });
        case "settings.set":
        case "settings.reset": {
          const store = state.stores[params.scope as "global"];
          if (params.expectedRevision !== store.revision) return reply(id, { ok: false, error: { code: "STALE_REVISION", message: "stale", retryable: true, details: { currentRevision: store.revision } } });
          store.revision = `r1:${++counter}`;
          store.values[params.rowId as "flag"] = op === "settings.set" ? { value: params.value, origin: params.scope, overridden: true } : { value: schema.sections[0].rows.find(r => r.id === params.rowId)!.default, origin: "default", overridden: false };
          return reply(id, { ok: true, result: { scope: params.scope, revision: store.revision, values: { [params.rowId]: store.values[params.rowId as "flag"] }, reload: state.reload } });
        }
      }
    },
  };
  return { state, stream, open: () => stream, exit };
}

function rig() {
  const fake = service();
  let notified = 0;
  const model = new PiSettingsModel({ open: fake.open, changed: () => { notified++; } });
  return { fake, model, notified: () => notified };
}
const choice = { id: "default:", kind: "default", machine: null, title: "Default Pi", request: {} };

function windowsLauncherProbe(override?: string) {
  const profile = String.raw`C:\Users\Profile`;
  const process = { env: { HOME: String.raw`C:\Other\Home`, PIERDR_SETTINGS_HOST: override }, exitCode: undefined };
  const stderr: string[] = [];
  let checkedPath: string | undefined;
  runInNewContext(HOST_COMMAND[2], {
    process,
    console: { error: (line: string) => stderr.push(line) },
    require(name: string) {
      switch (name) {
        case "node:path": return win32;
        case "node:os": return { homedir: () => profile };
        case "node:fs": return { statSync: (path: string) => { checkedPath = path; return undefined; } };
        default: throw new Error(`Unexpected launcher dependency: ${name}`);
      }
    },
  });
  return { checkedPath, code: process.exitCode, stderr: stderr.join("\n") };
}

test("the Windows launcher uses the OS profile unless explicitly overridden", () => {
  expect(HOST_COMMAND.slice(0, 2)).toEqual(["node", "-e"]);
  expect(windowsLauncherProbe().checkedPath).toBe(String.raw`C:\Users\Profile\.pierdr\settings-host\bin\pierdr-settings-host.mjs`);
  const override = String.raw`C:\Other\host.mjs`;
  expect(windowsLauncherProbe(override).checkedPath).toBe(override);
});

test("select negotiates, resolves, lists, and the page loads schema and values", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  expect(model.phase).toBe("ready");
  expect(fake.state.seen.map(r => r.op)).toEqual(["hello", "target.resolve", "settings.list"]);
  expect(fake.state.seen.every(r => r.v === 1)).toBe(true);
  await model.load("demo");
  const page = model.page("demo");
  expect(page.status).toBe("ready");
  expect(model.scopes(page)).toEqual(["global", "project"]);
  expect(model.rowState(page, schema.sections[0].rows[0])).toMatchObject({ value: false, overridden: false, fallback: { label: "Default", value: false } });
});

test("scope controls follow what the extension and the target both have", async () => {
  const { model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  expect(model.scopes(page)).toEqual(["global", "project"]);
  model.resolved.scopes = ["global"]; // a target without a project folder, though the extension offers project
  expect(model.scopes(page)).toEqual(["global"]);
});

test("project operations run on the selected machine, without sending the selected Pi target", async () => {
  const local = service(), remote = service();
  const ops = ["projects.browse", "projects.list", "projects.add", "projects.remove"];
  const path = "/team/project";
  const project = { path, name: "project", overrideCount: 2, revision: "r1:project" };
  const results: Record<string, object> = {
    "projects.browse": { path, parent: "/team", breadcrumbs: [{ path, name: "project" }], folders: [] },
    "projects.list": { projects: [project] },
    "projects.add": { project },
    "projects.remove": { removed: true },
  };
  remote.state.ops = ops;
  remote.state.respond = op => op in results ? { ok: true, result: results[op] } : undefined;
  const model = new PiSettingsModel({ open: machine => (machine === "remote" ? remote : local).stream, changed: () => {} });
  await model.select(choice);
  expect(model.supports("projects.list")).toBe(false);
  await expect(model.listProjects()).rejects.toBeInstanceOf(Error);
  await model.select({ ...choice, machine: "remote", request: { projectRoot: path } });
  expect(ops.every(op => model.supports(op))).toBe(true);
  expect(await model.browseProjects()).toEqual(results["projects.browse"]);
  expect(await model.browseProjects(path)).toEqual(results["projects.browse"]);
  expect(await model.listProjects()).toEqual(results["projects.list"]);
  expect(await model.addProject(path)).toEqual(results["projects.add"]);
  expect(await model.removeProject(path, project.revision)).toEqual(results["projects.remove"]);
  expect(local.state.seen.map(request => request.op)).toEqual(["hello", "target.resolve", "settings.list"]);
  expect(remote.state.seen.filter(request => ops.includes(request.op)).map(({ op, params }) => [op, params])).toEqual([
    ["projects.browse", {}], ["projects.browse", { path }], ["projects.list", {}],
    ["projects.add", { path }], ["projects.remove", { path, expectedRevision: project.revision }],
  ]);
});

test("a project's Global-only rows show the saved Global value without offering edits or resets", async () => {
  const { fake, model } = rig();
  fake.state.stores.global.values.size = { value: 7, origin: "global", overridden: true };
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const size = schema.sections[0].rows[1];
  model.setScope(page, "project");
  expect(model.rowState(page, size)).toMatchObject({ value: 7, origin: "global", locked: true, globalOnly: true, overridden: false });
  const before = fake.state.seen.length;
  await model.set(page, size.id, 4);
  await model.resetRow(page, size.id);
  expect(fake.state.seen).toHaveLength(before);
});

test("reset targets are writable overrides: Global excludes default values, Project counts explicit equal values", async () => {
  const { fake, model } = rig();
  const section = schema.sections[0];
  fake.state.schema = { ...schema, sections: [{ ...section, rows: section.rows.map(row => row.id === "size" ? { ...row, readOnly: true } : row) }] };
  // This value was saved before the row became read-only.
  fake.state.stores.global.values.size = { value: 8, origin: "global", overridden: true };
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  await model.set(page, "flag", false);
  await model.set(page, "keys", ["tab"]);
  expect(model.resettableRows(page)).toEqual([]);
  await model.set(page, "keys", ["right", "tab"]);
  expect(model.resettableRows(page).map((row: { id: string }) => row.id)).toEqual(["keys"]);
  expect(model.supports("settings.resetPage")).toBe(false);
  const before = fake.state.seen.length;
  await model.resetPage(page);
  expect(fake.state.seen).toHaveLength(before);
  expect(page.rowErrors[PAGE_RESET]).toBeTruthy();
  await model.resetRow(page, "keys"); // old hosts still offer row resets
  expect(model.resettableRows(page)).toEqual([]);
  model.setScope(page, "project");
  await model.set(page, "flag", false);
  expect(model.resettableRows(page).map((row: { id: string }) => row.id)).toEqual(["flag"]);
  model.resolved.projectWritable = false;
  expect(model.resettableRows(page)).toEqual([]);
});

test("the footer records only acknowledged changes in the current scope", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  expect(model.writeFeedback(page)).toBeNull();

  const saving = model.set(page, "flag", true);
  expect(model.writeFeedback(page)).toBeNull();
  await saving;
  expect(model.writeFeedback(page)).toEqual({ kind: "set", scope: "global", label: "Flag" });

  model.setScope(page, "project");
  expect(model.writeFeedback(page)).toBeNull();
  await model.set(page, "flag", true);
  expect(model.writeFeedback(page)).toEqual({ kind: "set", scope: "project", label: "Flag" });

  fake.state.fail = { code: "INVALID_VALUE" };
  await model.set(page, "flag", false);
  expect(page.rowErrors.flag).toBeTruthy();
  expect(model.writeFeedback(page)).toBeNull();
  fake.state.fail = null;
  await model.resetRow(page, "flag");
  expect(model.writeFeedback(page)).toEqual({ kind: "reset-row", scope: "project", label: "Flag" });

  await model.select({ ...choice, machine: "remote" });
  await model.load("demo");
  expect(model.writeFeedback(model.page("demo"))).toBeNull();
});

test("reset sends one current-scope request, rereads both stores and leaves unrelated reload notices", async () => {
  const { fake, model } = rig();
  fake.state.ops = ["settings.resetPage"];
  await model.select({ ...choice, request: { projectRoot: "/p" } });
  await model.load("demo");
  const page = model.page("demo");
  fake.state.reload = "reload";
  await model.set(page, "keys", ["right"]);
  model.setScope(page, "project");
  await model.set(page, "flag", true);
  const { revision } = model.store(page);
  fake.state.respond = op => {
    if (op !== "settings.resetPage") return;
    const values = { flag: { value: false, origin: "global", overridden: false } };
    fake.state.stores.project = { revision: "r1:reset", values };
    return { ok: true, result: { revision: "r1:reset", values, reload: "live", atomic: true } };
  };
  const before = fake.state.seen.length;
  const writing = model.resetPage(page, revision);
  expect(page.pending.has(PAGE_RESET)).toBe(true);
  await model.resetPage(page, revision); // another click while the first is pending
  await writing;
  expect(fake.state.seen.slice(before).map(({ op, params }) => [op, params])).toEqual([
    ["settings.resetPage", { target: { projectRoot: "/p" }, extensionId: "demo", scope: "project", expectedRevision: revision }],
    ["settings.read", { target: { projectRoot: "/p" }, extensionId: "demo", scope: "global" }],
    ["settings.read", { target: { projectRoot: "/p" }, extensionId: "demo", scope: "project" }],
  ]);
  expect(model.rowState(page, schema.sections[0].rows[0])).toMatchObject({ value: false, overridden: false });
  expect(model.resettableRows(page)).toEqual([]);
  expect(page.pending.has(PAGE_RESET)).toBe(false);
  expect(page.rowErrors[PAGE_RESET]).toBeUndefined();
  expect(model.writeFeedback(page)).toEqual({ kind: "reset-page", scope: "project", label: "Demo" });
  expect(model.reloadNotice(page)).toBe("Reload Pi (/reload) to apply: Keys.");
});

test("after a reset, the Project store still refreshes when the Global read fails", async () => {
  const { fake, model } = rig();
  fake.state.ops = ["settings.resetPage"];
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  model.setScope(page, "project");
  await model.set(page, "flag", true);
  fake.state.respond = (op, params) => {
    if (op === "settings.read" && params.scope === "global") {
      return { ok: false, error: { code: "STORE_INVALID", message: "Could not read Global.", retryable: true } };
    }
    if (op !== "settings.resetPage") return;
    const flag = { value: false, origin: "global", overridden: false };
    fake.state.stores.project = { revision: "r1:after-reset", values: { flag } };
    // A second process can save after Reset and before the next read.
    return { ok: true, result: { revision: "r1:reset", values: { flag }, reload: "live", atomic: true } };
  };
  await model.resetPage(page);
  expect(model.store(page).revision).toBe("r1:after-reset");
  expect(page.status).toBe("stale");
});

test("a reset confirmation cannot reset newer values that were loaded afterwards", async () => {
  const { fake, model } = rig();
  fake.state.ops = ["settings.resetPage"];
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  await model.set(page, "size", 4);
  const shown = model.store(page).revision;
  await model.set(page, "size", 8);
  fake.state.respond = op => op === "settings.resetPage" ? { ok: false, error: { code: "STALE_REVISION", message: "stale", retryable: true } } : undefined;
  await model.resetPage(page, shown);
  const request = fake.state.seen.find(request => request.op === "settings.resetPage");
  expect(request.params.expectedRevision).toBe(shown);
  expect(model.rowState(page, schema.sections[0].rows[1]).value).toBe(8);
  expect(page.rowErrors[PAGE_RESET]).toBe(errorText({ code: "STALE_REVISION" }));
});

test("a partial reset shows what changed while preserving the remaining override", async () => {
  const { fake, model } = rig();
  fake.state.ops = ["settings.resetPage"];
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  await model.set(page, "keys", ["right"]);
  await model.set(page, "size", 8);
  fake.state.respond = op => {
    if (op !== "settings.resetPage") return;
    fake.state.stores.global.revision = "r1:partial";
    Object.assign(fake.state.stores.global.values, { keys: { value: ["tab"], origin: "default", overridden: false } });
    return { ok: false, error: { code: "WRITE_FAILED", message: "refused", retryable: true, details: { partial: true, reset: ["keys"], failedRow: "size", revision: "r1:partial" } } };
  };
  const before = fake.state.seen.length;
  await model.resetPage(page);
  expect(fake.state.seen.slice(before).map(({ op, params }) => [op, params.scope])).toEqual([
    ["settings.resetPage", "global"], ["settings.read", "global"], ["settings.read", "project"],
  ]);
  expect(model.resettableRows(page).map((row: { id: string }) => row.id)).toEqual(["size"]);
  expect(model.store(page).revision).toBe("r1:partial");
  expect(page.rowErrors[PAGE_RESET]).not.toBe(errorText({ code: "WRITE_FAILED" }));
  expect(page.rowErrors[PAGE_RESET]).toContain("Keys");
  expect(page.rowErrors[PAGE_RESET]).toContain("Size");
  expect(model.writeFeedback(page)).toBeNull();
  expect(model.reloadNotice(page)).toBe("Reload Pi (/reload) to apply: Keys.");
});

test("writes queued on one machine cannot reach the settings service on a different machine", async () => {
  const original = service(), next = service();
  const model = new PiSettingsModel({ open: machine => (machine === "other" ? next : original).stream, changed: () => {} });
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  original.state.silent = true;
  const active = model.set(page, "size", 5);
  await Promise.resolve();
  const queued = model.set(page, "flag", true);
  await model.select({ ...choice, machine: "other" });
  await Promise.all([active, queued]);
  expect(original.state.seen.filter(request => request.op === "settings.set")).toHaveLength(1);
  expect(next.state.seen.map(request => request.op)).toEqual(["hello", "target.resolve", "settings.list"]);
});

test("set waits for the service; the shown value changes only when it confirms", async () => {
  const { model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const row = schema.sections[0].rows[1];
  const writing = model.set(page, "size", 7);
  expect(model.rowState(page, row)).toMatchObject({ value: 3, pending: true });
  await writing;
  expect(model.rowState(page, row)).toMatchObject({ value: 7, overridden: true, pending: false, error: null });
});

test("two quick writes use the revisions in turn, never the same one twice", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  await Promise.all([model.set(page, "size", 4), model.set(page, "flag", true)]);
  const writes = fake.state.seen.filter(r => r.op === "settings.set");
  expect(writes[0].params.expectedRevision).not.toBe(writes[1].params.expectedRevision);
  expect(page.rowErrors).toEqual({});
});

test("a stale write keeps the value, says so at the row and re-reads the store", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  fake.state.stores.global.revision = "r1:elsewhere"; // another program saved
  fake.state.stores.global.values.size = { value: 9, origin: "global", overridden: true } as any;
  await model.set(page, "flag", true);
  const flag = schema.sections[0].rows[0];
  expect(model.rowState(page, flag).error).toContain("changed somewhere else");
  expect(model.rowState(page, flag).value).toBe(false);
  expect(model.rowState(page, schema.sections[0].rows[1]).value).toBe(9);
  await model.set(page, "flag", true);
  expect(model.rowState(page, flag)).toMatchObject({ value: true, error: null });
});

test("a failed save keeps the value and names the failure; no value or secret is in the text", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  fake.state.fail = { code: "WRITE_FAILED", retryable: true };
  await model.set(page, "size", 8);
  const size = schema.sections[0].rows[1];
  expect(model.rowState(page, size)).toMatchObject({ value: 3, overridden: false });
  expect(model.rowState(page, size).error).toBe(errorText({ code: "WRITE_FAILED" }));
  expect(model.rowState(page, size).error).not.toContain("8");
});

test("a request nobody answers is an unknown outcome: the page reads again after the timeout", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  fake.state.silent = true;
  const writing = model.set(page, "size", 5);
  await Promise.resolve();
  fake.state.silent = false;
  model.client.sweep(Date.now() + 60_000);
  await writing;
  expect(model.rowState(page, schema.sections[0].rows[1]).error).toContain("may or may not be saved");
});

function earlyExit(report: object, stdinClosed = false) {
  return {
    onLine: () => () => {},
    onExit: (handler: (report: object) => void) => { queueMicrotask(() => handler(report)); return () => {}; },
    write: () => { if (stdinClosed) throw new Error("this stream has ended"); },
    kill: () => {},
  };
}

test("a missing installed host or Node receives the installation error", async () => {
  for (const report of [
    windowsLauncherProbe(),
    { code: 127, stderr: "sh: node: not found" },
  ]) {
    for (const stdinClosed of [false, true]) {
      const model = new PiSettingsModel({ changed: () => {}, open: () => earlyExit(report, stdinClosed) });
      await model.select(choice);
      expect(model.phase).toBe("failed");
      expect(model.error?.code).toBe("HOST_NOT_INSTALLED");
    }
  }

  const model = new PiSettingsModel({ changed: () => {}, open: () => {
    throw Object.assign(new Error("spawn node ENOENT"), { code: "ENOENT", path: "node" });
  } });
  await model.select(choice);
  expect(model.phase).toBe("failed");
  expect(model.error?.code).toBe("HOST_NOT_INSTALLED");
});

test("a transport failure or broken host is not reported as missing", async () => {
  for (const report of [
    { code: null, error: "lost the connection to the core" },
    { code: 1, stderr: "Cannot find module './internal.mjs' imported by the host" },
    { code: 127, stderr: "a host dependency stopped with code 127" },
  ]) {
    const model = new PiSettingsModel({ changed: () => {}, open: () => earlyExit(report) });
    await model.select(choice);
    expect(model.phase).toBe("failed");
    expect(model.error?.code).toBe("HOST_UNAVAILABLE");
  }
  const model = new PiSettingsModel({ changed: () => {}, open: () => { throw new Error("transport not available"); } });
  await model.select(choice);
  expect(model.error?.code).toBe("HOST_UNAVAILABLE");
});

test("a disconnected idle page stops being ready and retries the same target", async () => {
  const original = service(), restarted = service();
  let active = original;
  const phases: (string | undefined)[] = [];
  const model = new PiSettingsModel({ open: () => active.stream, changed: () => { phases.push(model.phase); } });
  await model.select(choice);
  await model.load("demo");
  expect(model.page("demo").status).toBe("ready");
  expect(model.client?.busy).toBe(false);

  const disconnect = { code: null, error: "lost the connection to the core" };
  original.exit(disconnect);
  original.exit(disconnect);
  expect(model.phase).toBe("failed");
  expect(model.page("demo").status).toBe("failed");
  expect(model.error?.code).toBe("HOST_UNAVAILABLE");
  expect(phases.filter(phase => phase === "failed")).toHaveLength(1);
  expect(model.choice).toBe(choice);
  await model.set(model.page("demo"), "flag", true);
  expect(original.state.seen.some(request => request.op === "settings.set")).toBe(false);

  active = restarted;
  await model.select(model.choice);
  await model.load("demo");
  original.exit(disconnect);
  expect(model.phase).toBe("ready");
  expect(model.page("demo").status).toBe("ready");
  expect(restarted.state.seen.map(request => request.op)).toEqual([
    "hello", "target.resolve", "settings.list", "settings.describe", "settings.read", "settings.read",
  ]);
  model.close();
  expect(phases.filter(phase => phase === "failed")).toHaveLength(1);
});

test("an interrupted write is not replayed after reconnecting", async () => {
  const original = service(), restarted = service();
  let active = original;
  const model = new PiSettingsModel({ open: () => active.stream, changed: () => {} });
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  original.state.silent = true;
  const writing = model.set(page, "flag", true);
  await Promise.resolve();
  original.exit({ code: null, error: "lost the connection to the core" });
  await writing;
  expect(original.state.seen.filter(request => request.op === "settings.set")).toHaveLength(1);
  expect(model.phase).toBe("failed");
  expect(page.pending.size).toBe(0);
  expect(model.writeFeedback(page)).toBeNull();

  active = restarted;
  await model.select(choice);
  await model.load("demo");
  expect(model.rowState(model.page("demo"), schema.sections[0].rows[0]).value).toBe(false);
  expect(restarted.state.seen.some(request => request.op === "settings.set")).toBe(false);
});

test("an exit after the final startup reply does not leave a ready page", async () => {
  const { fake, model } = rig();
  fake.state.respond = op => {
    if (op === "settings.list") queueMicrotask(() => fake.exit({ code: 0 }));
    return undefined;
  };
  await model.select(choice);
  expect(model.phase).toBe("failed");
  expect(model.error?.code).toBe("HOST_UNAVAILABLE");
});

test("a segmented control is for 2-3 short choices that fit on one line; anything else is a dropdown", () => {
  const of = (...labels: string[]) => labels.map(label => ({ value: label, label }));
  expect(fitsSegmented(of("Words", "Icons"))).toBe(true);
  expect(fitsSegmented(of("On", "Off", "Auto"))).toBe(true);
  expect(fitsSegmented(of("One line", "Full"))).toBe(true);
  expect(fitsSegmented(of("Full screen", "Maximize Activity", "Inside Activity"))).toBe(false); // too wide
  expect(fitsSegmented(of("2", "3", "4", "5"))).toBe(false); // too many
  expect(fitsSegmented(of("Only"))).toBe(false);
});

test("an unsupported contract version is named plainly", () => {
  expect(errorText({ code: "UNSUPPORTED_VERSION" })).toContain("different versions");
  expect(new HostClient(() => ({} as any)).busy).toBe(false);
});

const label = (extra: object = {}) => JSON.stringify({ v: 1, pid: 4242, agentDir: "/home/u/.pi/agent", cwd: "/home/u/proj", trusted: true, mode: "tui", piVersion: "1.8.0", ...extra });

test("the Pi in a terminal is found from its own label, and never guessed otherwise", () => {
  expect(locateTarget({ address: "zinpc/t1", state: "live", pid: 4242, labels: { "pierdr.target": label() } })).toMatchObject({ kind: "pi", machine: "zinpc", view: "tui", target: { agentDir: "/home/u/.pi/agent", projectRoot: "/home/u/proj", trusted: true } });
  expect(locateTarget({ address: "t2", state: "live", labels: {} })).toEqual({ kind: "none", reason: "no-target-label" });
  expect(locateTarget({ address: "t3", state: "live", pid: 9, labels: { "pierdr.target": label() } })).toEqual({ kind: "none", reason: "target-label-stale" });
  expect(locateTarget({ address: "t4", state: "asleep", labels: { "pierdr.target": label() } })).toEqual({ kind: "none", reason: "terminal-not-live" });
  expect(locateTarget({ address: "t5", state: "live", labels: { "pierdr.target": label({ mode: "rpc" }), "herdr.view": "gui-v2" } }).view).toBe("gui-v2");
  expect(machineOf("zinpc/t1")).toBe("zinpc");
  expect(machineOf("t1")).toBeNull();
});

test("the picker lists running Pis, then each machine's default Pi and its open project folders", () => {
  const found = candidates({
    terminals: [{ address: "zinpc/t1", state: "live", pid: 4242, labels: { "pierdr.target": label() } }, { address: "t2", state: "live", labels: {} }],
    spaces: [{ machine: "zinpc", folder: "/home/u/proj" }, { machine: null, folder: "/mnt/c/x" }, { machine: "zinpc", folder: "/home/u/proj" }],
    machines: [{ name: "zinpc" }],
  });
  expect(found.map(entry => entry.id)).toEqual(["pi:zinpc/t1", "default:", "default::/mnt/c/x", "default:zinpc", "default:zinpc:/home/u/proj"]);
  expect(found[0]).toMatchObject({ kind: "pi", machine: "zinpc", request: { agentDir: "/home/u/.pi/agent", pi: { pid: 4242 } } });
  expect(found[3].request).toEqual({});
  expect(found[4].request).toEqual({ projectRoot: "/home/u/proj" });
});
// LPT-2240: list rows, kept drafts, row notes, reload sentences, scope-aware rows, the session in the target, problems.

const listRow = (extra: object = {}) => ({ id: "keys", label: "Keys", type: "list", separator: "comma", default: ["tab", "right"], ...extra });
const schemaWith = (...rows: object[]) => ({ version: 1, extension: { id: "x", title: "X" }, sections: [{ id: "s", title: "S", rows }] });

test("arrow keys move within a group of choices and stop at its ends; other keys are not the group's", () => {
  expect(neighbour(0, 3, "right")).toBe(1);
  expect(neighbour(1, 3, "left")).toBe(0);
  expect(neighbour(2, 3, "right")).toBe(2);
  expect(neighbour(0, 3, "left")).toBe(0);
  // A row of segments ignores Up/Down (the page scrolls); a column of radios takes them too.
  expect(neighbour(0, 3, "down")).toBeNull();
  expect(neighbour(0, 3, "down", true)).toBe(1);
  expect(neighbour(1, 3, "up", true)).toBe(0);
  expect(neighbour(1, 3, "tab")).toBeNull();
  expect(neighbour(1, 3, "enter", true)).toBeNull();
});

test("an adapter message that names the item is not prefixed again", () => {
  expect(errorText({ code: "INVALID_VALUE", message: "Not allowed.", details: { index: 1 } })).toBe("Item 2: Not allowed.");
  expect(errorText({ code: "INVALID_VALUE", message: "Invalid value for x: item 2 is not bell.", details: { index: 1 } })).toBe("Invalid value for x: item 2 is not bell.");
});

test("a list row is a valid schema row with a separator, and nothing else is", () => {
  expect(validateSchema(schemaWith(listRow())).ok).toBe(true);
  expect(validateSchema(schemaWith(listRow({ separator: "line", default: [], minItems: 0, maxItems: 5, itemMaxLength: 40 }))).ok).toBe(true);
  expect(validateSchema(schemaWith(listRow({ separator: undefined }))).errors[0]).toContain("separator");
  expect(validateSchema(schemaWith(listRow({ separator: "tab" }))).ok).toBe(false);
  expect(validateSchema(schemaWith(listRow({ default: "tab" }))).errors[0]).toContain("list of text items");
  expect(validateSchema(schemaWith(listRow({ default: [1] }))).ok).toBe(false);
  expect(validateSchema(schemaWith(listRow({ maxItems: 0 }))).ok).toBe(false);
  expect(validateSchema(schemaWith(listRow({ minItems: 3, maxItems: 2 }))).ok).toBe(false);
  expect(validateSchema(schemaWith(listRow({ minItems: 2, default: ["a"] }))).errors[0]).toContain("default that the row itself refuses");
});

test("a list's field text and items convert both ways: trimmed, blanks dropped, the row's separator", () => {
  const comma = listRow();
  const line = listRow({ separator: "line", default: [] });
  expect(formatList(comma, ["tab", "ctrl+q"])).toBe("tab, ctrl+q");
  expect(formatList(line, ["bell", "command: say hi, there"])).toBe("bell\ncommand: say hi, there");
  expect(parseList(comma, " tab ,ctrl+q,, \n shift+tab ")).toEqual(["tab", "ctrl+q", "shift+tab"]);
  expect(parseList(line, "bell\r\n\n command: say hi, there \n")).toEqual(["bell", "command: say hi, there"]);
  expect(parseList(comma, "")).toEqual([]);
  expect(fieldText(comma, ["a", "b"])).toBe("a, b");
  expect(fieldText(listRow({ type: "string" }), "text")).toBe("text");
  expect(describeValue(comma, ["a", "b"])).toBe("a, b");
  expect(describeValue(comma, [])).toBe("None");
  expect(sameList(["a", "b"], ["a", "b"])).toBe(true);
  expect(sameList(["a", "b"], ["b", "a"])).toBe(false);
  expect(sameList(["a"], "a")).toBe(false);
});

test("a list value fits its row by its item and size limits", () => {
  const row = listRow({ minItems: 1, maxItems: 2, itemMaxLength: 4 });
  expect(fitsRow(row, ["tab"])).toBe(true);
  expect(fitsRow(row, [])).toBe(false);
  expect(fitsRow(row, ["a", "b", "c"])).toBe(false);
  expect(fitsRow(row, ["toolong"])).toBe(false);
  expect(fitsRow(row, ["a", " "])).toBe(false);
  expect(fitsRow(row, "tab")).toBe(false);
});

test("a row's scopes decide what a scope shows: rows that exist only globally and sections left empty are left out", () => {
  const two = { version: 1, extension: { id: "x", title: "X" }, sections: [
    { id: "a", title: "A", rows: [{ id: "q", label: "Q", type: "boolean", default: false, scopes: ["global", "project"] }, { id: "n", label: "N", type: "boolean", default: false, scopes: ["global"] }] },
    { id: "b", title: "B", rows: [{ id: "m", label: "M", type: "boolean", default: false, scopes: ["global"] }] },
    { id: "c", title: "C", rows: [{ id: "free", label: "Free", type: "boolean", default: false }] },
  ] };
  expect(sectionsInScope(two, "global").map(entry => entry.rows.map(row => row.id))).toEqual([["q", "n"], ["m"], ["free"]]);
  expect(sectionsInScope(two, "project").map(entry => [entry.section.id, entry.rows.map(row => row.id)])).toEqual([["a", ["q"]], ["c", ["free"]]]);
});

test("the page says when changes apply from the rows' own reload levels, naming rows or sections", () => {
  const rows = (...levels: (string | undefined)[]) => levels.map((reload, index) => ({ id: `r${index}`, label: `Row ${index}`, type: "boolean", default: false, reload }));
  const page = (...sections: object[][]) => ({ version: 1, extension: { id: "x", title: "X" }, sections: sections.map((section, index) => ({ id: `s${index}`, title: `Section ${index}`, rows: section })) });
  expect(reloadSummary(page(rows("live", undefined)), "global")).toBe("Changes apply as you edit.");
  expect(reloadSummary(page(rows("live", "reload")), "global")).toBe("Changes apply as you edit, except Row 1 after you reload Pi (/reload).");
  expect(reloadSummary(page(rows("reload", "reload")), "global")).toBe("Changes apply after you reload Pi (/reload).");
  expect(reloadSummary(page(rows("restart")), "global")).toBe("Changes apply after you restart Pi.");
  expect(reloadSummary(page(rows("live", "reload", "reload", "reload", "reload", "restart"), rows("live")), "global"))
    .toBe("Changes apply as you edit, except Section 0 after you restart Pi.");
  expect(reloadSummary(page(rows("live", "reload", "reload", "reload", "reload"), rows("live", "restart")), "global"))
    .toBe("Changes apply as you edit, except Section 0 after you reload Pi (/reload); Row 1 after you restart Pi.");
  // A row the scope does not offer does not count in it.
  const scoped = page([{ id: "g", label: "G", type: "boolean", default: false, reload: "reload", scopes: ["global"] }, { id: "p", label: "P", type: "boolean", default: false, scopes: ["global", "project"] }]);
  expect(reloadSummary(scoped, "project")).toBe("Changes apply as you edit.");
  expect(reloadSummary(scoped, "global")).toBe("Changes apply as you edit, except G after you reload Pi (/reload).");
});

test("a row's note comes from the read values as plain text and is empty otherwise", async () => {
  const { fake, model } = rig();
  fake.state.stores.global.values.flag = { value: false, origin: "global", overridden: true, note: "Effective: off. Disabled in Global." } as any;
  fake.state.stores.global.values.size = { value: 3, origin: "default", overridden: false, note: "   " } as any;
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  expect(model.rowState(page, schema.sections[0].rows[0]).note).toBe("Effective: off. Disabled in Global.");
  expect(model.rowState(page, schema.sections[0].rows[1]).note).toBeNull();
  expect(model.rowState(page, schema.sections[0].rows[2]).note).toBeNull();
});

test("a refused list keeps what was typed with the reason and the item until it is edited, and a save clears it", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const keys = schema.sections[0].rows[2];
  fake.state.fail = { code: "INVALID_VALUE", message: "That shortcut is already used by Confirm.", details: { rowId: "keys", index: 1 } };
  await model.set(page, "keys", ["tab", "enter"]);
  const refused = model.rowState(page, keys);
  expect(refused.error).toBe("Item 2: That shortcut is already used by Confirm.");
  expect(refused.draft).toEqual({ value: ["tab", "enter"] });
  expect(refused.value).toEqual(["tab"]); // what is saved is unchanged
  expect(refused.overridden).toBe(false);
  // Refreshing the page does not drop the draft.
  await model.load("demo");
  expect(model.rowState(page, keys).draft).toEqual({ value: ["tab", "enter"] });
  // Editing it (or Escape) drops draft and error together.
  model.discardDraft(page, "keys");
  expect(model.rowState(page, keys)).toMatchObject({ error: null, draft: undefined, value: ["tab"] });
  // A later save that the service accepts leaves no draft behind.
  fake.state.fail = null;
  await model.set(page, "keys", ["tab", "x"]);
  expect(model.rowState(page, keys)).toMatchObject({ value: ["tab", "x"], draft: undefined, error: null, overridden: true });
});

test("a refused value of a number or text row is kept the same way, and a refused scope's value does not follow into another", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const size = schema.sections[0].rows[1];
  fake.state.fail = { code: "WRITE_FAILED", retryable: true };
  await model.set(page, "size", 8);
  expect(model.rowState(page, size)).toMatchObject({ value: 3, draft: { value: 8 } });
  expect(model.rowState(page, size).error).toBe(errorText({ code: "WRITE_FAILED" }));
  model.setScope(page, "project");
  model.setScope(page, "global");
  expect(model.rowState(page, size)).toMatchObject({ draft: undefined, error: null });
});

test("an error about the store goes with the next read that works; the error of a refused value stays until it is edited", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const size = schema.sections[0].rows[1];
  const keys = schema.sections[0].rows[2];
  fake.state.fail = { code: "WRITE_FAILED", retryable: true };
  await model.set(page, "size", 8);
  fake.state.fail = { code: "INVALID_VALUE", message: "Not allowed.", details: { index: 0 } };
  await model.set(page, "keys", ["x"]);
  expect(model.rowState(page, size)).toMatchObject({ error: errorText({ code: "WRITE_FAILED" }), draft: { value: 8 } });
  await model.load("demo"); // Reload: the stores read fine
  expect(model.rowState(page, size)).toMatchObject({ error: null, draft: undefined });
  expect(model.rowState(page, keys)).toMatchObject({ error: "Item 1: Not allowed.", draft: { value: ["x"] } });
});

test("a write in one scope reads the other scopes again, so their effective values follow it", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const flag = schema.sections[0].rows[0];
  model.setScope(page, "project");
  expect(model.rowState(page, flag).value).toBe(false);
  model.setScope(page, "global");
  fake.state.stores.project.values.flag = { value: true, origin: "global", overridden: false } as any; // what the project now inherits
  await model.set(page, "size", 5);
  model.setScope(page, "project");
  expect(model.rowState(page, flag)).toMatchObject({ value: true, overridden: false });
  expect(fake.state.seen.filter(request => request.op === "settings.read" && request.params.scope === "project").length).toBeGreaterThan(1);
});

test("what a write still needs is told by row, and a write that needs nothing ends the wait", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  expect(model.reloadNotice(page)).toBeNull();
  fake.state.reload = "reload";
  await model.set(page, "keys", ["a"]);
  expect(model.reloadNotice(page)).toBe("Reload Pi (/reload) to apply: Keys.");
  fake.state.reload = "restart";
  await model.set(page, "flag", true);
  expect(model.reloadNotice(page)).toBe("Restart Pi to apply: Flag. Reload Pi (/reload) to apply: Keys.");
  fake.state.reload = "live"; // the adapter says this write put the row back to what the running Pi has
  await model.set(page, "keys", ["tab"]);
  expect(model.reloadNotice(page)).toBe("Restart Pi to apply: Flag.");
});

test("the Pi's session reaches the target from its label, only as absolute paths", () => {
  const located = (extra: object) => locateTarget({ address: "t1", state: "live", pid: 4242, labels: { "pierdr.target": label(extra) } }) as any;
  expect(located({ sessionFile: "/home/u/.pi/agent/sessions/a.jsonl", sessionLeaf: "leaf1" }).target)
    .toMatchObject({ sessionFile: "/home/u/.pi/agent/sessions/a.jsonl", sessionLeaf: "leaf1" });
  expect(located({ sessionFile: "/s.jsonl" }).target).toMatchObject({ sessionFile: "/s.jsonl" });
  expect("sessionLeaf" in located({ sessionFile: "/s.jsonl" }).target).toBe(false);
  expect("sessionFile" in located({ sessionFile: "relative.jsonl", sessionLeaf: "leaf1" }).target).toBe(false);
  expect("sessionLeaf" in located({ sessionFile: "relative.jsonl", sessionLeaf: "leaf1" }).target).toBe(false);
  expect("sessionFile" in located({}).target).toBe(false);
  // The picker's request carries it to the host.
  const [entry] = candidates({ terminals: [{ address: "t1", state: "live", pid: 4242, labels: { "pierdr.target": label({ sessionFile: "/s.jsonl", sessionLeaf: "l" }) } }] });
  expect(entry.request).toMatchObject({ sessionFile: "/s.jsonl", sessionLeaf: "l", pi: { pid: 4242 } });
});

test("the focused Pi can report a native Windows project folder", () => {
  const agentDir = String.raw`C:\Users\fixture\.pi\agent`;
  const cwd = String.raw`D:\Work Trees\example`;
  const terminal = { address: "windows/t4", state: "live", pid: 4242, labels: { "pierdr.target": label({ agentDir, cwd }) } };
  const result = locateTarget(terminal);
  expect(result).toMatchObject({ kind: "pi", machine: "windows", target: { agentDir, projectRoot: cwd } });
  expect(candidates({ terminals: [terminal] })[0].folder).toBe(cwd);
  expect(locateTarget({ ...terminal, labels: { "pierdr.target": label({ agentDir: "C:relative" }) } }).kind).toBe("none");
});

test("the service's problems stay on the model for the page list, beside the extensions that work", async () => {
  const { fake, model } = rig();
  fake.state.problems = [{ package: "broken-notes", code: "ADAPTER_INCOMPATIBLE", message: "broken-notes needs a newer settings service. Update Pierdr on this machine." }];
  await model.select(choice);
  expect(model.phase).toBe("ready");
  expect(model.extensions.map((extension: any) => extension.id)).toEqual(["demo"]);
  expect(model.problems).toEqual(fake.state.problems);
});
test("a page with no store refuses to write, plainly, and its rows are locked and unread", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  const row = schema.sections[0].rows[0];
  delete page.stores.global; // the read never worked in this scope
  expect(model.locked(page)).toMatchObject({ kind: "unreadable" });
  expect(model.rowState(page, row)).toMatchObject({ locked: true, unreadable: true });
  const before = fake.state.seen.length;
  await model.set(page, "flag", true);
  expect(fake.state.seen.length).toBe(before); // nothing was sent
  expect(page.rowErrors.flag).toContain("Nothing can be changed");
  expect(page.rowErrors.flag).not.toContain("revision");
});

test("a project that is not trusted is read-only: values shown, writes refused before the service", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  model.resolved.projectWritable = false;
  await model.load("demo");
  const page = model.page("demo");
  const row = schema.sections[0].rows[0];
  expect(model.locked(page)).toBeNull(); // global is still writable
  model.setScope(page, "project");
  expect(model.locked(page)).toMatchObject({ kind: "untrusted" });
  expect(model.rowState(page, row)).toMatchObject({ locked: true, unreadable: false, value: false });
  const before = fake.state.seen.length;
  await model.set(page, "flag", true);
  await model.resetRow(page, "flag");
  expect(fake.state.seen.length).toBe(before);
  expect(page.rowErrors.flag).toContain("cannot be changed here");
  model.setScope(page, "global");
  expect(model.locked(page)).toBeNull();
});
test("an extension icon is one of the fixed set; anything else is the plain package icon", () => {
  for (const name of ["package", "layers", "keyboard", "palette", "bell", "shield", "server", "integrations"]) expect(extensionIcon(name)).toBe(name);
  for (const name of [undefined, "", "rocket", "../bell", 3]) expect(extensionIcon(name as any)).toBe("package");
});

test("an extension the service no longer knows leaves the list, with a plain sentence and no technical text", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo");
  expect(errorText({ code: "EXTENSION_NOT_FOUND", message: "No installed extension with that id publishes settings for this target." }))
    .toBe("This extension is not installed or enabled for this Pi any more.");
  // A write the service refuses with EXTENSION_NOT_FOUND shows no row error: the extension leaves the list instead.
  fake.state.fail = { code: "EXTENSION_NOT_FOUND", message: "No installed extension with that id publishes settings for this target." };
  await model.set(page, "flag", true);
  expect(page.rowErrors.flag).toBeUndefined();
  expect(model.extensions.map((extension: any) => extension.id)).toEqual([]);
  expect(model.page("demo")).toBeUndefined();
});

test("listing again shows a package that was installed or broke since Settings opened, and is quiet when nothing changed", async () => {
  const { fake, model, notified } = rig();
  await model.select(choice);
  expect(model.problems).toEqual([]);
  const before = notified();
  await model.relist();
  expect(notified()).toBe(before); // nothing changed: no repaint
  fake.state.problems = [{ package: "late-broken", code: "ADAPTER_INCOMPATIBLE", message: "late-broken needs a newer settings service. Update Pierdr on this machine." }];
  fake.state.extensions = [{ id: "demo", title: "Demo", icon: "bell", scopes: ["global", "project"], enabled: true }];
  await model.relist();
  expect(model.problems.map((problem: any) => problem.package)).toEqual(["late-broken"]);
  expect(model.extensions[0]).toMatchObject({ id: "demo", icon: "bell" });
  expect(notified()).toBeGreaterThan(before);
});

test("an adapter without declared project stores is readable but has no project writes", async () => {
  const { fake, model } = rig();
  fake.state.ops = ["settings.resetPage"];
  fake.state.extensions = [{ id: "demo", title: "Demo", enabled: true, projectWritable: false }];
  fake.state.stores.project.values.flag = { value: true, overridden: true, origin: "project" };
  await model.select(choice);
  await model.load("demo");
  const page = model.page("demo")!;
  model.setScope(page, "project");

  expect(model.locked(page)).toMatchObject({ kind: "project-read-only", body: expect.stringContaining("does not declare") });
  expect(model.rowState(page, schema.sections[0].rows[0])).toMatchObject({ value: true, overridden: true, origin: "project" });
  expect(model.resettableRows(page)).toEqual([]);
  const before = fake.state.seen.length;
  await model.set(page, "flag", false);
  await model.resetRow(page, "flag");
  await model.resetSection(page, "main");
  await model.resetPage(page);
  expect(fake.state.seen).toHaveLength(before);

  model.setScope(page, "global");
  expect(model.locked(page)).toBeNull();
  await model.set(page, "flag", true);
  expect(fake.state.seen.slice(before)).toContainEqual(expect.objectContaining({
    op: "settings.set", params: expect.objectContaining({ scope: "global", rowId: "flag", value: true }),
  }));
});

test("project removal describes only the overrides the host can clean up", () => {
  expect(projectRemovalSummary({ overrideCount: 0, cleanupPartial: false })).toBe("This project has no overridden settings.");
  expect(projectRemovalSummary({ overrideCount: 1, cleanupPartial: false })).toBe("Its 1 overridden setting will be deleted.");
  for (const cleanupPartial of [true, undefined]) {
    expect(projectRemovalSummary({ overrideCount: 0, cleanupPartial })).toBe(
      "No overrides were found for extensions the settings service can clean up. Settings from disabled or unavailable extensions may stay on disk.",
    );
    expect(projectRemovalSummary({ overrideCount: 2, cleanupPartial })).toBe(
      "2 overridden settings will be deleted. Settings from disabled or unavailable extensions may stay on disk.",
    );
  }
  expect(projectRemovalSummary({ overrideCount: null, error: "The store links outside the project." })).toBe("The store links outside the project.");
});

test("the unavailable Pi extensions group has no placeholder extension page", async () => {
  const { fake, model } = rig();
  await model.select(choice);
  expect(piNavGroups(model)[0].entries.map(entry => entry.id)).toEqual(["pi:demo"]);
  fake.exit({ code: null, error: "connection lost" });
  expect(model.phase).toBe("failed");
  expect(piNavGroups(model)).toEqual([
    { entries: [{ id: "pi", title: "Pi extensions", icon: "package", status: "Unavailable" }] },
  ]);
});

test("the navigation has a Pi extensions heading only when something is under it", async () => {
  const { fake, model } = rig();
  expect(piNavGroups(model)).toEqual([{ entries: [{ id: "pi", title: "Pi extensions", icon: "package" }] }]);
  fake.state.extensions = [];
  const connecting = model.select(choice);
  expect(piNavGroups(model)).toEqual([{ heading: "Pi extensions", entries: [{ id: "pi", title: "Connecting…", icon: "package" }] }]);
  await connecting;
  expect(model.phase).toBe("ready");
  expect(piNavGroups(model)).toEqual([]); // a Pi whose packages publish no settings: no bare heading
  fake.state.problems = [{ package: "broken-notes", code: "ADAPTER_INCOMPATIBLE", message: "broken-notes needs a newer settings service." }];
  await model.relist();
  const [group] = piNavGroups(model);
  expect(group).toHaveProperty("heading", "Pi extensions");
  expect(group.entries).toEqual([{ id: "pi-problem:broken-notes", title: "broken-notes", icon: "package", disabled: true, hint: "broken-notes needs a newer settings service." }]);
  fake.state.extensions = [{ id: "demo", title: "Demo", icon: "shield", scopes: ["global"], enabled: true }];
  await model.relist();
  expect(piNavGroups(model)[0].entries[0]).toEqual({ id: "pi:demo", title: "Demo", icon: "shield" });
});
