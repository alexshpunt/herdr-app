// Settings pages of mods: a mod that declares global settings in its mod.json gets one page, named by its area ("Sidebar")
// and drawn by the shared schema controls. The App keeps no copy of a value: each is a field of the object the mod
// reads with `shared(storage)`, so a change reaches the running mod at once and persists like every shared value.
import { div } from "gpui-kit";
import { h_flex } from "gpui-base";
import { typography, modSettings, shared, setShared, uiText, uiSize } from "herdr";
import { ModSettingsModel, modPageKey, modIcon } from "./mod-model.js";

export const isModSection = section => String(section).startsWith("mod:");

export class ModSettings {
  constructor(view, controls) {
    this.view = view;
    this.controls = controls;
    this.model = new ModSettingsModel({
      declarations: () => (typeof modSettings === "function" ? modSettings() : []),
      shared,
      setShared,
    });
    this.reported = new Set(); // declarations already named in the log
    this.confirmReset = null; // the page key whose "Reset section" waits for its confirmation
  }

  /** The section is one of this source's pages. */
  owns(section) { return isModSection(section); }

  /** Settings opened, and whenever the declarations may have changed: inputs of number and text rows are made here,
   *  not while drawing. */
  start() { this.sync(); }
  tick() { this.sync(); }

  sync() {
    const { pages, problems } = this.model.list();
    for (const page of pages) this.controls.prepare(page);
    for (const problem of problems) {
      if (this.reported.has(`${problem.mod}:${problem.message}`)) continue;
      this.reported.add(`${problem.mod}:${problem.message}`);
      console.log(`Settings: the settings declared by the mod ${problem.mod} cannot be drawn: ${problem.message}`);
    }
  }

  /** One entry per mod page, plain among the other sections (no heading): "Sidebar" is a place of its own. */
  navGroups() {
    const { pages } = this.model.list();
    return pages.length ? [{ heading: null, entries: pages.map(page => ({ id: page.key, title: page.schema.extension.title, icon: modIcon(page.schema.extension.icon) })) }] : [];
  }

  show() {
    this.confirmReset = null;
    this.sync();
  }

  keyDown(event, kx) { return this.controls.keyDown(event, kx); }
  escapable() { return this.controls.escapable(); }

  close() {}

  /** The page items of the section; main.js wraps each in the body's padding. */
  render(t, section, cx) {
    this.controls.begin(cx);
    const page = this.model.list().pages.find(candidate => candidate.key === section);
    if (!page) return [this.controls.message(t, "These settings are not available", "The mod that adds them is not running in this window.")];
    const { title, description } = page.schema.extension;
    const controls = this.controls;
    // The same affordance as an extension page: "Reset section" asks once, then writes every default; it is inactive
    // while nothing differs from the defaults.
    const actions = this.confirmReset === page.key
      ? h_flex().gap(uiSize(8)).items_center()
        .child(controls.button(t, "mod-reset-confirm", "Reset section", cx, (_e, kx) => { this.confirmReset = null; this.model.resetPage(page); kx.notify(); }, { primary: true }))
        .child(controls.button(t, "mod-reset-cancel", "Cancel", cx, (_e, kx) => { this.confirmReset = null; kx.notify(); }))
      : controls.button(t, "mod-reset-page", "Reset section", cx, (_e, kx) => { this.confirmReset = page.key; kx.notify(); }, { enabled: this.model.anyOverridden(page) });
    return [
      controls.pageHeader(t, { text: title, about: description, icon: modIcon(page.schema.extension.icon), actions }),
      ...this.controls.groups(t, page, cx),
      div().px(uiSize(2)).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child("Changes apply as you edit."),
    ];
  }
}

export { modPageKey };
