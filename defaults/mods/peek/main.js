// The bar on top of a peeked agent (an overlay the agents list opens for a
// sub-agent, or a terminal address link): who it is and how it's doing, ↗ to
// go to its pane (or, without one, keep it as a tab in a space on its machine:
// the shown one, else its nearest ancestor's, else the first), ✕ to close.
// Props: { terminal, overlay, flowId?, peekMod?, name?, entry? }. The ask
// flow and mod entry select the one-row waiting-item header.

import { View, div, image, svg } from "gpui-kit";
import { h_flex } from "gpui-base";
import { typography, agents, terminals, panes, spaces, run, theme, props, shared, closeOverlay, uiText, uiSize } from "herdr";
import { waitingEntry, waitingForm, peekTarget } from "./forms.js";

// Header spacing and icon sizes, in UI-scaled pixels.
const HEADER_PADDING = 12;
const GROUP_GAP = 8;
const ICON_SIZE = 14;
const CONTROL_SIZE = 24;
const CHEVRON_WIDTH = 8;
const CHEVRON_HEIGHT = 12;
const CLOSE_SIZE = 12;
const CONTROL_RADIUS = 5;
const WAITING_FORMS = "project-spaces.waiting-forms";

const SPIN = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
// The icon from the app's program table: a one-color glyph or a picture.
function icon(p, size, color) {
  if (!p?.icon) return null;
  return p.tint ? svg(p.icon).size(uiSize(size)).flex_none().text_color(color) : image(p.icon).w(uiSize(size)).h(uiSize(size)).flex_none();
}
const WORDS = { working: "working", blocked: "needs you", done: "finished", idle: "idle" };

export default class Peek extends View {
  init(_props, cx) {
  }

  term() {
    return terminals().find((t) => t.address === props()?.terminal);
  }

  status() {
    const addr = props()?.terminal;
    return agents().find((a) => a.address === addr)?.status ?? this.term()?.status ?? null;
  }

  // A pane stays on its terminal's machine (terminal.keep refuses another one's space).
  keepSpace(terminal, parent) {
    const machine = terminal?.includes("/") ? terminal.split("/")[0] : null;
    const all = spaces();
    const shown = all.find((s) => s.active) ?? all[0];
    if ((shown?.machine ?? null) === machine) return shown;
    const there = all.filter((s) => (s.machine ?? null) === machine);
    if (there.length < 2) return there[0];
    const allPanes = panes();
    const allTerminals = terminals();
    const seen = new Set();
    while (parent && !seen.has(parent)) {
      seen.add(parent);
      const tab = allPanes.find((p) => p.terminal === parent)?.tab;
      const space = there.find((s) => s.tabs.some((c) => c.id === tab));
      if (space) return space;
      parent = allTerminals.find((t) => t.address === parent)?.parent;
    }
    return there[0];
  }

  button(t, id, label, onClick) {
    return div()
      .id(id)
      .role("button")
      .accessibility_label(label)
      .px(uiSize(8))
      .py(uiSize(2))
      .rounded(uiSize(5))
      .text_color(t.muted)
      .cursor_pointer()
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .on_click(onClick)
      .child(label);
  }

  iconButton(t, id, label, content, onClick) {
    return div()
      .id(id)
      .role("button")
      .size(uiSize(CONTROL_SIZE))
      .flex_none()
      .flex()
      .items_center()
      .justify_center()
      .rounded(uiSize(CONTROL_RADIUS))
      .text_color(t.muted)
      .cursor_pointer()
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .accessibility_label(label)
      .tooltip(label)
      .on_click(onClick)
      .child(content);
  }

  waitingHeader(t, terminal, overlay, id, isMod, title, k, home, space) {
    const findEntry = () => isMod
      ? waitingEntry(shared(WAITING_FORMS), terminal, "review", id)
      : waitingForm(shared(WAITING_FORMS), terminal, id);
    const entry = findEntry();
    const pic = icon(k?.program, ICON_SIZE, t.foreground);
    const name = k?.name || k?.template || k?.program?.name || terminal || "";
    const shortId = terminal?.split("/").pop() ?? "";
    const go = (direction) => {
      // Resolve again at click time in case an item was answered since render.
      const target = findEntry()?.[direction];
      if (target) {
        const { command, args } = peekTarget(target);
        run(command, args);
      }
    };
    const arrow = (direction, label) => this.iconButton(t, `ask-${direction}`, label,
      svg(`mods/peek/chevron-${direction === "previous" ? "left" : "right"}.svg`)
        .w(uiSize(CHEVRON_WIDTH)).h(uiSize(CHEVRON_HEIGHT)),
      () => go(direction));
    const itemTitle = entry?.title || title;
    return h_flex()
      .size_full()
      .px(uiSize(HEADER_PADDING))
      .gap(uiSize(GROUP_GAP))
      .items_center()
      .bg(t.surface)
      .border_b(1)
      .border_color(t.border)
      .text_size(uiText.secondary)
      .when(Boolean(pic), (el) => el.child(pic))
      .child(div().min_w(0).truncate().tooltip(name).font_weight(typography("weights").label).text_color(t.foreground).child(name))
      .child(div().flex_none().text_color(t.dim).child(shortId))
      .child(div().flex_1().min_w(0).truncate().text_color(t.muted)
        .when(Boolean(itemTitle), (el) => el.tooltip(itemTitle).child(`· ${itemTitle}`)))
      .when(Boolean(entry), (el) => el.child(h_flex().flex_none().items_center()
        .child(arrow("previous", "Previous waiting item"))
        .child(div().text_color(t.muted).child(`${entry.position}/${entry.count}`))
        .child(arrow("next", "Next waiting item"))))
      .when(isMod, (el) => el.child(this.button(t, "mod-open-tab", "Open as tab", () => run("mod.peek.keep", {})).flex_none()))
      .when(!isMod && (home || Boolean(space)), (el) => el.child(this.button(t, "ask-open-chat", "Open chat", () => {
        if (space && !space.active) run("space.select", { id: space.id });
        run(home ? "pane.focus" : "terminal.keep", { terminal });
        closeOverlay(overlay);
      }).flex_none()))
      .child(this.iconButton(t, "close", "Close peek", svg("mods/peek/close.svg").size(uiSize(CLOSE_SIZE)), () => closeOverlay(overlay)));
  }

  render() {
    const t = theme();
    const { terminal, overlay, flowId, peekMod, name, entry } = props() ?? {};
    const k = this.term();
    const st = this.status();
    const pic = icon(k?.program, 14, t.foreground);
    const parent = k?.parent ? terminals().find((p) => p.address === k.parent) : null;
    const home = panes().some((p) => p.terminal === terminal);
    const space = home ? null : this.keepSpace(terminal, k?.parent);
    if (peekMod || flowId) return this.waitingHeader(t, terminal, overlay, peekMod ? entry : flowId, Boolean(peekMod), name, k, home, space);
    const glyph = st === "working" ? SPIN[0] : st === "idle" ? "○" : st ? "●" : "·";
    return h_flex()
      .size_full()
      .px(uiSize(12))
      .gap(uiSize(8))
      .items_center()
      .bg(t.surface)
      .border_b(1)
      .border_color(t.border)
      .text_size(uiText.secondary)
      .child(div().w(uiSize(12)).flex_none().text_color(t[st] ?? t.dim).when(st === "working", (el) => el.frames(SPIN, 90)).child(glyph))
      .when(Boolean(pic), (el) => el.child(pic))
      .child(div().truncate().font_weight(typography("weights").label).text_color(t.foreground).child(k?.name || k?.template || k?.program?.name || terminal || ""))
      .when(Boolean(st), (el) => el.child(div().flex_none().text_color(t[st] ?? t.dim).child(WORDS[st] ?? st)))
      .when(Boolean(parent), (el) => el.child(div().truncate().text_color(t.dim).child(`from ${parent.name || parent.address}`)))
      .child(div().flex_1())
      .when(home || Boolean(space), (el) =>
        el.child(
          this.button(t, "keep", home ? "↗ go to" : "↗ keep", () => {
            if (space && !space.active) run("space.select", { id: space.id });
            run(home ? "pane.focus" : "terminal.keep", { terminal });
            closeOverlay(overlay);
          }),
        ),
      )
      .child(this.button(t, "close", "✕", () => closeOverlay(overlay)));
  }
}
