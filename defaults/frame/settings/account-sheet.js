// The modal sheet of the Account pages: a panel over a scrim that covers the whole Settings window, navigation included.
// A page returns it from `overlay(t, cx)`, sets `sheetOpen` while it shows and closes it from `closeSheet(kx)` (Escape is
// the window's `overlay.close` action, see account.js). The sheet draws; the page owns what it says and what its buttons
// do. Nothing here knows a credential.
//
// Keyboard: while a sheet is open the page sets `controls.modal` (account.js does it from `sheetOpen`), so the page's own
// controls get no focus handle and Tab stays among the sheet's controls. Build the sheet's controls with
// `{ behind: false }`. When the sheet closes, hand the keyboard back to its opener with `controls.restore(openerId, cx)`.
import { div, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { typography, uiText, uiSize } from "herdr";
import { I, ICON } from "./account-controls.js";

// Sizes, in design pixels (uiSize scales them with the interface font).
export const SHEET_WIDTH = 440; // the panel's widest (the mockup's 440)
const EDGE = 16; // room between the panel and the window's edge when the window is narrow
const PAD = 16; // the panel's padding (the mockup's 16)
const GAP = 12; // between the body's items
// The veil behind a sheet: a bluish tint on a light theme, black on a dark one (the mockup's --sheet-veil).
const VEIL_LIGHT = "#313e5424";
const VEIL_DARK = "#03070b70";
const luminance = color => {
  const hex = /^#([0-9a-f]{6})/iu.exec(String(color))?.[1];
  if (!hex) return 1;
  const [r, g, b] = [0, 2, 4].map(at => parseInt(hex.slice(at, at + 2), 16) / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};

const absorb = (_event, cx) => cx.stop_propagation();

export class AccountSheet {
  /** @param controls the page frame's AccountControls (buttons and the focus handles of the sheet's controls) */
  constructor(controls) {
    this.controls = controls;
  }

  /**
   * The sheet: scrim, panel, header (icon, title, close button), body and a right-aligned row of actions.
   * @param t the theme
   * @param {{ id: string, title: string, icon?: string, body: unknown[], actions?: unknown[], dialog?: boolean, width?: number, onClose: (kx: object) => void }} sheet
   *   `id` names the sheet's elements; `body` and `actions` are the elements to draw; `onClose` runs for the close button.
   */
  render(t, { id, title, icon = null, body, actions = [], onClose, dialog = false, width = SHEET_WIDTH }) {
    const close = this.controls.iconButton(t, `${id}-close`, "x", "Close", (_e, kx) => onClose(kx), { behind: false });
    const header = h_flex().w_full().px(uiSize(PAD)).py(uiSize(10)).gap(uiSize(8)).items_center().border_b(1).border_color(t.border)
      .when(Boolean(icon), el => el.child(svg(I(icon)).size(uiSize(ICON)).flex_none().text_color(t.muted)))
      .child(div().flex_1().min_w(0).when(!dialog, el => el.truncate()).text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).child(title))
      .child(close);
    const panel = v_flex().id(`${id}-panel`).w_full().max_w(uiSize(width)).mx(uiSize(EDGE))
      .when(dialog, el => el.role("dialog").accessibility_label(title))
      .rounded(uiSize(11)).border_1().border_color(t.border).bg(t.background).shadow_md()
      .on_mouse_down("left", absorb)
      .child(header)
      .child(v_flex().w_full().p(uiSize(PAD)).gap(uiSize(GAP)).children(body))
      .when(actions.length > 0, el => el.child(h_flex().w_full().px(uiSize(PAD)).pb(uiSize(PAD)).gap(uiSize(8)).items_center().justify_end().flex_wrap().children(actions)));
    // The scrim takes every press, so nothing behind the sheet reacts; it does not close the sheet (a key half typed in
    // is not lost by a stray click).
    return div().id(`${id}-scrim`).absolute().inset_0().flex().items_center().justify_center().bg(luminance(t.background) > 0.5 ? VEIL_LIGHT : VEIL_DARK)
      .on_mouse_down("left", absorb)
      .child(panel);
  }
}
