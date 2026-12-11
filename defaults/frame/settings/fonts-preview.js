import { div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";

// The specimen is laid out at r3's design size before the Fit scale is applied.
export const FONTS_PREVIEW_WIDTH = 1280;
export const FONTS_PREVIEW_HEIGHT = 800;
const SIDEBAR_WIDTH = 212;
const TITLEBAR_HEIGHT = 34;
const TERMINAL_SHARE = 0.36;
const ACTIVITY_SHARE = 0.36;

const HAIRLINE = 1;
const TURN_EDGE = 3;
const SPACE = { tight: 2, small: 4, glyph: 6, inner: 8, group: 12, section: 16 };
const RADIUS = { tag: 4, control: 6, bubble: 14 };
const BUBBLE_WIDTH = "85%";
const ICON = { brand: 16, action: 13, group: 12, send: 12 };
const STATUS_DOT = 6;
const SIDEBAR_INDENT = 24;
const SEND_SIZE = 22;
const HOT_TINT = "0d";
const HOT_EDGE = "80";
const PICKED_EDGE = "66";
const TURN_TINT = "2e";

const CATEGORY_LABEL = {
  interface: "Interface",
  terminal: "Terminal",
  chat: "Chat",
  activity: "Activity",
  code: "Code",
};

const GROUPS = [
  ["pierdr", [
    ["typography tokens", "2m", "working", true],
    ["history loading", "14m", "working"],
    ["compaction notices", "1h", "idle"],
    ["Terminal", "zsh", "dim"],
  ]],
  ["herdr-app", [
    ["settings schema", "6m", "working"],
    ["release window", "3h", "idle"],
  ]],
  ["pi-stereo-view", [["GUI v2 states", "1d", "idle"]]],
];

const TOOLS = [
  ["17:43", "read", "docs/typography-tokens.md", "0.2s"],
  ["17:43", "bash", 'rg -n "Consolas" src', "1.1s"],
  ["17:44", "edit", "src/theme.rs", "0.4s"],
  ["17:44", "edit", "src/markdown.rs", "0.3s"],
  ["17:45", "bash", "cargo test -q typography", "6.8s"],
];

// ASCII keeps the terminal specimen independent of a running shell or fixture session.
const PROMPT = [["dev@workstation", "ansi2"], [":"], ["~/dev/pierdr", "ansi4"], ["$ "]];
const TERMINAL = [
  [...PROMPT, ["cargo test -q typography"]],
  [["running 14 tests"]],
  [[".............."]],
  [["test result: "], ["ok", "ansi2"], [". 14 passed; 0 failed; finished in 0.41s"]],
  [...PROMPT, ["git status --short"]],
  [[" M", null, true], [" src/theme.rs"]],
  [[" M", null, true], [" src/markdown.rs"]],
  [["?? docs/typography-tokens.md", "dim"]],
  PROMPT,
];

/** A synthetic App specimen. All type comes from the same resolver as the live App. */
export function fontsPreview(theme, options) {
  return new Preview(theme, options).render();
}

class Preview {
  constructor(theme, { typography, terminalCell, scale, selected, hovered, onHover, onSelect }) {
    this.theme = theme;
    this.roles = typography.roles;
    this.terminalGrid = typography.terminalGrid;
    this.terminalCell = terminalCell;
    this.scale = scale;
    this.selected = selected;
    this.hovered = hovered;
    this.onHover = onHover;
    this.onSelect = onSelect;
  }

  px(value) { return value * this.scale; }
  length(value) { return `${this.px(value)}px`; }

  type(el, key, color = this.theme.foreground) {
    const role = this.roles[key];
    return el.font_family(role.family) // typography-guard: host-value draft roles from typography()/fontSettings preview
      .text_size(this.px(role.sizeDip)) // typography-guard: host-value draft roles from typography()/fontSettings preview
      .font_weight(role.weight) // typography-guard: host-value draft roles from typography()/fontSettings preview
      .text_color(color)
      .when(role.lineHeightDip !== null, node => node.line_height(this.length(role.lineHeightDip))); // typography-guard: host-value draft roles from typography()/fontSettings preview
  }

  text(key, value, color) {
    return this.type(div().min_w(0), key, color).child(value);
  }

  icon(name, size, color, directory = "mods/workspace-chrome") {
    return svg(`${directory}/${name}.svg`).size(this.px(size)).flex_none().text_color(color);
  }

  dot(color, square = false) {
    return div().size(this.px(STATUS_DOT)).rounded(this.px(square ? HAIRLINE : STATUS_DOT)).flex_none().bg(color);
  }

  region(el, part, category) {
    const { theme, hovered, selected } = this;
    const hot = category === hovered;
    const picked = category === selected;
    const edge = theme.accent.slice(0, 7);
    return el.id(`fonts-preview-${part}`).relative().role("button")
      .accessibility_label(`${CATEGORY_LABEL[category]} preview`).aria_selected(picked).cursor_pointer()
      .on_mouse_move((_event, cx) => {
        // The narrowest region wins when inline Code sits inside Chat or Activity.
        cx.stop_propagation();
        if (category !== hovered) this.onHover(category, true, cx);
      })
      .on_click((_event, cx) => {
        cx.stop_propagation();
        this.onSelect(category, cx);
      })
      .when(hot || picked, node => node.child(div().absolute().inset_0().border(this.px(HAIRLINE))
        .border_color(edge + (hot ? HOT_EDGE : PICKED_EDGE))
        .when(picked && !hot, outline => outline.border_dashed())
        .when(hot, outline => outline.bg(edge + HOT_TINT))));
  }

  titlebar() {
    const t = this.theme;
    const action = (icon, label) => h_flex().flex_none().items_center().gap(this.px(SPACE.small))
      .child(this.icon(icon, ICON.action, t.muted)).child(this.text("chrome.tab", label, t.muted));
    return this.region(h_flex().flex_none().items_center().gap(this.px(SPACE.group)).px(this.px(SPACE.group))
      .h(this.px(TITLEBAR_HEIGHT)).bg(t.chrome).border_b(this.px(HAIRLINE)).border_color(t.border), "titlebar", "interface")
      .child(h_flex().items_center().gap(this.px(SPACE.glyph))
        .child(this.icon("layers", ICON.brand, t.foreground)).child(this.text("chrome.title", "Herdr")))
      .child(this.text("chrome.tab", "pierdr", t.muted).pl(this.px(SPACE.group)).border_l(this.px(HAIRLINE)).border_color(t.border))
      .child(div().flex_1()).child(action("files", "Files")).child(action("git-compare", "Changes")).child(action("settings", "Settings"));
  }

  sidebar() {
    const t = this.theme;
    const group = (name, rows) => v_flex().gap(this.px(HAIRLINE))
      .child(h_flex().items_center().gap(this.px(SPACE.glyph)).px(this.px(SPACE.inner)).py(this.px(SPACE.small))
        .child(this.icon("folder", ICON.group, t.dim, "frame/settings")).child(this.text("sidebar.group", name)))
      .children(rows.map(([label, detail, status, active]) => h_flex().min_w(0).items_center().gap(this.px(SPACE.glyph))
        .pl(this.px(SIDEBAR_INDENT)).pr(this.px(SPACE.inner)).py(this.px(SPACE.tight)).rounded(this.px(RADIUS.control))
        .when(Boolean(active), row => row.bg(t.raised))
        .child(this.dot(t[status], status === "dim"))
        .child(this.text("sidebar.item", label).flex_1().truncate())
        .child(this.text("sidebar.detail", detail, t.dim).flex_none())));
    return this.region(v_flex().w(this.px(SIDEBAR_WIDTH)).flex_none().min_h(0).overflow_hidden()
      .bg(t.chrome).border_r(this.px(HAIRLINE)).border_color(t.border)
      .px(this.px(SPACE.glyph)).py(this.px(SPACE.inner)).gap(this.px(SPACE.glyph)), "sidebar", "interface")
      .children(GROUPS.map(([name, rows]) => group(name, rows)))
      .child(div().flex_1())
      .child(h_flex().items_center().gap(this.px(SPACE.small)).p(this.px(SPACE.inner))
        .border_t(this.px(HAIRLINE)).border_color(t.border)
        .child(this.text("sidebar.quota", "Codex", t.muted).flex_none())
        .child(this.text("sidebar.detail", "62% · resets 18:40", t.dim).truncate()));
  }

  tabs() {
    const t = this.theme;
    return this.region(h_flex().flex_none().items_center().gap(this.px(SPACE.small)).px(this.px(SPACE.inner)).py(this.px(SPACE.small))
      .border_b(this.px(HAIRLINE)).border_color(t.border), "tabs", "interface")
      .children(["conductor · pierdr", "typography", "herdr-app"].map((label, index) =>
        this.text("chrome.tab", label, index === 0 ? t.foreground : t.muted).flex_none()
          .px(this.px(SPACE.group)).py(this.px(SPACE.tight)).rounded(this.px(RADIUS.control))
          .when(index === 0, tab => tab.bg(t.raised))));
  }

  paneHeader(terminal) {
    const t = this.theme;
    return this.region(h_flex().flex_none().items_center().gap(this.px(SPACE.inner)).px(this.px(SPACE.group))
      .py(this.px(SPACE.tight)).border_b(this.px(HAIRLINE)).border_color(t.border), terminal ? "terminal-header" : "gui-header", "interface")
      .child(this.dot(terminal ? t.dim : t.working, terminal))
      .child(this.text("pane.title", terminal ? "Terminal" : "Pi · typography").flex_none())
      .child(this.text("pane.context", terminal ? "~/dev/pierdr · zsh" : "Working · bash cargo test -q typography", t.muted)
        .flex_1().truncate())
      .when(!terminal, row => row.child(h_flex().flex_none().items_center().gap(this.px(SPACE.small))
        .child(this.text("pane.badge", "TUI", t.muted))
        .child(this.text("pane.title", "GUI").bg(t.raised).rounded(this.px(RADIUS.tag)).px(this.px(SPACE.glyph)))));
  }

  clock(label) {
    const t = this.theme;
    return this.text("chat.meta", label, t.dim).flex_none().px(this.px(SPACE.small))
      .bg(t.raised).rounded(this.px(RADIUS.tag));
  }

  inline(part, value) {
    return this.region(this.text("code.inline", value).flex_none().px(this.px(SPACE.tight))
      .bg(this.theme.raised).rounded(this.px(RADIUS.tag)), `code-${part}`, "code");
  }

  chat() {
    const t = this.theme;
    const turn = color => v_flex().flex_none().min_w(0).gap(this.px(SPACE.small)).pl(this.px(SPACE.section))
      .py(this.px(SPACE.small)).border_l(this.px(TURN_EDGE)).border_color(color.slice(0, 7) + TURN_TINT);
    const prose = value => this.text("chat.body", value);
    const code = this.codeBlock("fence", [
      [["const", "ansi5"], [" body = tokens."], ["size", "ansi4"], ["("], ['"body"', "ansi2"], [", settings.chat);"]],
      [["const", "ansi5"], [" code = tokens."], ["family", "ansi4"], ["("], ['"code"', "ansi2"], ["); "], ["// follows Terminal", "dim"]],
    ]);
    const joined = (before, token, after) => h_flex().flex_none().min_w(0).items_baseline().flex_wrap().gap(this.px(SPACE.tight))
      .child(prose(before)).child(token).child(prose(after));
    return this.region(v_flex().flex_1().min_h(0).min_w(0).overflow_hidden()
      .gap(this.px(SPACE.inner)).pt(this.px(SPACE.group)).px(this.px(SPACE.section)), "chat", "chat")
      .child(turn(t.ansi5).items_end().child(this.clock("17:42"))
        .child(prose("Why does the sidebar look bigger than the chat? Make them match.")
          .max_w(BUBBLE_WIDTH).bg(t.raised).px(this.px(SPACE.group)).py(this.px(SPACE.glyph)).rounded(this.px(RADIUS.bubble))))
      .child(turn(t.ansi2)
        .child(h_flex().child(this.clock("17:43")))
        .child(prose("The sidebar and chat use the same Interface base size when Chat follows Interface."))
        .child(joined("Both use", this.inline("body-token", "type.size.body"), "from the shared type scale."))
        .child(this.text("chat.h3", "What changed").mt(this.px(SPACE.small)))
        .child(prose("•  Chat and Activity follow Interface until you pick their own."))
        .child(joined("•  Code follows the Terminal font;", this.inline("family-token", "Consolas"), "is gone."))
        .child(code).child(prose("Running the typography tests now.")));
  }

  composer() {
    const t = this.theme;
    return this.region(v_flex().flex_none().min_w(0).px(this.px(SPACE.section)).pb(this.px(SPACE.group)), "composer", "chat")
      .child(v_flex().gap(this.px(SPACE.small)).px(this.px(SPACE.group)).py(this.px(SPACE.inner))
        .bg(t.raised).rounded(this.px(RADIUS.bubble)).border(this.px(HAIRLINE)).border_color(t.border)
        .child(h_flex().items_center().child(this.text("composer.body", "Then check the key mask in Settings uses the Code font too"))
          .child(div().flex_none().ml(this.px(SPACE.tight)).w(this.px(HAIRLINE))
            .h(this.px(this.roles["composer.body"].sizeDip)).bg(t.foreground)))
        .child(h_flex().items_center().gap(this.px(SPACE.inner))
          .child(this.text("composer.meta", "gpt-5.1 · high", t.dim)).child(div().flex_1())
          .child(this.text("composer.meta", "42%", t.dim))
          .child(div().flex_none().flex().items_center().justify_center().size(this.px(SEND_SIZE))
            .rounded(this.px(SEND_SIZE)).bg(t.solid)
            .child(this.icon("fonts-preview-send", ICON.send, t.solid_foreground, "frame/settings")))));
  }

  codeBlock(part, rows, { background = this.theme.canvas, foreground = this.theme.foreground } = {}) {
    const t = this.theme;
    return this.region(v_flex().flex_none().min_w(0).overflow_hidden()
      .p(this.px(SPACE.inner)).bg(background).border(this.px(HAIRLINE)).border_color(t.border)
      .rounded(this.px(RADIUS.control)), `code-${part}`, "code")
      .children(rows.map(runs => h_flex().flex_none().items_baseline().whitespace_nowrap()
        .children(runs.map(([value, color]) => this.text("code.block", value, color ? t[color] : foreground).flex_none()))));
  }

  tool(index) {
    const t = this.theme;
    const [time, name, args, duration] = TOOLS[index];
    const code = (part, key, value, color) => this.region(this.text(key, value, color), `code-${part}-${index}`, "code");
    return h_flex().min_w(0).items_baseline().gap(this.px(SPACE.inner)).px(this.px(SPACE.small))
      .child(this.text("activity.meta", time, t.dim).flex_none().bg(t.raised)
        .rounded(this.px(RADIUS.tag)).px(this.px(SPACE.small)))
      .child(code("tool", "code.toolName", name, t.foreground).flex_none())
      .child(code("tool-args", "code.toolHint", args, t.muted).flex_1().truncate())
      .child(this.text("activity.meta", duration, t.dim).flex_none());
  }

  activity() {
    const t = this.theme;
    const note = value => this.text("activity.body", value, t.muted).italic()
      .px(this.px(SPACE.small)).mb(this.px(SPACE.glyph));
    const width = (FONTS_PREVIEW_WIDTH - SIDEBAR_WIDTH) * ACTIVITY_SHARE;
    return this.region(v_flex().flex_none().w(this.px(width)).min_h(0).overflow_hidden()
      .pt(this.px(SPACE.group)).px(this.px(SPACE.inner)).gap(this.px(SPACE.tight))
      .border_l(this.px(HAIRLINE)).border_color(t.border), "activity", "activity")
      .child(this.tool(0)).child(note("The audit lists three monospace families; Markdown is hard-coded to Consolas."))
      .child(this.tool(1)).child(this.codeBlock("ansi", [
        [["$ ", "dim"], ['rg -n "Consolas" src']],
        [["src/markdown.rs", "ansi2"], [':88: family: "Consolas",']],
        [["src/theme.rs", "ansi2"], [':41: mono: "Consolas"']],
      ], { background: t.background, foreground: t.terminal_foreground }))
      .child(this.tool(2)).child(this.tool(3)).child(note("Both literals now read the Code token."))
      .child(this.tool(4));
  }

  terminal() {
    const t = this.theme;
    const { widthDip, heightDip } = this.terminalCell;
    const role = this.roles["terminal.grid"];
    const { weight, boldWeight } = this.terminalGrid;
    // Use the renderer's cell pitch even when the font update changes the cell multipliers.
    // This ASCII specimen does not attach a terminal or emulate its full glyph renderer.
    const cellWidth = this.px(widthDip);
    const cellHeight = this.px(heightDip);
    const cell = () => div().flex_none().w(cellWidth).text_center();
    const line = (runs, index) => h_flex().flex_none().items_center().h(cellHeight)
      .when(index === 0, row => row.id("fonts-preview-terminal-row").role("group"))
      .children(runs.map(([value, color, bold], runIndex) => h_flex().flex_none().items_center()
        .when(Boolean(color), run => run.text_color(t[color]))
        .when(Boolean(bold), run => run.font_weight(boldWeight)) // typography-guard: host-value draft roles from typography()/fontSettings preview
        .children([...value].map((glyph, column) => cell()
          .when(index === 0 && runIndex === 0 && column === 0,
            el => el.id("fonts-preview-terminal-cell").role("group"))
          .child(glyph)))))
      .when(index === TERMINAL.length - 1, row => row.child(cell().h(cellHeight).bg(t.cursor)));
    return this.region(v_flex().flex_1().min_h(0).min_w(0).overflow_hidden().bg(t.background)
      .font_family(role.family) // typography-guard: host-value draft roles from typography()/fontSettings preview
      .text_size(this.px(role.sizeDip)) // typography-guard: host-value draft roles from typography()/fontSettings preview
      .font_weight(weight) // typography-guard: host-value draft roles from typography()/fontSettings preview
      .text_color(t.terminal_foreground)
      .line_height(this.length(heightDip)) // typography-guard: host-value host terminal measurement
      .px(this.px(SPACE.group)).py(this.px(SPACE.glyph)), "terminal", "terminal")
      .children(TERMINAL.map(line));
  }

  render() {
    const t = this.theme;
    return v_flex().id("fonts-preview-app").flex_none().overflow_hidden().bg(t.surface)
      .w(this.px(FONTS_PREVIEW_WIDTH)).h(this.px(FONTS_PREVIEW_HEIGHT))
      .on_hover((entered, cx) => {
        if (!entered && this.hovered !== null) this.onHover(this.hovered, false, cx);
      })
      .child(this.titlebar())
      .child(h_flex().items_stretch().flex_1().min_h(0).min_w(0).child(this.sidebar())
        .child(v_flex().flex_1().min_w(0).min_h(0).child(this.tabs()).child(this.paneHeader(false))
          .child(h_flex().items_stretch().flex_1().min_w(0).min_h(0)
            .child(v_flex().flex_1().min_w(0).min_h(0).child(this.chat()).child(this.composer()))
            .child(this.activity()))
          .child(v_flex().flex_none().min_h(0).h(this.px((FONTS_PREVIEW_HEIGHT - TITLEBAR_HEIGHT) * TERMINAL_SHARE))
            .border_t(this.px(HAIRLINE)).border_color(t.border)
            .child(this.paneHeader(true)).child(this.terminal()))));
  }
}
