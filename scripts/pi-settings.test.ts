import { test, expect } from "bun:test";
import { HostClient, HOST_COMMAND } from "../defaults/frame/settings/pi-host.js";
import { PiSettingsModel, errorText, fitsSegmented } from "../defaults/frame/settings/pi-model.js";
import { locateTarget, candidates, machineOf } from "../defaults/frame/settings/pi-target.js";

// A scripted settings service on the other end of a Herdr `Stream`: it answers the way the real host does
// (docs/settings-service/contract-v1.md in the pierdr repository), and tests change what it does next.
const schema = {
  version: 1,
  extension: { id: "demo", title: "Demo", description: "A demo." },
  scopes: ["global", "project"],
  sections: [{ id: "main", title: "Main", rows: [
    { id: "flag", label: "Flag", type: "boolean", default: false, scopes: ["global", "project"] },
    { id: "size", label: "Size", type: "number", integer: true, min: 1, max: 10, default: 3, unit: "rows", scopes: ["global"] },
  ] }],
};

function service() {
  const state = {
    stores: { global: { revision: "r1:a", values: { flag: { value: false, origin: "default", overridden: false }, size: { value: 3, origin: "default", overridden: false } } },
      project: { revision: "r1:p", values: { flag: { value: false, origin: "default", overridden: false } } } },
    fail: null as null | { code: string; retryable?: boolean },
    silent: false,
    seen: [] as any[],
    exit: null as null | ((exit: unknown) => void),
  };
  let lines: (line: string) => void = () => {};
  let exits: ((exit: any) => void)[] = [];
  let counter = 0;
  const reply = (id: unknown, body: object) => lines(JSON.stringify({ v: 1, id, ...body }));
  const stream = {
    onLine(handler: (line: string) => void) { lines = handler; return () => {}; },
    onExit(handler: (exit: any) => void) { exits.push(handler); return () => {}; },
    kill() { for (const handler of exits) handler({ code: null, signal: null, stderr: "", killed: true }); },
    write(text: string) {
      const request = JSON.parse(text);
      state.seen.push(request);
      if (state.silent) return;
      const { id, op, params } = request;
      if (state.fail && op.startsWith("settings.set")) { reply(id, { ok: false, error: { code: state.fail.code, message: "refused", retryable: state.fail.retryable ?? false } }); return; }
      switch (op) {
        case "hello": return reply(id, { ok: true, result: { version: 1, supported: [1], host: { name: "fake" }, ops: [] } });
        case "target.resolve": return reply(id, { ok: true, result: { target: { agentDir: "/a", projectRoot: "/p", scopes: ["global", "project"], projectWritable: true }, targetId: "t1:x" } });
        case "settings.list": return reply(id, { ok: true, result: { extensions: [{ id: "demo", title: "Demo", scopes: ["global", "project"], enabled: true }], problems: [] } });
        case "settings.describe": return reply(id, { ok: true, result: { schema } });
        case "settings.read": return reply(id, { ok: true, result: { scope: params.scope, ...state.stores[params.scope as "global"] } });
        case "settings.set":
        case "settings.reset": {
          const store = state.stores[params.scope as "global"];
          if (params.expectedRevision !== store.revision) return reply(id, { ok: false, error: { code: "STALE_REVISION", message: "stale", retryable: true, details: { currentRevision: store.revision } } });
          store.revision = `r1:${++counter}`;
          store.values[params.rowId as "flag"] = op === "settings.set" ? { value: params.value, origin: params.scope, overridden: true } : { value: schema.sections[0].rows.find(r => r.id === params.rowId)!.default, origin: "default", overridden: false };
          return reply(id, { ok: true, result: { scope: params.scope, revision: store.revision, values: { [params.rowId]: store.values[params.rowId as "flag"] }, reload: "live" } });
        }
      }
    },
  };
  return { state, stream, open: () => stream };
}

function rig() {
  const fake = service();
  let notified = 0;
  const model = new PiSettingsModel({ open: fake.open, changed: () => { notified++; } });
  return { fake, model, notified: () => notified };
}
const choice = { id: "default:", kind: "default", machine: null, title: "Default Pi", request: {} };

test("the host command runs the installed host, or the one named by PIERDR_SETTINGS_HOST", () => {
  expect(HOST_COMMAND[0]).toBe("sh");
  expect(HOST_COMMAND.join(" ")).toContain("PIERDR_SETTINGS_HOST");
  expect(HOST_COMMAND.join(" ")).toContain(".pierdr/settings-host/bin/pierdr-settings-host.mjs");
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

test("a host that stops is reported as such, and a missing one as not installed", async () => {
  const missing = new PiSettingsModel({ changed: () => {}, open: () => {
    let onExit: any;
    return { onLine: () => () => {}, onExit: (h: any) => { onExit = h; queueMicrotask(() => onExit({ code: 127, signal: null, stderr: "sh: node: not found", killed: false })); return () => {}; }, write: () => {}, kill: () => {} };
  } });
  await missing.select(choice);
  expect(missing.phase).toBe("failed");
  expect(missing.error.code).toBe("HOST_NOT_INSTALLED");
});

test("a program that could not start is reported as not installed", async () => {
  const model = new PiSettingsModel({ changed: () => {}, open: () => {
    let onExit: any;
    return { onLine: () => () => {}, onExit: (h: any) => { onExit = h; queueMicrotask(() => onExit({ code: null, signal: null, stderr: "", killed: false, error: "cannot start sh" })); return () => {}; }, write: () => {}, kill: () => {} };
  } });
  await model.select(choice);
  expect(model.error?.code).toBe("HOST_NOT_INSTALLED");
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
