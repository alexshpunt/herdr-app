// Native stand for the shipped Settings controls with deterministic, private data.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, uiSize } from "herdr";
import Settings from "./settings/main.js";
import { ExtensionKeysPage } from "./settings/account-keys.js";
import { PiProjectControls } from "./settings/pi-project-controls.js";

const key = { kind: "saved", label: "Key saved", mask: "•••• 7K2P" };
const updateLog = "error: the installed binary could not be replaced\nexit status: 1";

function projectControls(cx) {
  const controls = new PiProjectControls({
    machine: null,
    resetRows: ["a", "b"],
    currentPage: { schema: { extension: { title: "Test Extension" } } },
    activeModel: { supports: action => action === "settings.resetPage" },
    view: { close() {} },
  });
  controls.start(cx);
  return controls;
}

export default class TypographyControls extends View {
  init(_props, cx) {
    this.wide = projectControls(cx);
    this.compact = projectControls(cx);
  }

  render() {
    const t = theme();
    return v_flex().id("typography-controls-specimen").role("group").accessibility_label("Settings typography")
      .w_full().p(uiSize(14)).gap(uiSize(14)).bg(t.background)
      .child(div().child("Wide Reset"))
      .child(div().id("wide-reset").child(this.wide.title(t, { width: 840, compact: false, narrow: false })))
      .child(div().child("Compact Reset"))
      .child(div().id("compact-reset").w(uiSize(440))
        .child(this.compact.title(t, { width: 440, compact: true, narrow: true })))
      .child(h_flex().justify_between().items_center().p(uiSize(12)).rounded(uiSize(8)).bg(t.surface)
        .child("Extension key").child(ExtensionKeysPage.prototype.statusChip(t, key)))
      .child(v_flex().rounded(uiSize(8)).bg(t.surface)
        .child(div().p(uiSize(12)).child("The update failed."))
        .child(Settings.prototype.updateLog(t, updateLog)));
  }
}
