// Settings → Pi extensions: the settings of the Pi extensions (Stereo View, ...) of one chosen Pi, drawn from the schema
// each extension publishes through the Pierdr settings service. Nothing here knows an extension: rows are boolean,
// number, string or enum controls, and every value, default, rule and file belongs to the extension's adapter.
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, Popup } from "gpui-base";
import { spawnStream, terminals, spaces, machines, focused, uiText, uiSize } from "herdr";
import { HOST_COMMAND } from "./pi-host.js";
import { PiSettingsModel, describeValue, fitsSegmented } from "./pi-model.js";
import { locateTarget, candidates } from "./pi-target.js";

const I = name => `frame/settings/${name}.svg`;

// Sizes, in design pixels (uiSize scales them with the interface font).
const CONTROL_HEIGHT = 28; // text fields
const HIT = 28; // the reset button's hit area: at least 24 for WCAG 2.5.8
const ICON = 14; // the reset icon
const TEXT_FIELD_WIDTH = 112; // string rows
const HEADER_GAP = 4; // between the title and its description
const SECTION_GAP = 22; // between groups (the mockup's 22)
const INTRO_GAP = 16; // under the page title and the target header (the mockup's 16)
const COPY_GAP = 2; // between the lines of a row's text (the mockup's 2)
const HANDLE_POOL = 96; // focus handles made at start: more than the controls of the longest page
const DROPDOWN_WIDTH = 220;

export const PI_SECTION = "pi";
export const piSection = id => `pi:${id}`;
export const isPiSection = section => section === PI_SECTION || String(section).startsWith("pi:");

export class PiExtensionsSettings {
  constructor(view) {
    this.view = view;
    this.cx = null;
    this.dirty = false;
    this.model = new PiSettingsModel({
      open: machine => spawnStream(HOST_COMMAND[0], HOST_COMMAND.slice(1), { on: machine ?? "" }),
      // The window's timer repaints what changed (a stored context may not be able to notify after its turn).
      changed: () => { this.dirty = true; },
    });
    this.origin = null; // the Pi that had the keyboard when Settings opened, or why none did
    this.choosing = false; // the picker is open although a Pi is chosen
    this.editors = new Map(); // row key -> number editor
    this.texts = new Map(); // row key -> text input state
    // Focus handles cannot be made while rendering, and a page's controls are only known then. So a pool is made
    // at start; each render hands them out in order, and the same control gets the same handle while the page's
    // controls keep their order.
    this.pool = [];
    this.cursor = 0;
    this.menu = null; // the open dropdown: { id, choices, choose, current, selected }
    this.collapsed = new Map(); // "extension:section" -> bool (advanced sections start collapsed)
    this.confirmReset = null;
  }

  // Start ---------------------------------------------------------------

  /** Settings opened: pick up the Pi in the focused pane, if there is one. `address` comes from the opener, else focused(). */
  start(cx, address) {
    this.cx = cx;
    while (this.pool.length < HANDLE_POOL) this.pool.push(cx.focus_handle());
    let found = { kind: "none", reason: "no-pane" };
    const wanted = address ?? focused()?.terminal ?? null;
    if (wanted) {
      const record = terminals().find(terminal => terminal.address === wanted);
      found = record ? locateTarget(record) : { kind: "none", reason: "terminal-gone" };
    }
    this.origin = found;
    if (found.kind !== "pi") return;
    const [entry] = candidates({ terminals: terminals().filter(terminal => terminal.address === found.terminal) });
    this.choose(entry, cx);
  }

  choose(choice, cx) {
    if (!choice) return;
    this.cx = cx;
    this.choosing = false;
    this.editors.clear();
    this.texts.clear();
    cx.spawn(async cx => {
      this.cx = cx;
      await this.model.select(choice);
      // Opened onto "the Pi extensions" with a Pi found: show its first extension rather than the picker.
      if (this.view.section === PI_SECTION && !this.choosing && this.model.phase === "ready" && this.model.extensions.length) {
        this.view.section = piSection(this.model.extensions[0].id);
      }
      // Settings may have been opened straight onto one extension's page.
      if (this.view.section.startsWith("pi:")) {
        await this.model.load(this.view.section.slice(3));
        this.prepare(this.view.section.slice(3));
      }
      cx.notify();
    });
  }

  /** The window closes or reloads: stop the host process. */
  close() { this.model.close(); }

  /** The window's timer: time out unanswered requests and repaint what the service changed. */
  tick(cx) {
    this.model.sweep();
    if (this.dirty && cx) {
      this.dirty = false;
      cx.notify();
    }
  }

  // What the navigation needs ----------------------------------------------

  /** Entries under the "Pi extensions" heading: the Pi's extensions, or one entry that leads to choosing a Pi. */
  navEntries() {
    if (this.model.phase === "ready") return this.model.extensions.map(extension => ({ id: piSection(extension.id), title: extension.title, icon: "package" }));
    return [{ id: PI_SECTION, title: this.model.phase === "connecting" ? "Connecting…" : "Choose a Pi", icon: "package" }];
  }

  /** The section was shown: load its page. */
  show(section, cx) {
    this.cx = cx;
    this.confirmReset = null;
    this.choosing = section === PI_SECTION && this.model.choice != null;
    if (!section.startsWith("pi:") || this.model.phase !== "ready") return;
    const id = section.slice(3);
    cx.spawn(async cx => {
      this.cx = cx;
      await this.model.load(id);
      this.prepare(id);
      cx.notify();
    });
  }

  // Controls ------------------------------------------------------------

  /** The next handle of this render's pool; null when a page has more controls than the pool (they stay clickable). */
  handle() {
    return this.pool[this.cursor++] ?? null;
  }

  /** A clickable element the keyboard reaches: Tab stops here, Enter and Space act, focus shows a ring. */
  focusable(t, el, id, cx, act, ring = t.accent) {
    const handle = this.handle();
    const control = el.id(id).border_1().border_color("#00000000").on_click(act);
    if (!handle) return control;
    return control
      .track_focus(handle)
      .tab_stop(true)
      .focus_visible(s => s.border_color(ring))
      .on_key_down((e, kx) => {
        if (e.key !== "enter" && e.key !== "space" && e.key !== " ") return;
        act(e, kx);
        kx.stop_propagation();
      });
  }

  button(t, id, label, cx, act, { primary = false, enabled = true } = {}) {
    const el = div()
      .px(uiSize(12))
      .py(uiSize(5))
      .rounded(uiSize(7))
      .text_size(uiText.body)
      .whitespace_nowrap()
      .child(label);
    if (!enabled) return el.border_1().border_color(t.border).bg(t.raised).text_color(t.dim);
    return this.focusable(t, el, id, cx, act)
      .cursor_pointer()
      .bg(primary ? t.accent : t.raised)
      .text_color(primary ? t.accent_foreground : t.foreground)
      .hover(s => s.opacity(primary ? 0.9 : 1).bg(primary ? t.accent : t.hover));
  }

  toggle(t, id, on, cx, act, label) {
    const knob = div().w(uiSize(16)).h(uiSize(16)).rounded(uiSize(8)).bg(on ? t.accent_foreground : t.muted);
    // The On track is the accent colour, so the ring uses the text colour to stay visible in both states.
    return this.focusable(t, div(), id, cx, act, t.foreground)
      .w(uiSize(40))
      .h(uiSize(24))
      .rounded(uiSize(12))
      .cursor_pointer()
      .bg(on ? t.accent : t.hover)
      .flex()
      .items_center()
      .px(uiSize(1))
      .when(on, el => el.justify_end())
      .tooltip(`${label}: ${on ? "On" : "Off"}`)
      .child(knob);
  }

  /** A trigger showing the choice and a menu of all choices. ↑ ↓ move, Enter chooses, Escape closes (see keyDown). */
  dropdown(t, id, choices, selected, cx, choose) {
    const open = this.menu?.id === id;
    const current = choices.find(choice => choice.value === selected);
    const toggle = (_e, kx) => {
      this.cx = kx;
      if (open) this.menu = null;
      else {
        this.menu = { id, choices, choose, current: selected, selected: Math.max(0, choices.findIndex(choice => choice.value === selected)) };
        this.view.handle.focus(); // the window's key handler drives the open menu
      }
      kx.notify();
    };
    const trigger = this.focusable(t, h_flex(), id, cx, toggle)
      .w(uiSize(DROPDOWN_WIDTH)).h(uiSize(CONTROL_HEIGHT)).px(uiSize(10)).gap(uiSize(8)).items_center()
      .rounded(uiSize(7)).bg(t.raised).text_size(uiText.body).text_color(t.foreground).cursor_pointer()
      .when(open, el => el.border_color(t.accent))
      .hover(s => s.bg(t.hover))
      .child(div().flex_1().min_w(0).truncate().child(current?.label ?? String(selected)))
      .child(svg(I("chevron-down")).size(uiSize(11)).flex_none().text_color(t.muted));
    return Popup.new(`${id}-popup`, trigger).when(open, el => el.content(this.menuList(t)));
  }

  menuList(t) {
    const menu = this.menu;
    return v_flex().w(uiSize(DROPDOWN_WIDTH)).p(uiSize(4)).rounded(uiSize(8)).border_1().border_color(t.border).bg(t.background)
      .on_mouse_down_out((_e, kx) => { this.menu = null; kx.notify(); })
      .children(menu.choices.map((choice, index) => div().id(`${menu.id}-opt-${index}`).h(uiSize(28)).px(uiSize(8)).flex().items_center()
        .rounded(uiSize(5)).text_size(uiText.body).text_color(t.foreground).cursor_pointer()
        .hover(s => s.bg(t.hover))
        .when(index === menu.selected, el => el.bg(t.hover))
        .on_click((_e, kx) => this.pick(menu, index, kx))
        .child(choice.label)));
  }

  pick(menu, index, kx) {
    this.menu = null;
    this.cx = kx;
    const value = menu.choices[index].value;
    if (value !== menu.current) menu.choose(value); // choosing what is already shown writes nothing
    kx.notify();
  }

  /** Keys while a dropdown is open; Settings' key handler calls this first. Returns true when it took the key. */
  keyDown(event, kx) {
    const menu = this.menu;
    if (!menu) return false;
    const count = menu.choices.length;
    if (event.key === "down" || event.key === "up") menu.selected = (menu.selected + (event.key === "down" ? 1 : count - 1)) % count;
    else if (event.key === "enter" || event.key === "space" || event.key === " ") this.pick(menu, menu.selected, kx);
    else if (event.key === "escape") this.menu = null;
    else return false;
    kx.notify();
    kx.stop_propagation();
    return true;
  }

  /** Choices side by side; one is selected. Every choice is a tab stop. */
  segmented(t, id, choices, selected, cx, choose) {
    // Never wraps: fitsSegmented only allows labels that fit one line, and the row moves the whole control below the
    // text when the row is too narrow for both.
    return h_flex()
      .flex_none()
      .p(uiSize(2))
      .gap(uiSize(2))
      .rounded(uiSize(8))
      .border_1()
      .border_color(t.border)
      .bg(t.background)
      .children(choices.map(({ value, label }, index) => {
        const on = selected === value;
        return this.focusable(t, div(), `${id}-${index}`, cx, () => choose(value))
          .whitespace_nowrap()
          .px(uiSize(12))
          .py(uiSize(4))
          .rounded(uiSize(6))
          .text_size(uiText.body)
          .cursor_pointer()
          .when(on, el => el.bg(t.raised).text_color(t.foreground).border_color(t.border))
          .when(!on, el => el.text_color(t.muted).hover(s => s.text_color(t.foreground)))
          .child(label);
      }));
  }

  /** Make the input states of a page's number and text rows. Inputs cannot be made while rendering, so this runs
   *  when a page's schema arrives; render only looks them up. */
  prepare(pageId) {
    const page = this.model.page(pageId);
    if (!page?.schema) return;
    for (const section of page.schema.sections) {
      for (const row of section.rows) {
        const key = `${page.id}:${row.id}`;
        if (row.type === "number" && !this.editors.has(key)) {
          this.editors.set(key, this.view.numberEditor(
            () => ({ value: this.rowState(page, row).value, min: row.min ?? -Number.MAX_SAFE_INTEGER, max: row.max ?? Number.MAX_SAFE_INTEGER,
              unit: row.unit ? ` ${row.unit}` : "", fractional: row.integer !== true }),
            (value, kx) => this.save(page, row, value, kx),
          ));
        }
        if (row.type === "string" && !this.texts.has(key)) {
          const input = InputState.new({ placeholder: String(row.default ?? "") });
          const entry = { input, focused: false };
          const commit = kx => {
            const value = input.value().trim();
            if (value !== String(this.rowState(page, row).value)) this.save(page, row, value, kx);
          };
          input.on("focus", (_e, kx) => { entry.focused = true; kx.notify(); });
          input.on("blur", (_e, kx) => { entry.focused = false; commit(kx); kx.notify(); });
          input.on("submit", (_e, kx) => { commit(kx); this.view.handle.focus(); });
          this.texts.set(key, entry);
        }
      }
    }
  }

  numberControl(t, page, row) {
    const key = `${page.id}:${row.id}`;
    const editor = this.editors.get(key);
    const value = this.rowState(page, row).value;
    if (!editor) return div().text_size(uiText.body).text_color(t.muted).child(`${value}${row.unit ? ` ${row.unit}` : ""}`);
    const step = row.step ?? 1;
    const clamp = value => Math.max(row.min ?? -Infinity, Math.min(row.max ?? Infinity, Math.round(value * 1e6) / 1e6));
    const by = delta => (_e, kx) => this.save(page, row, clamp(this.rowState(page, row).value + delta), kx);
    return this.view.numberArea(this.view.stepper(t, `pi-${page.id}-${row.id}`, editor, by(-step), by(step)), editor);
  }

  textControl(t, page, row, state) {
    const key = `${page.id}:${row.id}`;
    const entry = this.texts.get(key);
    if (!entry) return div().text_size(uiText.body).text_color(t.muted).child(String(state.value));
    // Follow the saved value until the person types.
    if (!entry.focused && entry.input.value() !== String(state.value)) entry.input.set_value(String(state.value));
    return Input.new(entry.input)
      .w(uiSize(TEXT_FIELD_WIDTH))
      .h(uiSize(CONTROL_HEIGHT))
      .px(uiSize(8))
      .rounded(uiSize(7))
      .border_1()
      .border_color(state.error ? t.blocked : entry.focused ? t.accent : t.border)
      .bg(t.raised)
      .text_size(uiText.body)
      .text_color(t.foreground);
  }

  control(t, page, row, state, cx) {
    const save = value => this.save(page, row, value, cx);
    const id = `pi-${page.id}-${row.id}`;
    switch (row.type) {
      case "boolean": return this.toggle(t, id, state.value === true, cx, () => save(!(state.value === true)), row.label);
      case "enum": return fitsSegmented(row.choices)
        ? this.segmented(t, id, row.choices, state.value, cx, save)
        : this.dropdown(t, id, row.choices, state.value, cx, save);
      case "number": return this.numberControl(t, page, row);
      default: return this.textControl(t, page, row, state);
    }
  }

  rowState(page, row) { return this.model.rowState(page, row); }

  save(page, row, value, cx) {
    this.cx = cx;
    this.model.set(page, row.id, value);
  }

  // The reset icon: active only while this scope holds its own value.
  resetButton(t, page, row, state, cx) {
    const mark = svg(I("refresh")).size(uiSize(ICON)).text_color(state.overridden ? t.muted : t.dim);
    const box = div().w(uiSize(HIT)).h(uiSize(HIT)).flex().items_center().justify_center().rounded(uiSize(7)).child(mark);
    if (!state.overridden || state.pending) {
      return box.id(`pi-${page.id}-${row.id}-reset`).opacity(0.5).tooltip(page.scope === "project" ? "Already using the global value" : "Already using the default");
    }
    return this.focusable(t, box, `pi-${page.id}-${row.id}-reset`, cx, (_e, kx) => { this.cx = kx; this.model.resetRow(page, row.id); })
      .cursor_pointer()
      .hover(s => s.bg(t.hover))
      .tooltip(`Reset ${row.label} to ${page.scope === "project" ? "the global value" : "its default"}`);
  }

  // Pieces ----------------------------------------------------------------

  row(t, page, row, cx) {
    const state = this.rowState(page, row);
    return h_flex()
      .w_full()
      .min_h(uiSize(52))
      .px(uiSize(16))
      .py(uiSize(12))
      .gap(uiSize(12))
      .items_center()
      .flex_wrap()
      .child(v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(uiSize(COPY_GAP))
        .child(div().text_size(uiText.body).text_color(t.foreground).child(row.label))
        .when(Boolean(row.description), el => el.child(div().text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.muted).child(row.description)))
        .child(div().text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.muted)
          .child(`${state.fallback.label}: ${describeValue(row, state.fallback.value)}`))
        .when(Boolean(state.error), el => el.child(div().id(`pi-${page.id}-${row.id}-error`).text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.blocked).child(state.error))))
      .child(h_flex().flex_none().max_w_full().gap(uiSize(8)).items_center().opacity(state.pending ? 0.6 : 1)
        .child(this.control(t, page, row, state, cx))
        .child(this.resetButton(t, page, row, state, cx)));
  }

  group(t, page, section, cx) {
    const key = `${page.id}:${section.id}`;
    const collapsed = this.collapsed.has(key) ? this.collapsed.get(key) : section.advanced === true;
    const rows = section.rows.map(row => this.row(t, page, row, cx));
    const head = section.advanced === true
      ? this.focusable(t, h_flex(), `pi-${page.id}-${section.id}-fold`, cx, (_e, kx) => { this.collapsed.set(key, !collapsed); kx.notify(); })
        .items_center().gap(uiSize(6)).px(uiSize(2)).pb(uiSize(8)).cursor_pointer().text_size(uiText.body).font_semibold().text_color(t.foreground)
        .child(svg(I(collapsed ? "chevron-right" : "chevron-down")).size(uiSize(ICON)).text_color(t.dim))
        .child(section.title)
      : this.view.heading(t, section.title);
    return v_flex().w_full()
      .child(head)
      .when(!collapsed, el => el.child(this.view.card(t, rows)));
  }

  /** Which Pi is edited, and the way to change it. */
  targetHeader(t, cx) {
    const m = this.model;
    const choice = m.choice;
    const detail = [choice.machine ?? "This computer", m.resolved?.agentDir, m.resolved?.projectRoot ? `project ${m.resolved.projectRoot}` : null].filter(Boolean).join(" · ");
    return h_flex().w_full().gap(uiSize(12)).items_center().flex_wrap().px(uiSize(16)).py(uiSize(10)).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface)
      .child(v_flex().flex_grow(1).flex_basis(160).min_w(0).gap(uiSize(2))
        .child(div().text_size(uiText.body).font_medium().text_color(t.foreground).truncate().child(`Editing ${choice.title}`))
        .child(div().id("pi-target-detail").text_size(uiText.secondary).text_color(t.muted).truncate().tooltip(detail).child(detail)))
      .child(this.button(t, "pi-change", "Change…", cx, (_e, kx) => { this.cx = kx; this.view.showSection(PI_SECTION, kx); }));
  }

  message(t, title, body, actions = []) {
    return v_flex().w_full().gap(uiSize(8)).p(uiSize(16)).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface)
      .child(div().text_size(uiText.body).font_medium().text_color(t.foreground).child(title))
      .when(Boolean(body), el => el.child(div().text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.muted).child(body)))
      .when(actions.length > 0, el => el.child(h_flex().gap(uiSize(8)).pt(uiSize(4)).children(actions)));
  }

  title(t, text, about) {
    return v_flex().gap(uiSize(HEADER_GAP))
      .child(div().text_size(uiText.title).font_semibold().text_color(t.foreground).child(text))
      .when(Boolean(about), el => el.child(div().text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.muted).child(about)));
  }

  // The picker: every Pi that reports itself, then each machine's default Pi. Never a silent guess.
  picker(t, cx) {
    const m = this.model;
    const entries = candidates({ terminals: terminals(), spaces: spaces(), machines: machines() });
    const row = entry => {
      const current = m.choice?.id === entry.id;
      return h_flex().w_full().min_h(uiSize(52)).px(uiSize(16)).py(uiSize(10)).gap(uiSize(12)).items_center().flex_wrap()
        .child(v_flex().flex_grow(1).flex_basis(160).min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).text_color(t.foreground).truncate().child(entry.title))
          .child(div().text_size(uiText.secondary).text_color(t.muted).truncate().child(entry.detail)))
        .child(current
          ? div().text_size(uiText.secondary).text_color(t.muted).child("Editing")
          : this.button(t, `pi-pick-${entry.id}`, "Edit", cx, (_e, kx) => this.choose(entry, kx)));
    };
    const running = entries.filter(entry => entry.kind === "pi").map(row);
    const defaults = entries.filter(entry => entry.kind === "default").map(row);
    return v_flex().w_full().gap(uiSize(SECTION_GAP))
      .child(this.title(t, "Pi extensions", "Choose which Pi these settings belong to. Settings follow the Pi of the pane you opened them from; with none in focus, choose one here."))
      .when(m.phase === "failed", el => el.child(this.failed(t, cx)))
      .child(this.view.group(t, "Running Pis", running.length ? running
        : [this.view.row(t, "No Pi reports its settings", "A Pi appears here when it runs the Pierdr target extension (Pi 1.8.0 or newer).", div())]))
      .child(this.view.group(t, "Default Pi of a machine", defaults, "Edits the global settings of the machine's default agent folder. Project folders come from your open spaces."))
      .when(m.problems.length > 0, el => el.child(this.view.group(t, "Extensions that could not be read",
        m.problems.map(problem => this.view.row(t, problem.package, problem.message, div())))));
  }

  failed(t, cx) {
    const m = this.model;
    const missing = m.error?.code === "HOST_NOT_INSTALLED";
    return this.message(t, missing ? "The settings service is not installed here" : "Could not reach the settings service",
      missing ? `${m.error.message} Run the Pierdr installer on ${m.choice?.machine ?? "this computer"} (node settings-host/scripts/install.mjs in the Pierdr repository), then try again.` : m.error?.message,
      [this.button(t, "pi-retry", "Try again", cx, (_e, kx) => this.choose(m.choice, kx), { primary: true })]);
  }

  // Pages -----------------------------------------------------------------

  /** The page items of the section; main.js wraps each in the body's padding. */
  render(t, section, cx) {
    this.cx = cx;
    this.cursor = 0;
    const m = this.model;
    if (section === PI_SECTION || !m.choice || this.choosing) return [this.picker(t, cx)];
    const header = this.targetHeader(t, cx).mb(uiSize(INTRO_GAP));
    if (m.phase === "connecting") return [header, this.message(t, "Connecting…", `Starting the settings service on ${m.choice.machine ?? "this computer"}.`)];
    if (m.phase === "failed") return [header, this.failed(t, cx)];
    const id = section.slice(3);
    const extension = m.extensions.find(candidate => candidate.id === id);
    if (!extension) return [header, this.message(t, "This extension is not available", "It is not installed or enabled for this Pi any more.")];
    const page = m.page(id);
    if (!page || page.status === "loading") return [header, this.message(t, `Loading ${extension.title}…`, null)];
    if (page.status === "failed") {
      return [header, this.message(t, `Could not load ${extension.title}`, page.error, [this.button(t, "pi-reload", "Try again", cx, (_e, kx) => this.show(section, kx), { primary: true })])];
    }
    const schema = page.schema;
    const scopes = m.scopes(page);
    const resetLabel = page.scope === "project" ? "Clear project overrides" : "Reset section";
    const sectionIds = schema.sections.map(candidate => candidate.id);
    const actions = h_flex().gap(uiSize(8)).items_center().flex_wrap()
      .when(scopes.length > 1, el => el.child(this.segmented(t, `pi-${id}-scope`,
        scopes.map(scope => ({ value: scope, label: scope === "global" ? "Global" : "Project" })), page.scope, cx, scope => m.setScope(page, scope))))
      .child(this.confirmReset === id
        ? h_flex().gap(uiSize(8)).items_center()
          .child(this.button(t, "pi-reset-confirm", resetLabel, cx, (_e, kx) => { this.cx = kx; this.confirmReset = null; this.resetAll(page, sectionIds); }, { primary: true }))
          .child(this.button(t, "pi-reset-cancel", "Cancel", cx, (_e, kx) => { this.confirmReset = null; kx.notify(); }))
        : this.button(t, "pi-reset-page", resetLabel, cx, (_e, kx) => { this.confirmReset = id; kx.notify(); }, { enabled: m.anyOverridden(page) }));
    const intro = h_flex().w_full().gap(uiSize(12)).items_start().flex_wrap().mb(uiSize(INTRO_GAP))
      .child(div().flex_grow(1).flex_basis(200).min_w(0).child(this.title(t, schema.extension.title, schema.extension.description)))
      .child(actions);
    const items = [header, intro];
    if (page.status === "stale") items.push(this.message(t, "Showing the last values read", page.error, [this.button(t, "pi-refresh", "Reload", cx, (_e, kx) => this.show(section, kx))]).mb(uiSize(SECTION_GAP)));
    for (const sectionSchema of schema.sections) items.push(this.group(t, page, sectionSchema, cx).mb(uiSize(SECTION_GAP)));
    const footer = [schema.extension.storage ? `Saved in ${schema.extension.storage}.` : null,
      page.scope === "project" ? "Project values take priority." : "Changes apply as you edit.", page.notice].filter(Boolean).join(" ");
    items.push(div().px(uiSize(2)).text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.muted).child(footer));
    return items;
  }

  /** "Reset section": each group in turn, so the service resets every group in one step. */
  resetAll(page, sectionIds) {
    const m = this.model;
    const store = m.store(page);
    const rows = new Map(page.schema.sections.map(section => [section.id, section.rows]));
    for (const id of sectionIds) {
      if (rows.get(id).some(row => store.values[row.id]?.overridden)) m.resetSection(page, id);
    }
  }
}
