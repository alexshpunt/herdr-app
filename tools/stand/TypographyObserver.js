// A separately mounted read-only mod. It never schedules a render itself.
import { View, div } from "gpui-kit";
import { typography } from "herdr";

export default class TypographyObserver extends View {
  init() {
    this.mountedAt = typography().revision;
  }

  render() {
    const snapshot = typography();
    const chat = snapshot.roles["chat.body"];
    const label = `Observer r${snapshot.revision} (mounted r${this.mountedAt}) ${chat.sizeDip.toFixed(2)} DIP`;
    return div().id("typography-observer").role("group").accessibility_label(label)
      .font_family(chat.family).font_weight(chat.weight).text_size(chat.sizeDip)
      .line_height(chat.lineHeight).child(label);
  }
}
