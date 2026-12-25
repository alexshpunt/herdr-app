// App-owned settings mod. Preferences apply immediately; Workflow roles have a Save step.

import { View, div, svg, image } from "gpui-kit";
import { v_flex, h_flex, Scrollbar, ScrollHandle, InputState, Input, Popup } from "gpui-base";
import { hc, exec, sleepSettings, run, theme, themes, fonts, updates, telemetry, settings, layout, layoutOptions, unavailableLayoutOptions, layouts, shared, appHome, readTextFile, writeTextFile, playSound, props, openOverlay, closeOverlay, notify, window, typography, uiText, uiSize, uiPixels } from "herdr";
import * as herdr from "herdr";

import { WorkflowSettings } from "./workflow.js";
import { SchemaControls } from "./schema-controls.js";
import { PI_SECTION, PiExtensionsSettings, isPiSection } from "./pi-extensions.js";
import { ModSettings, isModSection } from "./mod-settings.js";
import { AccountSettings, isAccountSection, hasAccountPages } from "./account.js";
import { FontsPage } from "./fonts-page.js";

const I = (name) => `frame/settings/${name}.svg`;

const SECTIONS = [
  { id: "look", title: "Look", icon: "palette" },
  ...(window()?.platform === "macos" ? [{ id: "keyboard", title: "Keyboard", icon: "keyboard" }] : []),
  { id: "machines", title: "Machines", icon: "server" },
  { id: "integrations", title: "Integrations", icon: "integrations" },
  { id: "workflow", title: "Workflow", icon: "layers" },
  { id: "alerts", title: "Alerts", icon: "bell" },
  { id: "updates", title: "Updates", icon: "refresh" },
  { id: "privacy", title: "Privacy", icon: "shield" },
];

const LOOKS = { main: "Herdr", terminals: "Terminals", win98: "Herdr 98" };
const APPEARANCES = [
  [null, "System"],
  ["light", "Light"],
  ["dark", "Dark"],
];

// Match the original pixel sizes at the default 13 px rem.

const SETTINGS_WIDTH = 920;
const COMPACT_BELOW = 700;
const HORIZONTAL_NAV_BELOW = 590;

// Use the displayed units and bounds here, before converting to the file's units.
const LOOK_NUMBERS = {
  zoom: { read: (s) => Math.round(s.zoom * 100), min: 50, max: 300, unit: "%", percent: true },
  font_size: { read: (s) => roundedFontSize(s.font_size), min: 8, max: 32, unit: () => window()?.platform === "windows" ? " pt" : " px", fractional: true },
  font_weight: { read: (s) => s.font_weight, min: 100, max: 900 },
  terminal_line_height: { read: (s) => Math.round(s.terminal_line_height * 100), min: 80, max: 200, unit: "%", percent: true, step: 0.1 },
  terminal_cell_width: { read: (s) => Math.round(s.terminal_cell_width * 100), min: 80, max: 200, unit: "%", percent: true, step: 0.05 },
  terminal_scroll_speed: { read: (s) => Math.round(s.terminal_scroll_speed * 100), min: 10, max: 500, unit: "%", percent: true, step: 0.1 },
  ui_font_size: { read: (s) => roundedFontSize(s.ui_font_size_pt), min: 6, max: 16.5, unit: " pt", fractional: true },
};

function roundedFontSize(value) {
  return Number(value.toFixed(2));
}

function sleepNumber(seconds) {
  const scale = seconds > 0 && seconds % 60 === 0 ? 60 : 1;
  return { value: seconds / scale, unit: scale === 60 ? " min" : " sec", min: 0, max: Number.MAX_SAFE_INTEGER / scale, scale,
    label: seconds === 0 ? "Off" : null };
}

/** What to tell the person whose number was refused. A page that names its range in words (`words`, an extension's
 *  number row) says what kind of number and from where to where; Look keeps its short form. */
function rejectedNumber({ min, max, unit, fractional, words }) {
  if (!words) return `Enter ${min}–${max}${unit}.`;
  const low = min > -Number.MAX_SAFE_INTEGER;
  const high = max < Number.MAX_SAFE_INTEGER;
  const range = low && high ? ` from ${min} to ${max}` : low ? ` of at least ${min}` : high ? ` of at most ${max}` : "";
  return `Enter ${fractional === false ? "a whole number" : "a number"}${range}${unit}.`;
}

function parseNumber(draft, { min, max, fractional, scale = 1 }) {
  const text = draft.trim();
  if (!/^[+-]?(?:\d+(?:[.,]\d*)?|[.,]\d+)$/.test(text)) return null;
  const value = Number(text.replace(",", "."));
  if (!Number.isFinite(value) || value < min || value > max) return null;
  if (fractional) return value;
  const integer = Math.round(value * scale);
  return Number.isSafeInteger(integer) ? integer : null;
}

function isSettingsObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function sameJsonValue(before, after) {
  if (Object.is(before, after)) return true;
  if (!before || !after || typeof before !== "object" || typeof after !== "object" ||
      Array.isArray(before) !== Array.isArray(after)) return false;
  const keys = Object.keys(before);
  return keys.length === Object.keys(after).length &&
    keys.every(key => Object.hasOwn(after, key) && sameJsonValue(before[key], after[key]));
}

// The host keeps the original text at every path the edit did not change.
function settingsEdits(before, after, path = [], edits = []) {
  for (const key of new Set([...Object.keys(before), ...Object.keys(after)])) {
    const field = [...path, key];
    const previous = Object.hasOwn(before, key) ? before[key] : undefined;
    const value = Object.hasOwn(after, key) ? after[key] : undefined;
    if (isSettingsObject(previous) && isSettingsObject(value)) {
      settingsEdits(previous, value, field, edits);
    } else if (!sameJsonValue(previous, value)) {
      edits.push({ path: field, value });
    }
  }
  return edits;
}

export default class Settings extends View {
  init(_props, cx) {
    const asked = props()?.section;
    this.section = SECTIONS.some((s) => s.id === asked) || isPiSection(asked) || isModSection(asked) || (isAccountSection(asked) && hasAccountPages()) ? asked : "look";
    this.picking = null; // "font" | "ui_font" | "wsl" while its list is open
    this.filter = "";
    this.fontInput = InputState.new({ placeholder: "Type to search fonts" });
    this.fontInput.on("change", (_e, cx) => { this.filter = this.fontInput.value(); cx.notify(); });
    this.renameInput = InputState.new();
    this.renameInput.on("focus", (_e, cx) => { this.renameFocused = true; cx.notify(); });
    this.renameInput.on("blur", (_e, cx) => { this.renameFocused = false; cx.notify(); });
    this.renameInput.on("change", (_e, cx) => { if (this.machineEdit?.action === "rename") this.machineEdit.name = this.renameInput.value(); cx.notify(); });
    this.renameInput.on("submit", (_e, cx) => {
      const edit = this.machineEdit;
      if (edit?.action === "rename") this.machineAction(edit.machine, "rename", cx, edit.name);
    });
    this.person = {};
    this.previews = Object.create(null);
    this.previewsOf = "";
    this.layoutTitles = Object.create(null);
    this.showData = false;
    this.machineList = null;
    this.machineLoading = false;
    this.machineError = null;
    this.machineBusy = {};
    this.machineResults = {};
    this.machineEdit = null;
    this.machineNotice = null;
    this.sleep = Object.create(null); // machine name (empty for local) -> loading, value, or error
    this.sleepNumbers = new Map();
    this.numberEdit = null;
    this.bodyScroll = ScrollHandle.new();
    this.lookNumbers = Object.fromEntries(Object.entries(LOOK_NUMBERS).map(([key, spec]) => [
      key,
      this.numberEditor(
        () => ({ ...spec, value: spec.read(settings()), unit: typeof spec.unit === "function" ? spec.unit() : spec.unit ?? "" }),
        (value, cx) => this.change((q) => {
          q[key] = spec.percent ? value / 100 : value;
          if (key === "ui_font_size") q.ui_font_size_unit = "pt";
        }, cx, key),
      ),
    ]));
    this.wslDistros = [];
    this.wslListError = null;
    this.herd = null;
    this.herdErrors = {};
    this.herdBusy = false;
    this.herdConfirm = null;
    this.stack = [];
    this.copied = null;
    this.settingsErrors = {};
    this.pendingSave = null;
    this.settingsRevision = 0;
    this.broken = false;
    this.readError = null;
    this._cx = cx;
    this.handle = cx.focus_handle();
    this.sectionHandle = cx.focus_handle();
    this.fontsPage = new FontsPage(this, cx);
    this.handle.focus();
    this.workflow = new WorkflowSettings(this);
    this.listenToHost(cx);
    if (this.section === "workflow") this.workflow.refresh(cx);
    // Pages drawn from a schema: one set of controls, and a source for each kind of page. The mods' pages come first
    // in the navigation; the Pi extensions group is last.
    this.controls = new SchemaControls(this);
    this.controls.start(cx);
    this.pi = new PiExtensionsSettings(this, this.controls);
    this.account = new AccountSettings(this, this.pi.accountTarget);
    this.mods = new ModSettings(this, this.controls);
    this.providers = [this.account, this.mods, this.pi];
    // The focused pane supplies a machine and optional project shortcut, not an editing scope.
    this.pi.start(cx, props()?.origin);
    this.mods.start(cx);
    this.account.start(cx);
    if (isAccountSection(this.section)) this.pi.activateAccount(cx);
    cx.spawn(async (cx) => {
      await this.load();
      if (this.section === "machines") await this.loadMachines(cx);
      cx.notify();
    });
    // After "Check now": follow the look (the answer comes from the app), then
    // "Up to date" for a moment.
    cx.timer.every(300, (cx) => {
      for (const source of this.providers) source.tick(cx);
      this.fontsPage.tick(cx);
      if (!this.asked) return;
      if (updates().checking) this.asked = Date.now();
      else if (Date.now() - this.asked >= 3000) this.asked = null;
      cx.notify();
    });
    cx.timer.every(3000, (cx) => {
      if (this.section === "workflow" && this.workflow.draft) this.workflow.refreshCatalog(cx);
      if (this.section !== "machines") return;
      cx.spawn(async (cx) => {
        await this.loadMachines(cx);
        cx.notify();
      });
    });
  }

  file() {
    return `${appHome()}/settings.json`;
  }

  // Each layout file may name itself and a picture of itself.
  loadPreviews(names, cx) {
    const key = names.join("\n");
    this.previewsOf = key;
    cx.spawn(async (cx) => {
      const previews = Object.create(null);
      const titles = Object.create(null);
      for (const name of names) {
        try {
          const { title, preview } = JSON.parse((await readTextFile(`${appHome()}/layouts/${name}.json`)) ?? "{}");
          if (typeof preview === "string" && preview) previews[name] = preview;
          if (typeof title === "string" && title.trim()) titles[name] = title.trim();
        } catch {}
      }
      if (this.previewsOf !== key) return;
      this.previews = previews;
      this.layoutTitles = titles;
      cx.notify();
    });
  }

  async load() {
    const revision = this.settingsRevision = (this.settingsRevision ?? 0) + 1;
    const raw = await readTextFile(this.file());
    let person = null;
    try {
      const parsed = JSON.parse(raw || "{}");
      if (isSettingsObject(parsed)) person = parsed;
    } catch {}
    if (this.settingsRevision === revision) {
      this.person = person ?? {};
      this.broken = person === null;
      this.readError = null;
    }
    return { raw, person };
  }

  // Changes settings.json the way an agent would: read, change, write back
  // only if nobody changed it meanwhile (else read again and redo). Says so
  // when it couldn't.
  change(edit, cx, control) {
    if (control) delete (this.settingsErrors ??= {})[control];
    cx.spawn(async (cx) => {
      const pending = (this.pendingSave ?? Promise.resolve()).then(() => this.save(edit));
      this.pendingSave = pending;
      const failed = await pending;
      if (this.pendingSave === pending) this.pendingSave = null;
      if (failed && control) this.settingsErrors[control] = [failed.title, failed.body].filter(Boolean).join(". ");
      else if (failed) notify({ ...failed, level: "error" });
      cx.notify();
    });
  }

  // The toast saying why `edit` wasn't written, or null once it is.
  async save(edit) {
    let error;
    for (let attempt = 0; attempt < 3; attempt++) {
      let raw, next, text;
      try {
        const snapshot = await this.load();
        raw = snapshot.raw;
        if (snapshot.person === null) return { title: "settings.json has errors: fix it first" };
        next = JSON.parse(raw || "{}");
        edit(next);
        const edits = settingsEdits(snapshot.person, next);
        text = null;
        if (edits.length) {
          if (typeof herdr._patchSettingsText !== "function") return { title: "This App version cannot save settings" };
          text = herdr._patchSettingsText(raw, JSON.stringify(edits));
        }
      } catch (e) {
        return { title: "Cannot read settings.json", body: String(e?.message ?? e) };
      }
      try {
        if (text !== null) await writeTextFile(this.file(), text, raw);
        this.person = next;
        this.broken = false;
        this.readError = null;
        this.settingsRevision = (this.settingsRevision ?? 0) + 1;
        return null;
      } catch (e) {
        error = e;
      }
    }
    return { title: "Not saved to settings.json", body: String(error?.message ?? error) };
  }

  // Host dismissals and deep links pass through the same draft guard as navigation.
  listenToHost(cx) {
    cx.spawn(async (cx) => {
      for (;;) this.hostCommand(await herdr.nextCommand(), cx);
    });
  }

  hostCommand(command, cx) {
    if (command === "settings.close") return this.close(cx);
    if (!command.startsWith("settings.section:")) return;
    let section;
    try { section = JSON.parse(command.slice("settings.section:".length)); }
    catch { return; }
    if (typeof section !== "string") return;
    const valid = SECTIONS.some(s => s.id === section) || isPiSection(section) || isModSection(section) ||
      (isAccountSection(section) && hasAccountPages());
    this.showSection(valid ? section : "look", cx);
  }

  close(cx) {
    const close = () => {
      for (const source of this.providers ?? []) source.close();
      closeOverlay(props().overlay);
    };
    if (this.section === "workflow" && cx) return this.workflow.requestLeave(close, cx);
    close();
  }

  // Pieces ---------------------------------------------------------------

  heading(t, text, count) {
    const role = typography("settings.heading");
    return h_flex().items_center().gap(uiSize(6)).px(uiSize(2)).pb(uiSize(8))
      .text_size(role.sizeDip).font_weight(role.weight).line_height(role.lineHeight).text_color(t.foreground)
      .child(text)
      .when(count !== undefined, (el) => el.child(div().text_color(t.muted).font_weight(typography("weights").medium).child(String(count))));
  }

  caption(t, text) {
    return div().px(uiSize(2)).pt(uiSize(8)).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(text);
  }

  rows(t, rows) {
    return v_flex().w_full().children(rows.map((row, i) => i ? row.border_t(1).border_color(t.border) : row));
  }

  card(t, rows) {
    return this.rows(t, rows).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface);
  }

  // A scroll handle reveals direct children. Give each focusable row its own
  // child, but preserve the enclosing card's border, corners and separators.
  scrollCardRows(t, rows) {
    return rows.map((row, i) => div()
      .w_full()
      .border_x(1)
      .border_color(t.border)
      .bg(t.surface)
      .when(i === 0, (el) => el.border_t(1).rounded_t(uiSize(11)))
      .when(i === rows.length - 1, (el) => el.border_b(1).rounded_b(uiSize(11)))
      .child(i ? row.border_t(1).border_color(t.border) : row));
  }

  group(t, title, rows, caption) {
    return v_flex().w_full()
      .child(this.heading(t, title))
      .child(this.card(t, rows))
      .when(Boolean(caption), (el) => el.child(this.caption(t, caption)));
  }

  // One setting: what it is on the left, the control on the right.
  row(t, title, about, control, numberEditor) {
    const errorKey = typeof numberEditor === "string" ? numberEditor : null;
    const error = errorKey ? this.settingsErrors?.[errorKey] : null;
    const rejection = errorKey ? null : numberEditor?.rejected;
    const detail = rejection ?? about;
    return h_flex()
      .w_full()
      .min_h(uiSize(52))
      .px(uiSize(16))
      .py(uiSize(12))
      .gap(uiSize(12))
      .items_center()
      .flex_wrap()
      .child(
        v_flex()
          .flex_grow(1)
          .flex_basis(130)
          .min_w(0)
          .gap(uiSize(3))
          .child(div().text_size(uiText.body).text_color(t.foreground).child(title))
          .when(Boolean(detail), (el) => el.child(div()
            .text_size(typography("settings.help").sizeDip).line_height(typography("settings.help").lineHeight)
            .text_color(rejection ? t.blocked : t.muted).child(detail)))
          .when(Boolean(error), (el) => el.child(div()
            .text_size(typography("settings.help").sizeDip).line_height(typography("settings.help").lineHeight)
            .text_color(t.blocked).child(error))),
      )
      .child(div().flex_none().max_w_full().child(control));
  }

  button(t, id, label, onClick) {
    return div()
      .id(id)
      .px(uiSize(12))
      .py(uiSize(5))
      .rounded(uiSize(7))
      .border_1()
      .border_color(t.border)
      .bg(t.raised)
      .text_size(uiText.body)
      .text_color(onClick ? t.foreground : t.dim)
      .when(Boolean(onClick), (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click(onClick))
      .child(label);
  }

  numberEditor(read, save) {
    const input = InputState.new({ text_align: "right" });
    const editor = { input, read, save, rejected: null };
    input.on("focus", (_e, cx) => {
      if (this.numberEdit?.editor === editor) return;
      if (this.numberEdit) this.finishNumber(this.numberEdit.editor, cx);
      const shown = read();
      this.numberEdit = { editor, shown };
      editor.rejected = null;
      const text = String(shown.value);
      input.set_value(text);
      input.set_selected_range({ start: 0, end: text.length });
      if (editor.scrollIndex !== undefined) this.bodyScroll.scroll_to_item(editor.scrollIndex);
      cx.notify();
    });
    input.on("blur", (_e, cx) => this.finishNumber(editor, cx));
    input.on("submit", (_e, cx) => {
      if (this.numberEdit?.editor !== editor) return;
      this.finishNumber(editor, cx);
      this.handle.focus();
    });
    return editor;
  }

  finishNumber(editor, cx, cancel = false) {
    const edit = this.numberEdit;
    if (edit?.editor !== editor) return;
    this.numberEdit = null;
    if (!cancel) {
      const shown = edit.shown;
      const draft = editor.input.value();
      if (draft.trim() !== String(shown.value)) {
        const value = parseNumber(draft, shown);
        if (value === null) {
          editor.rejected = rejectedNumber(shown);
        } else if (value !== shown.value * (shown.scale ?? 1)) {
          editor.save(value, cx);
        }
      }
    }
    cx.notify();
  }

  cancelNumber(cx) {
    if (!this.numberEdit) return;
    this.finishNumber(this.numberEdit.editor, cx, true);
    this.handle.focus();
  }

  // Plain Settings controls don't take focus on a click. Treat an outside press
  // like a blur without preventing the next control from receiving the click.
  numberArea(el, editor) {
    return el.when(this.numberEdit?.editor === editor, (el) => el.on_mouse_down_out((_e, cx) => {
      if (this.numberEdit?.editor !== editor) return;
      this.finishNumber(editor, cx);
      editor.input.blur();
    }));
  }

  // An explicit step/reset acts on the stored value, not on an uncommitted draft.
  numberButton(editor, action) {
    return (event, cx) => {
      if (this.numberEdit?.editor === editor) this.cancelNumber(cx);
      if (editor.rejected) {
        editor.rejected = null;
        cx.notify();
      }
      action(event, cx);
    };
  }

  // Keep the label in the layout so showing the editor doesn't move the buttons.
  // Leave the native input mounted so Tab can reach it even when the label shows.
  stepper(t, id, editor, onMinus, onPlus) {
    const b = (k, label, action) =>
      div()
        .id(`${id}-${k}`)
        .w(uiSize(28))
        .min_h(uiSize(28))
        .line_height(typography("legacy.stepperGlyph").lineHeight)
        .py(uiSize(2))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(uiText.heading)
        .text_color(t.muted)
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click(this.numberButton(editor, action))
        .child(label);
    const editing = this.numberEdit?.editor === editor;
    const shown = editing ? this.numberEdit.shown : editor.read();
    const off = editing ? null : shown.label;
    // Each half grows from its own text width, adding the same free space on
    // both sides. The display number and the input share that right edge.
    const digitText = String(shown.value);
    const digits = div().relative().flex().flex_grow(1).flex_shrink_0().self_stretch().items_center()
      .child(div().opacity(0).child(digitText))
      .when(!editing && !off, (el) => el.child(h_flex().absolute().inset_0().items_center()
        .child(div().w_full().text_right().child(digitText))))
      .child(Input.new(editor.input).absolute().inset_0().opacity(editing ? 1 : 0).cursor_text());
    const unit = div().flex_grow(1).flex_shrink_0().opacity(off ? 0 : 1);
    if (shown.unit) unit.child(shown.unit);

    return h_flex()
      .items_center()
      .rounded(uiSize(7))
      .border_1()
      .border_color(editor.rejected ? t.blocked : t.border)
      .bg(t.raised)
      .overflow_hidden()
      .child(b("minus", "\u2212", onMinus))
      .child(h_flex()
        .id(`${id}-value`)
        .relative()
        .min_w(uiSize(54))
        .self_stretch()
        .items_center()
        .px(uiSize(4))
        .text_size(uiText.body)
        .text_color(t.foreground)
        .cursor_text()
        .on_mouse_down("left", (_e, cx) => {
          if (!editing) editor.input.focus();
          // Outside the digits, the native input does not claim the press.
          // Keep the dialog's own mouse focus handler from taking it back.
          cx.stop_propagation();
        })
        .when(editing, (el) => el.child(div().absolute().inset_0().rounded(uiSize(4)).border_1().border_color(t.accent)))
        .child(digits)
        .child(unit)
        .when(Boolean(off), (el) => el.child(h_flex().absolute().inset_0().items_center().justify_center().child(off))))
      .child(b("plus", "+", onPlus));
  }

  toggle(t, id, on, onClick) {
    return div()
      .id(id)
      .w(uiSize(36))
      .h(uiSize(20))
      .rounded(uiSize(10))
      .p(uiSize(2))
      .cursor_pointer()
      .bg(on ? t.accent : t.hover)
      .flex()
      .when(on, (el) => el.justify_end())
      .on_click(onClick)
      .child(div().w(uiSize(16)).h(uiSize(16)).rounded(uiSize(8)).bg(on ? t.accent_foreground : t.muted));
  }

  // Look -----------------------------------------------------------------

  // A small drawing of each layout, in the theme's colors (as the welcome draws them).
  preview(t, name) {
    const row = () => div().flex().flex_row();
    const col = () => div().flex().flex_col();
    const term = (bg = t.background, edge = t.border) => div().flex_1().rounded(uiSize(2)).bg(bg).border_1().border_color(edge);
    const line = (w, c = t.dim) => div().h(uiSize(3)).w(w).flex_none().rounded(uiSize(2)).bg(c);
    const lines = (n, c) => col().gap(uiSize(4)).p(uiSize(5)).children([...Array(n)].map((_, i) => line(i % 2 ? 22 : 32, c)));
    const frame = (el) => el.size_full().rounded(uiSize(6)).overflow_hidden().border_1().border_color(t.border).bg(t.surface);
    if (name === "main")
      return frame(row()).bg(t.chrome)
        .child(col().w(uiSize(36)).child(lines(4)))
        .child(col().flex_1().min_w(0).pr(uiSize(5)).pb(uiSize(6))
          .child(row().h(uiSize(14)).items_end().gap(uiSize(4)).pl(uiSize(8))
            .child(div().w(uiSize(24)).h(uiSize(10)).rounded_t(3).bg(t.background))
            .child(line(14).self_center()))
          .child(row().flex_1().rounded(uiSize(3)).overflow_hidden().bg(t.background)
            .child(col().flex_1().border_r(1).border_color(t.border).child(lines(2)))
            .child(col().flex_1().child(lines(2)))));
    if (name === "terminals") {
      const card = () => col().flex_1().rounded(uiSize(4)).border_1().border_color("#2c2f34").bg("#17191c").child(row().h(uiSize(7)).px(uiSize(3)).items_center().border_b(1).border_color("#25282c").child(line(14, "#5d6168")));
      return frame(col())
        .bg("#131619")
        .p(uiSize(4))
        .gap(uiSize(4))
        .child(row().h(uiSize(10)).gap(uiSize(3)).p(uiSize(1)).rounded(uiSize(4)).bg("#1d1f22").child(div().w(uiSize(30)).rounded(uiSize(3)).bg("#34373c").border_1().border_color("#4a4d53")).child(div().w(uiSize(30))))
        .child(row().flex_1().gap(uiSize(4)).child(card()).child(card()));
    }
    // A layout of the person's own: a plain frame.
    return frame(col()).child(row().h(uiSize(11)).border_b(1).border_color(t.border)).child(row().flex_1().p(uiSize(4)).child(term()));
  }

  pickerTile(t, selected) {
    return v_flex().gap(uiSize(4)).p(uiSize(3)).rounded(uiSize(8)).border_2()
      .border_color(selected ? t.accent : "#00000000")
      .cursor_pointer()
      .hover((s) => s.bg(t.hover));
  }

  layoutTitle(name) {
    return this.layoutTitles?.[name] || (Object.hasOwn(LOOKS, name) ? LOOKS[name] : name);
  }

  layoutThumbnail(t, name, height) {
    const preview = this.previews[name];
    return div().w_full().h(uiSize(height)).overflow_hidden()
      .child(preview ? image(preview).w_full().h(height).rounded(uiSize(6)).border_1().border_color(t.border) : this.preview(t, name));
  }

  layoutTile(t, name, selected, title) {
    return this.pickerTile(t, selected)
      .id(`st-l-${name}`)
      .role("button")
      .accessibility_label(selected ? `${title}, in use` : title)
      .tooltip(title)
      .on_click((_e, cx) => {
        run("layout.switch", { name });
        cx.notify();
      });
  }

  layoutPicker(t, cx) {
    const current = shared("layout") ?? "main";
    // Shipped looks in the welcome's order, then the person's own; new files show up by themselves.
    const shipped = Object.keys(LOOKS);
    const rank = (n) => (shipped.includes(n) ? shipped.indexOf(n) : shipped.length);
    const names = [...layouts()].sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
    const details = names.includes(current) ? names : [...names, current];
    if (details.join("\n") !== this.previewsOf) this.loadPreviews(details, cx);
    const others = names.filter((name) => name !== current);
    const title = layout()?.title?.trim() || this.layoutTitle(current);
    const options = this.layoutOptionRows(t);
    const active = h_flex().w_full().px(uiSize(16)).py(uiSize(14)).gap(uiSize(16)).items_center().flex_wrap()
      .child(this.layoutTile(t, current, true, title).w(uiSize(162)).max_w_full().child(this.layoutThumbnail(t, current, 86)))
      .child(v_flex().flex_grow(1).flex_basis(125).min_w(0).gap(uiSize(5))
        .child(h_flex().items_center().flex_wrap().gap(uiSize(8))
          .child(div().text_size(uiText.heading).font_weight(typography("weights").label).text_color(t.foreground).child(title))
          .child(div().px(uiSize(7)).py(uiSize(2)).rounded(uiSize(6)).bg(t.hover).text_size(uiText.secondary).font_weight(typography("weights").medium).text_color(t.accent).child("In use")))
        .when(!options, (el) => el.child(div().text_size(uiText.secondary).text_color(t.muted).child("This layout has no options."))));
    return v_flex().w_full().gap(uiSize(26))
      .child(this.group(t, "Layout", options ? [active, options] : [active]))
      .when(others.length > 0, (el) => el.child(v_flex().w_full()
        .child(this.heading(t, "Other layouts", others.length))
        .child(h_flex().w_full().flex_wrap().gap(uiSize(6))
          .children(others.map((name) => {
            const title = this.layoutTitle(name);
            return this.layoutTile(t, name, false, title)
              .w(uiSize(98))
              .max_w_full()
              .child(this.layoutThumbnail(t, name, 50))
              .child(div().w_full().truncate().text_size(uiText.secondary).text_color(t.muted).child(title));
          })))));
  }

  layoutOptionRows(t) {
    const shown = layout();
    const unavailable = unavailableLayoutOptions();
    const entries = Object.entries(shown?.options ?? {}).filter(([, option]) => option.kind === "switch" || option.kind === "choice");
    if (!entries.length) return null;

    const name = shared("layout");
    const title = shown.title?.trim() || this.layoutTitle(name);
    const active = layoutOptions();
    const change = (key, edit, cx) => this.change((p) => {
      const layouts = p.layouts;
      const previous = layouts && Object.hasOwn(layouts, name) ? layouts[name] : undefined;
      const ensureMap = (object, path) => {
        if (object !== undefined && (!object || typeof object !== "object" || Array.isArray(object)))
          throw new Error(`${path} must be an object`);
      };
      ensureMap(layouts, "layouts");
      ensureMap(previous, `layouts.${name}`);
      const saved = previous && Object.hasOwn(previous, key) ? previous[key] : undefined;
      p.layouts = { ...layouts, [name]: { ...previous, [key]: edit(saved) } };
    }, cx, `layout:${name}:${key}`);

    return v_flex()
      .w_full()
      .child(h_flex().px(uiSize(16)).pt(uiSize(10)).gap(uiSize(8)).flex_wrap().items_center()
        .child(div().text_size(uiText.secondary).font_weight(typography("weights").medium).text_color(t.muted).child(`${title} options`))
        .child(div().text_size(uiText.secondary).text_color(t.muted).child("Only affects this layout.")))
      .child(this.rows(t, entries.map(([key, option]) => {
        const id = `st-opt-${key}`;
        const value = Object.hasOwn(active, key) ? active[key] : option.default;
        const availability = Object.hasOwn(unavailable, key) ? unavailable[key] : null;
        const blocked = availability?.blocked ?? {};
        const missing = [...new Set(Object.values(blocked).flat())].join(", ");
        const description = [option.description, missing && `Requires mod: ${missing}.`].filter(Boolean).join(" ");
        const isSwitch = option.kind === "switch";
        const choose = (value, cx) => change(key, () => isSwitch ? value === "on" : value, cx);
        if (isSwitch && !availability) {
          const control = this.toggle(t, id, value, (_e, cx) => change(key, (saved) => !(typeof saved === "boolean" ? saved : option.default), cx));
          return this.row(t, option.label, description, control, `layout:${name}:${key}`);
        }
        const choices = isSwitch ? [{ value: "off", label: "Off" }, { value: "on", label: "On" }] : option.choices;
        const control = this.layoutOptionPicker(t, id, choices, availability ? availability.active : value, choose, blocked);
        return this.row(t, option.label, description, control, `layout:${name}:${key}`);
      })));
  }

  layoutOptionPicker(t, id, choices, selected, choose, blocked) {
    return h_flex()
      .max_w(uiSize(256))
      .flex_wrap()
      .p(uiSize(2))
      .gap(uiSize(2))
      .rounded(uiSize(8))
      .border_1()
      .border_color(t.border)
      .bg(t.background)
      .children(
        choices.map(({ value, label }, index) => {
          const enabled = !Object.hasOwn(blocked, value);
          return div()
            .id(`${id}-${index}`)
            .max_w(uiSize(240))
            .truncate()
            .tooltip(label)
            .px(uiSize(12))
            .py(uiSize(4))
            .rounded(uiSize(6))
            .text_size(uiText.body)
            .when(selected === value, (el) => el.bg(t.raised).text_color(t.foreground).border_1().border_color(t.border))
            .when(selected !== value, (el) => el.text_color(enabled ? t.muted : t.dim))
            .when(enabled, (el) => el.cursor_pointer()
              .when(selected !== value, (el) => el.hover((s) => s.text_color(t.foreground)))
              .on_click((_e, cx) => choose(value, cx)))
            .child(label);
        }),
      );
  }

  appearancePicker(t, cx) {
    const now = this.person.appearance ?? null;
    return h_flex()
      .p(uiSize(2))
      .gap(uiSize(2))
      .rounded(uiSize(8))
      .border_1()
      .border_color(t.border)
      .bg(t.background)
      .children(
        APPEARANCES.map(([value, label]) =>
          div()
            .id(`st-ap-${label}`)
            .px(uiSize(12))
            .py(uiSize(4))
            .rounded(uiSize(6))
            .text_size(uiText.body)
            .cursor_pointer()
            .when(now === value, (el) => el.bg(t.raised).text_color(t.foreground).border_1().border_color(t.border))
            .when(now !== value, (el) => el.text_color(t.muted).hover((s) => s.text_color(t.foreground)))
            .on_click((_e, cx) =>
              this.change((p) => {
                if (value === null) delete p.appearance;
                else p.appearance = value;
              }, cx, "appearance"),
            )
            .child(label),
        ),
      );
  }

  themePicker(t, light) {
    const s = settings();
    const current = light ? s.theme_light : s.theme_dark;
    return h_flex()
      .max_w_full()
      .flex_wrap()
      .gap(uiSize(6))
      .children(
        // A theme named like a layout (themes/win98.json) is that layout's own.
        themes()
          .filter((x) => Boolean(x.light) === light && (x.name === shared("layout") || !layouts().includes(x.name)))
          .map(({ name, colors: c }) => {
          const on = name === current;
          const label = name.replace(/[-_]+/g, " ").replace(/(^|\s)\p{L}/gu, (initial) => initial.toUpperCase());
          const dot = (color) => div().w(uiSize(6)).h(uiSize(6)).rounded(uiSize(3)).bg(color);
          return this.pickerTile(t, on)
            .id(`st-t-${name}`)
            .role("button")
            .accessibility_label(label)
            .aria_selected(on)
            .tooltip(label)
            .w(uiSize(90))
            .on_click((_e, cx) => {
              run("app.theme", { name });
              cx.notify();
            })
            .child(
              v_flex()
                .h(uiSize(30))
                .w_full()
                .p(uiSize(5))
                .justify_end()
                .gap(uiSize(3))
                .rounded(uiSize(6))
                .border_1()
                .border_color(t.border)
                .bg(c.background)
                .child(div().h(uiSize(3)).w(uiSize(36)).rounded(uiSize(2)).bg(c.terminal_foreground))
                .child(h_flex().gap(uiSize(4)).child(dot(c.accent)).child(dot(c.ansi1)).child(dot(c.ansi2)).child(dot(c.ansi3)).child(dot(c.ansi5))),
            )
            .child(
              div().w_full().truncate().text_center().text_size(uiText.secondary).text_color(on ? t.foreground : t.muted).child(label),
            );
        }),
      );
  }

  // The font in use, written in itself; a click opens the list.
  fontButton(t, which, family, def) {
    const open = this.picking === which;
    const trigger = div()
      .id(`st-f-${which}`)
      .w(uiSize(200))
      .max_w_full()
      .px(uiSize(12))
      .py(uiSize(6))
      .rounded(uiSize(7))
      .border_1()
      .border_color(open ? t.accent : t.border)
      .bg(t.raised)
      .cursor_pointer()
      .hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => {
        this.picking = open ? null : which;
        this.filter = "";
        this.fontInput.set_value("");
        if (this.picking) this.fontInput.focus();
        else this.handle.focus();
        cx.notify();
      })
      .child(div().truncate().font_family(family).text_size(uiText.body).text_color(t.foreground).child(family));
    return Popup.new(`st-fp-${which}`, trigger)
      .when(open, (el) => el.content(this.fontList(t, which, def)));
  }

  fontList(t, which, def) {
    const q = this.filter.toLowerCase();
    const matches = fonts().filter((f) => f.toLowerCase().includes(q)).slice(0, 200);
    const choose = (name, cx) => {
      this.change((p) => {
        if (name === null) delete p[which];
        else p[which] = name;
      }, cx, which);
      this.picking = null;
      this.handle.focus();
      cx.notify();
    };
    const item = (id, label, family, onClick) =>
      div()
        .id(id)
        .px(uiSize(10))
        .py(uiSize(5))
        .rounded(uiSize(6))
        .cursor_pointer()
        .hover((s) => s.bg(t.hover))
        .on_click(onClick)
        .child(div().font_family(family).text_size(uiText.body).text_color(t.foreground).child(label));
    return v_flex()
      .id(`st-font-list-${which}`)
      .w(uiSize(360))
      .on_mouse_down_out((_e, cx) => {
        this.picking = null;
        this.handle.focus();
        cx.notify();
      })
      .rounded(uiSize(8))
      .border_1()
      .border_color(t.border)
      .bg(t.background)
      // Let the child's native scroll run before stopping the page's wheel event.
      .on_scroll_wheel((_e, cx) => cx.stop_propagation())
      .child(
        div()
          .px(uiSize(12))
          .py(uiSize(8))
          .border_b(1)
          .border_color(t.border)
          .text_size(uiText.body)
          .child(Input.new(this.fontInput).h(uiSize(28)).text_color(t.foreground)),
      )
      .child(
        div()
          .id(`st-fl-${which}`)
          .h(uiSize(200))
          .p(uiSize(4))
          .overflow_y_scrollbar()
          .when(!q, (el) => el.child(item(`st-fd-${which}`, `Default (${def})`, def, (_e, cx) => choose(null, cx))))
          .children(matches.map((f, i) => item(`st-fi-${which}-${i}`, f, f, (_e, cx) => choose(f, cx)))),
      );
  }

  look(t, cx) {
    const s = settings();
    const p = this.person;
    // Numbers come back from the host as 32-bit floats: 1.1 reads as 1.100000023841858.
    const same = (a, b) => (typeof a === "number" && typeof b === "number" ? Math.abs(a - b) < 1e-4 : a === b);
    const own = (key, composed, def) => !same(p[key] ?? def, composed);
    const size = (key, value, d, min, max, cx) => this.change((q) => (q[key] = Math.max(min, Math.min(max, (q[key] ?? value) + d))), cx, key);
    const step = (key, value, d, lo, hi, cx) => this.change((q) => (q[key] = Math.round(Math.max(lo, Math.min(hi, (q[key] ?? value) + d)) * 100) / 100), cx, key);
    const numbers = this.lookNumbers;
    const fontRow = (which, title, family, def, sizeNow) => {
      const sizeKey = `${which}_size`;
      const isInterface = which === "ui_font";
      const editor = numbers[sizeKey];
      const { min, max } = LOOK_NUMBERS[sizeKey];
      return this.row(
        t,
        title,
        own(which, family, def) ? "This layout sets its own family; yours shows in the others." : null,
        this.numberArea(h_flex()
          .max_w_full()
          .flex_wrap()
          .gap(uiSize(8))
          .items_center()
          .child(this.fontButton(t, which, family, def))
          .child(this.stepper(t, `st-${sizeKey}`, editor,
            (_e, cx) => size(sizeKey, sizeNow, -1, min, max, cx),
            (_e, cx) => size(sizeKey, sizeNow, 1, min, max, cx)))
          .when(isInterface, (el) => el.child(this.button(t, "st-ui-font-size-reset", "Reset",
            p.ui_font_size == null ? null : this.numberButton(editor,
              (_e, cx) => this.change((q) => { delete q.ui_font_size; }, cx, "ui_font_size"))))), editor),
        editor,
      );
    };
    const weight = LOOK_NUMBERS.font_weight;
    const fontRows = [
      this.row(
        t,
        "Zoom",
        "Everything: terminals, panels, text.",
        this.numberArea(h_flex()
          .gap(uiSize(8))
          .items_center()
          .child(this.stepper(t, "st-zoom", numbers.zoom, () => run("app.zoom_out"), () => run("app.zoom_in")))
          .child(this.button(t, "st-zoom-reset", "Reset", this.numberButton(numbers.zoom, () => run("app.zoom_reset")))), numbers.zoom),
        numbers.zoom,
      ),
      fontRow("font", "Terminal font", s.font_family, s.font_defaults.terminalFamily, s.font_size),
      this.row(
        t,
        "Terminal font weight",
        own("font_weight", s.font_weight, s.font_defaults.terminalWeight) ? "This layout sets its own; yours shows in the others." : `Bold text is ${s.font_weight_bold} (font_weight_bold in settings.json).`,
        this.numberArea(this.stepper(t, "st-font_weight", numbers.font_weight,
          (_e, cx) => step("font_weight", s.font_weight, -100, weight.min, weight.max, cx),
          (_e, cx) => step("font_weight", s.font_weight, 100, weight.min, weight.max, cx)), numbers.font_weight),
        numbers.font_weight,
      ),
      ...[
        ["terminal_line_height", "Terminal line height"],
        ["terminal_cell_width", "Terminal cell width"],
        ["terminal_scroll_speed", "Terminal scroll speed"],
      ].map(([key, title]) => {
        const { min, max, step } = LOOK_NUMBERS[key];
        const by = (d) => (_e, cx) => this.change((q) => (q[key] = Math.max(min / 100, Math.min(max / 100, Math.round(Math.round(((q[key] ?? s[key]) + d) / step) * step * 100) / 100))), cx, key);
        return this.row(
          t, title,
          own(key, s[key], 1) ? "This layout sets its own; yours shows in the others." : null,
          this.numberArea(this.stepper(t, `st-${key}`, numbers[key], by(-step), by(step)), numbers[key]),
          numbers[key],
        );
      }),
      fontRow("ui_font", "Interface font", s.ui_font_family, s.font_defaults.interfaceFamily, s.ui_font_size_pt),
    ];
    // Layout, Theme, Fonts and the Size and fonts heading precede these rows.
    for (const [index, key] of ["zoom", "font_size", "font_weight", "terminal_line_height", "terminal_cell_width",
      "terminal_scroll_speed", "ui_font_size"].entries()) numbers[key].scrollIndex = index + 4;
    return [
      this.layoutPicker(t, cx).mb(uiSize(26)),
      this.group(t, "Theme", [
        this.row(t, "Appearance", "Light or dark, or as your system is now.", this.appearancePicker(t, cx), "appearance"),
        this.row(t, "Dark", null, this.themePicker(t, false)),
        this.row(t, "Light", null, this.themePicker(t, true)),
      ], "For the layout you're in: each layout keeps its own light and dark theme.").mb(uiSize(26)),
      this.fontsPage.lookCard(t),
      this.heading(t, "Size and fonts"),
      ...this.scrollCardRows(t, fontRows),
    ];
  }

  keyboard(t) {
    const choices = [
      ["auto", "Automatic (Alt on US keyboards)"],
      ["on", "Alt"],
      ["off", "Types characters"],
      ["left", "Left Option is Alt"],
      ["right", "Right Option is Alt"],
    ];
    const rows = choices.map(([value, label], i) => {
      const on = (this.person.option_as_alt ?? "auto") === value;
      return h_flex()
        .id(`st-option-${value}`)
        .gap(uiSize(10))
        .min_h(uiSize(52))
        .px(uiSize(16))
        .py(uiSize(12))
        .items_center()
        .when(i === 0, (el) => el.rounded_t(10))
        .when(i === choices.length - 1, (el) => el.rounded_b(10))
        .cursor_pointer()
        .hover((s) => s.bg(t.hover))
        .on_click((_e, cx) => this.change((p) => { p.option_as_alt = value; }, cx, "option"))
        .child(div().text_color(on ? t.accent : t.muted).child(on ? "◉" : "○"))
        .child(div().text_size(uiText.body).text_color(t.foreground).child(label));
    });
    if (this.settingsErrors?.option) rows.push(div().px(uiSize(16)).py(uiSize(8)).child(this.notice(t, this.settingsErrors.option)));
    return this.group(t, "Option key", rows, "Use Option for terminal shortcuts or to type accents and special characters.");
  }

  // Machines -------------------------------------------------------------

  async loadMachines(cx) {
    if (this.machineLoading) return;
    this.machineLoading = true;
    if (!this.sleep[""]) this.readSleep("", cx);
    if (window()?.platform === "windows") {
      try {
        const w = await exec("wsl.exe", ["--list", "--quiet"]);
        if (w.code !== 0) throw new Error(w.stderr || w.stdout || `wsl.exe exited with ${w.code}`);
        this.wslListError = null;
        this.wslDistros = w.stdout
          .split(/\r?\n/)
          .map((s) => s.replace(/\0/g, "").trim())
          .filter((s, i, all) => s && !["docker-desktop", "docker-desktop-data"].includes(s.toLowerCase()) && all.findIndex((d) => d.toLowerCase() === s.toLowerCase()) === i);
      } catch (e) { this.wslListError = `Couldn't list WSL distros: ${String(e)}`; }
    }
    try {
      const r = await hc(["machine", "ls", "--json"]);
      if (r.code !== 0) throw new Error(r.stderr || r.stdout || "Couldn't read machines.");
      const list = JSON.parse(r.stdout).machines;
      if (!Array.isArray(list)) throw new Error("Couldn't read machines.");
      this.machineList = list.filter((m) => !m.temporary);
      for (const machine of ["", ...this.machineList.map((m) => m.name)]) {
        if (!this.sleep[machine]) this.readSleep(machine, cx);
      }
      this.machineError = null;
    } catch (e) {
      this.machineError = String(e);
    } finally {
      this.machineLoading = false;
    }
  }

  readSleep(machine, cx, value) {
    if (this.sleep[machine]?.busy) return;
    this.sleep[machine] = { ...this.sleep[machine], busy: true, error: null };
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const options = machine ? { on: machine } : {};
        if (value !== undefined) options.sleep_after = value;
        const result = await sleepSettings(options);
        if (!Number.isSafeInteger(result.sleep_after) || result.sleep_after < 0) throw new Error("Invalid timeout returned by core");
        this.sleep[machine] = { value: result.sleep_after };
        if (!this.sleepNumbers.has(machine)) this.sleepNumbers.set(machine, this.numberEditor(
          () => sleepNumber(this.sleep[machine].value),
          (value, cx) => this.readSleep(machine, cx, value),
        ));
      } catch (e) {
        this.sleep[machine] = { ...this.sleep[machine], busy: false, error: String(e?.message ?? e) };
      }
      cx.notify();
    });
  }

  sleepRow(t, machine) {
    const entry = this.sleep[machine];
    let control;
    if (!entry || entry.busy) control = div().text_size(uiText.body).text_color(t.dim).child("Loading…");
    else if (entry.error) control = this.button(t, `st-sleep-retry-${machine || "local"}`, "Retry", (_e, cx) => this.readSleep(machine, cx));
    else {
      const seconds = entry.value;
      const editor = this.sleepNumbers.get(machine);
      control = this.numberArea(h_flex().gap(uiSize(6)).items_center()
        .child(this.button(t, `st-sleep-off-${machine || "local"}`, "Turn off",
          seconds > 0 ? this.numberButton(editor, (_e, cx) => this.readSleep(machine, cx, 0)) : undefined))
        .child(this.stepper(t, `st-sleep-${machine || "local"}`, editor,
          (_e, cx) => this.readSleep(machine, cx, Math.max(0, seconds - 60)),
          (_e, cx) => this.readSleep(machine, cx, Math.min(Number.MAX_SAFE_INTEGER, seconds + 60)))), editor);
    }
    return this.row(t, "Sleep after", entry?.error ?? "Sleep frees memory when agents are idle. Off keeps them awake.", control, this.sleepNumbers.get(machine));
  }

  machineAction(machine, action, cx, name) {
    if (this.machineBusy[machine]) return;
    if (action === "rename" && (!name?.trim() || name.trim() === machine)) return;
    this.machineBusy[machine] = action;
    delete this.machineResults[machine];
    this.machineEdit = null;
    this.handle.focus();
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const args = ["machine", action, machine];
        if (action === "rename") args.push(name.trim());
        const r = await hc(args);
        let payload = null;
        try { payload = JSON.parse(r.stdout || r.stderr); } catch {}
        if (r.code !== 0) throw new Error(payload?.error?.message || (r.stderr || r.stdout || "It didn't work.").trim());
        const message = action === "update"
          ? `Updated ${machine}${payload?.version ? ` to hc ${payload.version}` : ""}; its terminals kept running.`
          : action === "rename" ? `Renamed ${machine} to ${name.trim()}.` : `Removed ${machine}; its terminals keep running there.`;
        if (action === "update") this.machineResults[machine] = { message, ok: true };
        else this.machineNotice = message;
      } catch (e) {
        this.machineResults[machine] = { message: String(e), ok: false };
      } finally {
        delete this.machineBusy[machine];
      }
      await this.loadMachines(cx);
      cx.notify();
    });
  }

  olderCore(remote, local) {
    const parse = (v) => /^(\d+)\.(\d+)\.(\d+)(?:-([^+]+))?(?:\+.*)?$/.exec(v ?? "");
    const a = parse(remote), b = parse(local);
    if (!a || !b) return false;
    for (let i = 1; i <= 3; i++) {
      if (+a[i] !== +b[i]) return +a[i] < +b[i];
    }
    if (!a[4] || !b[4]) return Boolean(a[4] && !b[4]);
    const x = a[4].split("."), y = b[4].split(".");
    for (let i = 0; i < Math.max(x.length, y.length); i++) {
      if (x[i] === y[i]) continue;
      if (x[i] === undefined || y[i] === undefined) return x[i] === undefined;
      const xn = /^\d+$/.test(x[i]), yn = /^\d+$/.test(y[i]);
      return xn && yn ? +x[i] < +y[i] : xn !== yn ? xn : x[i] < y[i];
    }
    return false;
  }

  machineRow(t, m, localVersion) {
    const busy = this.machineBusy[m.name];
    const edit = this.machineEdit?.machine === m.name ? this.machineEdit : null;
    const state = String(m.state ?? "unknown").replace(/[_-]/g, " ");
    const color = ["connected", "online"].includes(m.state) ? t.ansi2 : ["connecting", "reconnecting"].includes(m.state) ? t.working : t.blocked;
    const result = this.machineResults[m.name];
    const controls = h_flex().max_w_full().flex_wrap().gap(uiSize(6)).items_center();
    if (busy) controls.child(svg("mods/workspace-chrome/spinner.svg").size(uiSize(12)).text_color(t.working).spin(900)).child(div().text_size(uiText.secondary).text_color(t.muted).child(busy === "update" ? "Updating…" : busy === "rename" ? "Renaming…" : "Removing…"));
    else {
      if (this.olderCore(m.version, localVersion)) controls.child(this.button(t, `st-m-update-${m.name}`, "Update", (_e, cx) => this.machineAction(m.name, "update", cx)));
      for (const [action, label] of [["rename", "Rename"], ["rm", "Remove"]]) {
        controls.child(this.button(t, `st-m-${action}-${m.name}`, label, (_e, cx) => {
          this.machineEdit = { machine: m.name, action, name: m.name };
          if (action === "rename") {
            this.renameInput.set_value(m.name);
            this.renameInput.set_selected_range({ start: 0, end: encodeURIComponent(m.name).replace(/%[0-9A-F]{2}/g, "_").length });
            this.renameFocused = true;
            this.renameInput.focus();
          }
          cx.notify();
        }));
      }
    }
    const row = v_flex().w_full().min_h(uiSize(52)).px(uiSize(16)).py(uiSize(12)).gap(uiSize(8))
      .child(h_flex().gap(uiSize(10)).items_center().flex_wrap()
        .child(div().w(uiSize(7)).h(uiSize(7)).flex_none().rounded(uiSize(4)).bg(color))
        .child(v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(uiSize(3))
          .child(div().text_size(uiText.body).text_color(t.foreground).child(m.name))
          .child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(`${m.target ?? ""} · ${state} · ${m.version ? `hc ${m.version}` : "hc version unknown"}`)))
        .when(m.keeps_running_after_logout === false, el => el.child(div().id(`st-m-logout-${m.name}`)
          .text_color(t.blocked).cursor_pointer().tooltip("Agents stop when you disconnect. Click for the fix.")
          .on_click(() => run("mod.open", { name: "machine-add" })).child("⚠")))
        .child(controls.flex_none()));
    row.child(this.sleepRow(t, m.name));
    if (m.state === "needs_login") {
      const command = `hc machine login ${m.name}`;
      row.child(v_flex().gap(uiSize(5))
        .child(div().text_size(uiText.body).text_color(t.blocked).child("needs a login: run"))
        .child(h_flex().gap(uiSize(8)).items_center()
          .child(div().flex_1().min_w(0).text_size(uiText.body).text_color(t.foreground).child(command))
          .child(this.button(t, `st-m-login-copy-${m.name}`, this.copiedLogin === command ? "Copied" : "Copy", (_e, cx) => {
            cx.write_to_clipboard(command);
            this.copiedLogin = command;
            cx.notify();
          }))));
    }
    if (busy === "update") row.child(div().text_size(uiText.body).text_color(t.dim).child("Copying this computer's herdr-core. Its terminals keep running."));
    if (edit && !busy) {
      const cancel = this.button(t, `st-m-cancel-${m.name}`, "Cancel", (_e, cx) => { this.machineEdit = null; this.handle.focus(); cx.notify(); });
      if (edit.action === "rm") row.child(v_flex().gap(uiSize(8))
        .child(div().text_size(uiText.body).text_color(t.muted).child(`Remove ${m.name}? Its terminals keep running there.`))
        .child(h_flex().gap(uiSize(6)).child(cancel).child(this.button(t, `st-m-confirm-${m.name}`, "Remove machine", (_e, cx) => this.machineAction(m.name, "rm", cx)))));
      else row.child(v_flex().gap(uiSize(6))
        .child(div().text_size(uiText.secondary).text_color(t.dim).child("New name (addresses using the old name stop working)"))
        .child(h_flex().gap(uiSize(6)).items_center()
          .child(Input.new(this.renameInput).flex_1().min_w(0).h(uiSize(32)).px(uiSize(10)).rounded(uiSize(7)).border_1().border_color(this.renameFocused ? t.accent : t.input).bg(t.background).text_size(uiText.body).text_color(t.foreground))
          .child(cancel).child(this.button(t, `st-m-save-${m.name}`, "Save", (_e, cx) => this.machineAction(m.name, "rename", cx, edit.name)))));
    }
    if (result) row.child(div().text_size(uiText.body).text_color(result.ok ? t.ansi2 : t.blocked).child(result.message));
    return row;
  }

  selectWsl(value, cx) {
    const now = this.person.wsl ?? null;
    this.picking = null;
    this.handle.focus();
    if (now === value) {
      cx.notify();
      return;
    }
    // Saved at once: the next start applies it, and Setup installs hc or offers a retry there.
    this.change((p) => {
      const switching = Boolean(p.wsl) !== Boolean(value);
      // A Windows core path cannot run under WSL; a WSL path cannot run on Windows.
      if (switching && (value === null || /^[a-z]:/i.test(p.core ?? "") || (p.core ?? "").includes("\\"))) delete p.core;
      if (value === null) delete p.wsl;
      else p.wsl = value;
    }, cx);
  }

  wslButton(t) {
    const open = this.picking === "wsl";
    const label = this.person.wsl ? `${this.person.wsl} (WSL)` : "Windows";
    const trigger = h_flex()
      .id("st-wsl-button")
      .min_w(uiSize(140))
      .px(uiSize(12))
      .py(uiSize(5))
      .gap(uiSize(8))
      .items_center()
      .justify_between()
      .rounded(uiSize(7))
      .border_1()
      .border_color(open ? t.accent : t.border)
      .bg(t.raised)
      .cursor_pointer()
      .hover((s) => s.bg(t.hover))
      .child(div().text_size(uiText.body).text_color(t.foreground).child(label))
      .child(svg("mods/workspace-chrome/chevron-down.svg").size(uiSize(12)).text_color(t.muted));
    trigger.on_click((_e, cx) => {
      this.picking = open ? null : "wsl";
      if (open) this.handle.focus();
      cx.notify();
    });
    return Popup.new("st-wsl-popover", trigger)
      .when(open, (el) => el.content(this.wslList(t)));
  }

  wslList(t) {
    const now = this.person.wsl ?? null;
    const distros = [...this.wslDistros];
    if (now && !distros.includes(now)) distros.unshift(now);
    const choices = [[null, "Windows"], ...distros.map((d) => [d, `${d} (WSL)`])];
    return v_flex()
      .id("st-wsl-list")
      .min_w(uiSize(140))
      .mt(uiSize(4))
      .p(uiSize(4))
      .rounded(uiSize(8))
      .border_1()
      .border_color(t.border)
      .bg(t.popover)
      .shadow_md()
      .children(
        choices.map(([value, label]) => {
          const on = now === value;
          return h_flex()
            .id(`st-wsl-${value ?? "windows"}`)
            .px(uiSize(10))
            .py(uiSize(6))
            .gap(uiSize(12))
            .items_center()
            .justify_between()
            .rounded(uiSize(6))
            .cursor_pointer()
            .hover((s) => s.bg(t.hover))
            .on_click((_e, cx) => this.selectWsl(value, cx))
            .child(div().text_size(uiText.body).text_color(on ? t.foreground : t.muted).child(label))
            .when(on, (el) => el.child(svg("mods/workspace-chrome/check.svg").size(uiSize(12)).text_color(t.accent)));
        }),
      );
  }

  machines(t) {
    const version = updates().core.version;
    const activeWsl = settings()?.wsl ?? null;
    const selectedWsl = this.person.wsl ?? null;
    const hasWsl = window()?.platform === "windows" && (this.wslDistros.length > 0 || Boolean(selectedWsl) || Boolean(activeWsl));
    const connected = Boolean(version);
    const pendingRestart = hasWsl && selectedWsl !== activeWsl;
    const localAbout = `${activeWsl ? `WSL (${activeWsl}) · ` : ""}${connected || !hasWsl ? "Connected · " : ""}${version ? `hc ${version}` : "hc version unknown"}${pendingRestart ? ` · Restart to switch to ${selectedWsl ?? "Windows"}` : ""}`;
    const restartBtn = div()
      .id("st-wsl-restart")
      .px(uiSize(12))
      .py(uiSize(5))
      .rounded(uiSize(7))
      .cursor_pointer()
      .bg(t.accent)
      .text_color(t.accent_foreground)
      .text_size(uiText.body)
      .font_weight(typography("weights").label)
      .hover((s) => s.opacity(0.9))
      .on_click(() => run("app.restart"))
      .child("Restart");
    const statusDot = div().w(uiSize(7)).h(uiSize(7)).rounded(uiSize(4)).bg(t.ansi2);
    const localControl = hasWsl
      ? h_flex()
          .gap(uiSize(8))
          .items_center()
          .child(this.wslButton(t))
          .when(pendingRestart, (el) => el.child(restartBtn))
          .when(connected, (el) => el.child(statusDot))
      : statusDot;
    const rows = [
      this.row(t, "This computer", localAbout, localControl).id("st-local-machine"),
      this.sleepRow(t, ""),
      ...(hasWsl && this.wslListError ? [this.row(t, "WSL", this.wslListError, div())] : []),
      ...(this.machineList ?? []).map((m) => this.machineRow(t, m, version)),
    ];
    const footer = v_flex().w_full().min_h(uiSize(52)).px(uiSize(16)).py(uiSize(12)).gap(uiSize(8)).justify_center()
      .when(this.machineList === null && !this.machineError, (el) => el.child(h_flex().gap(uiSize(8)).items_center().child(svg("mods/workspace-chrome/spinner.svg").size(uiSize(12)).text_color(t.working).spin(900)).child(div().text_size(uiText.secondary).text_color(t.muted).child("Reading machines…"))))
      .when(this.machineList?.length === 0, (el) => el.child(div().text_size(uiText.secondary).text_color(t.muted).child("No other machines yet.")))
      .when(Boolean(this.machineError), (el) => el.child(div().text_size(uiText.secondary).text_color(t.blocked).child(this.machineError)))
      .when(Boolean(this.machineNotice), (el) => el.child(div().text_size(uiText.secondary).text_color(t.ansi2).child(this.machineNotice)))
      .child(h_flex().child(this.button(t, "st-m-add", "Add a machine", () => run("mod.open", { name: "machine-add" }))));
    const localSleep = this.sleepNumbers.get("");
    if (localSleep) localSleep.scrollIndex = 2;
    const remoteStart = rows.length - (this.machineList?.length ?? 0) + 1;
    this.machineList?.forEach((machine, index) => {
      const editor = this.sleepNumbers.get(machine.name);
      if (editor) editor.scrollIndex = remoteStart + index;
    });
    return [
      this.heading(t, "Machines"),
      ...this.scrollCardRows(t, [...rows, footer]),
      this.caption(t, "Your computers, reached over ssh. Their terminals keep running when you disconnect."),
    ];
  }

  // Alerts ---------------------------------------------------------------

  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
    const file = (f) => (f ? f.split(/[\\/]/).pop() : "Herdr's sound");
    return this.group(t, "Sounds", [
      this.row(
          t,
          "Play sounds",
          "When an agent needs you, and when one finishes while you're not looking. A note shows in the corner either way.",
          this.toggle(t, "st-sounds", on, (_e, cx) => this.change((p) => (p.sounds = { ...(p.sounds ?? {}), enabled: !on }), cx)),
      ),
      this.row(t, "An agent needs you", file(sounds.blocked), this.button(t, "st-play-blocked", "Play", () => playSound("blocked"))),
      this.row(t, "An agent finished", file(sounds.done), this.button(t, "st-play-done", "Play", () => playSound("done"))),
    ], "Want your own sounds? Ask your agent to set sounds.done and sounds.blocked in settings.json to an MP3.");
  }

  // Updates --------------------------------------------------------------

  updates(t) {
    const u = updates();
    const at = (secs) => {
      const d = new Date(secs * 1000);
      return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    };
    const checked = u.checked ? ` Checked at ${at(u.checked)}.` : "";
    const result = u.checking ? "Checking\u2026" : u.checked
      ? `Up to date.${checked}`
      : "No successful check. Check your connection and try again.";
    // Pressed: "Checking\u2026" while it looks, then "Up to date" for a moment
    // (a find changes the row instead). One per row: an element shows once.
    const asked = this.asked && Date.now() - this.asked < 3000;
    const check = (id) =>
      !u.checks
        ? null
        : u.checking && this.asked
          ? div().px(uiSize(12)).py(uiSize(5)).text_size(uiText.body).text_color(t.dim).child("Checking\u2026")
          : asked && u.checked && !u.checking
            ? div().px(uiSize(12)).py(uiSize(5)).text_size(uiText.body).text_color(t.ansi2).child("\u2713 Up to date")
            : this.button(t, id, "Check now", (_e, cx) => {
                this.asked = Date.now();
                run("app.check_updates");
                cx.notify();
              });
    const primary = (id, label, f) =>
      div().id(id).px(uiSize(12)).py(uiSize(5)).rounded(uiSize(7)).cursor_pointer().bg(t.accent).text_color(t.accent_foreground).text_size(uiText.body).font_weight(typography("weights").label).hover((s) => s.opacity(0.9)).on_click(f).child(label);
    const app = !u.app.updates
      ? ["A build from source: it updates with git, not here.", null]
      : u.app.ready
        ? [`${u.app.ready} is ready. Restart to switch now; it also switches when you quit.`, primary("st-app-update", "Restart to update", () => run("app.update"))]
        : [result, check("st-check-app")];
    const c = u.core;
    const failure = !c.managed && !c.updating && c.error;
    const core = c.managed
      ? [`Managed by ${c.managed}: update it there.${c.ready ? ` ${c.ready} is available.` : ""}`, u.checks ? check("st-check-core") : null]
      : c.updating
        ? ["Updating\u2026 your terminals keep running.", null]
        : failure
          ? ["The update failed.", primary("st-core-retry", "Try again", () => run("app.update_core"))]
          : c.ready
            ? [`${c.ready} is ready. Your terminals keep running through it.`, primary("st-core-update", "Update herdr-core", () => run("app.update_core"))]
            : u.checks
              ? [result, check("st-check-core")]
              : ["Not checked: a build from source looks for no updates.", null];
    return v_flex().w_full().gap(uiSize(26))
      .child(this.group(t, "Herdr", [
        this.row(t, `Herdr ${u.app.version}`, app[0], h_flex().max_w_full().flex_wrap().gap(uiSize(8))
          .child(this.button(t, "st-whats-new", "What's new", () => { closeOverlay(props()?.overlay); run("app.whats_new"); }))
          .when(Boolean(app[1]), (el) => el.child(app[1]))),
      ]))
      .child(this.group(t, "herdr-core", [
        this.row(t, `herdr-core ${c.version ?? ""}`, core[0], core[1] ?? div()),
        ...(failure ? [this.updateLog(t, c.error)] : []),
      ], "Herdr looks for both every hour and tells you in the corner. herdr-core runs your terminals, so they keep running through its updates."));
  }


  updateLog(t, message) {
    const code = typography("settings.code");
    return div().id("st-core-update-log").w_full().min_w(0).px(uiSize(16)).py(uiSize(10))
      .font_family(code.family).text_size(code.sizeDip).font_weight(code.weight)
      .line_height(code.lineHeight).text_color(t.muted).child(message);
  }

  // Privacy --------------------------------------------------------------

  // A report as it goes out, one line per line of JSON.
  report(t, id, title, about, report) {
    const lines = JSON.stringify(report, null, 2).split("\n");
    const code = typography("settings.code");
    return v_flex()
      .w_full()
      .px(uiSize(16))
      .py(uiSize(12))
      .gap(uiSize(4))
      .child(div().text_size(uiText.body).text_color(t.foreground).child(title))
      .when(Boolean(about), (el) => el.child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(about)))
      .child(
        v_flex()
          .id(id)
          .mt(uiSize(4))
          .w_full()
          .min_w(0)
          .p(uiSize(10))
          .rounded(uiSize(8))
          .border_1()
          .border_color(t.border)
          .bg(t.background)
          .children(lines.map((l) => div().font_family(code.family).text_size(code.sizeDip).font_weight(code.weight)
            .line_height(code.lineHeight).text_color(t.muted).child(l || " "))),
      );
  }

  integrations(t) {
    const workflow = this.person.workflow_enabled !== false;
    const usage = this.person.usage_enabled !== false;
    return v_flex().w_full()
      .child(this.heading(t, "Integrations"))
      .child(this.row(t, "Workflow", "Agent tools and Herdr prompt context. Edit roles in Workflow. Reload running Pi sessions to apply changes.", this.toggle(t, "st-workflow", workflow, (_e, cx) => this.change(p => { p.workflow_enabled = !workflow; }, cx))))
      .child(this.row(t, "Usage", "Record model tokens and costs locally and show the Usage panel. Turning this off keeps existing records and stops new recording; disabled periods are not imported later.", this.toggle(t, "st-usage", usage, (_e, cx) => this.change(p => { p.usage_enabled = !usage; }, cx))))
      .child(div().pt(uiSize(14)).text_size(uiText.body).text_color(t.dim).child("Applies to every connected machine and to other machines when they reconnect. Usage recording is separate from anonymous usage sharing in Privacy."));
  }
  privacy(t) {
    const s = telemetry();
    const on = s ? s.setting : this.person.telemetry !== false;
    const at = (secs) => new Date(secs * 1000).toLocaleString();
    const why = s?.off_because ? `Off for now: ${s.off_because} is set where Herdr started.` : null;
    const rows = [
      this.row(
          t,
          "Share anonymous usage data",
          why ?? "Once a day: which agents and features you use, how many spaces and tabs, your system and Herdr's version. Never what's in your terminals, never names of files, folders or projects.",
          this.toggle(t, "st-telemetry", on, (_e, cx) =>
            this.change((p) => {
              if (on) p.telemetry = false;
              else delete p.telemetry;
            }, cx, "telemetry"),
          ),
          "telemetry",
      ),
      this.row(
          t,
          "What we send",
          s && !s.sends ? "This build never sends: it's built from source. You can still see what a release would send." : "Exactly what leaves your computer, word for word.",
          this.button(t, "st-telemetry-show", this.showData ? "Hide" : "Show", (_e, cx) => {
            this.showData = !this.showData;
            cx.notify();
          }),
      ),
    ];
    if (!this.showData) return this.group(t, "Usage data", rows);
    if (!s?.enabled) return this.group(t, "Usage data", rows, "Nothing is collected or sent while it's off.");
    rows.push(...s.queued.map((r, i) => this.report(t, `st-tq-${i}`, `Waiting to send: ${r.day}`, "Sent as is, soon.", r)));
    if (s.draft) rows.push(this.report(t, "st-td", "Today so far", "A draft: it changes until the day ends (UTC), then goes out once.", s.draft));
    if (s.last_sent) rows.push(this.report(t, "st-tl", `Last sent: ${s.last_sent.report.day}`, `Sent ${at(s.last_sent.at)}.`, s.last_sent.report));
    return this.group(t, "Usage data", rows);
  }

  // ----------------------------------------------------------------------

  showSection(section, cx) {
    if (this.section === section) return;
    if (this.section === "machines" && section !== "machines") this.leaveHerd?.();
    if (this.section === "workflow" && this.workflow.draft) {
      return this.workflow.requestLeave(kx => this.showSection(section, kx), cx);
    }
    this.pi.chrome.pageChanged();
    this.section = section;
    this.picking = null;
    this.machineEdit = null;
    this.handle.focus();
    if (section === "workflow") {
      if (this.workflow.draft) this.workflow.refreshCatalog(cx);
      else this.workflow.refresh(cx);
    }
    if (section === "machines") cx.spawn(async (cx) => { await this.loadMachines(cx); cx.notify(); });
    if (isAccountSection(section)) this.pi.activateAccount(cx);
    this.owner(section)?.show(section, cx);
    cx.notify();
  }

  /** The source of schema pages that owns a section, or undefined for a built-in section. */
  owner(section) {
    return (this.providers ?? []).find((source) => source.owns(section));
  }

  focusSection(cx) {
    // The nav button has no focus handle in the frame that still contains the modal.
    cx.spawn(async kx => {
      if (this.section === "pi" || !this.sectionHandle) this.handle.focus();
      else this.sectionHandle.focus();
      kx.notify();
    });
  }

  navigation(t, waiting, compact, narrow, modal) {
    const entries = [...SECTIONS, ...(this.providers ?? []).flatMap(source => source.navGroups().flatMap(group => [
      ...(group.heading ? [{ heading: group.heading }] : []), ...group.entries,
    ]))];
    const nav = narrow ? h_flex().items_center().p(uiSize(6)).gap(uiSize(2)) : v_flex().min_h_full().p(uiSize(10)).gap(uiSize(2));
    nav.children(entries.map(s => {
      if (s.heading) return div().flex_none().px(uiSize(10)).pt(uiSize(narrow ? 0 : 14)).pb(uiSize(narrow ? 0 : 4))
        .text_size(uiText.secondary).font_weight(typography("weights").medium).text_color(t.muted).child(s.heading);
      if (s.disabled) return h_flex().id(`st-s-${s.id}`).gap(uiSize(10)).px(uiSize(10)).py(uiSize(7)).items_start().rounded(uiSize(7))
        .when(narrow, el => el.flex_none().whitespace_nowrap()).tooltip(s.hint ?? s.title)
        .child(div().mt(uiSize(2)).flex_none().child(svg(I(s.icon)).size(uiSize(15)).text_color(t.dim)))
        .child(v_flex().flex_1().min_w(0).gap(uiSize(2))
          .child(div().text_size(uiText.body).text_color(t.dim).truncate().child(s.title))
          .when(Boolean(s.hint) && !narrow, el => el.child(div().text_size(uiText.secondary).line_height(typography("legacy.settingsNavHint").lineHeight).text_color(t.muted).child(s.hint))));
      const on = s.id === this.section || Boolean(s.status && s.id === PI_SECTION && isPiSection(this.section));
      const label = s.status ? `${s.title}, ${s.status}` : s.title;
      const title = div().min_w(0).text_size(uiText.body).text_color(on ? t.foreground : t.muted).child(s.title);
      const caption = s.status ? v_flex().min_w(0).gap(uiSize(2)).when(!narrow, el => el.flex_1())
        .child(title.when(!narrow, el => el.truncate())).child(div().text_size(uiText.secondary).text_color(t.muted).child(s.status))
        : title.when(!narrow, el => el.flex_1().truncate());
      return h_flex().id(`st-s-${s.id}`).gap(uiSize(10)).px(uiSize(10)).py(uiSize(7)).items_center().rounded(uiSize(7))
        .when(narrow, el => el.flex_none().whitespace_nowrap())
        .cursor_pointer().bg(on ? t.raised : "#00000000").hover(st => st.bg(t.hover))
        .role("button").selected(on).accessibility_label(label)
        .when(on && !modal, el => el.track_focus(this.sectionHandle).tab_stop(true).focus_visible(st => st.bg(t.hover)))
        .on_click((_e, cx) => { if (!on) this.showSection(s.id, cx); }).tooltip(label)
        .child(div().flex_none().child(svg(I(s.icon)).size(uiSize(15)).text_color(on ? t.accent : t.dim)))
        .child(caption)
        .when(s.id === "updates" && waiting, el => el.child(div().flex_none().w(uiSize(7)).h(uiSize(7)).rounded(uiSize(4)).bg(t.accent)));
    }));
    return div().id("st-nav").flex_none().min_h(0).border_color(t.border).bg(t.surface)
      .when(narrow, el => el.w_full().overflow_x_scroll().border_b(1))
      .when(!narrow, el => el.w(uiSize(compact ? 148 : 190)).h_full().border_r(1).overflow_y_scrollbar())
      .child(nav.when(!narrow, el => el.child(div().flex_1())).child(
        this.button(t, "st-feedback", "Send feedback", (_e, cx) => {
          const open = () => { closeOverlay(props()?.overlay); run("app.feedback"); };
          if (this.section === "workflow") this.workflow.requestLeave(open, cx);
          else open();
        }).flex_none().whitespace_nowrap(),
      ));
  }

  render(cx) {
    const colors = theme();
    const t = colors?.background && typeof colors.background === "string" ? { ...colors, ...palette(colors) } : colors;
    if (this.fontsPage?.open) return this.fontsPage.render(t);
    const fontsToast = this.section === "look" ? this.fontsPage?.lookToast?.(t) ?? null : null;
    const u = updates();
    const waiting = Boolean(u.app.ready || (u.core.ready && !u.core.managed));
    const viewport = globalThis.window.viewport_size();
    const zoom = settings().zoom;
    const available = viewport.width / zoom / uiPixels(1);
    const expectedWidth = Math.min(SETTINGS_WIDTH, available - (available <= HORIZONTAL_NAV_BELOW + 16 ? 16 : 32));
    const width = Math.max(1, this.panelWidth ? this.panelWidth / zoom / uiPixels(1) : expectedWidth);
    const compact = width <= COMPACT_BELOW;
    const narrow = width <= HORIZONTAL_NAV_BELOW;
    const dialogHeight = Math.max(1, Math.min(uiPixels(620), viewport.height * 0.85 / zoom - 2));
    const owner = this.owner?.(this.section);
    const chrome = this.pi?.chrome ?? {
      title: () => div(), overlay: () => null, keyDown: () => false, pageChanged() {},
    };
    const feedback = this.pi?.feedback;
    const accountModal = isAccountSection(this.section) && Boolean(this.account?.pageSheetOpen);
    const title = chrome.title(t, { width, compact, narrow, accountModal });
    const sectionPage = this.section === "look" ? this.look(t, cx)
      : this.section === "machines" ? this.machines(t)
      : this.section === "workflow" && this.workflow ? this.workflow.render(t, this.person.workflow_enabled !== false, dialogHeight - uiPixels(39), cx)
      : owner ? owner.render(t, this.section, cx)
      : this.section === "keyboard" ? this.keyboard(t)
        : this.section === "integrations" ? this.integrations(t)
        : this.section === "alerts" ? this.alerts(t)
        : this.section === "privacy" ? this.privacy(t)
        : this.updates(t);
    const page = Array.isArray(sectionPage) ? sectionPage : [sectionPage];
    const sheet = chrome.overlay(t, dialogHeight) ?? (isAccountSection(this.section) && this.account ? this.account.overlay(t, cx) : null);
    const body = (narrow ? v_flex() : h_flex()).flex_1().min_h(0).min_w(0).w_full()
      .child(this.navigation(t, waiting, compact, narrow, Boolean(sheet)))
      .child(v_flex().flex_1().min_h(0).min_w(0).when(!narrow, el => el.h_full()).when(narrow, el => el.w_full())
        .child(div().relative().flex_1().min_h(0).w_full()
          .child(v_flex().id("st-body").size_full().overflow_y_scroll().track_scroll(this.bodyScroll)
            // Padding scrolls with the content.
            .children(page.map((item, index) => div().flex_none().px(uiSize(compact ? 14 : 28))
              .when(index === 0, el => el.pt(uiSize(compact ? 16 : 22)))
              .when(index === page.length - 1, el => el.pb(uiSize(compact ? 16 : 22))).child(item))))
          .child(Scrollbar.vertical("st-body").mode("always").absolute().inset_0()))
        .when(Boolean(feedback), el => el.child(div().id("pi-page-feedback").role("status").accessibility_label(feedback)
          .flex_none().px(uiSize(compact ? 14 : 28)).py(uiSize(8)).bg(t.surface).border_t(1).border_color(t.border)
          .text_size(uiText.body).text_color(t.muted).child(feedback)))
        .when(Boolean(chrome.actionError), el => el.child(div().id("pi-project-action-error").role("alert").px(uiSize(14)).py(uiSize(8))
          .border_t(1).border_color(t.border).text_size(uiText.body).text_color(t.blocked).child(chrome.actionError))));
    return v_flex().id("settings").relative().track_focus(this.handle).w_full().h(dialogHeight).min_h(0).bg(t.background)
      .on_size_change(({ width }, kx) => {
        if (this.panelWidth === width) return;
        this.panelWidth = width;
        kx.notify();
      })
      .when(Boolean(chrome.escapable || this.picking || this.numberEdit || (this.section === "workflow" && (this.workflow.canCancel() || this.workflow.draft || this.workflow.busy)) || owner?.escapable?.()), el => el.on_action("overlay.close", (_e, cx) => {
        if (chrome.keyDown({ key: "escape" }, cx)) return;
        if (this.numberEdit) this.cancelNumber(cx);
        else if (owner?.escapable?.()) owner.keyDown({ key: "escape" }, cx);
        else if (this.section === "workflow" && this.workflow.canCancel()) this.workflow.cancel(cx);
        else if (this.section === "workflow" && (this.workflow.draft || this.workflow.busy)) this.close(cx);
        else {
          this.picking = null;
          this.handle.focus();
          cx.notify();
        }
        cx.stop_propagation();
      }))
      .on_key_down((e, cx) => {
        const k = e.key;
        if (chrome.keyDown(e, cx)) return;
        if (this.section === "workflow") {
          if (k === "escape" && this.workflow.canCancel()) {
            this.workflow.cancel(cx);
            cx.stop_propagation();
            return;
          }
          if (this.workflow.picking) return this.workflow.keyDown(e, cx);
        }
        if (this.numberEdit && k === "escape") {
          this.cancelNumber(cx);
          cx.stop_propagation();
          return;
        }
        if (owner?.keyDown(e, cx)) return;
        if (k === "tab" && !this.picking && !this.machineEdit) {
          if (e.modifiers.shift) globalThis.window.focus_prev();
          else globalThis.window.focus_next();
          cx.stop_propagation();
          return;
        }
        if (this.machineEdit) {
          if (k === "escape") this.machineEdit = null;
          else return;
          this.handle.focus();
          cx.stop_propagation();
          cx.notify();
          return;
        }
        if (k === "escape") {
          if (this.picking) this.picking = null;
          else { this.close(cx); cx.stop_propagation(); return; }
          this.handle.focus();
        } else return;
        cx.stop_propagation();
        cx.notify();
      })
      .when(Boolean(this.broken), el => el.child(div().id("st-broken").px(uiSize(16)).py(uiSize(8))
        .text_size(uiText.body).text_color(t.blocked).child("settings.json has errors. Check settings.error before making changes.")))
      .child(title).child(body).when(Boolean(fontsToast), el => el.child(fontsToast)).when(Boolean(sheet), el => el.child(sheet));
  }
}


// Merged fork typography settings and upstream herd/notifications/update pages.
const MONO = "JetBrains Mono";

function rgb(hex) {
  const value = hex.slice(1, 7);
  return [0, 2, 4].map(offset => parseInt(value.slice(offset, offset + 2), 16));
}

function mix(from, to, amount) {
  const end = rgb(to);
  return "#" + rgb(from).map((value, i) =>
    Math.round(value + (end[i] - value) * amount).toString(16).padStart(2, "0")
  ).join("");
}

function luminance(color) {
  const [r, g, b] = rgb(color).map(value => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a, b) {
  const light = Math.max(a, b);
  const dark = Math.min(a, b);
  return (light + 0.05) / (dark + 0.05);
}

// Keep the surface and text colors in sync with machine-add, which loads separately.
function palette(t) {
  // Some layouts use a terminal background that cannot carry chrome text.
  const foregroundLuminance = luminance(t.foreground);
  const base = [t.background, t.popover, t.surface].find(color =>
    color && contrast(foregroundLuminance, luminance(color)) >= 4.5
  ) ?? t.background;
  const dark = luminance(base) < 0.179;
  const tintInk = contrast(foregroundLuminance, luminance(base)) >= 4.5
    ? t.foreground : dark ? "#ffffff" : "#000000";
  const tint = amount => mix(base, tintInk, amount);
  const canvas = dark ? base : tint(0.033);
  const card = dark ? tint(0.055) : base;
  const canvasLuminance = luminance(canvas);
  const cardLuminance = luminance(card);
  const ink = cardLuminance < 0.179 ? "#ffffff" : "#000000";
  const readable = color => {
    if (!color) return ink;
    for (let step = 0; step < 10; step++) {
      const candidate = step === 0 ? color : mix(color, ink, step / 10);
      const light = luminance(candidate);
      if (contrast(light, canvasLuminance) >= 4.5 && contrast(light, cardLuminance) >= 4.5) return candidate;
    }
    return ink;
  };
  const foreground = readable(t.foreground);
  const muted = readable(t.muted);
  const dim = readable(tint(dark ? 0.55 : 0.61));
  const danger = readable(t.blocked);
  const control = tint(dark ? 0.11 : 0.055);
  const controlHover = tint(dark ? 0.17 : 0.095);
  const rail = dark ? mix(base, "#000000", 0.18) : mix(tint(0.045), "#b8ad9b", 0.04);
  return {
    rail, canvas, card, control, controlHover, foreground, muted, dim, danger,
    border: tint(dark ? 0.13 : 0.15),
    subtleBorder: tint(dark ? 0.08 : 0.10),
    navActive: dark ? tint(0.11) : card,
    rowHover: tint(dark ? 0.085 : 0.035),
    navHover: tint(dark ? 0.065 : 0.08),
    switchOff: tint(dark ? 0.2 : 0.32),
    switchOffHover: tint(dark ? 0.25 : 0.37),
    dangerFill: mix(t.blocked, "#000000", 0.38),
  };
}

async function herdCommand(args) {
  const r = await hc(["--json", ...args]);
  let value;
  try { value = JSON.parse(r.stdout || r.stderr); } catch {}
  if (r.code === 0 && value) return value;
  throw Object.assign(new Error(value?.error?.message ?? (r.stderr || r.stdout || "Herdr core didn't answer.").trim()),
    { kind: value?.error?.kind });
}

function accessLabel(member) {
  return member.outbound === "everyone" && !member.expires_at ? "Full access" : "Limited access";
}

function herdAddAction(status) {
  if (!status || status.error || status.equivocated || ["removed", "equivocated"].includes(status.sync_state)) return null;
  if (status.joined === false) return "setup";
  if (status.joined && status.admin && status.sync_state === "connected" && !["cut", "expired"].includes(status.relay_state)) return "invite";
  return null;
}

const herdEnabled = () => Boolean(shared("herd.enabled"));

const herdPage = {
  initHerd() {
    this.machineList = null;
    this.machineBusy = {};
    this.machineResults = {};
    this.wslDistros = [];
    this.renameInput = InputState.new();
    this.renameInput.on("focus", (_e, cx) => { this.renameFocused = true; cx.notify(); });
    this.renameInput.on("blur", (_e, cx) => { this.renameFocused = false; cx.notify(); });
    this.renameInput.on("change", (_e, cx) => {
      if (this.machineEdit?.action === "rename") this.machineEdit.name = this.renameInput.value();
      cx.notify();
    });
    this.renameInput.on("submit", (_e, cx) => {
      const edit = this.machineEdit;
      if (edit?.action === "rename") this.machineAction(edit.machine, "rename", cx, edit.name);
    });
  },

  enterHerd(cx) {
    cx.spawn(async (cx) => {
      await Promise.all([this.loadMachines(), window()?.platform === "windows" && this.loadWsl()]);
      cx.notify();
    });
    this.machinePoll = cx.timer.every(3000, (cx) => {
      if (this.section !== "machines" || !window()?.visible || this.herdBusy || Object.keys(this.machineBusy).length) return;
      cx.spawn(async (cx) => {
        await this.loadMachines();
        cx.notify();
      });
    });
  },

  leaveHerd() {
    this.machinePoll?.cancel();
    this.machinePoll = null;
    this.copyReset?.cancel();
    this.copyReset = null;
    this.copied = null;
  },

  cancelHerdEdit() {
    if (!this.machineEdit && !this.herdConfirm) return false;
    this.machineEdit = null;
    this.herdConfirm = null;
    return true;
  },

  copyHerdText(text, cx) {
    cx.write_to_clipboard(text);
    this.copyReset?.cancel();
    this.copied = text;
    this.copyReset = cx.timer.after(1800, (cx) => {
      this.copied = null;
      cx.notify();
    });
    cx.notify();
  },

  openMachineAdd(tab, herdSsh) {
    const { width } = globalThis.window.viewport_size();
    const zoom = settings().zoom;
    this.closeWindow();
    openOverlay({
      mod: "machine-add", kind: "dialog", modal: true,
      width: Math.min(920, Math.max(1, width / zoom - 24)),
      props: { from: "settings", tab, herdSsh },
    });
  },

  loadMachines() {
    if (!this.machineLoad) {
      this.machineLoad = this.readMachines().finally(() => { this.machineLoad = null; });
    }
    return this.machineLoad;
  },

  async readMachines() {
    const herd = herdEnabled() ? herdCommand(["network", "status"]).catch(error => ({ error })) : Promise.resolve(null);
    try {
      const r = await hc(["machine", "ls", "--json"]);
      if (r.code !== 0) throw new Error(r.stderr || r.stdout || "Couldn't read machines.");
      const list = JSON.parse(r.stdout).machines;
      if (!Array.isArray(list)) throw new Error("Couldn't read machines.");
      this.machineList = list;
      this.machineError = null;
    } catch (e) {
      this.machineError = String(e);
    } finally {
      this.herd = await herd;
    }
  },

  async refreshMachines() {
    await this.machineLoad;
    await this.loadMachines();
  },

  async loadWsl() {
    try {
      const w = await exec("wsl.exe", ["--list", "--quiet"]);
      if (w.code !== 0) throw new Error(w.stderr || w.stdout || `wsl.exe exited with ${w.code}`);
      this.wslListError = null;
      this.wslDistros = w.stdout
        .split(/\r?\n/)
        .map((s) => s.replace(/\0/g, "").trim())
        .filter((s, i, all) => s && !["docker-desktop", "docker-desktop-data"].includes(s.toLowerCase()) && all.findIndex((d) => d.toLowerCase() === s.toLowerCase()) === i);
    } catch (e) { this.wslListError = `Couldn't list WSL distros: ${String(e)}`; }
  },

  machineAction(machine, action, cx, name) {
    if (this.machineBusy[machine]) return;
    if (action === "rename" && (!name?.trim() || name.trim() === machine)) return;
    this.machineBusy[machine] = action;
    delete this.machineResults[machine];
    this.machineEdit = null;
    this.handle.focus();
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const args = ["machine", action, machine];
        if (action === "rename") args.push(name.trim());
        const r = await hc(args);
        let payload = null;
        try { payload = JSON.parse(r.stdout || r.stderr); } catch {}
        if (r.code !== 0) throw new Error(payload?.error?.message || (r.stderr || r.stdout || "It didn't work.").trim());
        const message = action === "update"
          ? `Updated ${machine}${payload?.version ? ` to hc ${payload.version}` : ""}; its terminals kept running.`
          : action === "rename" ? `Renamed ${machine} to ${name.trim()}.` : `Removed ${machine}; its terminals keep running there.`;
        if (action === "update") this.machineResults[machine] = { message, ok: true };
        else this.machineNotice = message;
      } catch (e) {
        this.machineResults[machine] = { message: String(e), ok: false };
      } finally {
        await this.refreshMachines();
        delete this.machineBusy[machine];
        cx.notify();
      }
    });
  },

  olderCore(remote, local) {
    const parse = (v) => /^(\d+)\.(\d+)\.(\d+)(?:-([^+]+))?(?:\+.*)?$/.exec(v ?? "");
    const a = parse(remote), b = parse(local);
    if (!a || !b) return false;
    for (let i = 1; i <= 3; i++) {
      if (+a[i] !== +b[i]) return +a[i] < +b[i];
    }
    if (!a[4] || !b[4]) return Boolean(a[4] && !b[4]);
    const x = a[4].split("."), y = b[4].split(".");
    for (let i = 0; i < Math.max(x.length, y.length); i++) {
      if (x[i] === y[i]) continue;
      if (x[i] === undefined || y[i] === undefined) return x[i] === undefined;
      const xn = /^\d+$/.test(x[i]), yn = /^\d+$/.test(y[i]);
      return xn && yn ? +x[i] < +y[i] : xn !== yn ? xn : x[i] < y[i];
    }
    return false;
  },

  machineRow(t, m, localVersion) {
    const busy = this.machineBusy[m.name];
    const edit = this.machineEdit?.machine === m.name ? this.machineEdit : null;
    const state = String(m.state ?? "unknown").replace(/[_-]/g, " ");
    const color = ["connected", "online"].includes(m.state) ? t.ansi2 : ["connecting", "reconnecting"].includes(m.state) ? t.working : t.blocked;
    const result = this.machineResults[m.name];
    const members = herdEnabled() ? this.herd?.members ?? [] : [];
    const shadow = m.shadows_network && members.find(member => member.name === m.shadows_network);
    const controls = h_flex().max_w_full().flex_wrap().gap(6).items_center();
    if (busy) controls.child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)).child(div().text_size(12).text_color(t.muted).child(busy === "update" ? "Updating…" : busy === "rename" ? "Renaming…" : "Removing…"));
    else {
      if (shadow) {
        if (!this.herdBusy) controls.child(this.button(t, `st-switch-${m.name}`, "Switch to herd", (_e, cx) => {
          this.herdAction(["machine", "rm", "--ssh", m.name], cx, "ssh:" + m.name);
        }));
      } else if (herdEnabled() && this.herd?.admin && !members.some(member => member.name === m.name)) {
        controls.child(this.button(t, `st-add-herd-${m.name}`, "Add to herd", () => this.openMachineAdd("invite", {
          name: m.name, target: m.target, existing: true,
        })));
      }
      if (this.olderCore(m.version, localVersion)) controls.child(this.button(t, `st-m-update-${m.name}`, "Update", (_e, cx) => this.machineAction(m.name, "update", cx)));
      for (const [action, label] of [["rename", "Rename"], ["rm", "Remove"]]) {
        if (action === "rm" && (shadow || edit?.action === "rm")) continue;
        controls.child(this.button(t, `st-m-${action}-${m.name}`, label, (_e, cx) => {
          this.machineEdit = { machine: m.name, action, name: m.name };
          if (action === "rename") {
            this.renameInput.set_value(m.name);
            this.renameInput.set_selected_range({ start: 0, end: encodeURIComponent(m.name).replace(/%[0-9A-F]{2}/g, "_").length });
            this.renameFocused = true;
            this.renameInput.focus();
          }
          cx.notify();
        }, action === "rm" ? "danger" : "secondary"));
      }
    }
    const row = v_flex().w_full().min_h(54).px(16).py(12).gap(8)
      .child(h_flex().gap(12).items_center().flex_wrap()
        .child(this.iconBox(t, "server"))
        .child(v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(3)
          .child(h_flex().gap(6).items_center()
            .child(div().text_size(13.5).font_medium().text_color(t.foreground).child(m.name))
            .child(this.pill(t, "SSH")))
          .child(div().text_size(12).line_height("17px").text_color(t.muted).child(`${m.target ?? ""}${shadow ? " · Also in your herd" : ""} · ${state} · ${m.version ? `hc ${m.version}` : "hc version unknown"}`)))
        .when(m.keeps_running_after_logout === false, el => el.child(div().id(`st-m-logout-${m.name}`)
          .text_color(t.danger).cursor_pointer().tooltip("Agents stop when you disconnect. Click for the fix.")
          .on_click(() => this.openMachineAdd("ssh")).child("⚠")))
        .child(controls.flex_none())
        .child(div().w(7).h(7).flex_none().rounded(4).bg(color)));
    if (m.state === "needs_login") {
      const command = `hc machine login ${m.name}`;
      row.child(v_flex().gap(5)
        .child(div().text_size(12.5).text_color(t.danger).child("needs a login: run"))
        .child(h_flex().gap(8).items_center()
          .child(div().flex_1().min_w(0).text_size(12.5).font_family(MONO).text_color(t.foreground).child(command))
          .child(this.button(t, `st-m-login-copy-${m.name}`, this.copied === command ? "Copied" : "Copy", (_e, cx) => {
            this.copyHerdText(command, cx);
          }))));
    }
    if (busy === "update") row.child(div().text_size(12.5).text_color(t.dim).child("Copying this computer's herdr-core. Its terminals keep running."));
    if (edit && !busy) {
      const cancelEdit = (_e, cx) => { this.machineEdit = null; this.handle.focus(); cx.notify(); };
      if (edit.action === "rm") row.child(this.confirmStrip(t, `st-m-rm-${m.name}-strip`,
        `Remove ${m.name}? Its terminals keep running there.`, cancelEdit,
        (_e, cx) => this.machineAction(m.name, "rm", cx)));
      else row.child(v_flex().gap(6)
        .child(div().text_size(12).text_color(t.dim).child("New name (addresses using the old name stop working)"))
        .child(h_flex().gap(6).items_center()
          .child(div().flex_1().min_w(0).on_mouse_down("left", (_e, cx) => cx.stop_propagation())
            .child(Input.new(this.renameInput).w_full().h(32).px(10).rounded(7).border_1()
              .border_color(this.renameFocused ? t.accent : t.input).bg(t.rail).text_size(13).text_color(t.foreground)))
          .child(this.button(t, `st-m-cancel-${m.name}`, "Cancel", cancelEdit)).child(this.button(t, `st-m-save-${m.name}`, "Save", (_e, cx) => this.machineAction(m.name, "rename", cx, edit.name)))));
    }
    if (result) row.child(div().text_size(12.5).text_color(result.ok ? t.ansi2 : t.danger).child(result.message));
    const error = this.herdErrors?.["ssh:" + m.name];
    if (error) row.child(this.notice(t, error));
    return row;
  },

  selectWsl(value, cx) {
    const now = this.person.wsl ?? null;
    this.picking = null;
    this.handle.focus();
    if (now === value) {
      cx.notify();
      return;
    }
    // Saved at once: the next start applies it, and Setup installs hc or offers a retry there.
    this.change((p) => {
      if (value === null) delete p.wsl;
      else p.wsl = value;
    }, cx, "wsl");
  },

  wslButton(t) {
    const open = this.picking === "wsl";
    const label = this.person.wsl ? `${this.person.wsl} (WSL)` : "Windows";
    const trigger = h_flex()
      .id("st-wsl-button")
      .min_w(140)
      .px(12)
      .py(5)
      .gap(8)
      .items_center()
      .justify_between()
      .rounded(7)
      .border_1()
      .border_color(open ? t.accent : t.border)
      .bg(t.control)
      .cursor_pointer()
      .hover((s) => s.bg(t.controlHover))
      .child(div().text_size(13).text_color(t.foreground).child(label))
      .child(svg("mods/workspace-chrome/chevron-down.svg").size(12).text_color(t.muted));
    trigger.on_click((_e, cx) => {
      this.picking = open ? null : "wsl";
      if (open) this.handle.focus();
      cx.notify();
    });
    return Popup.new("st-wsl-popover", trigger)
      .when(open, (el) => el.content(this.wslList(t)));
  },

  wslList(t) {
    const now = this.person.wsl ?? null;
    const distros = [...this.wslDistros];
    if (now && !distros.includes(now)) distros.unshift(now);
    const choices = [[null, "Windows"], ...distros.map((d) => [d, `${d} (WSL)`])];
    return v_flex()
      .id("st-wsl-list")
      .on_mouse_down_out((_e, cx) => { this.picking = null; cx.notify(); })
      .min_w(140)
      .mt(4)
      .p(4)
      .rounded(8)
      .border_1()
      .border_color(t.border)
      .bg(t.card)
      .shadow_md()
      .children(
        choices.map(([value, label]) => {
          const on = now === value;
          return h_flex()
            .id(`st-wsl-${value ?? "windows"}`)
            .px(10)
            .py(6)
            .gap(12)
            .items_center()
            .justify_between()
            .rounded(6)
            .cursor_pointer()
            .hover((s) => s.bg(t.rowHover))
            .on_click((_e, cx) => this.selectWsl(value, cx))
            .child(div().text_size(13).text_color(on ? t.foreground : t.muted).child(label))
            .when(on, (el) => el.child(svg("mods/workspace-chrome/check.svg").size(12).text_color(t.accent)));
        }),
      );
  },

  machineHeaderAction(t) {
    if (!herdEnabled()) return this.primaryButton(t, "st-m-add", "+ Add a machine", () => this.openMachineAdd("ssh"));
    const action = herdAddAction(this.herd);
    if (action === "setup") return this.primaryButton(t, "st-herd-setup", "Set up", () => this.openMachineAdd());
    return this.primaryButton(t, "st-herd-invite", "+ Add a machine", () => this.openMachineAdd(action === "invite" ? undefined : "ssh"));
  },

  herdStatus(t) {
    const status = this.herd;
    let title = "Reading herd status…";
    let subtitle = "";
    let color = t.dim;
    let cloud = false;
    let paused = false;
    if (status?.error) {
      const unsupported = ["usage", "unknown_method", "method_not_found"].includes(status.error.kind);
      title = unsupported ? "Update herdr-core" : "Herd status unavailable";
      subtitle = unsupported ? "Install the latest herdr-core to use Your herd." : status.error.message;
    } else if (status?.sync_state === "removed") {
      title = "Removed";
      subtitle = "This computer was removed from the herd and needs a new invite to rejoin.";
      color = t.blocked;
    } else if (status?.equivocated || status?.sync_state === "equivocated") {
      title = "Quarantined";
      subtitle = "Network conflict detected";
      color = t.blocked;
    } else if (status?.joined) {
      if (status.relay_state === "cut" || status.relay_state === "expired") {
        paused = true;
        title = "Relay access paused";
        color = t.working;
        cloud = true;
        subtitle = "Check your account to restore relay access.";
      } else if (status.sync_state === "kx_mismatch") {
        title = "Update needed";
        color = t.working;
        subtitle = "Update herdr-core to sync.";
      } else if (status.sync_state === "connected") {
        title = "Connected";
        color = t.ansi2;
        cloud = status.mode === "hosted";
        const relay = status.relays?.[0]?.replace(/^https?:\/\//, "").replace(/\/$/, "");
        subtitle = cloud ? "Herdr Cloud" : ["Self-hosted", relay].filter(Boolean).join(" · ");
      } else {
        title = "Offline";
        subtitle = "Reconnecting to herd…";
      }
    } else if (status?.joined === false) {
      title = "Set up your herd";
      subtitle = "Connect another computer or your phone.";
    }

    const subRow = h_flex().gap(6).items_center().flex_wrap()
      .when(Boolean(subtitle), el => el.child(div().text_size(12).text_color(t.muted).child(subtitle)))
      .when(cloud, el => el
        .when(Boolean(subtitle), r => r.child(div().text_size(12).text_color(t.dim).child("·")))
        .child(div().id("st-herd-cloud").text_size(12).text_color(t.accent).cursor_pointer()
          .hover(s => s.opacity(0.8)).on_click((_e, cx) => cx.open_url("https://cloud.herdr.dev"))
          .child("cloud.herdr.dev ↗")));
    return v_flex().gap(5).rounded(11).border_1().border_color(paused ? t.working + "60" : t.subtleBorder)
      .bg(t.card)
      .child(h_flex().w_full().px(16).py(14).gap(12).items_center().justify_between()
        .child(h_flex().gap(10).items_center().flex_1().min_w(0)
          .child(div().size(8).flex_none().rounded_full().bg(color))
          .child(v_flex().gap(3).flex_1().min_w(0)
            .child(div().text_size(13.5).font_semibold().text_color(t.foreground).child(title))
            .child(subRow))))
      .when(status?.joined && !status.admin, el => el.child(div().px(16).pb(12).text_size(12).text_color(t.muted).child("Limited access · only herd admins can invite devices and manage access.")));
  },

  herdAction(args, cx, key) {
    if (this.herdBusy) return;
    const errors = this.herdErrors ??= {};
    delete errors[key];
    this.herdBusy = true;
    cx.notify();
    cx.spawn(async cx => {
      try {
        await herdCommand(args);
        await this.refreshMachines();
        if (args[1] === "rm" && !args.includes("--ssh") && this.stack?.at(-1)?.key === args[2]) this.popPage(cx);
      } catch (error) {
        errors[key] = error.message;
      } finally {
        this.herdBusy = false;
        cx.notify();
      }
    });
  },

  memberRow(t, member, machines, device = false) {
    const machine = machines.find(m => m.key === member.key || m.shadows_network === member.name);
    const online = ["connected", "online"].includes(machine?.state) || Boolean(device && member.core_id);
    const limited = member.outbound !== "everyone" || Boolean(member.expires_at);
    const status = member.blocked ? "Blocked" : online ? "Online" : "Offline";
    return h_flex().id("st-device-" + member.key).w_full().min_h(44).px(14).py(9).gap(10).items_center()
      .cursor_pointer().hover(s => s.bg(t.rowHover))
      .on_click((_e, cx) => {
        this.pushDevice(member, cx);
      })
      .child(this.iconBox(t, device ? "smartphone" : "server"))
      .child(v_flex().flex_1().min_w(0).gap(2)
        .child(h_flex().gap(6).items_center()
          .child(div().min_w(0).truncate().text_size(13).font_medium().text_color(t.foreground).child(member.name))
          .when(limited, el => el.child(this.pill(t, "Limited", "warn"))))
        .child(h_flex().gap(6).items_center().flex_wrap().text_size(11.5).text_color(t.muted)
          .child(device ? accessLabel(member) : "Your herd")
          .when(Boolean(machine?.version), el => el.child(div().font_family(MONO).child("· hc " + machine.version)))))
      .child(h_flex().flex_none().items_center().gap(8)
        .child(div().size(7).rounded_full().bg(member.blocked ? t.blocked : online ? t.ansi2 : t.dim))
        .child(div().text_size(11.5).text_color(t.dim).child(status))
        .child(svg("mods/workspace-chrome/chevron-right.svg").size(14).text_color(t.dim)));
  },

  deviceDetail(t, member) {
    const machines = (this.herd.members ?? []).filter(m => !m.blocked && m.inbound !== "nobody");
    const all = member.outbound === "everyone";
    const limited = !all || Boolean(member.expires_at);
    const scope = new Set((member.outbound ?? "").split(","));
    const selected = machine => all || scope.has(machine.name) || scope.has(machine.key);
    const canChange = this.herd.admin && !this.herdBusy;
    const lastAdmin = member.admin && this.herd.members.filter(m => m.admin && !m.expires_at).length <= 1;
    const key = member.fingerprint ?? member.key;
    const adminKey = "admin:" + member.key;
    const scopeKey = "scope:" + member.key;
    const expiryKey = "expiry:" + member.key;
    const access = (key, args, cx) => this.herdAction(["machine", "access", member.key, ...args], cx, key);
    const error = key => this.herdErrors?.[key];
    const admin = this.toggle(t, "st-device-admin", member.admin, canChange && !lastAdmin && !limited
      ? (_e, cx) => access(adminKey, ["--admin", member.admin ? "off" : "on"], cx) : undefined);
    const accessRows = [
      this.row(t, limited ? "Limited access" : "Full access",
        limited ? "Access can be limited by machine or expiry." : "Every machine, no end", div()),
      this.row(t, "Manage the herd", lastAdmin ? "At least one admin is required." : limited ? "Admins need full access with no expiry." : "", admin),
    ];
    if (error(adminKey)) accessRows.push(div().px(16).py(8).child(this.notice(t, error(adminKey))));
    if (machines.length) {
      const editable = this.herd.admin && !member.admin;
      accessRows.push(v_flex().gap(6).px(16).py(12)
        .child(div().text_size(12).font_medium().text_color(t.muted).child("Can reach these machines"))
        .when(!editable, el => el.child(div().text_size(12).text_color(t.dim)
          .child(machines.filter(selected).map(machine => machine.name).join(", ") || "None")))
        .when(editable, el => el.child(v_flex().children(machines.map(machine => {
          const on = selected(machine);
          return h_flex().id("st-device-scope-" + machine.key).gap(9).items_center()
            .px(8).py(5).rounded(6).text_size(12.5).text_color(t.foreground)
            .when(canChange, row => row.cursor_pointer().hover(s => s.bg(t.rowHover)).on_click((_e, cx) => {
              const keys = machines.filter(other => other.key === machine.key ? !on : selected(other)).map(other => other.key);
              const outbound = keys.length === machines.length ? "everyone" : keys.join(",") || "off";
              access(scopeKey, ["--outbound", outbound], cx);
            }))
            .child(div().size(16).flex_none().rounded(4).flex().justify_center().items_center()
              .bg(on ? t.accent : t.control).border_1().border_color(on ? t.accent : t.border)
              .when(on, box => box.child(svg("mods/workspace-chrome/check.svg").size(11).text_color(t.accent_foreground))))
            .child(machine.name);
        }))))
        .when(Boolean(error(scopeKey)), el => el.child(this.notice(t, error(scopeKey)))));
    }
    if (member.expires_at) {
      const days = Math.max(0, Math.ceil((member.expires_at - Date.now() / 1000) / 86400));
      const expiry = this.herd.admin ? h_flex().gap(6).flex_wrap()
        .child(this.button(t, "st-device-extend", "Extend +7d", canChange ? (_e, cx) => {
          const seconds = Math.max(0, Math.ceil(member.expires_at - Date.now() / 1000)) + 604800;
          access(expiryKey, ["--extend", seconds + "s"], cx);
        } : undefined))
        .child(this.button(t, "st-device-no-expiry", "Remove expiry", canChange
          ? (_e, cx) => access(expiryKey, ["--no-expiry"], cx) : undefined)) : div();
      accessRows.push(this.row(t, days ? "Access ends in " + days + (days === 1 ? " day" : " days") : "Access expired", "", expiry));
      if (error(expiryKey)) accessRows.push(div().px(16).py(8).child(this.notice(t, error(expiryKey))));
    }
    return v_flex().gap(20)
      .child(this.group(t, "Access", accessRows))
      .child(this.group(t, "Key", [this.row(t, "Fingerprint", null, h_flex().gap(8).flex_wrap().items_center()
        .child(div().text_size(12).max_w_full().min_w(0).font_family(MONO).text_color(t.muted).child(key))
        .child(this.button(t, "st-device-copy", this.copied === key ? "Copied" : "Copy",
          (_e, cx) => this.copyHerdText(key, cx))))]))
      .when(this.herd.admin, el => el.child(this.herdDanger(t, "Remove from herd",
        "Remove " + member.name + "? This device will need a new invite to rejoin.",
        ["machine", "rm", member.key])));
  },

  herdDanger(t, title, about, args) {
    const key = "danger:" + args.join(":");
    const confirming = this.herdConfirm === key;
    const error = this.herdErrors?.[key];
    const controls = confirming
      ? this.confirmStrip(t, "st-herd-confirm", null,
          (_e, cx) => { this.herdConfirm = null; cx.notify(); },
          (_e, cx) => {
            if (this.herdConfirm !== key) return;
            this.herdConfirm = null;
            this.herdAction(args, cx, key);
          })
      : this.button(t, "st-herd-danger", title, this.herdBusy
          ? undefined : (_e, cx) => { this.herdConfirm = key; cx.notify(); }, "danger");
    return this.card(t, [
      this.row(t, title, about, controls),
      ...(error ? [div().px(14).py(8).child(this.notice(t, error))] : []),
    ]);
  },

  machines(t) {
    const version = updates().core.version;
    const activeWsl = settings()?.wsl ?? null;
    const selectedWsl = this.person.wsl ?? null;
    const hasWsl = window()?.platform === "windows" && (this.wslDistros.length > 0 || Boolean(selectedWsl) || Boolean(activeWsl));
    const connected = Boolean(version);
    const pendingRestart = hasWsl && selectedWsl !== activeWsl;
    const localAbout = `${activeWsl ? `WSL (${activeWsl}) · ` : ""}${connected || !hasWsl ? "Connected · " : ""}${version ? `hc ${version}` : "hc version unknown"}${pendingRestart ? ` · Restart to switch to ${selectedWsl ?? "Windows"}` : ""}`;
    const restartBtn = this.button(t, "st-wsl-restart", "Restart", () => run("app.restart"));
    const statusDot = div().w(7).h(7).rounded(4).bg(t.ansi2);
    const localControl = hasWsl
      ? h_flex()
          .gap(8)
          .items_center()
          .child(this.wslButton(t))
          .when(pendingRestart, (el) => el.child(restartBtn))
          .when(connected, (el) => el.child(statusDot))
      : statusDot;
    const allMachines = this.machineList ?? [];
    const remote = allMachines.filter(m => !m.temporary && (herdEnabled() || !m.network));
    if (!herdEnabled()) {
      const plainRows = [
        this.row(t, "This computer", localAbout, localControl).id("st-local-machine"),
        ...((hasWsl && this.wslListError) || this.settingsErrors?.wsl ? [this.row(t, "WSL", this.wslListError, div(), "wsl")] : []),
        ...remote.map(m => this.machineRow(t, m, version)),
      ];
      const needsFooter = !this.machineList || remote.length === 0 || this.machineError || this.machineNotice;
      const plainFooter = v_flex().w_full().min_h(52).px(16).py(12).gap(8).justify_center()
        .when(this.machineList === null && !this.machineError, (el) => el.child(h_flex().gap(8).items_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)).child(div().text_size(12).text_color(t.muted).child("Reading machines…"))))
        .when(this.machineList && remote.length === 0, (el) => el.child(div().text_size(12).text_color(t.muted).child("No other machines yet.")))
        .when(Boolean(this.machineError), (el) => el.child(div().text_size(12).text_color(t.danger).child(this.machineError)))
        .when(Boolean(this.machineNotice), (el) => el.child(div().text_size(12).text_color(t.ansi2).child(this.machineNotice)));
      return this.group(t, "Machines", needsFooter ? [...plainRows, plainFooter] : plainRows);
    }
    const members = this.herd?.members ?? [];
    const hidden = new Set(allMachines.filter(m => m.temporary).map(m => m.key));
    const ssh = remote.filter(m => !m.network);
    const localRow = h_flex().id("st-local-machine").w_full().min_h(44).px(14).py(9).gap(10).items_center()
      .child(this.iconBox(t, "monitor"))
      .child(v_flex().flex_1().min_w(0).gap(2)
        .child(h_flex().gap(6).items_center()
          .child(div().text_size(13).font_medium().text_color(t.foreground).child(this.herd?.own_name ?? "This computer"))
          .when(Boolean(this.herd?.own_name), el => el.child(this.pill(t, "This computer"))))
        .child(h_flex().gap(6).items_center().flex_wrap().text_size(11.5).text_color(t.muted)
          .when(Boolean(activeWsl), el => el.child("WSL (" + activeWsl + ") ·"))
          .when(connected || !hasWsl, el => el.child("Connected ·"))
          .child(div().font_family(MONO).child(version ? "hc " + version : "hc version unknown"))
          .when(pendingRestart, el => el.child("· Restart to switch to " + (selectedWsl ?? "Windows")))))
      .child(div().flex_none().child(localControl));
    const rows = [
      localRow,
      ...((hasWsl && this.wslListError) || this.settingsErrors?.wsl ? [this.row(t, "WSL", this.wslListError, div(), "wsl")] : []),
      ...remote.filter(m => m.network && !members.some(member => member.key === m.key)).map(m => this.row(t, m.name, "Your herd", div())),
      ...members.filter(m => !m.is_self && m.inbound !== "nobody" && !m.blocked && !hidden.has(m.key)
        && !ssh.some(s => s.shadows_network === m.name)).map(m => this.memberRow(t, m, remote)),
      ...ssh.map(m => this.machineRow(t, m, version)),
    ];
    const showFooter = (this.machineList === null && !this.machineError)
      || (this.machineList && remote.length === 0)
      || Boolean(this.machineError)
      || Boolean(this.machineNotice);
    const footer = showFooter ? [v_flex().w_full().min_h(44).px(16).py(10).gap(6).justify_center()
      .when(this.machineList === null && !this.machineError, (el) => el.child(h_flex().gap(8).items_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)).child(div().text_size(12).text_color(t.muted).child("Reading machines…"))))
      .when(this.machineList && remote.length === 0, (el) => el.child(div().text_size(12).text_color(t.muted).child("No other machines yet.")))
      .when(Boolean(this.machineError), (el) => el.child(div().text_size(12).text_color(t.danger).child(this.machineError)))
      .when(Boolean(this.machineNotice), (el) => el.child(div().text_size(12).text_color(t.ansi2).child(this.machineNotice)))] : [];
    const devices = members.filter(m => !m.is_self && m.inbound === "nobody");
    return v_flex().gap(20).child(this.herdStatus(t))
      .child(this.group(t, "Machines", [...rows, ...footer], null, "Shown in your sidebar"))
      .when(devices.length > 0, el => el.child(this.group(t, "Other devices",
        devices.map(m => this.memberRow(t, m, allMachines, true)), null, "Not shown in sidebar")))
      .when(this.herd?.joined, el => el.child(this.herdDanger(t, "Leave this herd",
        "This computer will lose access to your herd and need a new invite to rejoin.", ["network", "leave"])));
  },
};
const alertsPage = {
  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
    const file = (f) => (f ? div().font_family(MONO).child(f.split(/[\\/]/).pop()) : "Herdr's sound");
    return v_flex().w_full().gap(26)
      .child(this.group(t, "Sounds", [
        this.row(
          t,
          "Play sounds",
          "When an agent needs you, and when one finishes while you're not looking.",
          this.toggle(t, "st-sounds", on, (_e, cx) => this.change((p) => (p.sounds = { ...(p.sounds ?? {}), enabled: !on }), cx, "sounds")),
          "sounds",
        ),
        this.row(t, "An agent needs you", file(sounds.blocked), this.button(t, "st-play-blocked", "Play", () => playSound("blocked"))),
        this.row(t, "An agent finished", file(sounds.done), this.button(t, "st-play-done", "Play", () => playSound("done"))),
      ], "Want your own sounds? Ask your agent to set sounds.done and sounds.blocked in settings.json to an MP3."))
      .child(this.group(t, "Notifications", [
        this.row(
          t,
          "Show notifications",
          "Choose where Herdr shows app and agent alerts.",
          this.segmented(t, "st-notifications", [
            ["in_app", "In-app"], ["system", "System"],
          ], this.person.notifications ?? "in_app", (value, cx) => this.change((p) => {
            if (value === "in_app") delete p.notifications;
            else p.notifications = value;
          }, cx, "notifications")),
          "notifications",
        ),
        this.row(
          t,
          "Send a test notification",
          window()?.platform === "macos"
            ? "macOS may ask for permission the first time."
            : "See how a notification shows outside Herdr.",
          this.button(t, "st-test-notification", "Send", () => run("app.test_notification")),
        ),
      ]));
  },
};
const updatesPage = {
  stopUpdateCheck() {
    this.updateCheck?.cancel();
    this.updateCheck = null;
    this.asked = null;
  },

  followUpdateCheck(cx) {
    this.updateCheck = cx.timer.after(300, (cx) => {
      if (updates().checking) this.asked = Date.now();
      if (Date.now() - this.asked < 3000) this.followUpdateCheck(cx);
      else this.stopUpdateCheck();
      cx.notify();
    });
  },


  updates(t) {
    const u = updates();
    const a = u.app;
    const c = u.core;
    const checks = !u.off_because && u.checks !== false;
    const at = (secs) => {
      const d = new Date(secs * 1000);
      return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    };
    const asked = this.asked && Date.now() - this.asked < 3000;
    const current = !a.ready && !a.available && !c.ready;
    const result = u.checking ? null : u.checked
      ? `${current ? `${asked ? "✓ " : ""}Up to date. ` : ""}Checked at ${at(u.checked)}.`
      : u.check_failed
        ? "No successful check. Check your connection and try again."
        : u.mode === "off" ? "Automatic checks are off." : "Checks for updates every hour.";
    const check = u.checking
      ? div().px(12).py(5).text_size(13).text_color(t.dim).child("Checking…")
      : this.button(t, "st-check-updates", "Check now", (_e, cx) => {
          this.stopUpdateCheck();
          this.asked = Date.now();
          run("app.check_updates");
          this.followUpdateCheck(cx);
          cx.notify();
        });
    const disabled = "Updates are turned off by HERDR_APP_NO_UPDATE.";
    const ready = !u.off_because && a.updates && a.ready;
    const staged = !ready ? null : u.mode === "auto"
      ? `${ready} is ready. It installs when you quit or restart.`
      : `${ready} is ready. Restart to install it.`;
    const appCanDownload = !u.off_because && a.updates && !a.downloading && Boolean(a.available);
    const primaryId = ready ? "st-app-update" : appCanDownload ? "st-app-download" : c.error ? "st-core-retry" : "st-core-update";
    const action = (id, label, callback) =>
      this.button(t, id, label, callback, id === primaryId ? "primary" : "secondary");
    let app;
    if (u.off_because) {
      app = [disabled, null];
    } else if (!a.updates) {
      app = ["This build updates with git.", null];
    } else if (a.downloading) {
      app = [a.available ? `Downloading ${a.available}…` : "Downloading…", null];
    } else if (a.available || a.error) {
      app = [
        a.error ? `Download failed. ${a.error}` : `${a.available} is available.`,
        a.available ? action("st-app-download", a.error ? "Try again" : "Download", () => run("app.download_update")) : null,
      ];
    } else {
      app = [null, null];
    }
    const core = u.off_because
      ? ["In-app core updates are off.", null]
      : c.managed
        ? [`Managed by ${c.managed}.${c.ready ? ` ${c.ready} is available.` : ""}`, null]
        : c.updating
          ? ["Updating… your terminals keep running.", null]
          : c.error
            ? [`The update failed: ${c.error}`, action("st-core-retry", "Try again", () => run("app.update_core"))]
            : c.ready
              ? [`${c.ready} is available. Your terminals keep running through the update.`, action("st-core-update", "Update herdr-core", () => run("app.update_core"))]
              : checks
                ? [null, null]
                : ["This build does not check for new core releases.", null];

    const version = (label, value) => h_flex().items_center().gap(6).child(label)
      .when(Boolean(value), el => el.child(div().font_family(MONO).text_size(12).text_color(t.dim).child(value)));
    const descriptions = {
      auto: "Checks hourly and installs downloaded updates when you quit or restart.",
      notify: "Checks hourly. You choose when to download and restart.",
      off: "Checks only when you choose Check now.",
    };
    return v_flex().w_full().gap(20)
      .when(checks, (el) => el.child(this.group(t, "Update mode", [
        this.row(t, "App updates", descriptions[u.mode], this.segmented(t, "st-updates", [
          ["auto", "Automatic"], ["notify", "Notify only"], ["off", "Off"],
        ], u.mode, (value, cx) => this.change((p) => {
          if (value === "auto") delete p.updates;
          else p.updates = value;
        }, cx, "updates")), "updates"),
        this.row(t, "Check for updates", result, check),
      ])))
      .child(this.group(t, "Herdr", [
        this.row(t, version("Herdr", a.version), [app[0], staged].filter(Boolean).join(" "), h_flex().max_w_full().flex_wrap().gap(8)
          .child(this.button(t, "st-whats-new", "What's new", () => run("app.whats_new")))
          .when(Boolean(app[1]), (el) => el.child(app[1]))
          .when(Boolean(ready), (el) => el.child(action("st-app-update", "Restart to update", () => run("app.update"))))),
      ]))
      .child(this.group(t, "herdr-core", [
        this.row(t, version("herdr-core", c.version), core[0], core[1]),
      ]));
  },
};


const baseMachines = Settings.prototype.machines;
const baseSelectWsl = Settings.prototype.selectWsl;
const baseLoadMachines = Settings.prototype.loadMachines;
const baseMachineRow = Settings.prototype.machineRow;
const pageMachineRow = herdPage.machineRow;

Object.assign(Settings.prototype, herdPage, alertsPage, updatesPage, {
  selectWsl: baseSelectWsl,
  async loadMachines(cx) {
    if (this.machineLoad) return this.machineLoad;
    const context = cx ?? this._cx;
    this.machineLoad = (async () => {
      if (context) this.readSleep?.("", context);
      if (window()?.platform === "windows") await this.loadWsl();
      const herd = herdEnabled() ? herdCommand(["network", "status"]).catch(error => ({ error })) : Promise.resolve(null);
      try {
        const r = await hc(["machine", "ls", "--json"]);
        if (r.code !== 0) throw new Error(r.stderr || r.stdout || "Couldn't read machines.");
        const list = JSON.parse(r.stdout).machines;
        if (!Array.isArray(list)) throw new Error("Couldn't read machines.");
        this.machineList = list.filter((m) => !m.temporary);
        this.machineError = null;
        if (context) {
          for (const machine of ["", ...this.machineList.map((m) => m.name)]) {
            if (!this.sleep[machine]) this.readSleep(machine, context);
          }
        }
      } catch (e) {
        this.machineError = String(e);
      } finally {
        this.herd = await herd;
      }
    })().finally(() => { this.machineLoad = null; });
    return this.machineLoad;
  },
  machines(t) {
    this.wslDistros ??= [];
    this.machineList ??= null;
    this.machineError ??= null;
    this.machineBusy ??= {};
    this.machineResults ??= {};
    this.machineEdit ??= null;
    this.machineNotice ??= null;
    this.herdErrors ??= {};
    this.stack ??= [];
    this.copied ??= null;
    if (!herdEnabled()) return baseMachines.call(this, t);
    return herdPage.machines.call(this, t);
  },
  machineRow(t, m, localVersion) {
    if (!herdEnabled()) return baseMachineRow.call(this, t, m, localVersion);
    const row = pageMachineRow.call(this, t, m, localVersion);
    if (this.sleep && this.sleepRow) row.child(this.sleepRow(t, m.name));
    return row;
  },
  alerts: alertsPage.alerts,
  stopUpdateCheck: updatesPage.stopUpdateCheck,
  followUpdateCheck: updatesPage.followUpdateCheck,
  updates: updatesPage.updates,
  notice(t, message) {
    return div().text_size(uiText.secondary).text_color(t.danger ?? t.blocked).child(message);
  },
  pill(t, label, tone = "muted") {
    const color = tone === "accent" ? t.accent : tone === "warn" ? t.working : t.muted;
    const bg = tone === "warn" ? t.working + "1a" : tone === "accent" ? t.accent + "1a" : t.control;
    return div().flex_none().px(6).py(1).rounded(4).bg(bg)
      .text_size(10.5).font_medium().text_color(color).child(label);
  },
  iconBox(t, name) {
    const dir = name === "smartphone" ? "frame/settings/" : "mods/workspace-chrome/";
    return div().size(20).flex_none().flex().items_center().justify_center()
      .child(svg(dir + name + ".svg").size(15).text_color(t.dim));
  },
  segmented(t, id, options, current, select) {
    return h_flex().p(2).gap(2).rounded(8).border_1().border_color(t.subtleBorder).bg(t.rail)
      .children(options.map(([value, label]) => {
        const selected = current === value;
        return div().id(`${id}-${label}`).px(10).h(24).flex().items_center().rounded(6)
          .text_size(uiText.secondary).font_weight(typography("weights").medium).text_color(selected ? t.foreground : t.muted).cursor_pointer()
          .when(selected, el => el.bg(t.control).border_1().border_color(t.border))
          .hover(s => s.bg(t.controlHover).text_color(t.foreground))
          .on_click((_e, cx) => select(value, cx)).child(label);
      }));
  },
  confirmStrip(t, id, message, cancel, confirm) {
    return h_flex().id(id).w_full().gap(12).justify_between().items_center().flex_wrap()
      .child(message ? div().flex_grow(1).flex_basis(185).min_w(0)
        .text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(message) : div().flex_grow(1))
      .child(h_flex().flex_none().gap(8).items_center()
        .child(this.button(t, id + "-cancel", "Cancel", cancel))
        .child(this.button(t, id + "-confirm", "Confirm", confirm)));
  },
  primaryButton(t, id, label, onClick) {
    return this.button(t, id, label, onClick);
  },
  closeWindow() {
    closeOverlay(props()?.overlay);
  },
  popPage(cx) {
    this.stack?.pop();
    this.cancelHerdEdit?.();
    this.handle?.focus();
    cx.notify();
  },
  pushDevice(member, cx) {
    this.cancelHerdEdit?.();
    (this.stack ??= []).push({ key: member.key, name: member.name });
    this.handle?.focus();
    cx.notify();
  },
  dismiss(cx) {
    if (this.picking) this.picking = null;
    else if (!this.cancelHerdEdit()) {
      if (this.stack?.length) this.popPage(cx);
      else this.closeWindow();
      return;
    }
    this.handle?.focus();
    cx.notify();
  },
});
