// An App-owned stand specimen, not installed into normal App homes.
import { View, div } from "gpui-kit";
import { AnsiRows, TextView, v_flex } from "gpui-base";
import { fontSettings, settings, setShared, theme, typography } from "herdr";

const output = "fixture.typography";

function sample(id, snapshot, caption) {
  const role = snapshot.roles["chrome.tab"];
  const label = `${caption} ${role.sizeDip.toFixed(2)} DIP`;
  return div().id(id).role("group").accessibility_label(label)
    .p(8).font_family(role.family).font_weight(role.weight)
    .text_size(role.sizeDip).line_height(role.lineHeight).child(label);
}

export default class TypographyProbe extends View {
  init() {
    this.draft = null;
    this.saved = null;
    this.steps = 0;
  }

  act(action, cx) {
    cx.spawn(async cx => {
      try {
        switch (action) {
          case "draft": {
            this.saved = (await fontSettings({ action: "read" })).preferences;
            const preferences = { ...this.saved, ui_font_size: 9.5 };
            const { typography: snapshot } = await fontSettings({ action: "preview", draft: preferences });
            this.draft = { preferences, snapshot };
            break;
          }
          case "chat": {
            this.saved = (await fontSettings({ action: "read" })).preferences;
            const preferences = { ...this.saved, typography: {
              ...this.saved.typography, chat: { ...this.saved.typography?.chat, size: 12 },
            } };
            const { typography: snapshot } = await fontSettings({ action: "preview", draft: preferences });
            this.draft = { preferences, snapshot };
            break;
          }
          case "code":
          case "terminal": {
            this.saved = (await fontSettings({ action: "read" })).preferences;
            const preferences = action === "code"
              ? { ...this.saved, typography: {
                  ...this.saved.typography, code: { family: "Consolas", size: 12, line_height: 1.65 },
                } }
              : { ...this.saved, font_size: 12 };
            const { typography: snapshot } = await fontSettings({ action: "preview", draft: preferences });
            this.draft = { preferences, snapshot };
            break;
          }
          case "invalid": {
            const before = (await fontSettings({ action: "read" })).preferences;
            const rejected = [];
            for (const draft of [
              { ui_font_size: NaN }, { font_size: Infinity },
              { typography: { chat: { size: -Infinity } } },
              { ui_font_size: null }, { font_szie: 12 }, { typography: { chat: { szie: 12 } } },
              { typography: { chat: [] } },
              new Date(0), { typography: { chat: new Number(12) } },
              Object.setPrototypeOf(new Date(0), Object.prototype),
            ]) {
              try {
                await fontSettings({ action: "apply", before, draft });
                rejected.push("");
              } catch (error) {
                rejected.push(String(error));
              }
            }
            this.rejected = rejected;
            break;
          }
          case "apply-silent":
            // No setShared (which requests a global refresh) or cx.notify here.
            // The separate observer must react to the App's Apply invalidation.
            await fontSettings({ action: "apply", before: this.saved, draft: this.draft.preferences });
            return;
          case "apply":
            await fontSettings({ action: "apply", before: this.saved, draft: this.draft.preferences });
            break;
          case "undo":
            await fontSettings({ action: "apply", before: this.draft.preferences, draft: this.saved });
            this.draft = null;
            break;
        }
        this.steps++;
        setShared(output, { action, steps: this.steps, applied: typography(), legacy: settings(), draft: this.draft, rejected: this.rejected ?? [] });
      } catch (error) {
        setShared(output, { action, error: String(error) });
      }
      cx.notify();
    });
  }

  render() {
    const t = theme();
    const applied = typography();
    const roles = applied.roles;
    const markdown = TextView.markdown("typography-markdown", "# Heading\n\nBody **strong** and `literal`.\n\n```text\nsource data\n```")
      .typography({
        body: roles["chat.body"], h1: roles["chat.h1"], h2: roles["chat.h2"], h3: roles["chat.h3"],
        inlineCode: roles["code.inline"], blockCode: roles["code.block"],
        strongWeight: applied.weights.strong, codeEmphasisWeight: applied.weights.label,
      });
    const ansi = AnsiRows(["\x1b[32mANSI\x1b[0m \x1b[1moutput\x1b[0m"], {
      role: roles["code.block"], boldWeight: applied.weights.label, foreground: t.foreground,
      inverseBackground: t.background, palette: [
        t.ansi0, t.ansi1, t.ansi2, t.ansi3, t.ansi4, t.ansi5, t.ansi6, t.ansi7,
        t.ansi8, t.ansi9, t.ansi10, t.ansi11, t.ansi12, t.ansi13, t.ansi14, t.ansi15,
      ],
    });
    const button = (action, text) => div().id(`typography-${action}`).role("button")
      .cursor_pointer().bg(t.raised).p(8).on_click((_event, cx) => this.act(action, cx)).child(text);
    return v_flex().size_full().gap(4).bg(t.surface).text_color(t.foreground)
      .child(sample("typography-applied", applied, `Applied r${applied.revision}`))
      .when(!!this.draft, el => el.child(sample("typography-preview", this.draft.snapshot, "Draft")))
      .child(button("sample", "Sample typography"))
      .child(button("draft", "Draft 9.5 pt"))
      .child(button("chat", "Draft Chat only"))
      .child(button("code", "Draft Code only"))
      .child(button("terminal", "Draft Terminal only"))
      .child(button("invalid", "Try invalid font edits"))
      .when(!!this.draft, el => el.child(button("apply-silent", "Apply without notifying")))
      .when(!!this.draft, el => el.child(button("apply", "Apply font draft")).child(button("undo", "Undo font apply")))
      .child(div().p(8).child(markdown))
      .child(div().p(8).child(ansi));
  }
}
