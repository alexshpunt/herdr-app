// The controls of Settings pages that are drawn from a schema: boolean, number, string and enum rows, each with a
// label, a description, a default and a reset. Nothing here knows who publishes the schema: a page names its source
// (`page.source`, see `SettingsSource` in pi-model.js) and the controls ask it for values and tell it what changed.
// Used by the Pi extensions pages (pi-extensions.js) and by the pages mods declare (mod-settings.js).
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextareaState, Textarea, Popup } from "gpui-base";
import { typography, uiText, uiSize } from "herdr";
import { describeValue, fieldText, fitsSegmented, isRadio, neighbour, parseList, sameList, sectionsInScope } from "./schema.js";

const I = name => `frame/settings/${name}.svg`;
const isPiPage = page => page.key.startsWith("pi:");
const atDefault = (row, value) => row.type === "list" ? sameList(row.default, value) : value === row.default;

// Sizes, in design pixels (uiSize scales them with the interface font).
const CONTROL_HEIGHT = 28; // text fields
const HIT = 28; // the reset button's hit area: at least 24 for WCAG 2.5.8
const ICON = 14; // the reset icon
const TEXT_FIELD_WIDTH = 112; // string rows
const LIST_FIELD_WIDTH = 158; // list rows (the mockup's 158 px textarea); wraps below the text when the row is narrow
const LIST_MIN_ROWS = 2; // a list field shows two lines when empty or short ...
const LIST_MAX_ROWS = 6; // ... grows with its content up to six, then scrolls
const HEADER_GAP = 4; // between the title and its description
const LABEL_LINE = 23; // a row label's line: set so a radio row spaces its label and description like a plain row (measured on screen: cap top to the next line's cap top)
const HEADER_ICON = 20; // the extension's icon before the page title
const HEADER_ICON_GAP = 10;
export const SECTION_GAP = 22; // between groups (the mockup's 22)
export const INTRO_GAP = 16; // under the page title and the target header (the mockup's 16)
const COPY_GAP = 2; // between the lines of a row's text (the mockup's 2)
const HANDLE_POOL = 96; // focus handles made at start; a page that needs more grows the pool when its schema arrives
const HANDLES_PER_ROW = 2; // a control and its reset
const HANDLES_CHROME = 16; // header buttons, the scope switch and the reset-page buttons
const DROPDOWN_WIDTH = 220;
const RADIO = 16; // the radio circle of a described choice
const RADIO_DOT = 8;

/** A page element id that is safe to build from a source-qualified key such as `mod:project-spaces`. */
const slug = key => String(key).replace(/[^A-Za-z0-9_-]+/g, "-");

export class SchemaControls {
  constructor(view) {
    this.view = view;
    this.cx = null;
    this.editors = new Map(); // row key -> number editor
    this.texts = new Map(); // row key -> text input state
    // Focus handles cannot be made while rendering, and a page's controls are only known then. So a pool is made
    // at start; each render hands them out in order, and the same control gets the same handle while the page's
    // controls keep their order.
    this.pool = [];
    this.cursor = 0;
    this.active = null; // the text or list field that has the keyboard: { input, page, row, ... }
    this.page = null; // the page being drawn, for keys that act on it
    this.menu = null; // the open dropdown: { id, choices, choose, current, selected }
    this.collapsed = new Map(); // "page:section" -> bool (advanced sections start collapsed)
  }

  /** Settings opened. */
  start(cx) {
    this.cx = cx;
    while (this.pool.length < HANDLE_POOL) this.pool.push(cx.focus_handle());
  }

  /** Make sure the pool covers a page: about two handles a row (the control and its reset), one more for each choice
   *  of a segmented or radio row, one for each section's fold, and the page's own buttons. Handles cannot be made
   *  while drawing, so this runs when the page's schema arrives; the pool only grows. */
  ensurePool(schema, cx = this.cx) {
    let need = HANDLES_CHROME;
    for (const section of schema?.sections ?? []) {
      need += 1;
      for (const row of section.rows) need += HANDLES_PER_ROW + (row.type === "enum" ? row.choices.length : 0);
    }
    try {
      while (this.pool.length < need) this.pool.push(cx.focus_handle());
    } catch {
      // A context that cannot make handles now keeps the pool it has; the rest of the page stays clickable.
    }
  }

  /** A page starts drawing: its controls take handles from the first one again. */
  begin(cx) {
    this.cx = cx;
    this.cursor = 0;
  }

  /** The inputs of a source were made again (a new page, another Pi): forget the old ones. */
  forget(prefix) {
    for (const map of [this.editors, this.texts]) for (const key of [...map.keys()]) if (key.startsWith(prefix)) map.delete(key);
  }

  // Controls ------------------------------------------------------------

  /** The next handle of this render's pool; null when a page has more controls than the pool (they stay clickable). */
  handle() {
    return this.pool[this.cursor++] ?? null;
  }

  /** A clickable element the keyboard reaches: Tab stops here, Enter and Space act, focus shows a ring. `step` (a
   *  member of a group) takes the arrow keys too: it gets the key's name and returns true when it moved the focus. */
  focusable(t, el, id, cx, act, ring = t.accent, step = null, stay = false) {
    const handle = this.handle();
    const control = el.id(id).border_1().border_color("#00000000").on_click(act);
    if (!handle) return control;
    return control
      .track_focus(handle)
      .tab_stop(true)
      .focus_visible(s => s.border_color(ring))
      .on_key_down((e, kx) => {
        if (e.key === "enter" || e.key === "space" || e.key === " ") {
          act(e, kx);
          if (stay) handle.focus(); // choosing redraws the page; the keyboard stays on the control
        } else if (!step || !step(e.key, kx)) return;
        kx.stop_propagation();
      });
  }

  /** The arrow keys of a group of focusables: Left/Right (and Up/Down in a column) move the focus to the neighbour,
   *  stopping at the ends; nothing is chosen until Enter or Space. The members are consecutive tab stops, so the
   *  window moves the focus the way Tab does, which also draws the focus ring (a handle focused directly shows none). */
  stepper(count, vertical = false) {
    return index => key => {
      const target = neighbour(index, count(), key, vertical);
      if (target === null) return false;
      if (target > index) globalThis.window.focus_next();
      else if (target < index) globalThis.window.focus_prev();
      return true;
    };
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
      .role("button")
      .accessibility_label(label)
      .cursor_pointer()
      .bg(primary ? t.accent : t.raised)
      .text_color(primary ? t.accent_foreground : t.foreground)
      .hover(s => s.opacity(primary ? 0.9 : 1).bg(primary ? t.accent : t.hover));
  }

  toggle(t, id, on, cx, act, label) {
    const knob = div().w(uiSize(16)).h(uiSize(16)).rounded(uiSize(8)).bg(on ? t.accent_foreground : t.muted);
    // The On track is the accent colour, so the ring uses the text colour to stay visible in both states.
    return this.focusable(t, div(), id, cx, act, t.foreground, null, true)
      .role("switch")
      .aria_selected(on)
      .accessibility_label(label)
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
      .role("combo_box")
      .accessibility_label(current?.label ?? String(selected))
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
    if (!menu) return event.key === "escape" ? this.escape(kx) : false;
    const count = menu.choices.length;
    if (event.key === "down" || event.key === "up") menu.selected = (menu.selected + (event.key === "down" ? 1 : count - 1)) % count;
    else if (event.key === "enter" || event.key === "space" || event.key === " ") this.pick(menu, menu.selected, kx);
    else if (event.key === "escape") this.menu = null;
    else return false;
    kx.notify();
    kx.stop_propagation();
    return true;
  }

  /** True while Escape has something to give up (an open menu, a field in use, refused values on the page): Settings
   *  then takes the Escape for itself instead of closing. */
  escapable() {
    return Boolean(this.menu || this.active || Object.keys(this.page?.drafts ?? {}).length > 0);
  }

  /** Escape in a field gives up what was typed there: the field shows the saved value again and the keyboard goes back
   *  to the window. With no field in use, it drops the values the service refused on the page. Either way it is taken,
   *  so Settings stays open; the next Escape closes it. */
  escape(kx) {
    const entry = this.active;
    if (entry) {
      const state = this.rowState(entry.page, entry.row);
      entry.discarding = true;
      entry.programmatic = fieldText(entry.row, state.value);
      entry.input.set_value(entry.programmatic);
      entry.page.source.discardDraft?.(entry.page, entry.row.id);
      this.view.handle.focus(); // the field's blur then finds nothing to save
    } else {
      const page = this.page;
      const refused = Object.keys(page?.drafts ?? {});
      if (refused.length === 0) return false;
      for (const rowId of refused) {
        // The field may still hold the refused text (and the keyboard): it shows the saved value and does not save again.
        const entry = this.texts.get(`${page.key}:${rowId}`);
        const row = page.schema.sections.flatMap(section => section.rows).find(candidate => candidate.id === rowId);
        if (entry && row) {
          entry.discarding = true;
          entry.programmatic = fieldText(row, this.rowState(page, row).value);
          entry.input.set_value(entry.programmatic);
        }
        page.source.discardDraft?.(page, rowId);
      }
      this.view.handle.focus();
    }
    kx.notify();
    kx.stop_propagation();
    return true;
  }

  /** Choices side by side; one is selected. Every choice is a tab stop. */
  segmented(t, id, choices, selected, cx, choose) {
    // Never wraps: fitsSegmented only allows labels that fit one line, and the row moves the whole control below the
    // text when the row is too narrow for both.
    const step = this.stepper(() => choices.length);
    return h_flex()
      .id(`${id}-group`)
      .role("radio_group")
      .flex_none()
      .p(uiSize(2))
      .gap(uiSize(2))
      .rounded(uiSize(8))
      .border_1()
      .border_color(t.border)
      .bg(t.background)
      .children(choices.map(({ value, label }, index) => {
        const on = selected === value;
        return this.focusable(t, div(), `${id}-${index}`, cx, () => choose(value), t.accent, step(index), true)
          .role("radio_button")
          .aria_selected(on)
          .accessibility_label(label)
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

  /** Choices one under the other, each with its own explanation; one is selected. Every choice is a tab stop. The
   *  default says so in its explanation, so no "Default" line is needed under the row. */
  radio(t, id, row, selected, cx, choose) {
    const step = this.stepper(() => row.choices.length, true);
    return v_flex().id(`${id}-group`).role("radio_group").accessibility_label(row.label).w_full().gap(uiSize(10)).children(row.choices.map(({ value, label, description }, index) => {
      const on = selected === value;
      const note = value === row.default ? `${description} (Default)` : description;
      const circle = div().flex_none().w(uiSize(RADIO)).h(uiSize(RADIO)).mt(uiSize(2)).rounded(uiSize(RADIO / 2)).border_1()
        .border_color(on ? t.accent : t.muted).flex().items_center().justify_center()
        .when(on, el => el.child(div().w(uiSize(RADIO_DOT)).h(uiSize(RADIO_DOT)).rounded(uiSize(RADIO_DOT / 2)).bg(t.accent)));
      return this.focusable(t, h_flex(), `${id}-${index}`, cx, () => choose(value), t.accent, step(index), true)
        .role("radio_button")
        .aria_selected(on)
        .accessibility_label(label)
        .w_full()
        .items_start()
        .gap(uiSize(10))
        .py(uiSize(2))
        .rounded(uiSize(6))
        .cursor_pointer()
        .child(circle)
        .child(v_flex().flex_grow(1).min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).text_color(t.foreground).child(label))
          .child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(note)));
    }));
  }

  /** Make the input states of a page's number and text rows. Inputs cannot be made while rendering, so a source
   *  calls this when a page's schema arrives (a page that is known at start, as a mod's, at start); render only
   *  looks them up. */
  prepare(page, cx) {
    if (!page?.schema) return;
    this.ensurePool(page.schema, cx);
    for (const section of page.schema.sections) {
      for (const row of section.rows) {
        const key = `${page.key}:${row.id}`;
        if (row.type === "number" && !this.editors.has(key)) {
          this.editors.set(key, this.view.numberEditor(
            () => {
              // A number the service refused stays shown, beside the reason, until it is edited or Escape is pressed.
              const state = this.rowState(page, row);
              const shown = typeof state.draft?.value === "number" ? state.draft.value : state.value;
              return { value: shown, min: row.min ?? -Number.MAX_SAFE_INTEGER, max: row.max ?? Number.MAX_SAFE_INTEGER,
                unit: row.unit ? ` ${row.unit}` : "", fractional: row.integer !== true, words: true };
            },
            (value, kx) => this.save(page, row, value, kx),
          ));
        }
        if ((row.type === "string" || row.type === "list") && !this.texts.has(key)) this.texts.set(key, this.fieldEntry(page, row));
      }
    }
  }

  /** The state behind a string or list row's field: an input, or a textarea that grows between two and six lines.
   *  What the person types is saved when the field loses the keyboard or Enter is pressed in a one-line field; a
   *  value the service refuses stays in the field (`draft`) with the reason until it is edited or Escape is pressed. */
  fieldEntry(page, row) {
    const list = row.type === "list";
    const input = list ? TextareaState.new({ rows: LIST_MIN_ROWS }) : InputState.new({ placeholder: String(row.default ?? "") });
    if (list) input.set_auto_grow(LIST_MIN_ROWS, LIST_MAX_ROWS);
    const entry = { input, focused: false, page, row, programmatic: null };
    const commit = kx => {
      const state = this.rowState(page, row);
      const text = input.value();
      // A refused value is not sent again by leaving the field; it goes when it is edited.
      if (state.draft && text === fieldText(row, state.draft.value)) return;
      const next = list ? parseList(row, text) : text.trim();
      if (list ? sameList(next, state.value) : next === String(state.value)) {
        if (state.draft || state.error) page.source.discardDraft?.(page, row.id);
        return;
      }
      this.save(page, row, next, kx);
    };
    input.on("focus", (_e, kx) => { entry.focused = true; entry.discarding = false; this.active = entry; kx.notify(); });
    input.on("blur", (_e, kx) => {
      entry.focused = false;
      if (this.active === entry) this.active = null;
      // Escape gave the text up: the blur that follows must not save it, and the field shows the saved value again.
      const given = entry.discarding;
      entry.discarding = false;
      if (!given) commit(kx);
      kx.notify();
    });
    input.on("change", (_e, kx) => {
      // Typing into a refused value ends its error; the field's own `set_value` is not typing.
      if (input.value() === entry.programmatic) return;
      const state = this.rowState(page, row);
      if (state.draft || state.error) page.source.discardDraft?.(page, row.id);
      kx.notify();
    });
    input.on("submit", (_e, kx) => { commit(kx); this.view.handle.focus(); });
    return entry;
  }

  /** The field shows what is saved, or the refused value while there is one; never while the person is typing or
   *  while a save is on its way. */
  syncField(entry, row, state) {
    const wanted = fieldText(row, state.draft ? state.draft.value : state.value);
    if (entry.focused || state.pending || entry.input.value() === wanted) return;
    entry.programmatic = wanted;
    entry.input.set_value(wanted);
  }

  numberControl(t, page, row) {
    const key = `${page.key}:${row.id}`;
    const editor = this.editors.get(key);
    const value = this.rowState(page, row).value;
    if (!editor) return div().text_size(uiText.body).text_color(t.muted).child(`${value}${row.unit ? ` ${row.unit}` : ""}`);
    const step = row.step ?? 1;
    const clamp = value => Math.max(row.min ?? -Infinity, Math.min(row.max ?? Infinity, Math.round(value * 1e6) / 1e6));
    const by = delta => (_e, kx) => this.save(page, row, clamp(this.rowState(page, row).value + delta), kx);
    return this.view.numberArea(this.view.stepper(t, `schema-${slug(page.key)}-${row.id}`, editor, by(-step), by(step)), editor);
  }

  textControl(t, page, row, state) {
    const key = `${page.key}:${row.id}`;
    const entry = this.texts.get(key);
    if (!entry) return div().text_size(uiText.body).text_color(t.muted).child(String(state.value));
    this.syncField(entry, row, state);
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

  /** A list row: its items in a small multi-line field, one per line or separated by commas as the row says. */
  listControl(t, page, row, state) {
    const entry = this.texts.get(`${page.key}:${row.id}`);
    if (!entry) return div().text_size(uiText.body).text_color(t.muted).child(describeValue(row, state.value));
    this.syncField(entry, row, state);
    return Textarea.new(entry.input)
      .w(uiSize(LIST_FIELD_WIDTH))
      .max_w_full()
      .px(uiSize(8))
      .py(uiSize(5))
      .rounded(uiSize(7))
      .border_1()
      .border_color(state.error ? t.blocked : entry.focused ? t.accent : t.border)
      .bg(t.raised)
      .text_size(uiText.body)
      .line_height(typography("legacy.settingsList").lineHeight)
      .text_color(t.foreground);
  }

  control(t, page, row, state, cx) {
    const save = value => this.save(page, row, value, cx);
    const id = `schema-${slug(page.key)}-${row.id}`;
    switch (row.type) {
      case "boolean": return this.toggle(t, id, state.value === true, cx, () => save(!(state.value === true)), row.label);
      case "enum":
        if (isRadio(row)) return this.radio(t, id, row, state.value, cx, save);
        return fitsSegmented(row.choices)
          ? this.segmented(t, id, row.choices, state.value, cx, save)
          : this.dropdown(t, id, row.choices, state.value, cx, save);
      case "number": return this.numberControl(t, page, row);
      case "list": return this.listControl(t, page, row, state);
      default: return this.textControl(t, page, row, state);
    }
  }

  rowState(page, row) { return page.source.rowState(page, row); }

  /** Tell the page's source. A synchronous source (a mod's) has changed state by the time it returns, so the window
   *  is told to draw it; an asynchronous one (the Pi service) repaints through its own timer. */
  save(page, row, value, cx) {
    this.cx = cx;
    const result = page.source.set(page, row.id, value);
    if (!(result && typeof result.then === "function")) cx?.notify?.();
    return result;
  }

  // The reset icon: active only while this scope holds its own value.
  resetButton(t, page, row, state, cx) {
    const pi = isPiPage(page);
    const active = pi ? this.piResetIds?.has(row.id) : state.overridden;
    // Keep the control column and focus order stable, without drawing a disabled reset.
    if (pi && !active) { this.handle(); return div().w(uiSize(HIT)).h(uiSize(HIT)); }
    const mark = svg(I("refresh")).size(uiSize(ICON)).text_color(pi ? t.accent : active ? t.muted : t.dim);
    const box = div().w(uiSize(HIT)).h(uiSize(HIT)).flex().items_center().justify_center().rounded(uiSize(7)).child(mark);
    const id = `schema-${slug(page.key)}-${row.id}-reset`;
    if (state.pending && pi) { this.handle(); return box.id(id).opacity(0.5).disabled(true); }
    if (!active || state.pending) {
      return box.id(id).opacity(0.5).tooltip(page.scope === "project" ? "Already using the global value" : "Already using the default");
    }
    return this.focusable(t, box, id, cx, (_e, kx) => {
      this.cx = kx;
      const result = page.source.resetRow(page, row.id);
      if (!(result && typeof result.then === "function")) kx.notify();
    })
      .role("button")
      .accessibility_label(pi ? `${page.scope === "project" ? "Reset to global" : "Reset to default"}: ${row.label}` : `Reset ${row.label}`)
      .cursor_pointer()
      .hover(s => s.bg(t.hover))
      .tooltip(`Reset ${row.label} to ${page.scope === "project" ? "the global value" : "its default"}`);
  }

  // Pieces ----------------------------------------------------------------

  /** Whether the line "Default: …" shows under a row. A source may say no (a page whose rows already show it). */
  showsDefault(page, row) { return page.defaultLine ? page.defaultLine(row) : true; }

  scopeStatus(t, page, row, state, id) {
    if (!isPiPage(page) || state.unreadable) return [];
    const override = page.scope === "project" && state.overridden;
    const label = state.globalOnly ? "Global only"
      : override ? "Overridden here"
      : state.origin === "environment" ? "Set by the environment"
      : state.origin === "session" ? "Set by this session"
      : page.scope === "project" ? "Inherited from Global"
      : atDefault(row, state.value) ? null : "Changed from default";
    return label ? [h_flex().id(`${id}-scope-status`).gap(uiSize(6)).mt(uiSize(2)).items_center()
      .when(override, el => el.child(div().flex_none().w(uiSize(5)).h(uiSize(5)).rounded(uiSize(3)).bg(t.muted)))
      .child(div().text_size(uiText.secondary).text_color(t.muted).child(label))] : [];
  }

  row(t, page, row, cx, section) {
    const state = this.rowState(page, row);
    const id = `schema-${slug(page.key)}-${row.id}`;
    const rejection = this.editors.get(`${page.key}:${row.id}`)?.rejected;
    const lines = [
      ...(row.description ? [div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(row.description)] : []),
      // A radio row's choices already mark the default; in a project it still says what the global value is.
      ...(!isPiPage(page) && this.showsDefault(page, row) && (!isRadio(row) || page.scope === "project") ? [div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted)
        .child(`${state.fallback.label}: ${describeValue(row, state.fallback.value)}`)] : []),
      ...this.scopeStatus(t, page, row, state, id),
      // What the adapter says about the row beyond its value, as plain text ("Effective: off. Disabled in Global.").
      ...(state.note ? [div().id(`${id}-note`).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(state.note)] : []),
      ...(state.error ? [div().id(`${id}-error`).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.blocked).child(state.error)] : []),
      // A number the person typed that is no number, or outside the range: said here, and the field shows what is saved.
      ...(rejection ? [div().id(`${id}-rejected`).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.blocked).child(rejection)] : []),
    ];
    if (isRadio(row)) return this.radioRow(t, page, row, state, cx, section, lines);
    const copy = v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(uiSize(COPY_GAP))
      .child(div().text_size(uiText.body).text_color(t.foreground).child(row.label))
      .children(lines);
    return h_flex()
      .w_full()
      .min_h(uiSize(52))
      .px(uiSize(16))
      .py(uiSize(12))
      .gap(uiSize(12))
      .items_center()
      .flex_wrap()
      .child(copy)
      .child(h_flex().flex_none().max_w_full().gap(uiSize(8)).items_center().opacity(state.pending ? 0.6 : 1)
        .child(state.locked ? this.lockedValue(t, row, state) : this.control(t, page, row, state, cx))
        .when(!state.locked, el => el.child(this.resetButton(t, page, row, state, cx))));
  }

  /** What a row shows while its page cannot be changed (see the source's `locked`): the value as plain text, with no
   *  control to click or Tab to. A value that was never read is not guessed. */
  lockedValue(t, row, state) {
    return div().id(`schema-locked-${slug(row.id)}`).text_size(uiText.body).text_color(t.muted).child(state.unreadable ? "Not read" : describeValue(row, state.value));
  }

  /** A row whose choices explain themselves: the choices take the row's width and the reset sits at its end. The
   *  label is left out when it only repeats the group's title. */
  radioRow(t, page, row, state, cx, section, lines) {
    const repeats = section && String(section.title).trim().toLowerCase() === String(row.label).trim().toLowerCase();
    const reset = () => div().flex_none().child(this.resetButton(t, page, row, state, cx));
    // With a label of its own, the reset sits on the label's line as in every other row; only a row without a label
    // (the group's title says it) keeps the reset at the end of the choices.
    if (!repeats) {
      return v_flex()
        .w_full()
        .min_h(uiSize(52))
        .px(uiSize(16))
        .py(uiSize(12))
        .gap(uiSize(10))
        .opacity(state.pending ? 0.6 : 1)
        // The label line is no taller than the text: the reset button's taller box is laid over it (centred, reaching
        // into the row's padding), so this row spaces its label and description like every other row.
        .child(v_flex().w_full().gap(uiSize(COPY_GAP))
          .child(div().relative().w_full().h(uiSize(LABEL_LINE))
            .child(div().w_full().min_w(0).text_size(uiText.body).text_color(t.foreground).child(row.label))
            .when(!state.locked, el => el.child(h_flex().absolute().inset_0().items_center().justify_end().child(reset()))))
          .children(lines))
        .child(state.locked ? this.lockedValue(t, row, state) : this.control(t, page, row, state, cx));
    }
    return h_flex()
      .w_full()
      .min_h(uiSize(52))
      .px(uiSize(16))
      .py(uiSize(12))
      .gap(uiSize(12))
      .items_start()
      .child(v_flex().flex_grow(1).min_w(0).gap(uiSize(10)).opacity(state.pending ? 0.6 : 1)
        .children(lines)
        .child(state.locked ? this.lockedValue(t, row, state) : this.control(t, page, row, state, cx)))
      .when(!state.locked, el => el.child(reset()));
  }

  /** The groups of a page: a heading, a card of rows, the section's description under it. */
  groups(t, page, cx) {
    this.page = page;
    const pi = isPiPage(page);
    this.piResetIds = pi ? new Set(page.source.resettableRows(page).map(row => row.id)) : null;
    // Pi shows the Global-only rows alongside inherited or overridden rows; they are read-only in a project.
    const groups = pi && page.scope === "project" ? page.schema.sections.map(section => ({ section, rows: section.rows })) : sectionsInScope(page.schema, page.scope);
    return groups.map(({ section, rows }) => this.group(t, page, section, cx, rows).mb(uiSize(SECTION_GAP)));
  }

  group(t, page, section, cx, shown = section.rows) {
    const key = `${page.key}:${section.id}`;
    const collapsed = this.collapsed.has(key) ? this.collapsed.get(key) : section.advanced === true;
    const rows = shown.map(row => this.row(t, page, row, cx, section));
    const head = section.advanced === true
      ? this.focusable(t, h_flex(), `schema-${slug(page.key)}-${section.id}-fold`, cx, (_e, kx) => { this.collapsed.set(key, !collapsed); kx.notify(); })
        .items_center().gap(uiSize(6)).px(uiSize(2)).pb(uiSize(8)).cursor_pointer().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.accent)
        .child(svg(I(collapsed ? "chevron-right" : "chevron-down")).size(uiSize(ICON)).text_color(t.dim))
        .child(section.title)
      : this.sectionHeading(t, section.title);
    return v_flex().w_full()
      .child(head)
      .when(!collapsed, el => el.child(this.view.card(t, rows)))
      .when(!collapsed && Boolean(section.description), el => el.child(this.view.caption(t, section.description)));
  }

  message(t, title, body, actions = []) {
    return v_flex().w_full().gap(uiSize(8)).p(uiSize(16)).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface)
      .child(div().text_size(uiText.body).font_weight(typography("weights").medium).text_color(t.foreground).child(title))
      .when(Boolean(body), el => el.child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(body)))
      .when(actions.length > 0, el => el.child(h_flex().gap(uiSize(8)).pt(uiSize(4)).children(actions)));
  }

  title(t, text, about) {
    return v_flex().gap(uiSize(HEADER_GAP))
      .child(this.titleLine(t, text))
      .when(Boolean(about), el => el.child(this.about(t, about)));
  }

  /** The page title, with the extension's own icon before it when it has one. */
  titleLine(t, text, icon) {
    const title = div().text_size(uiText.title).font_weight(typography("weights").label).text_color(t.foreground).child(text);
    return icon
      ? h_flex().items_center().gap(uiSize(HEADER_ICON_GAP)).child(div().flex_none().child(svg(I(icon)).size(uiSize(HEADER_ICON)).text_color(t.accent))).child(title)
      : title;
  }

  about(t, text) {
    return div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(text);
  }

  /** The head of an extension page: the title and the page's actions (scope, reset) on one line, the description under
   *  both at the page's full width, so a long description never gets squeezed beside the buttons. A page with no
   *  actions, such as a mod's, passes none. */
  pageHeader(t, { text, about, icon, actions }) {
    return v_flex().w_full().gap(uiSize(HEADER_GAP)).mb(uiSize(INTRO_GAP))
      .child(h_flex().w_full().gap(uiSize(12)).items_center().flex_wrap()
        .child(div().flex_grow(1).flex_basis(160).min_w(0).child(this.titleLine(t, text, icon)))
        .when(Boolean(actions), el => el.child(actions)))
      .when(Boolean(about), el => el.child(this.about(t, about)));
  }

  /** A section's heading: the accent colour, as in the mockup (other Settings pages keep the plain one). */
  sectionHeading(t, text) {
    return h_flex().items_center().px(uiSize(2)).pb(uiSize(8)).text_size(uiText.body).font_weight(typography("weights").label).text_color(t.accent).child(text);
  }
}
