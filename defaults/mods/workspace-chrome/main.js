import { View, div, image, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, run, props, window, shared, setShared, updates, layout, typography, uiSize } from "herdr";

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

// The sidebar's rail goes by its width, not a flag: dragging its edge narrows it too.
const narrow = () => (find(layout(), "sidebar")?.size?.px ?? Infinity) < 160;

// To the rail (on macOS wide enough for the traffic lights), or back to the width it had.
function toggleSidebar() {
  const width = find(layout(), "sidebar")?.size?.px;
  if (!narrow()) setShared("sidebar.width", width);
  // Mods edited before the rail went by width still read the flag.
  setShared("sidebar.collapsed", !narrow());
  run("layout.resize", { id: "sidebar", px: narrow() ? (shared("sidebar.width") ?? 268) : window()?.platform === "macos" ? 76 : 44 });
}

// The right side panel's toggle; while the panel is open, its header holds it and the window buttons.
function toggleSidePanel() {
  run("layout.toggle", { id: "side-panel" });
}

export default class WorkspaceChrome extends View {
  button(id, label, action) {
    const t = theme();
    const titleType = typography("chrome.title");
    return div().id(id).size(uiSize(26)).flex_none().flex().items_center().justify_center().rounded(uiSize(6)).text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation()).on_click(action).child(label);
  }
  render() {
    const t = theme();
    const titleType = typography("chrome.title");
    const collapsed = narrow();
    if (props()?.panel === "right") {
      const w = window(), win = w?.platform === "windows";
      const icon = name => svg(`mods/tabs/${name}.svg`).size(uiSize(16));
      return h_flex().size_full().bg(t.chrome).pl(uiSize(10)).pr(uiSize(10)).gap(uiSize(3)).items_center()
        .child(this.button("side-panel-toggle", svg("mods/workspace-chrome/sidebar-right.svg").size(uiSize(15)), toggleSidePanel).tooltip("Side panel"))
        .child(div().flex_1())
        .when(Boolean(w?.buttons), el => el
          .child(this.button("minimize", win ? icon("win-min") : "−", () => run("window.minimize")))
          .child(this.button("maximize", win ? icon(w.maximized ? "win-restore" : "win-max") : "□", () => run("window.maximize")))
          .child(this.button("close-window", win ? icon("win-close") : svg("mods/pane/close.svg").size(uiSize(13)), () => run("window.close"))));
    }
    if (props()?.footer) {
      const row = (id, icon, label, dim, action) => h_flex().id(id).h(uiSize(28)).px(uiSize(8)).gap(uiSize(9)).items_center().rounded(uiSize(8))
        .when(collapsed, el => el.relative().w(uiSize(32)).px(0).justify_center().tooltip(label))
        .text_color(dim ? t.dim : t.muted).hover(s => s.bg(t.hover).text_color(t.foreground)).cursor_pointer()
        .on_click(action).child(svg(`mods/workspace-chrome/${icon}.svg`).size(uiSize(14)))
        .when(!collapsed, el => el.child(label));
      const { app, mode } = updates();
      const ready = div().size(uiSize(6)).rounded_full().bg(t.accent);
      return v_flex().size_full().bg(t.chrome).border_t(1).border_color(t.border).px(uiSize(8)).pt(uiSize(4)).pb(uiSize(8)).text_size(titleType.sizeDip)
        .when(collapsed, el => el.px(0).items_center())
        .child(row("settings", "settings", "Settings", false, () => run("app.settings"))
          .when(Boolean(app.ready || (app.available && !(mode === "auto" && app.downloading))), el => el.child(collapsed ? ready.absolute().top(uiSize(5)).right(uiSize(6)) : ready)))
        .child(row("machine", "plus", "Add machine", true, () => run("mod.open", { name: "machine-add" })));
    }
    return h_flex().size_full().bg(t.chrome).pl(uiSize(collapsed ? 6 : 14)).pr(uiSize(10)).gap(uiSize(4)).items_center().text_size(titleType.sizeDip)
      .when(window()?.platform === "macos" && !window()?.fullscreen && !collapsed, el => el.pl(uiSize(76)))
      .when(!collapsed, el => el.child(h_flex().flex_1().gap(uiSize(8)).items_center().child(image("frame/welcome/herdr.png").size(uiSize(20)).rounded(uiSize(5))).child(div().font_weight(titleType.weight).line_height(titleType.lineHeight).text_color(t.foreground).child("Herdr"))))
      .when(!collapsed, el => el.child(this.button("search", svg("mods/workspace-chrome/search.svg").size(uiSize(15)), () => run("mod.open", { name: "picker" }))))
      // On the macOS rail the traffic lights fill the row; the agents list's » unfolds it.
      .when(!(collapsed && window()?.platform === "macos"), el => el.child(this.button("sidebar-toggle", svg("mods/workspace-chrome/sidebar.svg").size(uiSize(15)), toggleSidebar)));
  }
}
