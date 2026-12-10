// A text prompt. Enter saves, Esc cancels.
import { View, div } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { typography, run, props, closeOverlay, theme, uiText, uiSize } from "herdr";

export default class Prompt extends View {
  init(_props, cx) {
    this.text = props()?.value ?? "";
    this.input = InputState.new({ value: this.text });
    if (this.text) this.input.set_selected_range({ start: 0, end: this.text.length });
    this.input.on("change", (_e, cx) => { this.text = this.input.value(); cx.notify(); });
    this.input.on("submit", () => this.submit());
    this.inputFocused = true;
    this.input.on("focus", (_e, cx) => { this.inputFocused = true; cx.notify(); });
    this.input.on("blur", (_e, cx) => { this.inputFocused = false; cx.notify(); });
    this.input.focus();
    cx.timer.after(600, () => this.input.focus());
    this.handle = cx.focus_handle();
  }

  submit() {
    const p = props();
    closeOverlay(p.overlay);
    run(p.command.name, { ...(p.command.args ?? {}), name: this.text });
  }

  key(e, cx) {
    if (e.key === "escape") { closeOverlay(props().overlay); cx.stop_propagation(); }
  }

  render() {
    const t = theme();
    const p = props() ?? {};
    const label = (text) => div().pt(uiSize(16)).pb(uiSize(7)).text_size(uiText.secondary).text_color(t.dim).child(text);
    const button = (id, text, primary, action) => h_flex().id(id).h(uiSize(32)).px(uiSize(14)).items_center().rounded(uiSize(8))
      .border_1().border_color(primary ? t.solid : t.input).bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : t.foreground).text_size(uiText.body).font_weight(typography("weights").medium).cursor_pointer()
      .hover(s => s.opacity(0.88)).on_click(action).child(text);
    return v_flex().id("prompt").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .w_full().min_h(0).p(uiSize(18)).bg(t.popover).text_color(t.foreground)
      .child(h_flex().items_center().child(div().flex_1().text_size(uiText.heading).font_weight(typography("weights").label).child((p.title ?? "").replace(/^./, (c) => c.toUpperCase())))
        .child(div().text_size(uiText.caption).text_color(t.dim).child("Esc")))
      .child(label("Name"))
      .child(Input.new(this.input).h(uiSize(36)).px(uiSize(10)).rounded(uiSize(9)).border_1().border_color(this.inputFocused ? t.accent : t.input).bg(t.background).text_size(uiText.body).text_color(t.foreground))
      .when(Boolean(p.hint), el => el.child(div().pt(uiSize(6)).text_size(uiText.secondary).text_color(t.dim).child(p.hint)))
      .child(h_flex().pt(uiSize(20)).gap(uiSize(8)).justify_end()
        .child(button("pm-cancel", "Cancel", false, () => closeOverlay(p.overlay)))
        .child(button("pm-save", "Save", true, () => this.submit())));
  }
}
