// One window for this launch's unpresented spotlights. The app supplies the
// release range; only entries shown in full here count as presented.
import { View, div, svg, image } from "gpui-kit";
import { v_flex, h_flex, Scrollbar } from "gpui-base";
import { typography, theme, props, closeOverlay, presentUpdateNotes, updates, uiText, uiSize } from "herdr";
import { versionHeader, releaseItems } from "./release-notes.js";

export default class WhatsNew extends View {
  init(_props, cx) {
    this.notes = props()?.notes ?? [];
    presentUpdateNotes(this.notes.filter(n => n.spotlight).map(n => n.version));
    this.handle = cx.focus_handle();
    this.handle.focus();
    cx.timer.after(600, () => this.handle.focus());
  }

  done() {
    closeOverlay(props().overlay);
  }

  releaseNotes(t) {
    const body = v_flex().gap(uiSize(18));
    for (const [i, note] of this.notes.entries()) {
      const current = updates().notes?.find(n => n.version === note.version) ?? note;
      const entry = v_flex().gap(uiSize(16));
      if (i > 0) entry.mt(uiSize(10)).pt(uiSize(26)).border_t(1).border_color(t.border);
      entry
        .child(versionHeader(t, note))
        .child(releaseItems(t, current, { width: this.notesWidth, onSizeChange: (size, cx) => { this.notesWidth = size.width; cx.notify(); } }));
      body.child(entry);
    }
    return body;
  }

  render() {
    const t = theme();
    return v_flex()
      .id("whatsnew").track_focus(this.handle).size_full().bg(t.popover)
      .on_key_down((e, cx) => {
        if (e.key === "escape" || e.key === "enter") {
          this.done();
          cx.stop_propagation();
        }
      })
      .child(h_flex().flex_none().h(uiSize(52)).cursor_grab().pl(uiSize(20)).pr(uiSize(12)).gap(uiSize(10)).items_center().border_b(1).border_color(t.border)
        .child(image("frame/welcome/herdr.png").w(uiSize(24)).h(uiSize(24)).rounded(uiSize(6)).flex_none())
        .child(div().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).child("What's new in Herdr"))
        .child(div().flex_1())
        .child(div().id("wn-close").size(uiSize(26)).rounded(uiSize(7)).flex().items_center().justify_center()
          .text_color(t.muted).cursor_pointer().hover(s => s.bg(t.hover).text_color(t.foreground))
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .on_click(() => this.done()).child(svg("mods/workspace-chrome/x.svg").size(uiSize(14)))))
      .child(div().relative().flex_1().min_h(0)
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .child(div().id("wn-body").size_full().overflow_y_scroll()
          .child(div().px(uiSize(22)).pt(uiSize(20)).pb(uiSize(20)).child(this.releaseNotes(t))))
        .child(Scrollbar.vertical("wn-body").mode("always").absolute().inset_0()))
      .child(h_flex().flex_none().px(uiSize(16)).py(uiSize(12)).gap(uiSize(8)).items_center().border_t(1).border_color(t.border)
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .child(div().pl(uiSize(6)).flex_1().text_size(uiText.secondary).text_color(t.dim).child("Something off or missing? Settings › Send feedback."))
        .child(h_flex().id("wn-done").h(uiSize(30)).px(uiSize(12)).items_center().rounded(uiSize(8)).cursor_pointer()
          .text_size(uiText.body).font_weight(typography("weights").medium).bg(t.solid).text_color(t.solid_foreground).hover(s => s.opacity(0.88))
          .on_click(() => this.done()).child("Got it")));
  }
}
