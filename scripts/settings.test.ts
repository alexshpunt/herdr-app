import { test, expect } from "bun:test";
import { readFile } from "node:fs/promises";
import { herdrUi } from "./herdr-ui-fixture";
import { modelChoices, currentModelLabel } from "../defaults/frame/settings/models.js";
import * as fontModel from "../defaults/frame/settings/fonts-model.js";

// What a click in the Settings window writes to settings.json, without a window or a core.
const source = await readFile(new URL("../defaults/frame/settings/main.js", import.meta.url), "utf8");
const workflowSource = await readFile(new URL("../defaults/frame/settings/workflow.js", import.meta.url), "utf8");
const fontsSource = await readFile(new URL("../defaults/frame/settings/fonts-page.js", import.meta.url), "utf8");
const projectSource = await readFile(new URL("../defaults/frame/settings/pi-project-controls.js", import.meta.url), "utf8");
const keysSource = await readFile(new URL("../defaults/frame/settings/account-keys.js", import.meta.url), "utf8");
const welcomeSource = await readFile(new URL("../defaults/frame/welcome/main.js", import.meta.url), "utf8");
type SettingEdit = { path: string[]; value?: unknown };
const patchCalls: { raw: string | null; edits: SettingEdit[] }[] = [];
// settings.json as the mod sees it through readTextFile / writeTextFile.
const disk: {
  raw: string | null;
  writes: number;
  fail?: string;
  readFail?: string;
  race?: string;
  beforeWrite?: () => Promise<void>;
  toasts: any[];
} = { raw: null, writes: 0, toasts: [] };

function resetDisk(raw: string | null, { fail, readFail, race }: Pick<typeof disk, "fail" | "readFail" | "race"> = {}) {
  patchCalls.length = 0;
  Object.assign(disk, { raw, writes: 0, fail, readFail, race, beforeWrite: undefined, toasts: [] });
  shown.name = "example";
}

function delayNextWrite() {
  let signalStarted!: () => void;
  let release!: () => void;
  const started = new Promise<void>((resolve) => { signalStarted = resolve; });
  const released = new Promise<void>((resolve) => { release = resolve; });
  disk.beforeWrite = () => {
    disk.beforeWrite = undefined;
    signalStarted();
    return released;
  };
  return { started, release };
}
const shown = {
  name: "example",
  options: {
    zebra: { kind: "switch", label: "Zebra", default: false },
    apple: { kind: "switch", label: "Apple", default: true },
    mode: { kind: "choice", label: "Sidebar button", default: "rail", choices: [
      { value: "rail", label: "Rail" }, { value: "hide", label: "Hide" },
    ] },
  },
};
const element: any = new Proxy({}, {
  get: () => () => element,
});
type Rendered = {
  items: (Rendered | string)[];
  id?: string;
  click?: (event: unknown, cx: unknown) => void;
  key?: (event: { key: string; modifiers?: { control?: boolean; platform?: boolean; shift?: boolean } }, cx: unknown) => void;
  outside?: (event: unknown, cx: unknown) => void;
  input?: TestInput;
  tooltipText?: string;
  typeStyle?: Record<string, string | number>;
};

function recordElement(input?: TestInput) {
  const node: Rendered = { items: [], input, tooltipText: undefined };
  const proxy: any = new Proxy(node, {
    get(target, method) {
      if (method in target || method === "id" || method === "click") {
        if (method === "id" && !target.id) return (id: string) => { target.id = id; return proxy; };
        return Reflect.get(target, method);
      }
      if (method === "child" || method === "content") return (item: Rendered | string) => { node.items.push(item); return proxy; };
      if (method === "children") return (items: Rendered[]) => { node.items.push(...items); return proxy; };
      if (method === "when") return (yes: boolean, build: (el: Rendered) => void) => { if (yes) build(proxy); return proxy; };
      if (method === "on_click") return (action: Rendered["click"]) => { node.click = action; return proxy; };
      if (method === "on_key_down") return (action: Rendered["key"]) => { node.key = action; return proxy; };
      if (method === "on_mouse_down_out") return (action: Rendered["outside"]) => { node.outside = action; return proxy; };
      if (method === "tooltip") return (message: string) => { node.tooltipText = message; return proxy; };
      if (["font_family", "font_weight", "text_size", "line_height"].includes(String(method))) {
        return (value: string | number) => { (node.typeStyle ??= {})[String(method)] = value; return proxy; };
      }
      return () => proxy;
    },
  });
  return proxy;
}

function* renderedItems(node: Rendered | string): Iterable<Rendered | string> {
  yield node;
  if (typeof node !== "string") for (const child of node.items) yield* renderedItems(child);
}

function control(tree: Rendered | string, id: string) {
  return Array.from(renderedItems(tree)).find((item): item is Rendered => typeof item !== "string" && item.id === id);
}

function activeLayout(tree: Rendered, name: string) {
  const tile = `st-l-${name}`;
  const section = tree.items.find((item) => control(item, tile));
  expect(section).toBeDefined();
  return section!;
}

let record = false;
let platform = "linux";
let wslList: { code: number; stdout: string; stderr: string } | Error;
const commands: string[] = [];
let otherLayouts: Record<string, { title?: string }> = {};
type InputEvent = "focus" | "blur" | "submit" | "change";
class TestInput {
  focused = false;
  text = "";
  selection = { start: 0, end: 0 };
  handlers: Partial<Record<InputEvent, (event: unknown, cx: unknown) => void>> = {};
  on(event: InputEvent, handler: (event: unknown, cx: unknown) => void) { this.handlers[event] = handler; }
  emit(event: InputEvent, cx: unknown) { this.handlers[event]?.(null, cx); }
  set_value(text: string) { this.text = text; }
  value() { return this.text; }
  set_selected_range(range: typeof this.selection) { this.selection = range; }
  focus() { this.focused = true; }
}

class TestTextarea extends TestInput {
  rows: [number, number] | undefined;
  set_auto_grow(min: number, max: number) { this.rows = [min, max]; }
}
const makeElement = () => record ? recordElement() : element;
const numericDefaults = {
  zoom: 1, font_size: 12, font_weight: 500, font_family: "JetBrains Mono",
  ui_font_size_pt: 10.5, ui_font_family: "Geist",
  font_weight_bold: 700,
  font_defaults: { terminalFamily: "JetBrains Mono", interfaceFamily: "Geist", terminalWeight: 500 },
  terminal_line_height: 1, terminal_cell_width: 1, terminal_scroll_speed: 1,
};
let sleepSeconds = 120;
const sleepCalls: { on?: string; sleep_after?: number }[] = [];
let unavailable: Record<string, unknown> = {};
const values: Record<string, any> = {
  ...herdrUi,
  View: class {},
  div: makeElement,
  h_flex: makeElement,
  v_flex: makeElement,
  svg: makeElement,
  Popup: { new: (_id: string, trigger: Rendered) => makeElement().child(trigger) },
  InputState: { new: () => new TestInput() },
  Input: { new: (state: TestInput) => record ? recordElement(state) : element },
  TextareaState: { new: () => new TestTextarea() },
  Textarea: { new: (state: TestTextarea) => record ? recordElement(state) : element },
  spaces: () => [],
  machines: () => [],
  Scrollbar: { vertical: makeElement },
  ScrollHandle: { new: () => ({ scroll_to_item: (_index: number) => {} }) },
  props: () => ({}),
  theme: () => ({}),
  settings: () => numericDefaults,
  sleepSettings: async (options: { on?: string; sleep_after?: number }) => {
    sleepCalls.push(options);
    if (options.sleep_after !== undefined) sleepSeconds = options.sleep_after;
    return { sleep_after: sleepSeconds };
  },
  window: () => ({ platform }),
  updates: () => ({ app: {}, core: { version: "0.1.22" } }),
  hc: async () => ({ code: 0, stdout: '{"machines":[]}', stderr: "" }),
  exec: async () => {
    if (wslList instanceof Error) throw wslList;
    return wslList;
  },
  layout: () => otherLayouts[shown.name] ?? shown,
  layouts: () => ["example", ...Object.keys(otherLayouts)],
  run: (cmd: string, args: { name: string }) => {
    commands.push(cmd);
    if (cmd === "layout.switch") shown.name = args.name;
  },
  layoutOptions: () => ({}),
  unavailableLayoutOptions: () => unavailable,
  shared: () => shown.name,
  appHome: () => "/home",
  notify: (n: any) => { disk.toasts.push(n); },
  readTextFile: async () => {
    if (disk.readFail) throw new Error(disk.readFail);
    return disk.raw;
  },
  // Check frame requests and CAS here. Rust tests verify the real raw patch output.
  _patchSettingsText: (raw: string | null, patch: string) => {
    const edits: SettingEdit[] = JSON.parse(patch);
    patchCalls.push({ raw, edits });
    const parsed = JSON.parse(raw || "{}");
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error("Expected a settings object");
    }
    for (const { path, value } of edits) {
      const field = path.at(-1)!;
      const parent = path.slice(0, -1).reduce((object, key) => object[key], parsed);
      if (value === undefined) delete parent[field];
      else parent[field] = value;
    }
    return JSON.stringify(parsed);
  },
  writeTextFile: async (_path: string, text: string, expected: string | null) => {
    disk.writes++;
    if (disk.beforeWrite) await disk.beforeWrite();
    if (disk.fail) throw new Error(disk.fail);
    if (disk.race !== undefined) {
      disk.raw = disk.race;
      disk.race = undefined;
    }
    if (expected !== disk.raw) throw new Error("changed since read");
    disk.raw = text;
  },
};
function loadWithStubs(source: string, exportedClass: string, bindings: Record<string, unknown> = {}) {
  const names = [...source.matchAll(/^import \{([^}]*)\}/gm)].flatMap(m => m[1].split(",").map(n => n.trim()).filter(Boolean));
  const namespaces = [...source.matchAll(/^import \* as (\w+) from "herdr";$/gm)].map(m => m[1]);
  const args = names.map(name => bindings[name] ?? values[name] ?? (() => undefined));
  const body = source.replace(/^import \{[^}]*\} from "[^"]+";\n/gm, "").replace(/^import \* as \w+ from "herdr";\n/gm, "").replace(exportedClass, "return class");
  return new Function(...names, ...namespaces, body)(...args, ...namespaces.map(name => bindings[name] ?? values));
}

const WorkflowSettings = loadWithStubs(workflowSource, "export class", { modelChoices, currentModelLabel });
// The schema-drawn pages (Pi extensions, mod pages) have their own tests; here they are inert stand-ins.
class InertPage {
  chrome = { title: makeElement, overlay: () => null, keyDown: () => false };
  start() {}
  navGroups() { return []; }
  owns() { return false; }
  tick() {}
  close() {}
}
const FontsPage = loadWithStubs(fontsSource, "export class", { ...fontModel, fontsPreview: makeElement });
const Settings = loadWithStubs(source, "export default class", {
  WorkflowSettings,
  FontsPage,
  SchemaControls: InertPage,
  PiExtensionsSettings: InertPage,
  ModSettings: InertPage,
  AccountSettings: InertPage,
  isPiSection: () => false,
  isModSection: () => false,
  isAccountSection: () => false,
  hasAccountPages: () => false,
});

function settled(invoke: (cx: unknown) => void) {
  return new Promise<void>((done) => {
    invoke({ notify() {}, spawn: (task: (cx: unknown) => Promise<void>) => task({ notify: done }) });
  });
}

async function change(raw: string | null, edit: (q: Record<string, any>) => void, fail?: string, readFail?: string) {
  resetDisk(raw, { fail, readFail });
  const view = new Settings();
  await settled((cx) => view.change(edit, cx));
  return { view, toasts: disk.toasts };
}

test("unavailable positions keep their row, explain why, and cannot be clicked", () => {
  record = true;
  unavailable = {
    zebra: { blocked: { off: ["usage"] }, active: "on" },
    mode: { blocked: { hide: ["panel"] }, active: "rail" },
  };
  try {
    const view = new Settings();
    const tree = view.layoutOptionRows({});
    const strings = [...renderedItems(tree)].filter((item) => typeof item === "string");
    expect(strings).toContain("Zebra");
    expect(strings).toContain("Requires mod: usage.");
    expect(strings).toContain("Requires mod: panel.");
    expect(control(tree, "st-opt-zebra-0")).toBeDefined();
    expect(control(tree, "st-opt-zebra-0")?.click).toBeUndefined();
    expect(control(tree, "st-opt-zebra-1")?.click).toBeFunction();
    expect(control(tree, "st-opt-mode-0")?.click).toBeFunction();
    expect(control(tree, "st-opt-mode-1")?.click).toBeUndefined();
  } finally {
    record = false;
    unavailable = {};
  }
});

test("a change writes settings.json, keeping what else it holds", async () => {
  const { view, toasts } = await change('{"font_size": 15}', (q) => { q.wsl = "Ubuntu"; });
  expect(JSON.parse(disk.raw!)).toEqual({ font_size: 15, wsl: "Ubuntu" });
  expect(view.person).toEqual({ font_size: 15, wsl: "Ubuntu" });
  expect(toasts).toEqual([]);
});

test("a save sends only its edit and uses the latest exact snapshot on retry", async () => {
  const initial = '{"font_size":9e0,"keep":{"number":1.0,"name":"\\u0061"}}';
  const latest = initial.replace('1.0', '1.000000000001000000');
  resetDisk(initial, { race: latest });
  const view = new Settings();
  await settled(cx => view.change((p: Record<string, unknown>) => { p.wsl = "Ubuntu"; }, cx));
  expect(disk.writes).toBe(2);
  expect(patchCalls).toEqual([initial, latest].map(raw => ({
    raw, edits: [{ path: ["wsl"], value: "Ubuntu" }],
  })));
  expect(JSON.parse(disk.raw!).wsl).toBe("Ubuntu");
});

test("Settings deletes the intended key, not its neighbors", async () => {
  const raw = '{"ui_font_size":10,"unknown":9007199254740993}';
  const { toasts } = await change(raw, p => { delete p.ui_font_size; });
  expect(patchCalls).toEqual([{ raw, edits: [{ path: ["ui_font_size"] }] }]);
  expect(JSON.parse(disk.raw!)).not.toHaveProperty("ui_font_size");
  expect(toasts).toEqual([]);
});

test("a no-op retains the whole settings file, even with noncanonical values", async () => {
  const raw = '{ "zoom": 1.0, "nested": [9007199254740993, {"a":"\\u0061"}] }';
  await change(raw, p => { p.zoom = 1; });
  expect(patchCalls).toEqual([]);
  expect(disk.writes).toBe(0);
  expect(disk.raw).toBe(raw);
});

test("Welcome patches only appearance, including on retry and reset", async () => {
  const Welcome = loadWithStubs(welcomeSource, "export default class");
  const raw = '{"theme":"\\u0070aper","zoom":1e0}';
  const latest = '{"theme":"\\u0070aper","zoom":1.0}';
  resetDisk(raw, { race: latest });
  const view = new Welcome();
  await settled(cx => view.setAppearance("dark", cx));
  expect(patchCalls).toEqual([raw, latest].map(raw => ({
    raw, edits: [{ path: ["appearance"], value: "dark" }],
  })));
  expect(JSON.parse(disk.raw!).appearance).toBe("dark");
  const before = disk.raw;
  await settled(cx => view.setAppearance(null, cx));
  expect(patchCalls.at(-1)).toEqual({ raw: before, edits: [{ path: ["appearance"] }] });
  expect(JSON.parse(disk.raw!)).not.toHaveProperty("appearance");
});

test("new frames do not write settings on a host without the private patch binding", async () => {
  const { _patchSettingsText, ...legacyHost } = values;
  const LegacySettings = loadWithStubs(source, "export default class", { herdr: legacyHost });
  const LegacyWelcome = loadWithStubs(welcomeSource, "export default class", { herdr: legacyHost });
  const raw = '{"zoom":1e0,"appearance":"dark"}';
  resetDisk(raw);
  const settings = new LegacySettings();
  await settled(cx => settings.change((p: Record<string, unknown>) => { p.appearance = "light"; }, cx));
  expect(disk.writes).toBe(0);
  expect(disk.toasts).toHaveLength(1);
  expect(disk.toasts[0].level).toBe("error");

  const welcome = new LegacyWelcome();
  welcome.appearance = "dark";
  const tasks: Promise<void>[] = [];
  const cx = { notify() {}, spawn: (task: (cx: unknown) => Promise<void>) => tasks.push(task(cx)) };
  welcome.setAppearance("light", cx);
  await Promise.all(tasks);
  expect(disk.writes).toBe(0);
  expect(disk.raw).toBe(raw);
  expect(welcome.appearance).toBe("dark");
});

type Choice = (value: string, cx: unknown) => void;

function captureChoice(view: InstanceType<typeof Settings>, render: () => void) {
  let choose!: Choice;
  view.layoutOptionPicker = (_t: unknown, _id: string, _options: unknown, _selected: unknown, action: Choice) => {
    choose = action;
    return element;
  };
  render();
  return (value: string) => settled((cx) => choose(value, cx));
}

async function clickFirstOption(raw: string, race?: string, clicks = 1) {
  resetDisk(raw, { race });
  const view = new Settings();
  const labels: string[] = [];
  const actions: ((event: unknown, cx: unknown) => void)[] = [];
  view.row = (_t: unknown, label: string) => { labels.push(label); return element; };
  view.toggle = (_t: unknown, _id: string, _on: boolean, action: (event: unknown, cx: unknown) => void) => {
    actions.push(action);
    return element;
  };
  captureChoice(view, () => view.layoutOptionRows({}));
  expect(labels).toEqual(["Zebra", "Apple", "Sidebar button"]);
  await Promise.all(Array.from({ length: clicks }, () => settled((cx) => actions[0](null, cx))));
}

function layoutChoice(view: InstanceType<typeof Settings>) {
  view.row = () => element;
  view.toggle = () => element;
  return captureChoice(view, () => view.layoutOptionRows({}));
}

test("the Layout card follows a pick and brings its options with it", () => {
  resetDisk(null);
  otherLayouts = Object.fromEntries(Array.from({ length: 11 }, (_, i) => [
    `other-${i}`, { title: `Other ${i}` },
  ]));
  record = true;
  try {
    const view = new Settings();
    view.previews = {};
    view.layoutTitles = Object.fromEntries(Object.entries(otherLayouts).map(([name, { title }]) => [name, title]));
    const cx = { spawn() {}, notify() {} };
    const first = view.layoutPicker({}, cx);
    const firstActive = activeLayout(first, "example");
    expect(Array.from(renderedItems(firstActive))).toContain("Zebra");
    expect(control(firstActive, "st-opt-zebra")).toBeDefined();
    expect(control(firstActive, "st-l-other-0")).toBeUndefined();
    expect(Array.from(renderedItems(first))).toContain("11");
    const next = control(first, "st-l-other-0");
    expect(next).toBeDefined();
    next!.click!(null, cx);

    const second = view.layoutPicker({}, cx);
    const active = activeLayout(second, "other-0");
    expect(Array.from(renderedItems(active))).toContain("Other 0");
    expect(Array.from(renderedItems(active))).toContain("This layout has no options.");
    expect(control(second, "st-opt-zebra")).toBeUndefined();
    expect(control(active, "st-l-example")).toBeUndefined();
    expect(Array.from(renderedItems(second))).toContain("11");

    otherLayouts = { "other-0": otherLayouts["other-0"], "other-1": otherLayouts["other-1"] };
    const third = Array.from(renderedItems(view.layoutPicker({}, cx)));
    expect(third).toContain("2");
  } finally {
    record = false;
    otherLayouts = {};
  }
});

test("an option click can save when settings.json is empty", async () => {
  resetDisk("");
  await layoutChoice(new Settings())("hide");
  expect(JSON.parse(disk.raw!)).toEqual({ layouts: { example: { mode: "hide" } } });
  expect(disk.toasts).toEqual([]);
});

test("overlapping clicks keep the layout each control was rendered for", async () => {
  resetDisk('{"layouts":{"example":{"mode":"rail"},"other":{"mode":"hide"}},"keep":1}');
  const view = new Settings();
  const example = layoutChoice(view);
  const write = delayNextWrite();
  const pending = example("hide");
  await write.started;
  shown.name = "other";
  const other = layoutChoice(view);
  const second = other("rail");
  write.release();
  await Promise.all([pending, second]);
  expect(JSON.parse(disk.raw!)).toEqual({ layouts: { example: { mode: "hide" }, other: { mode: "rail" } }, keep: 1 });
  expect(disk.toasts).toEqual([]);
});

test("an option click retries a conflict and preserves unrelated choices", async () => {
  const raw = '{"layouts":{"example":{"retired":"keep"},"other":{"mode":"full"}},"outside":1}';
  const raced = '{"layouts":{"example":{"retired":"keep"},"other":{"mode":"full"}},"outside":2}';
  await clickFirstOption(raw, raced);
  expect(disk.writes).toBe(2);
  expect(patchCalls[1]).toEqual({ raw: raced, edits: [{ path: ["layouts", "example", "zebra"], value: true }] });
  expect(JSON.parse(disk.raw!)).toEqual({
    layouts: { example: { retired: "keep", zebra: true }, other: { mode: "full" } },
    outside: 2,
  });
  expect(disk.toasts).toEqual([]);
});

test("two switch clicks before reload flip the latest saved value twice", async () => {
  await clickFirstOption('{"layouts":{"example":{"zebra":"retired","keep":1}}}', undefined, 2);
  expect(JSON.parse(disk.raw!)).toEqual({ layouts: { example: { zebra: false, keep: 1 } } });
  expect(disk.writes).toBeGreaterThanOrEqual(2);
  expect(disk.toasts).toEqual([]);
});

test("an option click leaves malformed settings maps alone", async () => {
  for (const raw of ['{"layouts":[]}', '{"layouts":{"example":[]}}']) {
    await clickFirstOption(raw);
    expect(disk.raw).toBe(raw);
    expect(disk.writes).toBe(0);
    expect(disk.toasts[0].body).toContain("must be an object");
  }
});

test("a broken settings.json is never written over, and says so", async () => {
  for (const raw of ['{"font_size": 15, "theme": "x",}', "null", "[]", "42", "{broken"]) {
    const { toasts } = await change(raw, (q) => { q.wsl = "Ubuntu"; });
    expect(disk.writes).toBe(0);
    expect(toasts).toEqual([{ title: "settings.json has errors: fix it first", level: "error" }]);
  }
});

test("a write that keeps failing is reported, not dropped", async () => {
  const { view, toasts } = await change("{}", (q) => { q.wsl = "Ubuntu"; }, "disk full");
  expect(disk.writes).toBe(3);
  expect(toasts).toEqual([{ title: "Not saved to settings.json", body: "disk full", level: "error" }]);
  expect(view.person?.wsl).toBeUndefined();
});

test("a settings.json that can't be read, or an edit that throws, says why", async () => {
  const unread = await change("{}", (q) => { q.wsl = "Ubuntu"; }, undefined, "permission denied");
  expect(disk.writes).toBe(0);
  expect(unread.toasts).toEqual([{ title: "Cannot read settings.json", body: "permission denied", level: "error" }]);

  const thrown = await change("{}", () => { throw new Error("no such section"); });
  expect(disk.writes).toBe(0);
  expect(thrown.toasts).toEqual([{ title: "Cannot read settings.json", body: "no such section", level: "error" }]);
});

test("Settings surfaces distro list failures and recovers without losing the selected distro", async () => {
  resetDisk('{"wsl":"Ubuntu"}');
  const { view, cx, drain } = settingsEditor();
  await drain();
  view.wslDistros = [];
  platform = "windows";
  try {
    wslList = new Error("wsl.exe unavailable");
    await view.loadMachines(cx);
    expect(view.wslListError).toContain("Couldn't list WSL distros: Error: wsl.exe unavailable");
    expect(view.person.wsl).toBe("Ubuntu");
    wslList = { code: 1, stdout: "", stderr: "WSL is starting" };
    await view.loadMachines(cx);
    expect(view.wslListError).toContain("WSL is starting");
    wslList = { code: 0, stdout: "Ubuntu\r\n日本語\r\nubuntu\r\ndocker-desktop\r\n", stderr: "" };
    await view.loadMachines(cx);
    expect(view.wslListError).toBeNull();
    expect(view.wslDistros).toEqual(["Ubuntu", "日本語"]);
    await drain();
  } finally {
    platform = "linux";
  }
});

test("Settings WSL Restart runs app.restart without requesting an update", () => {
  const { view } = settingsEditor();
  view.person = { wsl: "Ubuntu" };
  view.wslDistros = ["Ubuntu"];
  view.machineList = [];
  commands.length = 0;
  record = true;
  platform = "windows";
  try {
    const restart = control(makeElement().children(view.machines({})), "st-wsl-restart");
    expect(restart?.click).toBeFunction();
    restart!.click!(null, {});
    expect(commands).toEqual(["app.restart"]);
  } finally {
    record = false;
    platform = "linux";
  }
});

test("Settings saves the chosen distro at once and keeps what else settings.json holds", async () => {
  resetDisk('{"font":"Geist","core":"/home/Name With Space/hc"}');
  const view = new Settings();
  view.handle = { focus() {} };
  await view.load();
  await settled((cx) => view.selectWsl("Ubuntu", cx));
  const expected = { font: "Geist", core: "/home/Name With Space/hc", wsl: "Ubuntu" };
  expect(view.person).toEqual(expected);
  expect(JSON.parse(disk.raw!)).toEqual(expected);
});

test("Settings saves Windows as no distro", async () => {
  resetDisk('{"font":"Geist","wsl":"Ubuntu"}');
  const view = new Settings();
  view.handle = { focus() {} };
  await view.load();
  await settled((cx) => view.selectWsl(null, cx));
  expect(view.person).toEqual({ font: "Geist" });
  expect(JSON.parse(disk.raw!)).toEqual({ font: "Geist" });
});

function settingsEditor() {
  const pending: Promise<void>[] = [];
  let focusChanges = 0;
  let focused: object | undefined;
  let closed = 0;
  const cx = {
    spawn(task: (cx: unknown) => Promise<void>) { pending.push(task(cx)); },
    notify() {},
    focus_handle: () => ({
      focus() { focusChanges++; focused = this; },
      is_focused() { return focused === this; },
    }),
    stop_propagation() {},
    async sleep() {},
    timer: { every() {}, after() {} },
  };
  const drain = async () => { while (pending.length) await pending.shift(); };
  const view = new Settings();
  view.init({}, cx);
  view.layoutPicker = makeElement;
  view.themePicker = makeElement;
  view.close = () => { closed++; };
  const render = (make = () => makeElement().children(view.look({}, cx))): Rendered => {
    record = true;
    try { return make(); }
    finally { record = false; }
  };
  function field(id: string, tree = render()) {
    const frame = control(tree, `st-${id}-value`);
    expect(frame).toBeDefined();
    const input = [...renderedItems(frame!)].find((item): item is Rendered => typeof item !== "string" && Boolean(item.input))?.input;
    expect(input).toBeDefined();
    return input!;
  }
  return { view, cx, drain, field, render, focusChanges: () => focusChanges, closed: () => closed };
}

test("the role editor saves exact prompt text, rejects blank active text, and keeps text in None", async () => {
  const ui = settingsEditor();
  const role = { id: "feature", name: "Features", model: "fixture/test", thinking: "off" };
  const writes: object[] = [];
  const ProfileEditor = loadWithStubs(workflowSource, "export class", {
    modelChoices, currentModelLabel,
    workflow: async (action: string, args: object, editor?: true) => {
      if (action === "models") return { models: [] };
      expect(editor).toBe(true);
      if (action === "set") writes.push(args);
      return { profiles: [{ ...role, ...args }] };
    },
  });
  const profile = new ProfileEditor(ui.view);
  profile.edit(role, ui.cx);
  await ui.drain();
  const render = (height = 620) => ui.render(() => makeElement().children(profile.render({}, true, height, ui.cx)));
  const field = [...renderedItems(control(render(), "wf-system-prompt")!)].find(item => typeof item !== "string" && item.input);
  const input = (field as Rendered).input as TestTextarea;
  await ui.drain();
  expect(input.rows?.[0]).toBe(16);
  expect(input.rows?.[1]).toBeGreaterThan(16);
  render(340);
  await ui.drain();
  expect(input.rows?.[0]).toBe(input.rows?.[1]);
  expect(input.rows?.[1]).toBeLessThan(16);
  const choose = (id: string) => {
    profile.picking = "systemPromptMode";
    profile.choose(profile.choices().find((item: { id: string }) => item.id === id), ui.cx);
  };
  const save = () => control(render(), "wf-save")!.click!(null, ui.cx);
  choose("append");
  input.set_value("\t\r\n\u0085\uFEFF");
  save();
  expect(input.focused).toBe(true);
  expect(control(render(), "wf-prompt-error")).toBeDefined();
  expect(writes).toEqual([]);

  const text = "  First line\n\tC:\\literal\\path • 雪\n  ";
  input.set_value(text);
  input.emit("change", ui.cx);
  expect(control(render(), "wf-prompt-error")).toBeUndefined();
  expect(writes).toEqual([]);
  save();
  await ui.drain();
  expect(writes).toEqual([{ profile: role.id, systemPromptMode: "append", systemPrompt: text }]);

  profile.edit({ ...role, systemPromptMode: "append", systemPrompt: text }, ui.cx);
  choose("none");
  expect(input.value()).toBe(text);
  save();
  await ui.drain();
  expect(writes[1]).toEqual({ profile: role.id, systemPromptMode: "none" });
});

function fontReply(preferences = {}) {
  return {
    preferences, typography: herdrUi.typography(), terminalCell: { widthDip: 9, heightDip: 20 },
    limits: { interfaceSize: [6, 16.5], terminalSize: [6, 72], textSize: [6, 24], terminalLine: [0.8, 2], textLine: [1, 2] },
  };
}

function fontsEditor(request: (action: any) => Promise<unknown>) {
  const ui = settingsEditor();
  const Page = loadWithStubs(fontsSource, "export class", {
    ...fontModel, fontsPreview: makeElement,
    fontSettings: (action: { action: string }) => action.action === "families"
      ? Promise.resolve({ monospace: ["Fixture Mono"], other: ["Fixture Serif"] })
      : request(action),
  });
  const page = ui.view.fontsPage = new Page(ui.view, ui.cx);
  const render = () => {
    const previous = globalThis.window;
    try {
      globalThis.window = { viewport_size: () => ({ width: 1280, height: 800 }) } as unknown as typeof window;
      return ui.render(() => page.render({}));
    } finally { globalThis.window = previous; }
  };
  const click = (id: string, tree = render()) => {
    const item = control(tree, `fonts-${id}`);
    expect(item?.click).toBeFunction();
    item!.click!(null, ui.cx);
  };
  const key = (key: string, modifiers = {}) => render().key!({ key, modifiers }, ui.cx);
  const open = async () => { click("entry", ui.render()); await ui.drain(); };
  return { ...ui, page, renderFonts: render, click, key, open };
}

for (const path of ["back", "close", "cancel", "escape"]) {
  test(`Fonts ${path} discards a dirty draft and returns focus to the same Look card`, async () => {
    const actions: string[] = [];
    const ui = fontsEditor(async request => { actions.push(request.action); return fontReply({}); });
    const scroll = ui.view.bodyScroll;
    await ui.open();
    expect(ui.page.handles.get("chat-header").is_focused()).toBe(true);
    expect(control(ui.renderFonts(), "fonts-apply")?.click).toBeUndefined();
    ui.click("chat-more-size");
    await ui.drain();
    expect(control(ui.renderFonts(), "fonts-apply")?.click).toBeFunction();
    if (path === "escape") ui.key("escape");
    else ui.click(path);
    await ui.drain();
    expect(ui.page.open).toBe(false);
    expect(ui.page.notice.text).toBe("Font changes discarded");
    expect(ui.page.handles.get("entry").is_focused()).toBe(true);
    expect(ui.view.bodyScroll).toBe(scroll);
    expect(ui.closed()).toBe(0);
    expect(actions).toEqual(["show", "read", "preview", "show"]);
  });
}

test("Fonts Apply failure retains the draft; success closes and Look Undo reverses only font preferences", async () => {
  const before = { font: "Fixture Mono", terminal_cell_width: 1.15 };
  const applies: object[] = [];
  let failing = true;
  const ui = fontsEditor(async request => {
    if (request.action === "apply") {
      applies.push(request);
      if (failing) throw Error("Font preferences changed on disk");
    }
    return fontReply(before);
  });
  await ui.open();
  ui.click("chat-more-line_height");
  await ui.drain();
  ui.click("apply");
  await ui.drain();
  expect(ui.page.open).toBe(true);
  expect(control(ui.renderFonts(), "fonts-error")?.items).toContain("Font preferences changed on disk");
  expect(ui.page.session.model.changes).toBe(1);
  failing = false;
  ui.click("apply");
  await ui.drain();
  expect(ui.page.open).toBe(false);
  expect(ui.page.notice.text).toBe("Fonts applied to the App");
  expect(ui.page.handles.get("entry").is_focused()).toBe(true);
  ui.click("apply-undo", ui.render(() => ui.page.lookToast({})));
  await ui.drain();
  const draft = { ...before, typography: { chat: { line_height: 1.6 } } };
  expect(applies).toEqual([
    { action: "apply", before, draft }, { action: "apply", before, draft }, { action: "apply", before: draft, draft: before },
  ]);
  expect(ui.page.notice.text).toBe("Fonts restored");
});

test("Fonts arrow preview is transient, Escape closes only its menu, and keyboard history stays in the draft", async () => {
  const previews: unknown[] = [];
  const ui = fontsEditor(async request => {
    if (request.action === "preview") previews.push(request.draft);
    expect(request.action).not.toBe("apply");
    return fontReply();
  });
  await ui.open();
  ui.click("chat-family");
  await ui.drain();
  ui.key("down");
  await ui.drain();
  expect(previews.at(-1)).toEqual({ typography: { chat: { family: "Fixture Mono" } } });
  expect(ui.page.session.model.changes).toBe(0);
  ui.key("escape");
  expect(ui.page.session.menu).toBeNull();
  expect(ui.page.handles.get("chat-family").is_focused()).toBe(true);
  ui.click("chat-family");
  ui.key("down");
  ui.key("enter");
  await ui.drain();
  expect(ui.page.session.model.changes).toBe(1);
  ui.key("z", { control: true });
  await ui.drain();
  expect(ui.page.session.model.changes).toBe(0);
  ui.key("z", { control: true, shift: true });
  await ui.drain();
  expect(ui.page.session.model.changes).toBe(1);
  expect(ui.page.notice.text).toContain("Redone: Chat font:");
});

test("Fonts searches installed families and chooses a filtered result without applying", async () => {
  const calls: string[] = [];
  const ui = fontsEditor(async request => { calls.push(request.action); return fontReply(); });
  await ui.open();
  ui.click("chat-family");
  await ui.drain();
  const search = ui.page.familySearch;
  expect(search.focused).toBe(true);
  const labels = () => ui.page.session.menu.options.map((item: { shown: string }) => item.shown);
  expect(labels()).toEqual(["Same as Interface", "Fixture Mono", "Fixture Serif"]);
  search.set_value("unavailable");
  search.emit("change", ui.cx);
  ui.key("enter");
  expect(ui.page.session.model.changes).toBe(0);
  expect(ui.page.session.menu.options).toEqual([]);

  search.set_value(" SeRiF ");
  search.emit("change", ui.cx);
  expect(labels()).toEqual(["Fixture Serif"]);
  search.emit("submit", ui.cx);
  await ui.drain();
  expect(ui.page.session.menu).toBeNull();
  expect(ui.page.session.model.draft).toEqual({ typography: { chat: { family: "Fixture Serif" } } });
  expect(calls).toEqual(["show", "read", "preview"]);
  expect(ui.page.handles.get("chat-family").is_focused()).toBe(true);
});

test("late font preview replies cannot overwrite the latest commit or a dismissed hover", async () => {
  const model = new fontModel.FontDraft(fontReply());
  const medium = fontReply({ marker: "latest" });
  const waiting: ((reply: unknown) => void)[] = [];
  const request = () => new Promise(resolve => waiting.push(resolve));
  const draft = { typography: { chat: { size: 12.5 } } };
  model.commit(draft, "Chat size");
  const old = model.resolve(request, { typography: { chat: { family: "Slow hover" } } });
  const latest = model.resolve(request);
  waiting[1]!(medium);
  expect(await latest).toBe(true);
  waiting[0]!(fontReply({ marker: "old" }));
  expect(await old).toBe(false);
  expect(model.preview).toBe(medium);
  const hover = model.resolve(request, { typography: { chat: { family: "Late hover" } } });
  model.clearPreview();
  waiting[2]!(fontReply({ marker: "late" }));
  expect(await hover).toBe(false);
  expect(model.preview).toBe(medium);
  expect(model.canApply).toBe(true);
});

test("a family hover cannot interrupt validation of a size change", async () => {
  const model = new fontModel.FontDraft(fontReply());
  const waiting: ((reply: unknown) => void)[] = [];
  const request = () => new Promise(resolve => waiting.push(resolve));
  model.commit({ typography: { chat: { size: 12.5 } } }, "Chat size");
  const validation = model.resolve(request);
  const hover = model.resolve(request, { typography: { chat: { size: 12.5, family: "Test" } } });
  const transient = fontReply({ marker: "hover" });
  waiting[1]!(transient);
  await hover;
  expect(model.preview).toBe(transient);
  expect(model.canApply).toBe(false);
  const committed = fontReply({ marker: "validated" });
  waiting[0]!(committed);
  await validation;
  expect(model.preview).toBe(transient);
  expect(model.canApply).toBe(true);
  model.clearPreview();
  expect(model.preview).toBe(committed);
});

test("focusing each number requests its own direct scroll child", () => {
  const editor = settingsEditor();
  const positions: number[] = [];
  editor.view.bodyScroll = { scroll_to_item: (index: number) => positions.push(index) };
  const page = editor.render();
  for (const id of ["zoom", "font_size", "font_weight", "terminal_line_height", "terminal_cell_width", "terminal_scroll_speed", "ui_font_size"]) {
    const field = editor.field(id, page);
    field.emit("focus", editor.cx);
    const child = page.items[positions.at(-1)!];
    expect(control(child, `st-${id}-value`)).toBeDefined();
    field.emit("blur", editor.cx);
  }
  expect(positions).toEqual([4, 5, 6, 7, 8, 9, 10]);
});

test("all seven Look numbers select their displayed number without the unit and save only once", async () => {
  const cases = [
    ["zoom", "100", "137,4", 1.37, "zoom"],
    ["font_size", "12", "13,25", 13.25, "font_size"],
    ["font_weight", "500", "423.7", 424, "font_weight"],
    ["terminal_line_height", "100", "115,5", 1.16, "terminal_line_height"],
    ["terminal_cell_width", "100", "102", 1.02, "terminal_cell_width"],
    ["terminal_scroll_speed", "100", "125", 1.25, "terminal_scroll_speed"],
    ["ui_font_size", "10.5", "10,75", 10.75, "ui_font_size"],
  ] as const;
  for (const [id, shown, draft, expected, key] of cases) {
    resetDisk('{"untouched":true}');
    const editor = settingsEditor();
    await editor.drain();
    const input = editor.field(id);
    input.emit("focus", editor.cx);
    expect(input.text).toBe(shown);
    expect(input.selection).toEqual({ start: 0, end: shown.length });
    input.text = draft;
    const before = editor.focusChanges();
    input.emit("submit", editor.cx);
    input.emit("blur", editor.cx);
    await editor.drain();
    expect(editor.focusChanges()).toBe(before + 1);
    expect(JSON.parse(disk.raw!)).toEqual({
      untouched: true, [key]: expected, ...(id === "ui_font_size" ? { ui_font_size_unit: "pt" } : {}),
    });
    expect(disk.writes).toBe(1);
  }
});

test("blur commits a changed number; malformed, out-of-range and unchanged drafts do not write", async () => {
  resetDisk('{"font_size":12,"ui_font_size_unit":"pt"}');
  const editor = settingsEditor();
  await editor.drain();
  const input = editor.field("font_size");
  for (const invalid of ["", " ", "NaN", "1e1", "12pt", "12,3,4", "7.99", "32.01"]) {
    input.emit("focus", editor.cx);
    input.text = invalid;
    input.emit("blur", editor.cx);
    await editor.drain();
    expect(disk.writes).toBe(0);
    const rejected = editor.render();
    expect([...renderedItems(rejected)]).toContain("Enter 8–32 px.");
    expect([...renderedItems(rejected)]).not.toContain("!");
  }
  input.emit("focus", editor.cx);
  expect([...renderedItems(editor.render())]).not.toContain("Enter 8–32 px.");
  expect(input.text).toBe("12");
  input.text = "12,0";
  input.emit("blur", editor.cx);
  await editor.drain();
  expect(disk.writes).toBe(0);
  expect([...renderedItems(editor.render())]).not.toContain("!");
  input.emit("focus", editor.cx);
  input.text = " 12.5 ";
  const before = editor.focusChanges();
  input.emit("blur", editor.cx);
  await editor.drain();
  expect(editor.focusChanges()).toBe(before);
  expect(JSON.parse(disk.raw!).font_size).toBe(12.5);
});

test("Escape exits the draft before native blur, without closing Settings or writing", async () => {
  resetDisk('{"font_size":12}');
  const editor = settingsEditor();
  await editor.drain();
  const input = editor.field("font_size");
  input.emit("focus", editor.cx);
  input.text = "28";
  const before = editor.focusChanges();
  const oldWindow = globalThis.window;
  try {
    globalThis.window = { viewport_size: () => ({ width: 900, height: 800 }) } as unknown as typeof window;
    control(editor.render(() => editor.view.render(editor.cx)), "settings")!.key!({ key: "escape" }, editor.cx);
  } finally {
    globalThis.window = oldWindow;
  }
  input.emit("blur", editor.cx);
  await editor.drain();
  expect(editor.focusChanges()).toBe(before + 1);
  expect(editor.closed()).toBe(0);
  expect(disk.writes).toBe(0);
});

test("the font step buttons retain their delta and bounds and the interface Reset keeps the unit marker", async () => {
  resetDisk('{"font_size":31.5,"ui_font_size":10.5,"ui_font_size_unit":"pt"}');
  const editor = settingsEditor();
  await editor.drain();
  control(editor.render(), "st-font_size-plus")!.click!(null, editor.cx);
  await editor.drain();
  expect(JSON.parse(disk.raw!).font_size).toBe(32);
  control(editor.render(), "st-font_size-minus")!.click!(null, editor.cx);
  await editor.drain();
  expect(JSON.parse(disk.raw!).font_size).toBe(31);
  control(editor.render(), "st-ui-font-size-reset")!.click!(null, editor.cx);
  await editor.drain();
  expect(JSON.parse(disk.raw!)).toEqual({ font_size: 31, ui_font_size_unit: "pt" });
});


test("Settings keeps the positive Reset count emphasized at both widths", () => {
  const Controls = loadWithStubs(projectSource, "export class", {
    AccountControls: class { begin() {} focusable(_t: unknown, box: any, id: string) { return box.id(id); } },
    AccountSheet: class {}, ICON: 14, CONTROL_HEIGHT: 28, I: (name: string) => name,
    machineLabel: () => "This computer",
  });
  const chrome = new Controls({
    machine: null, resetRows: ["a", "b"], currentPage: { schema: { extension: { title: "Test Extension" } } },
    activeModel: { supports: () => false }, projects: [],
  });
  const role = herdrUi.typography("settings.resetCount")!;
  record = true;
  try {
    for (const compact of [false, true]) {
      const tree = chrome.title({}, { compact, narrow: compact, width: compact ? 480 : 920 });
      const reset = control(tree, "pi-reset-page")!;
      const count = control(reset, "pi-reset-count")!;
      expect(count.items).toEqual(["2"]);
      expect(count.typeStyle).toEqual({ text_size: role.sizeDip, font_weight: role.weight });
      expect([...renderedItems(reset)].includes("Reset Test Extension to defaults")).toBe(!compact);
    }
  } finally { record = false; }
});

test("Settings paints a key tail and a literal update log in Code, leaving prose separate", () => {
  const Keys = loadWithStubs(keysSource, "export class", {
    KEYS_PAGE: {}, KEYS_OPERATIONS: [], ICON: 14, I: (name: string) => name,
  });
  const role = herdrUi.typography("settings.code")!;
  const expected = { font_family: role.family, text_size: role.sizeDip, font_weight: role.weight };
  const mask = "•••• 7K2P";
  const editor = settingsEditor();
  record = true;
  try {
    const chip = Keys.prototype.statusChip({}, { kind: "saved", label: "Key saved", mask }, "full");
    const tail = [...renderedItems(chip)].find((item): item is Rendered => typeof item !== "string" && item.items.includes(mask));
    expect(tail?.typeStyle).toEqual(expected);
    const compact = Keys.prototype.statusChip({}, { kind: "saved", label: "Key saved", mask }, "text");
    expect([...renderedItems(compact)]).not.toContain(mask);

    const data = "literal exit code 1";
    const log = editor.view.updateLog({}, data);
    expect(log.items).toEqual([data]);
    expect(log.typeStyle).toEqual({ ...expected, line_height: role.lineHeight });
  } finally { record = false; }
});

test("Sleep after edits the shown unit, stores whole seconds and preserves the machine target", async () => {
  resetDisk("{}");
  sleepSeconds = 120;
  sleepCalls.length = 0;
  const editor = settingsEditor();
  await editor.drain();
  const machine = "fixture";
  const row = () => editor.view.sleepRow({}, machine);
  editor.view.readSleep(machine, editor.cx);
  await editor.drain();
  let input = editor.field("sleep-fixture", editor.render(row));
  input.emit("focus", editor.cx);
  expect(input.text).toBe("2");
  input.text = "1,25";
  input.emit("blur", editor.cx);
  await editor.drain();
  input = editor.field("sleep-fixture", editor.render(row));
  input.emit("focus", editor.cx);
  expect(input.text).toBe("75");
  input.text = "0.4";
  input.emit("submit", editor.cx);
  await editor.drain();
  expect([...renderedItems(editor.render(row))]).toContain("Off");
  input.emit("focus", editor.cx);
  expect(input.text).toBe("0");
  expect(sleepCalls).toEqual([{ on: machine }, { on: machine, sleep_after: 75 }, { on: machine, sleep_after: 0 }]);
  expect(disk.writes).toBe(0);
});
