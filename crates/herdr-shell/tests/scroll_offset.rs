use gpui::{IntoElement, Render, TestAppContext, VisualTestContext};
use herdr_shell::{HostModule, HostValue, ShellRoot, ShellRuntime, policy::Policy};
use std::{cell::RefCell, ops::Deref, rc::Rc};

struct Mounted(gpui::Entity<ShellRoot>);
fn scroll_offset_is_painted_without_notify(cx: &mut TestAppContext) {
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note } from "fixture";
export default class extends View {
  init(_, cx) { this.scroll = ScrollHandle.new(); this.focus = cx.focus_handle(); this.focus.focus(); }
  render() {
    return div().w(100).h(100).overflow_x_scroll().overflow_y_scroll().track_scroll(this.scroll)
      .track_focus(this.focus).on_key_down((e) => {
        if (e.key === "s") this.scroll.set_offset({ x: 35, y: 45 });
      }).on_scroll_change((e) => note(e.offset.x, e.offset.y))
      .child(div().w(200).h(250).flex_none());
  }
}"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.js"), source).unwrap();
    let notes = Rc::new(RefCell::new(Vec::new()));
    let calls = notes.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(HostModule::new("fixture").function("note", move |args| {
                calls.borrow_mut().push((args.number(0)?, args.number(1)?));
                Ok(HostValue::Null)
            }))
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    for _ in 0..4 {
        visual.update(|window, cx| window.simulate_next_frame(cx));
        visual.simulate_keystrokes("n");
    }
    assert_eq!(&*notes.borrow(), &[(0., 0.)]);
    visual.simulate_keystrokes("s");
    for _ in 0..4 {
        visual.simulate_keystrokes("n");
        visual.update(|window, cx| window.simulate_next_frame(cx));
    }
    assert_eq!(
        &*notes.borrow(),
        &[(0., 0.), (35., 45.)],
        "scroll change must reach the painted frame without cx.notify"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}
impl Render for Mounted {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}
#[gpui::test]
fn plain_scroll_position_obeys_layout_and_scale(cx: &mut TestAppContext) {
    cx.update(herdr_shell::init);
    for scale in [1.0, 1.5] {
        herdr_shell::set_pixel_scale(scale);
        set_and_clamp_position(cx);
    }
    herdr_shell::set_pixel_scale(1.0);
    disabled_axis(cx);
    scroll_offset_is_painted_without_notify(cx);
}

fn set_and_clamp_position(cx: &mut TestAppContext) {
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
    this.preLayoutRejected = 0;
    try { this.scroll.set_offset({ x: 10, y: 10 }); } catch { this.preLayoutRejected = 1; }
  }
  render() {
    return div().id("area").w(100).h(100).overflow_x_scroll().overflow_y_scroll()
      .track_scroll(this.scroll).track_focus(this.focus).on_key_down((event, cx) => {
        if (event.key === "r") {
          const p = this.scroll.offset();
          note(p.x, p.y, this.rejected, this.preLayoutRejected);
          return;
        }
        if (typeof this.scroll.set_offset !== "function") {
          note(-1, -1, -1, this.preLayoutRejected);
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
                calls.borrow_mut().push((
                    args.number(0)?,
                    args.number(1)?,
                    args.number(2)?,
                    args.number(3)?,
                ));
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
            (35., 45., 0., 1.),
            (35., 45., 6., 1.),
            (100., 150., 6., 1.),
            (0., 0., 6., 1.)
        ],
        "script offsets use positive coordinates, stay within the laid-out extent, and reject invalid inputs"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}

fn disabled_axis(cx: &mut TestAppContext) {
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note } from "fixture";
export default class extends View {
  init(_, cx) { this.scroll = ScrollHandle.new(); this.focus = cx.focus_handle(); this.focus.focus(); this.enabled = true; }
  render() {
    const area = div().w(100).h(100);
    if (this.enabled) area.overflow_x_scroll();
    return area.track_scroll(this.scroll).track_focus(this.focus).on_key_down((e, cx) => {
      if (e.key === "d") { this.enabled = false; cx.notify(); }
      if (e.key === "s") this.scroll.set_offset({ x: 25, y: 50 });
      if (e.key === "r") { const p = this.scroll.offset(); note(p.x, p.y); }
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
                calls.borrow_mut().push((args.number(0)?, args.number(1)?));
                Ok(HostValue::Null)
            }))
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    visual.simulate_keystrokes("s");
    visual.update(|window, cx| window.draw(cx).clear(cx));
    visual.simulate_keystrokes("r");
    visual.simulate_keystrokes("d");
    visual.update(|window, cx| window.draw(cx).clear(cx));
    visual.simulate_keystrokes("s");
    visual.update(|window, cx| window.draw(cx).clear(cx));
    visual.simulate_keystrokes("r");
    assert_eq!(&*notes.borrow(), &[(25., 0.), (0., 0.)]);
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}
