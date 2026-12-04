import { View, div, svg, image } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, spaces, panes, knownAgents, run, openOverlay, closeOverlay, props, window, keys, shared, setShared, readTextFile, exec, uiText, uiSize } from "herdr";
import { resolveLinearTarget } from "./linear-target.js";
import { resolveGithubTarget } from "./github-target.js";

// The last agents each machine reported, shown at once while knownAgents() checks again.
const KNOWN = "new-menu.agents";

function formatShortcut(keys, mac) {
  const labels = mac
    ? { control: "⌃", alt: "⌥", shift: "⇧", platform: "⌘", function: "Fn" }
    : { control: "Ctrl", alt: "Alt", shift: "⇧", platform: "Super", function: "Fn" };
  const modifier = new Map([
    ["ctrl", "control"], ["alt", "alt"], ["shift", "shift"], ["fn", "function"],
    ["cmd", "platform"], ["super", "platform"], ["win", "platform"],
    ["secondary", mac ? "platform" : "control"],
  ]);
  const keyLabels = new Map([...Object.entries(labels), ["escape", "Esc"], ["pageup", "Page Up"], ["pagedown", "Page Down"]]);
  const lowerAscii = text => text.replace(/[A-Z]/g, letter => letter.toLowerCase());

  return (keys ?? "").split(/\p{White_Space}+/u).filter(Boolean).map(stroke => {
    const parts = stroke.split("-");
    const held = new Set();
    let key;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const lower = lowerAscii(part);
      const mod = modifier.get(lower);
      if (mod) {
        held.add(mod);
      } else if (i === parts.length - 1) {
        if (/^[A-Z]$/.test(part)) held.add("shift");
        key = lower;
      } else if (parts[i + 1] === "" && stroke.endsWith("-")) {
        key = "-";
        break;
      } else if (parts[i + 1].length > 1 && parts[i + 1].startsWith(">")) {
        key = part;
        i++;
      } else {
        return stroke;
      }
    }
    // A modifier-only stroke presses the first held key in GPUI's priority order.
    if (key === undefined) {
      key = ["shift", "control", "alt", "platform", "function"].find(mod => held.has(mod));
      if (key === undefined) return stroke;
      held.delete(key);
    }
    const first = [...key][0] ?? "";
    const label = keyLabels.get(key) ?? first.toUpperCase() + key.slice(first.length);
    return [...Object.keys(labels).filter(mod => held.has(mod)).map(mod => labels[mod]), label].join(mac ? "" : " ");
  }).join(", ");
}

function shortcut(name) {
  const k = keys().find(b => b.section === "global" && b.action === name);
  return formatShortcut(k?.keys, window()?.platform === "macos");
}

export default class NewMenu extends View {
  init(_props, cx) {
    const space = spaces().find(s => s.active);
    const machine = space?.machine;
    const cwd = panes().find(p => p.focused)?.cwd || space?.folder;
    this.linear = null;
    this.github = null;
    cx.spawn(async cx => {
      this.linear = await resolveLinearTarget(cwd, machine, readTextFile, exec);
      cx.notify();
    });
    cx.spawn(async cx => {
      this.github = await resolveGithubTarget(cwd, machine, exec);
      cx.notify();
    });
    const where = machine ?? "";
    this.agents = shared(KNOWN)?.[where] ?? [];
    this.handle = cx.focus_handle();
    this.handle.focus();
    cx.spawn(async cx => {
      try {
        this.agents = await knownAgents({ on: machine });
        setShared(KNOWN, { ...shared(KNOWN), [where]: this.agents });
      }
      catch { this.failed = true; }
      cx.notify();
    });
  }
  row(id, icon, name, action, hint = "", enabled = true) {
    const t = theme();
    return h_flex().id(id).h(uiSize(31)).px(uiSize(9)).gap(uiSize(10)).rounded(uiSize(7)).items_center().flex_none()
      .text_color(enabled ? t.foreground : t.dim).when(enabled, el => el.hover(s => s.bg(t.selected)))
      .on_click(() => { if (enabled) { closeOverlay(props().overlay); action(); } })
      .child(icon).child(div().flex_1().child(name)).child(div().text_size(uiText.caption).text_color(t.dim).child(hint));
  }
  render() {
    const t = theme();
    const space = spaces().find(s => s.active);
    const startAgent = agent => run("tab.new", { space: space?.id, argv: agent.run });
    const installed = this.agents.filter(a => a.installed);
    const choices = this.failed ? installed : [...installed, ...this.agents.filter(a => !a.installed).slice(0, 2)];
    return v_flex().min_h(0).w_full().h(uiSize(Math.min(615, 291 + Math.max(1, choices.length + (this.failed ? 1 : 0)) * 31))).bg(t.popover).p(uiSize(5)).text_size(uiText.body)
      .id("new-menu").track_focus(this.handle)
      .on_key_down((e) => {
        if (e.modifiers.control || e.modifiers.platform || e.modifiers.alt) return;
        const agent = /^[1-9]$/.test(e.key) ? installed[Number(e.key) - 1] : null;
        if (!agent) return;
        closeOverlay(props().overlay);
        startAgent(agent);
      })
      .child(this.row("terminal", svg("icons/shell.svg").size(uiSize(14)), "Terminal", () => run("tab.new", { space: space?.id }), shortcut("tab.new")))
      .child(this.row("linear", div().w(uiSize(14)).child("◉"), "Linear", () => run("tab.new", { name: "Linear", space: space?.id, mod: "linear-browser", props: this.linear }), this.linear ? "" : "Checking…", Boolean(this.linear && space)))
      .child(this.row("github", div().w(uiSize(14)).child("◉"), "GitHub", () => run("tab.new", { name: "GitHub", space: space?.id, mod: "linear-browser", props: { url: this.github } }), this.github ? "" : "Checking…", Boolean(this.github && space)))
      .child(this.row("notion", div().w(uiSize(14)).child("◉"), "Notion", () => run("tab.new", { name: "Notion", space: space?.id, mod: "linear-browser", props: { url: "https://app.notion.com/" } }), "", Boolean(space)))
      .child(this.row("website", div().w(uiSize(14)).child("◉"), "Website…", () => run("tab.new", { name: "Website", space: space?.id, mod: "linear-browser" }), "", Boolean(space)))
      .child(div().px(uiSize(9)).pt(uiSize(8)).pb(uiSize(4)).text_size(uiText.caption).text_color(t.dim).child("Start an agent"))
      .child(v_flex().flex_1().min_h(0).overflow_y_scrollbar()
        .children(choices.map((a, i) => this.row(a.key, a.tint ? svg(a.icon).size(uiSize(14)).text_color(t.foreground) : image(a.icon).size(uiSize(14)), a.name,
          () => startAgent(a), a.installed ? (i < 9 ? String(i + 1) : "") : "not installed", a.installed)))
        .when(this.failed || this.agents.length === 0, el => el.child(div().px(uiSize(9)).py(uiSize(6)).text_color(t.dim).child(this.failed ? "Could not check installed agents" : "Checking installed agents…"))))
      .child(div().h(uiSize(1)).mx(uiSize(4)).my(uiSize(5)).bg(t.border))
      .child(this.row("space", div().w(uiSize(14)).child("+"), "New space", () => run("space.new"), shortcut("space.new")))
      .child(this.row("worktree", svg("mods/workspace-chrome/branch.svg").size(uiSize(14)), "New worktree…", () => openOverlay({ mod: "worktree", kind: "dialog", width: 460, height: 280, props: { space: space?.id, folder: panes().find(p => p.focused)?.cwd, action: "new" } }), "", Boolean(space)))
      .child(this.row("worktree-open", svg("mods/workspace-chrome/branch.svg").size(uiSize(14)), "Open worktree\u2026", () => openOverlay({ mod: "worktree", kind: "dialog", width: 560, height: 480, props: { space: space?.id, folder: panes().find(p => p.focused)?.cwd, action: "open" } }), "", Boolean(space)));
  }
}
