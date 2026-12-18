import { test, expect, mock } from "bun:test";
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
  mouseDown?: (event: unknown, cx: unknown) => void;
  mouseUp?: (event: unknown, cx: unknown) => void;
  key?: (event: { key: string; modifiers?: { control?: boolean; platform?: boolean; shift?: boolean } }, cx: unknown) => void;
  outside?: (event: unknown, cx: unknown) => void;
  input?: TestInput;
  tooltipText?: string;
  typeStyle?: Record<string, string | number>;
  selfStart?: boolean;
};

function recordElement(input?: TestInput) {
  const node: Rendered = { items: [], input, tooltipText: undefined, mouseDown: undefined, mouseUp: undefined, selfStart: false };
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
      if (method === "self_start") return () => { node.selfStart = true; return proxy; };
      if (method === "on_mouse_down") return (_button: string, action: Rendered["mouseDown"]) => { node.mouseDown = action; return proxy; };
      if (method === "on_mouse_up") return (_button: string, action: Rendered["mouseUp"]) => { node.mouseUp = action; return proxy; };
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
let herdEnabled = true;
const overlayChanges: unknown[][] = [];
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
let herdHc: ((args: string[]) => Promise<{ code: number; stdout: string; stderr: string }>) | undefined;
mock.module("gpui-kit", () => ({ View: class {}, div: makeElement, svg: makeElement, image: makeElement, PathBuilder: {} }));
mock.module("gpui-base", () => ({
  h_flex: makeElement, v_flex: makeElement, TextView: {}, Popup: { new: makeElement },
  Scrollbar: { new: makeElement, vertical: makeElement },
  ScrollHandle: { new: () => ({ release() {} }) }, InputState: { new: makeElement }, Input: { new: makeElement },
}));
mock.module("herdr", () => ({
  ...herdrUi,
  theme: () => ({ background: "#17191d", foreground: "#eeeeef", border: "#ffffff18", blocked: "#f0705f" }), themes: () => [], fonts: () => [], settings: () => ({ zoom: 1 }),
  telemetry: () => ({}), playSound: () => {}, props: () => ({ overlay: "settings" }),
  closeOverlay: (id: string) => overlayChanges.push(["close", id]),
  openOverlay: (spec: unknown) => overlayChanges.push(["open", spec]),
  nextCommand: () => new Promise(() => {}),
  window: () => ({ platform }),
  updates: () => ({ app: {}, core: { version: "0.1.22" } }),
  hc: async (args: string[]) => herdHc ? herdHc(args) : ({ code: 0, stdout: '{"machines":[]}', stderr: "" }),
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
  shared: (key: string) => key === "herd.enabled" ? herdEnabled : shown.name,
  home: () => "/home", appHome: () => "/home", setShared: () => {},
  notify: (n: any) => { disk.toasts.push(n); },
  readTextFile: async () => {
    if (disk.readFail) throw new Error(disk.readFail);
    return disk.raw;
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
}));
const values: Record<string, any> = {
  ...herdrUi,
  View: class {},
  div: makeElement,
  h_flex: makeElement,
  v_flex: makeElement,
  svg: makeElement,
  image: makeElement,
  Popup: { new: (_id: string, trigger: Rendered) => makeElement().child(trigger) },
  Button: { new: (id: string) => record ? recordElement().id(id) : element },
  Radio: { new: (id: string) => record ? recordElement().id(id) : element },
  InputState: { new: () => new TestInput() },
  Input: { new: (state: TestInput) => record ? recordElement(state) : element },
  TextareaState: { new: () => new TestTextarea() },
  Textarea: { new: (state: TestTextarea) => record ? recordElement(state) : element },
  spaces: () => [],
  machines: () => [],
  Scrollbar: { vertical: makeElement },
  ScrollHandle: { new: () => ({ scroll_to_item: (_index: number) => {} }) },
  props: () => ({ overlay: "settings" }),
  theme: () => ({}),
  themes: () => [],
  fonts: () => [],
  telemetry: () => ({}),
  playSound: () => {},
  openOverlay: (spec: unknown) => overlayChanges.push(["open", spec]),
  closeOverlay: (id: string) => overlayChanges.push(["close", id]),
  settings: () => numericDefaults,
  sleepSettings: async (options: { on?: string; sleep_after?: number }) => {
    sleepCalls.push(options);
    if (options.sleep_after !== undefined) sleepSeconds = options.sleep_after;
    return { sleep_after: sleepSeconds };
  },
  window: () => ({ platform }),
  updates: () => ({ app: {}, core: { version: "0.1.22" } }),
  hc: async (args: string[]) => herdHc ? herdHc(args) : ({ code: 0, stdout: '{"machines":[]}', stderr: "" }),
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
  shared: (key: string) => key === "herd.enabled" ? herdEnabled : shown.name,
  home: () => "/home", appHome: () => "/home", setShared: () => {},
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
  const body = source.replace(/^import \{[^}]*\} from "[^"]+";\n/gm, "")
    .replace(/^import \* as \w+ from "herdr";\n/gm, "")
    .replace(exportedClass, "return class");
  return new Function(...names, ...namespaces, body)(...args, ...namespaces.map(name => bindings[name] ?? values));
}

const { herdPage, herdEnabled: herdPageEnabled, alertsPage, updatesPage, privacyPage } = await import("../defaults/frame/settings/pages/herd.js")
  .then(async herd => ({
    ...herd,
    ...(await import("../defaults/frame/settings/pages/alerts.js")),
    ...(await import("../defaults/frame/settings/pages/updates.js")),
    ...(await import("../defaults/frame/settings/pages/privacy.js")),
  }));
const { palette } = await import("../defaults/frame/settings/ui.js");
const { surfaces } = await import("../defaults/mods/machine-add/main.js");

const WorkflowSettings = loadWithStubs(workflowSource, "export class", { modelChoices, currentModelLabel });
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
  herdPage, herdEnabled: herdPageEnabled, alertsPage, updatesPage, privacyPage,
});

function contrastRatio(a: string, b: string) {
  const luminance = (hex: string) => [0.2126, 0.7152, 0.0722].reduce((sum, weight, i) => {
    const offset = 1 + i * 2;
    const channel = parseInt(hex.slice(offset, offset + 2), 16) / 255;
    return sum + weight * (channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4);
  }, 0);
  const [dark, light] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (light + 0.05) / (dark + 0.05);
}

const win98 = (await Bun.file(new URL("../defaults/themes/win98.json", import.meta.url)).json()).colors;
test.each([
  ["Graphite", { background: "#17191d", popover: "#25272b", foreground: "#eeeeef", muted: "#98999b", border: "#ffffff18", blocked: "#f0705f" }],
  ["Paper", { background: "#ffffff", popover: "#ffffff", foreground: "#1b1b1e", muted: "#69696b", border: "#00000017", blocked: "#c93c2c" }],
  ["Win98", win98],
])("%s keeps Settings and Add a machine readable", (name, theme) => {
  const settingsColors = palette(theme);
  const addColors = surfaces(theme);
  for (const colors of [settingsColors, addColors]) {
    for (const surface of [colors.canvas, colors.card]) {
      for (const text of [colors.foreground, colors.muted, colors.dim, colors.danger]) {
        expect(contrastRatio(text, surface)).toBeGreaterThanOrEqual(4.5);
      }
    }
  }
  expect(settingsColors).toMatchObject(addColors);
  if (name === "Win98") {
    expect(settingsColors.card).toBe(theme.popover);
    expect(settingsColors.canvas).not.toBe(settingsColors.card);
  }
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
  return view;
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
    const view = await clickFirstOption(raw);
    expect(disk.raw).toBe(raw);
    expect(disk.writes).toBe(0);
    expect(view.settingsErrors["layout:example:zebra"]).toContain("must be an object");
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
    await view.loadWsl();
    expect(view.wslListError).toContain("Couldn't list WSL distros: Error: wsl.exe unavailable");
    expect(view.person.wsl).toBe("Ubuntu");
    wslList = { code: 1, stdout: "", stderr: "WSL is starting" };
    await view.loadWsl();
    expect(view.wslListError).toContain("WSL is starting");
    wslList = { code: 0, stdout: "Ubuntu\r\n日本語\r\nubuntu\r\ndocker-desktop\r\n", stderr: "" };
    await view.loadWsl();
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
    const restart = control(view.machines({}), "st-wsl-restart");
    expect(restart?.click).toBeFunction();
    restart!.click!(null, {});
    expect(commands).toEqual(["app.restart"]);
  } finally {
    record = false;
    platform = "linux";
  }
});

test("Settings clears the core when switching between Windows and WSL", async () => {
  for (const [raw, selected, expected] of [
    ['{"font":"Geist","core":"C:\\\\Herdr\\\\hc.exe"}', "Ubuntu", { font: "Geist", wsl: "Ubuntu" }],
    ['{"font":"Geist","core":"/home/user/hc","wsl":"Ubuntu"}', null, { font: "Geist" }],
  ] as const) {
    resetDisk(raw);
    const view = new Settings();
    view.handle = { focus() {} };
    await view.load();
    await settled((cx) => view.selectWsl(selected, cx));
    expect(view.person).toEqual(expected);
    expect(JSON.parse(disk.raw!)).toEqual(expected);
  }
});

test("Settings preserves the core while staying on the same connection platform", async () => {
  for (const [raw, selected] of [
    ['{"core":"C:\\\\Herdr\\\\hc.exe"}', null],
    ['{"core":"/home/user/hc","wsl":"Ubuntu"}', "Ubuntu"],
    ['{"core":"/home/user/hc","wsl":"Ubuntu"}', "Debian"],
  ] as const) {
    resetDisk(raw);
    const view = new Settings();
    view.handle = { focus() {} };
    await view.load();
    if ((view.person.wsl ?? null) === selected) view.selectWsl(selected, { notify() {} });
    else await settled((cx) => view.selectWsl(selected, cx));
    expect(JSON.parse(disk.raw!).core).toBe(JSON.parse(raw).core);
    expect(view.person.core).toBe(JSON.parse(raw).core);
  }
});

function settingsEditor() {
  const pending: Promise<void>[] = [];
  let focusChanges = 0;
  let focused: object | undefined;
  let closed = 0;
  const cx = {
    spawn(task: (cx: unknown) => Promise<void>) { pending.push(task(cx)); },
    notify() {},
    bind_keys() {},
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
  view.listenToHost = () => {}; // Tests deliver host commands directly, without a permanent queue reader.
  view.init({}, cx);
  view.pi.chrome = { title: makeElement, overlay: () => null, keyDown: () => false, pageChanged() {} };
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
  expect(input.rows?.[0]).toBe(8);
  expect(input.rows?.[1]).toBeGreaterThan(8);
  render(200);
  await ui.drain();
  expect(input.rows?.[0]).toBe(input.rows?.[1]);
  expect(input.rows?.[1]).toBeLessThan(8);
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

test("Fonts 100% preview lets its scroll content keep its natural height", async () => {
  const ui = fontsEditor(async () => fontReply());
  await ui.open();
  expect(control(ui.renderFonts(), "fonts-preview-stage")?.selfStart).toBe(false);
  ui.click("actual");
  expect(control(ui.renderFonts(), "fonts-preview-stage")?.selfStart).toBe(true);
  ui.click("fit");
  expect(control(ui.renderFonts(), "fonts-preview-stage")?.selfStart).toBe(false);
});

test("Fonts toast shields the underlying row while Undo restores the draft", async () => {
  const ui = fontsEditor(async () => fontReply());
  await ui.open();
  ui.click("chat-more-line_height");
  await ui.drain();
  const tree = ui.renderFonts();
  const toast = control(tree, "fonts-draft-toast")!;
  const undo = control(toast, "fonts-draft-undo")!;
  expect(toast.mouseDown).toBeFunction();
  expect(toast.mouseUp).toBeFunction();
  expect(toast.click).toBeFunction();

  let rowCalls = 0;
  const dispatch = (handler: Rendered["click"]) => {
    let stopped = false;
    const cx = { ...ui.cx, stop_propagation: () => { stopped = true; } };
    handler?.(null, cx);
    if (!stopped) rowCalls++;
  };
  dispatch(toast.mouseDown);
  dispatch(toast.mouseUp);
  dispatch(toast.click);
  expect(rowCalls).toBe(0);
  undo.click!(null, ui.cx);
  await ui.drain();
  expect(ui.page.session.model.changes).toBe(0);
  expect(rowCalls).toBe(0);
});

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

test("restoring shipped defaults saves the whole draft even when another caller changed an unchanged field", async () => {
  const ui = settingsEditor();
  const shipped = { id: "feature", name: "Features", description: "Shipped", model: "fixture/test", fallbackModel: null, thinking: "high", systemPromptMode: "none", systemPrompt: null };
  let stored = { ...shipped };
  const writes: object[] = [];
  const ProfileEditor = loadWithStubs(workflowSource, "export class", {
    modelChoices, currentModelLabel,
    workflow: async (action: string, args: any) => {
      if (action === "models") return { models: [] };
      if (action === "set") { writes.push(args); stored = { ...stored, ...args }; }
      return { profiles: [stored] };
    },
  });
  const profile = new ProfileEditor(ui.view);
  profile.defaults = { profiles: [shipped] };
  profile.edit({ ...shipped }, ui.cx);
  await ui.drain();
  stored = { ...stored, description: "Changed elsewhere" };
  profile.restoreDraft(ui.cx);
  expect(profile.dirty()).toBe(true);
  profile.back(ui.cx);
  expect(profile.confirmation).toBe("discard");
  profile.cancelConfirmation(ui.cx);
  profile.save(ui.cx);
  await ui.drain();
  expect(stored.description).toBe("Shipped");
  expect(writes).toEqual([{ profile: shipped.id, name: shipped.name, description: shipped.description, model: shipped.model, fallbackModel: null, thinking: shipped.thinking, systemPromptMode: "none", systemPrompt: null }]);

  profile.edit({ ...shipped }, ui.cx);
  await ui.drain();
  profile.restoreDraft(ui.cx);
  profile.revert(ui.cx);
  expect(profile.dirty()).toBe(false);
  profile.save(ui.cx);
  await ui.drain();
  expect(writes).toHaveLength(1);
});

test("leaving a changed role asks before navigating and honors the chosen destination", async () => {
  const ui = settingsEditor();
  await ui.drain();
  const profile = ui.view.workflow;
  ui.view.section = "workflow";
  profile.edit({ id: "feature", name: "Features", model: "fixture/test", thinking: "off" }, ui.cx);
  profile.inputs.name.set_value("Changed");
  ui.view.showSection("privacy", ui.cx);
  expect(ui.view.section).toBe("workflow");
  expect(profile.confirmation).toBe("discard");
  profile.cancelConfirmation(ui.cx);
  expect(profile.inputs.name.value()).toBe("Changed");
  ui.view.showSection("privacy", ui.cx);
  const tree = ui.render(() => makeElement().children(profile.editor({}, true)));
  control(tree, "wf-discard")!.click!(null, ui.cx);
  expect(ui.view.section).toBe("privacy");
  expect(profile.draft).toBeNull();
  await ui.drain();
});

test("host dismissal and section links preserve an unsaved role until discard", async () => {
  const ui = settingsEditor();
  await ui.drain();
  let closed = 0;
  ui.view.providers = [{ close() { closed++; }, owns() { return false; } }];
  delete ui.view.close;
  ui.view.section = "workflow";
  const profile = ui.view.workflow;
  profile.edit({ id: "feature", name: "Features", model: "fixture/test", thinking: "off" }, ui.cx);
  profile.prompt.set_value("Unsaved prompt");

  ui.view.hostCommand("settings.close", ui.cx);
  expect(closed).toBe(0);
  expect(profile.confirmation).toBe("discard");
  profile.cancelConfirmation(ui.cx);
  ui.view.hostCommand(`settings.section:${JSON.stringify("privacy")}`, ui.cx);
  expect(ui.view.section).toBe("workflow");
  expect(profile.prompt.value()).toBe("Unsaved prompt");
  expect(profile.confirmation).toBe("discard");
  profile.discard(ui.cx);
  expect(ui.view.section).toBe("privacy");
  expect(closed).toBe(0);
  await ui.drain();
});

test("closing Settings protects an unsaved role and closes only after discard", async () => {
  const ui = settingsEditor();
  await ui.drain();
  let closed = 0;
  ui.view.providers = [{ close() { closed++; } }];
  delete ui.view.close;
  ui.view.section = "workflow";
  ui.view.workflow.edit({ id: "feature", name: "Features", model: "fixture/test", thinking: "off" }, ui.cx);
  ui.view.workflow.prompt.set_value("Unsaved prompt");
  ui.view.close(ui.cx);
  expect(closed).toBe(0);
  expect(ui.view.workflow.confirmation).toBe("discard");
  ui.view.workflow.cancelConfirmation(ui.cx);
  expect(ui.view.workflow.prompt.value()).toBe("Unsaved prompt");
  ui.view.close(ui.cx);
  ui.view.workflow.discard(ui.cx);
  expect(closed).toBe(1);
  await ui.drain();
});

test("edits made while a role save is pending remain in the editor", async () => {
  const ui = settingsEditor();
  await ui.drain();
  let release!: () => void;
  const pending = new Promise<void>(resolve => { release = resolve; });
  const role = { id: "feature", name: "Features", model: "fixture/test", thinking: "off" };
  const writes: object[] = [];
  const ProfileEditor = loadWithStubs(workflowSource, "export class", {
    modelChoices, currentModelLabel,
    workflow: async (action: string, args: object) => {
      if (action === "models") return { models: [] };
      writes.push(args);
      await pending;
      return { profiles: [{ ...role, ...args }] };
    },
  });
  const profile = new ProfileEditor(ui.view);
  profile.edit(role, ui.cx);
  profile.inputs.name.set_value("Saved name");
  profile.save(ui.cx);
  profile.inputs.description.set_value("Typed during save");
  profile.prompt.set_value("New prompt");
  release();
  await ui.drain();
  expect(profile.draft).not.toBeNull();
  expect(profile.dirty()).toBe(true);
  expect(profile.inputs.description.value()).toBe("Typed during save");
  expect(profile.prompt.value()).toBe("New prompt");
  profile.save(ui.cx);
  await ui.drain();
  expect(writes[1]).toEqual({ profile: "feature", description: "Typed during save", systemPrompt: "New prompt" });
  expect(profile.draft).toBeNull();
});

test("edits made while removing a role remain as a new draft", async () => {
  const ui = settingsEditor();
  await ui.drain();
  let release!: () => void;
  const pending = new Promise<void>(resolve => { release = resolve; });
  const role = { id: "feature", name: "Features", model: "fixture/test", thinking: "off" };
  const writes: { action: string; args: object }[] = [];
  const ProfileEditor = loadWithStubs(workflowSource, "export class", {
    modelChoices, currentModelLabel,
    workflow: async (action: string, args: object) => {
      if (action === "models") return { models: [] };
      writes.push({ action, args });
      await pending;
      return { profiles: action === "remove" ? [] : [{ ...args }] };
    },
  });
  const profile = new ProfileEditor(ui.view);
  profile.config = { profiles: [role] };
  profile.edit(role, ui.cx);
  profile.confirmation = "remove";
  profile.commit("remove", { profile: role.id }, ui.cx);
  profile.inputs.description.set_value("Typed during removal");
  release();
  await ui.drain();
  expect(profile.draft).not.toBeNull();
  expect(profile.original).toBeNull();
  expect(profile.dirty()).toBe(true);
  expect(profile.inputs.description.value()).toBe("Typed during removal");
  profile.save(ui.cx);
  await ui.drain();
  expect(writes[1].action).toBe("add");
  expect(writes[1].args).toMatchObject({ description: "Typed during removal" });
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

test("native Settings specimens include the key mask", async () => {
  const Keys = loadWithStubs(keysSource, "export class", {
    KEYS_PAGE: {}, KEYS_OPERATIONS: [], ICON: 14, I: (name: string) => name,
  });
  class Controls { start() {} title() { return makeElement(); } }
  record = true;
  try {
    for (const name of ["TypographyControls.js", "TypographyFrameControls.js"]) {
      const source = await readFile(new URL(`../tools/stand/${name}`, import.meta.url), "utf8");
      const body = source.replace(/^import .*;\n/gm, "").replace("export default class", "return class");
      const Specimen = new Function("View", "div", "h_flex", "v_flex", "theme", "uiSize", "Settings", "ExtensionKeysPage", "PiProjectControls", body)(
        class {}, makeElement, makeElement, makeElement, values.theme, herdrUi.uiSize,
        Settings, Keys, Controls,
      );
      const specimen = new Specimen();
      specimen.init({}, {});
      const tree = specimen.render();
      const mask = [...renderedItems(tree)].find((item): item is Rendered =>
        typeof item !== "string" && item.items.includes("•••• 7K2P"));
      expect(mask?.typeStyle).toMatchObject({ font_family: herdrUi.typography("settings.code").family });
    }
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

test("Your herd keeps the paused cloud link and gates setup and invites by core state", () => {
  const view = new Settings();
  const t = { dim: "#aaa", working: "#aa0", border: "#333", background: "#111" };
  record = true;
  try {
    view.herd = { joined: true, admin: true, relay_state: "cut", sync_state: "connected" };
    let tree = view.herdStatus(t);
    expect(Array.from(renderedItems(tree))).toContain("Relay access paused");
    expect(control(tree, "st-herd-cloud")?.click).toBeDefined();
    expect(control(view.machineHeaderAction(t), "st-herd-invite")?.click).toBeDefined();

    view.herd = { joined: true, admin: false, mode: "hosted", sync_state: "connected" };
    tree = view.herdStatus(t);
    expect(control(view.machineHeaderAction(t), "st-herd-invite")?.click).toBeDefined();
    expect(Array.from(renderedItems(tree))).toContain("Limited access · only herd admins can invite devices and manage access.");

    view.herd.admin = true;
    expect(control(view.machineHeaderAction(t), "st-herd-invite")?.click).toBeDefined();
    view.herd = { joined: false };
    expect(control(view.machineHeaderAction(t), "st-herd-setup")?.click).toBeDefined();
  } finally { record = false; }
});

test("limited and last-admin devices cannot change the admin toggle", () => {
  const view = new Settings();
  const desktop = { key: "desktop", name: "Desktop", inbound: "everyone", outbound: "everyone", admin: true };
  const phone = { key: "phone", name: "Phone", inbound: "nobody", outbound: "desktop", expires_at: 4_000_000_000, admin: false };
  const t = { muted: "#ccc", blocked: "#f00", border: "#333", background: "#111" };
  view.herd = { admin: true, members: [desktop, phone] };
  record = true;
  try {
    const limited = view.deviceDetail(t, phone);
    expect(control(limited, "st-device-admin")?.click).toBeUndefined();
    expect(control(limited, "st-device-scope-desktop")?.click).toBeDefined();
    expect(control(limited, "st-device-extend")?.click).toBeDefined();
    expect(control(view.deviceDetail(t, desktop), "st-device-admin")?.click).toBeUndefined();

    phone.outbound = "everyone";
    phone.expires_at = 0;
    const calls: string[][] = [];
    view.herdAction = (args: string[]) => calls.push(args);
    control(view.deviceDetail(t, phone), "st-device-admin")?.click?.(null, null);
    expect(calls).toEqual([["machine", "access", "phone", "--admin", "on"]]);

    view.herd.admin = false;
    const readOnly = view.deviceDetail(t, phone);
    expect(control(readOnly, "st-device-admin")?.click).toBeUndefined();
    expect(control(readOnly, "st-herd-danger")).toBeUndefined();
  } finally { record = false; }
});

test("Your herd keeps SSH add available when it cannot offer setup or invites", () => {
  const view = new Settings();
  view.person = {};
  view.machineList = [];
  const tabs: string[] = [];
  view.openMachineAdd = (tab: string) => tabs.push(tab);
  const t = { working: "#aa0", border: "#333", background: "#111" };
  record = true;
  try {
    for (const status of [
      undefined,
      { error: { kind: "usage" } },
      { joined: true, admin: false, sync_state: "connected" },
      { joined: true, admin: true, sync_state: "offline" },
      { joined: true, admin: true, sync_state: "connected", relay_state: "cut" },
      { joined: true, admin: true, sync_state: "removed" },
      { joined: true, admin: true, sync_state: "connected", equivocated: true },
    ]) {
      view.herd = status;
      const tree = view.machines(t);
      expect(control(tree, "st-herd-setup")).toBeUndefined();
      expect(control(tree, "st-m-add-ssh")).toBeUndefined();
      const headerBtn = view.machineHeaderAction(t);
      expect(headerBtn).toBeDefined();
      headerBtn!.click!(null, {});
    }
    expect(tabs).toEqual(Array(7).fill("ssh"));

    for (const status of [{ joined: false }, { joined: true, admin: true, sync_state: "connected" }]) {
      view.herd = status;
      expect(control(view.machines(t), "st-m-add-ssh")).toBeUndefined();
    }
  } finally { record = false; }
});

test("legacy SSH remove stays compatible and switching requires a confirmed herd member", async () => {
  const view = new Settings();
  const t = { muted: "#ccc", accent: "#abc", border: "#333", background: "#111" };
  const machine = { name: "lab", target: "user@lab", state: "connected", shadows_network: "lab-peer" };
  const member = { name: "lab-peer", key: "peer" };
  view.machineBusy = {};
  view.machineResults = {};
  view.handle = { focus() {} };
  view.loadMachines = async () => {};
  let task: Promise<void> | undefined;
  const cx = { notify() {}, spawn(run: (cx: any) => Promise<void>) { task = run(cx); } };
  const calls: string[][] = [];
  herdHc = async (args) => { calls.push(args); return { code: 0, stdout: "{}", stderr: "" }; };
  record = true;
  try {
    view.herd = { joined: false };
    expect(control(view.machineRow(t, machine), "st-switch-lab")).toBeUndefined();
    view.machineAction("lab", "rm", cx);
    await task;
    expect(calls).toEqual([["machine", "rm", "lab"]]);

    view.herd = { admin: true, joined: true, members: [member] };
    const shadowed = view.machineRow(t, machine);
    expect(control(shadowed, "st-m-rm-lab")).toBeUndefined();
    control(shadowed, "st-switch-lab")?.click?.(null, cx);
    await task;
    expect(calls.at(-1)).toEqual(["--json", "machine", "rm", "--ssh", "lab"]);
  } finally { record = false; herdHc = undefined; }
});

test("Escape dismisses the picker, confirm strip, and device page before closing Settings", () => {
  const view = new Settings();
  const cx = { notify() {} };
  view.handle = { focus() {} };
  view.stack = [{ key: "desktop", name: "Desktop" }];
  view.picking = "wsl";
  view.herdConfirm = "danger:machine:rm:desktop";
  overlayChanges.length = 0;

  view.dismiss(cx);
  expect(view.picking).toBeNull();
  expect(view.herdConfirm).toBeTruthy();
  expect(view.stack).toHaveLength(1);
  view.dismiss(cx);
  expect(view.herdConfirm).toBeNull();
  expect(view.stack).toHaveLength(1);
  view.dismiss(cx);
  expect(view.stack).toHaveLength(0);
  expect(overlayChanges).toEqual([]);
  view.dismiss(cx);
  expect(overlayChanges).toEqual([["close", "settings"]]);
});

test("leaving the herd requires a separate confirmation control", () => {
  const view = new Settings();
  const cx = { notify() {} };
  const actions: string[][] = [];
  const args = ["network", "leave"];
  view.herdAction = (args: string[]) => actions.push(args);
  const render = () => view.herdDanger({ blocked: "#f00" }, "Leave this herd", "Requires a new invite.", args);
  record = true;
  try {
    const first = render();
    expect(control(first, "st-herd-confirm-confirm")).toBeUndefined();
    const trigger = control(first, "st-herd-danger")!.click!;
    trigger(null, cx);
    trigger(null, cx);
    const armed = render();
    expect(control(armed, "st-herd-danger")).toBeUndefined();
    expect(actions).toEqual([]);
    const confirm = control(armed, "st-herd-confirm-confirm")!.click!;
    control(armed, "st-herd-confirm-cancel")!.click!(null, cx);
    confirm(null, cx);
    expect(actions).toEqual([]);
    trigger(null, cx);
    control(render(), "st-herd-confirm-confirm")!.click!(null, cx);
    expect(actions).toEqual([args]);
  } finally { record = false; }
});

test("broken settings.json shows a warning with the current section", async () => {
  const view = new Settings();
  const previous = globalThis.window;
  Object.assign(globalThis, { window: { viewport_size: () => ({ width: 1280, height: 820 }) } });
  view.stack = [];
  view.section = "alerts";
  view.handle = { focus() {} };
  const cx = { notify() {} };
  record = true;
  try {
    resetDisk("{broken");
    await view.load();
    expect([...renderedItems(view.render(cx))]).toContain("settings.json has errors. Check settings.error before making changes.");
    resetDisk('{"sounds":{"enabled":false}}');
    await view.load();
    expect([...renderedItems(view.render(cx))]).not.toContain("settings.json has errors. Check settings.error before making changes.");
  } finally {
    record = false;
    Object.assign(globalThis, { window: previous });
  }
});

test("Add a machine closes Settings before opening the settings hand-off", () => {
  const view = new Settings();
  const previous = globalThis.window;
  Object.assign(globalThis, { window: { viewport_size: () => ({ width: 1280, height: 820 }) } });
  overlayChanges.length = 0;
  try {
    view.openMachineAdd("invite", { name: "lab" });
    expect(overlayChanges).toEqual([
      ["close", "settings"],
      ["open", expect.objectContaining({
        mod: "machine-add", kind: "dialog",
        props: { from: "settings", tab: "invite", herdSsh: { name: "lab" } },
      })],
    ]);
  } finally { Object.assign(globalThis, { window: previous }); }
});
