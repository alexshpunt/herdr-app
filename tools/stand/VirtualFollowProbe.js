// Private stand specimen. Timer samples are evidence, not a guarantee about every painted frame.
import { View, div } from "gpui-kit";
import { v_flex, h_flex, v_virtual_list, VirtualListScrollHandle, ScrollHandle, Scrollbar } from "gpui-base";
import { theme } from "herdr";

export default class VirtualFollowProbe extends View {
  init(_props, cx) {
    this.count = 300;
    this.scroll = VirtualListScrollHandle.new();
    this.nested = ScrollHandle.new();
    this.nestedOffset = 0;
    this.running = false;
    this.following = true;
    this.events = 0;
    this.samples = 0;
    this.bottomSamples = 0;
    this.offset = 0;
    this.scroll.scroll_to_bottom();
    cx.timer.every(16, cx => {
      this.offset = this.scroll.offset().y;
      if (!this.running) this.nestedOffset = this.nested.offset().y;
      if (!this.following) {
        const y = this.scroll.offset().y;
        const max = this.scroll.content_size().height - this.scroll.viewport_size().height;
        this.samples++;
        if (max > 0 && y >= max - 1) this.bottomSamples++;
      }
      if (this.running) {
        this.count++;
        if (this.following) this.scroll.scroll_to_bottom();
      }
      cx.notify();
    });
  }
  render(_cx) {
    const t = theme();
    const status = `follow=${this.following};events=${this.events};samples=${this.samples};bottom=${this.bottomSamples};offset=${Math.round(this.offset)};nested=${Math.round(this.nestedOffset)};count=${this.count}`;
    return v_flex().size_full().bg(t.surface)
      .child(div().id("follow-probe-status").role("group").accessibility_label(status).child(status))
      .child(div().id("follow-probe-start").role("button").accessibility_label("Start stream")
        .p(6).child("Start stream").on_click((_event, cx) => { this.running = true; cx.notify(); }))
      .child(div().id("follow-probe-reset").role("button").accessibility_label("Resume following")
        .p(6).child("Resume following").on_click((_event, cx) => {
          console.log("FOLLOW_PROBE_RESUME");
          this.following = true; this.samples = 0; this.bottomSamples = 0;
          this.scroll.scroll_to_bottom(); cx.notify();
        }))
      .child(div().id("follow-probe-list").role("group").accessibility_label("Follow list").relative().flex_1().min_h(0)
        .child(v_virtual_list("follow-probe-rows", this.count, 48, i => String(i), range => {
          const rows = [];
          for (let i = range.start; i < range.end; i++) {
            const row = h_flex().w_full().h(48).items_center().bg(i % 2 ? t.surface : t.raised)
              .child(div().flex_1().child(`Row ${i}`));
            if (i === 298) row.child(div().id("follow-nested").role("group").accessibility_label("Nested scroll area")
              .w(90).h(40).overflow_y_scroll().track_scroll(this.nested).child(div().h(240).child("Nested scroll area")));
            rows.push(row);
          }
          return rows;
        }).track_scroll(this.scroll).on_user_scroll((_offset, cx) => {
          this.events++;
          this.following = false;
          this.scroll.cancel_pending_scroll();
          cx.notify();
        }))
        .child(Scrollbar.vertical("follow-probe-rows").absolute().inset_0().mode("always")));
  }
}
