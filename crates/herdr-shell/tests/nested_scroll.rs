use gpui::{IntoElement, Render, TestAppContext, VisualTestContext};
use herdr_shell::{HostModule, HostValue, ShellRoot, ShellRuntime, policy::Policy};
use std::{cell::RefCell, ops::Deref, rc::Rc};

struct Mounted(gpui::Entity<ShellRoot>);
impl Render for Mounted {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

#[gpui::test]
fn plain_scroll_handle_sets_and_clamps_position_in_script_pixels(cx: &mut TestAppContext) {
    cx.update(herdr_shell::init);
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note } from "fixture";
export default class extends View {
  init(_, cx) {
    this.scroll = ScrollHandle.new();
    this.focus = cx.focus_handle();
    this.focus.focus();
    this.rejected = 0;
  }
  render() {
    return div().id("area").w(100).h(100).overflow_x_scroll().overflow_y_scroll()
      .track_scroll(this.scroll).track_focus(this.focus).on_key_down((event, cx) => {
        if (event.key === "r") {
          const p = this.scroll.offset();
          note(p.x, p.y, this.rejected);
          return;
        }
        if (typeof this.scroll.set_offset !== "function") {
          note(-1, -1, -1);
          return;
        }
        if (event.key === "1") this.scroll.set_offset({ x: 35, y: 45 });
        if (event.key === "2") this.scroll.set_offset({ x: 999, y: 999 });
        if (event.key === "3") this.scroll.set_offset({ x: -9, y: -7 });
        if (event.key === "4") {
          const invalid = [undefined, null, {}, { x: NaN, y: 0 }, { x: 0, y: Infinity }, { x: "5", y: 0 }];
          this.rejected = 0;
          for (const value of invalid) {
            try { this.scroll.set_offset(value); } catch { this.rejected++; }
          }
        }
        cx.notify();
      }).child(div().w(200).h(250).flex_none());
  }
}"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.js"), source).unwrap();
    let notes = Rc::new(RefCell::new(Vec::new()));
    let calls = notes.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(HostModule::new("fixture").function("note", move |args| {
                calls
                    .borrow_mut()
                    .push((args.number(0)?, args.number(1)?, args.number(2)?));
                Ok(HostValue::Null)
            }))
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    let frame = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    };
    frame(&mut visual);
    visual.simulate_keystrokes("1");
    frame(&mut visual);
    visual.simulate_keystrokes("r");
    visual.simulate_keystrokes("4");
    frame(&mut visual);
    visual.simulate_keystrokes("r");
    visual.simulate_keystrokes("2");
    frame(&mut visual);
    visual.simulate_keystrokes("r");
    visual.simulate_keystrokes("3");
    frame(&mut visual);
    visual.simulate_keystrokes("r");
    assert_eq!(
        &*notes.borrow(),
        &[
            (35., 45., 0.),
            (35., 45., 6.),
            (100., 150., 6.),
            (0., 0., 6.)
        ],
        "script offsets use positive coordinates, stay within the laid-out extent, and reject invalid inputs"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}

#[gpui::test]
fn a_keyboard_selected_tab_in_a_measured_virtual_row_is_revealed(cx: &mut TestAppContext) {
    reveal_tab(cx, 0, false);
}

#[gpui::test]
fn a_keyboard_selected_tab_in_an_unmeasured_virtual_row_is_revealed(cx: &mut TestAppContext) {
    reveal_tab(cx, 1, false);
}

#[gpui::test]
fn a_keyboard_selected_tab_in_a_measured_scrollbar_row_is_revealed(cx: &mut TestAppContext) {
    reveal_tab(cx, 0, true);
}

#[gpui::test]
fn a_keyboard_selected_tab_in_an_unmeasured_scrollbar_row_is_revealed(cx: &mut TestAppContext) {
    reveal_tab(cx, 1, true);
}

fn reveal_tab(cx: &mut TestAppContext, measured_index: usize, scrollbar: bool) {
    cx.update(herdr_shell::init);
    let source = r#"
import { View, div } from "gpui-kit";
import { Button, h_flex, ScrollHandle, v_virtual_list, supports_nested_scroll_reveal } from "gpui-base";
import { note } from "fixture";
export default class extends View {
  init(_, cx) {
    if (supports_nested_scroll_reveal !== true) throw new Error("nested scroll reveal capability missing");
    this.scroll = ScrollHandle.new();
    this.focus = Array.from({ length: 5 }, () => cx.focus_handle());
    this.focus[0].focus();
    this.revision = 0;
  }
  render() {
    return div().w(120).h(100).child(v_virtual_list("list", 2, [80, 20], i => String(i),
      range => Array.from({length: range.end - range.start}, (_, n) => range.start + n).map(i => i === 1 ? div().w(120).h(20) : h_flex().id("tabs").w(120).h(40).SCROLL_METHOD().track_scroll(this.scroll)
        .on_size_change(() => {})
        .children(this.focus.map((focus, index) => Button.new("tab-" + index).w(40).h(40).flex_none()
          .track_focus(focus).tab_stop(true).child(String(index))
          .on_key_down((event, cx) => {
            if (event.key === "r") {
              const p = this.scroll.offset();
              note(p.x, p.y, index, this.scroll.content_size().width, this.scroll.viewport_size().width);
              return;
            }
            if (event.key !== "right") return;
            const next = Math.min(index + 1, this.focus.length - 1);
            this.revision++;
            cx.notify();
            this.scroll.scroll_to_item(next);
            this.focus[next].focus();
            cx.notify();
            cx.stop_propagation();
          })))),
      { item_cache: range => Array.from({ length: range.end - range.start }, () => String(this.revision)) })
      .with_item_to_measure_index(MEASURE_INDEX).w(120).h(100));
  }
}"#.replace("MEASURE_INDEX", &measured_index.to_string())
    .replace("SCROLL_METHOD", if scrollbar { "overflow_x_scrollbar" } else { "overflow_x_scroll" });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.js"), source).unwrap();
    let notes = Rc::new(RefCell::new(Vec::new()));
    let calls = notes.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(HostModule::new("fixture").function("note", move |a| {
                calls.borrow_mut().push((
                    a.number(0)?,
                    a.number(1)?,
                    a.number(2)?,
                    a.number(3)?,
                    a.number(4)?,
                ));
                Ok(HostValue::Null)
            }))
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    for _ in 0..3 {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    }
    for _ in 0..4 {
        visual.simulate_keystrokes("right");
        for _ in 0..3 {
            visual.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
            visual.run_until_parked();
        }
    }
    visual.simulate_keystrokes("r");
    assert_eq!(
        *notes.borrow(),
        vec![(80., 0., 4., 200., 120.)],
        "the last focused button must be fully visible in the overflowing row"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}
