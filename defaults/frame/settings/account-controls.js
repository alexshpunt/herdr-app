// The small set of controls the Account pages are made of: buttons, tabs, segmented choices, text fields and the
// focus handling that makes every one of them reachable with the keyboard. Nothing here knows a credential or a
// provider; pages decide what the controls mean.
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, Input, Popup } from "gpui-base";
import { typography, uiText, uiSize } from "herdr";

export const I = name => `frame/settings/${name}.svg`;

// Sizes, in design pixels (uiSize scales them with the interface font).
export const CONTROL_HEIGHT = 30; // buttons and text fields (the mockup's --hit)
export const ICON = 15; // icons next to text (the mockup's --icon)
export const HIT = 28; // an icon-only button's hit area: at least 24 for WCAG 2.5.8
const TAB_RULE = 2; // the underline of the shown tab
const HANDLE_POOL = 96; // focus handles made at start: more than the controls of the longest page
const NO_BORDER = "#00000000";

export class AccountControls {
  constructor() {
    this.pool = [];
    this.cursor = 0;
    this.handles = new Map(); // control id -> focus handle, as of the last render
    this.modal = false; // a sheet is open: what is behind it is not a tab stop
    this.menu = null; // the open dropdown: { id, choices, choose, current, selected, width }
    this.wanted = null; // the control `restore` will give the keyboard to once it is drawn
  }

  /** Focus handles cannot be made while rendering, and a page's controls are only known then. So a pool is made at
   *  start; each render hands them out in order, and the same control gets the same handle while the page's controls
   *  keep their order. */
  start(cx) {
    while (this.pool.length < HANDLE_POOL) this.pool.push(cx.focus_handle());
  }

  /** A new render begins: hand the pool out from the start. */
  begin() {
    this.cursor = 0;
    this.handles = new Map();
  }

  /** Controls of the page drawn while a sheet is open get no handle, so Tab stays inside the sheet. */
  handle(id, behind = false) {
    if (behind && this.modal) return null;
    const handle = this.pool[this.cursor++] ?? null;
    if (handle) this.handles.set(id, handle);
    return handle;
  }

  /**
   * Move the keyboard to a control once it has been drawn (a sheet opened: into it; a sheet closed: back to its opener).
   * The control may not exist yet, so the request waits for the render that draws it; `flush` (the window's timer) does it.
   */
  restore(id, cx) {
    this.wanted = id;
    cx?.spawn(async kx => { this.flush(kx); kx.notify(); });
  }

  /** Give the keyboard to the control `restore` is waiting for, if it has been drawn. */
  flush(cx) {
    if (!this.wanted) return;
    const handle = this.handles.get(this.wanted);
    if (!handle) return;
    this.wanted = null;
    handle.focus();
    cx.notify();
  }

  /**
   * A clickable element the keyboard reaches: Tab stops here, Enter and Space act, focus shows a ring.
   * `behind`: the element belongs to the page, not to a sheet.
   */
  focusable(t, el, id, act, { ring = t.accent, behind = true, keys = null } = {}) {
    const handle = this.handle(id, behind);
    const control = el.id(id).border_1().border_color(NO_BORDER).on_click(act);
    if (!handle) return control;
    return control
      .track_focus(handle)
      .tab_stop(true)
      .focus_visible(s => s.border_color(ring))
      .on_key_down((e, kx) => {
        if (keys?.(e, kx) === true) { kx.stop_propagation(); return; }
        if (e.key !== "enter" && e.key !== "space" && e.key !== " ") return;
        act(e, kx);
        kx.stop_propagation();
      });
  }

  /**
   * A button. `primary` is the one main action of a view (solid); `danger` is a destructive one (text in the error
   * colour); `enabled: false` keeps it in place, dim, without hover or pointer, and `why` says why in a tooltip.
   */
  button(t, id, label, act, { primary = false, danger = false, enabled = true, why = null, behind = true, icon = null, wide = false } = {}) {
    const text = div().whitespace_nowrap().child(label);
    const content = icon
      ? h_flex().gap(uiSize(6)).items_center().justify_center().child(svg(I(icon)).size(uiSize(ICON)).flex_none()).child(text)
      : text;
    const el = h_flex()
      .items_center()
      .justify_center()
      .min_h(uiSize(CONTROL_HEIGHT))
      .px(uiSize(12))
      .py(uiSize(5))
      .rounded(uiSize(7))
      .text_size(uiText.body)
      .when(wide, e => e.min_w(uiSize(82)))
      .child(content);
    if (!enabled) {
      return el.id(id).border_1().border_color(t.border).bg(t.raised).text_color(t.dim).when(Boolean(why), e => e.tooltip(why));
    }
    return this.focusable(t, el, id, act, { behind, ring: t.accent })
      .cursor_pointer()
      .bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : danger ? t.blocked : t.foreground)
      .border_color(primary ? t.solid : t.border)
      .hover(s => s.opacity(primary ? 0.9 : 1).bg(primary ? t.solid : t.hover));
  }

  /** A button with an icon and no text: give it a tooltip that names the action. */
  iconButton(t, id, icon, label, act, { behind = true } = {}) {
    const box = h_flex().w(uiSize(HIT)).h(uiSize(HIT)).items_center().justify_center().rounded(uiSize(7))
      .child(svg(I(icon)).size(uiSize(ICON)).text_color(t.muted));
    return this.focusable(t, box, id, act, { behind })
      .cursor_pointer()
      .hover(s => s.bg(t.hover))
      .tooltip(label);
  }

  /** Choices side by side; one is selected. Every choice is a tab stop. Never wraps: keep the labels short. */
  segmented(t, id, choices, selected, choose, { behind = true } = {}) {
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
        return this.focusable(t, div(), `${id}-${index}`, (_e, kx) => choose(value, kx), { behind })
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

  /** The page tabs of the Account frame: an underline marks the shown one; focus is a ring around the tab. Left and
   *  Right on a focused tab show the previous or next page and keep the keyboard on its tab. */
  tabs(t, id, pages, selected, choose) {
    const step = index => (e, kx) => {
      const by = e.key === "left" ? -1 : e.key === "right" ? 1 : 0;
      if (by === 0) return false;
      const next = pages[(index + by + pages.length) % pages.length];
      if (!next || next.id === pages[index].id) return false;
      this.restore(`${id}-${next.id}`);
      choose(next.id, kx);
      return true;
    };
    return h_flex().w_full().gap(uiSize(16)).border_b(1).border_color(t.border)
      .children(pages.map((page, index) => {
        const on = page.id === selected;
        return this.focusable(t, v_flex(), `${id}-${page.id}`, (_e, kx) => choose(page.id, kx), { keys: step(index) })
          .rounded(uiSize(6))
          .px(uiSize(2))
          .cursor_pointer()
          .child(div().pt(uiSize(5)).pb(uiSize(6)).text_size(uiText.body)
            .when(on, el => el.font_weight(typography("weights").label).text_color(t.foreground))
            .when(!on, el => el.text_color(t.muted).hover(s => s.text_color(t.foreground)))
            .child(page.title))
          .child(div().h(uiSize(TAB_RULE)).w_full().bg(on ? t.accent : NO_BORDER));
      }));
  }

  /**
   * A trigger that shows the chosen option and opens a list of all of them. Arrow keys move, Enter or Space chooses,
   * Escape closes: the page forwards the window's keys to `menuKey`. `focusWindow` gives the keyboard to the window's own
   * key handler while the list is open.
   */
  dropdown(t, id, choices, selected, choose, { width = 150, focusWindow = null, behind = true } = {}) {
    const open = this.menu?.id === id;
    const current = choices.find(choice => choice.value === selected);
    const toggle = (_e, kx) => {
      if (open) this.menu = null;
      else {
        this.menu = { id, choices, choose, current: selected, selected: Math.max(0, choices.findIndex(choice => choice.value === selected)), width };
        focusWindow?.();
      }
      kx.notify();
    };
    const trigger = this.focusable(t, h_flex(), id, toggle, { behind })
      .w(uiSize(width)).h(uiSize(CONTROL_HEIGHT)).px(uiSize(10)).gap(uiSize(8)).items_center().rounded(uiSize(7)).bg(t.raised)
      .border_color(open ? t.accent : t.border).text_size(uiText.body).text_color(t.foreground).cursor_pointer()
      .hover(s => s.bg(t.hover))
      .child(div().flex_1().min_w(0).truncate().child(current?.label ?? String(selected)))
      .child(svg(I("chevron-down")).size(uiSize(11)).flex_none().text_color(t.muted));
    return Popup.new(`${id}-popup`, trigger).when(open, el => el.content(this.menuList(t)));
  }

  menuList(t) {
    const menu = this.menu;
    return v_flex().w(uiSize(menu.width)).p(uiSize(4)).rounded(uiSize(8)).border_1().border_color(t.border).bg(t.background)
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
    const value = menu.choices[index].value;
    if (value !== menu.current) menu.choose(value, kx); // choosing what is already shown changes nothing
    kx.notify();
  }

  /** Keys while a dropdown is open; returns true when it took the key. */
  menuKey(event, kx) {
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

  /** A text field in the look of the page's other controls. `error` turns the border to the error colour. */
  field(t, state, { width = null, error = false, focused = false } = {}) {
    return Input.new(state)
      .when(width !== null, el => el.w(uiSize(width)))
      .when(width === null, el => el.w_full())
      .h(uiSize(CONTROL_HEIGHT))
      .px(uiSize(8))
      .rounded(uiSize(6))
      .border_1()
      .border_color(error ? t.blocked : focused ? t.accent : t.border)
      .bg(t.background)
      .text_size(uiText.body)
      .text_color(t.foreground);
  }
}
