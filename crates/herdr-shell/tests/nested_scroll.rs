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
fn scroll_change_reports_reveal_once_and_stops_after_unmount(cx: &mut TestAppContext) {
    cx.update(herdr_shell::init);
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note } from "fixture";
export default class extends View {
  init(_, cx) {
    this.scroll = ScrollHandle.new();
    this.focus = cx.focus_handle();
    this.focus.focus();
    this.shown = true;
  }
  render() {
    return div().size_full().track_focus(this.focus).on_key_down((e, cx) => {
      if (e.key === "e") this.scroll.scroll_to_item(4);
      if (e.key === "h") this.shown = false;
      cx.notify();
    }).child(this.shown ? div().id("area").flex().flex_col().w(40).h(120)
      .overflow_y_scroll().track_scroll(this.scroll)
      .on_scroll_change((position, cx) => {
        note(position.offset.y, position.content_size.height, position.viewport_size.height);
        cx.notify();
      }).children([0, 1, 2, 3, 4].map(i => div().h(40).flex_none().child(String(i)))) : div());
  }
}"#;
    std::fs::write(dir.path().join("main.js"), source).unwrap();
    let notes = Rc::new(RefCell::new(Vec::new()));
    let calls = notes.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(HostModule::new("fixture").function("note", move |a| {
                calls
                    .borrow_mut()
                    .push((a.number(0)?, a.number(1)?, a.number(2)?));
                Ok(HostValue::Null)
            }))
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    // Repeated prepaints before the next frame must coalesce into one event.
    visual.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(notes.borrow().is_empty());
    for _ in 0..3 {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    }
    assert_eq!(&*notes.borrow(), &[(0., 200., 120.)]);
    visual.simulate_keystrokes("e");
    for _ in 0..3 {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    }
    assert_eq!(&*notes.borrow(), &[(0., 200., 120.), (80., 200., 120.)]);
    visual.simulate_keystrokes("h");
    for _ in 0..3 {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    }
    assert_eq!(
        notes.borrow().len(),
        2,
        "unmounted element must not report changes"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}

#[gpui::test]
fn scroll_change_is_cancelled_when_element_disappears_before_delivery(cx: &mut TestAppContext) {
    use std::cell::Cell;
    cx.update(herdr_shell::init);
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note, shown } from "fixture";
export default class extends View {
  init() { this.scroll = ScrollHandle.new(); }
  render() {
    return shown() ? div().id("area").w(40).h(120).overflow_y_scroll()
      .track_scroll(this.scroll).on_scroll_change(() => note()).child(div().h(200)) : div();
  }
}"#;
    std::fs::write(dir.path().join("main.js"), source).unwrap();
    let visible = Rc::new(Cell::new(true));
    let calls = Rc::new(Cell::new(0));
    let note_calls = calls.clone();
    let shown = visible.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(
                HostModule::new("fixture")
                    .function("note", move |_| {
                        note_calls.set(note_calls.get() + 1);
                        Ok(HostValue::Null)
                    })
                    .function("shown", move |_| Ok(HostValue::Bool(shown.get()))),
            )
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let root = window.update(cx, |host, _, _| host.0.clone()).unwrap();
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(calls.get(), 0, "callback must wait until the next frame");
    visible.set(false);
    visual.update(|window, cx| {
        runtime.refresh(&root, cx).unwrap();
        // Production runs next-frame callbacks before drawing the dirty view.
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    visual.run_until_parked();
    assert_eq!(
        calls.get(),
        0,
        "unmounted element must not deliver the queued callback"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}

#[gpui::test]
fn scroll_change_reports_latest_geometry_from_dirty_frame(cx: &mut TestAppContext) {
    use std::cell::Cell;
    cx.update(herdr_shell::init);
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note, height } from "fixture";
export default class extends View {
  init() { this.scroll = ScrollHandle.new(); }
  render() {
    return div().id("area").flex().flex_col().w(40).h(120).overflow_y_scroll()
      .track_scroll(this.scroll).on_scroll_change(position => note(position.content_size.height))
      .child(div().h(height()).flex_none());
  }
}"#;
    std::fs::write(dir.path().join("main.js"), source).unwrap();
    let height = Rc::new(Cell::new(200.));
    let notes = Rc::new(RefCell::new(Vec::new()));
    let size = height.clone();
    let calls = notes.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(
                HostModule::new("fixture")
                    .function("height", move |_| Ok(HostValue::Number(size.get())))
                    .function("note", move |args| {
                        calls.borrow_mut().push(args.number(0)?);
                        Ok(HostValue::Null)
                    }),
            )
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let root = window.update(cx, |host, _, _| host.0.clone()).unwrap();
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    height.set(250.);
    visual.update(|window, cx| {
        runtime.refresh(&root, cx).unwrap();
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    visual.run_until_parked();
    assert_eq!(
        &*notes.borrow(),
        &[250.],
        "only the newest geometry is delivered"
    );
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
}

#[gpui::test]
fn scroll_change_from_previous_application_is_cancelled_on_reload(cx: &mut TestAppContext) {
    cx.update(herdr_shell::init);
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
import { View, div } from "gpui-kit";
import { ScrollHandle } from "gpui-base";
import { note } from "fixture";
export default class extends View {
  init() { this.scroll = ScrollHandle.new(); }
  render() {
    return div().id("area").w(40).h(120).overflow_y_scroll().track_scroll(this.scroll)
      .on_scroll_change(() => note(VERSION)).child(div().h(200));
  }
}"#;
    std::fs::write(dir.path().join("main.js"), source.replace("VERSION", "1")).unwrap();
    let notes = Rc::new(RefCell::new(Vec::new()));
    let calls = notes.clone();
    herdr_shell::policy::set_default(
        Policy::new()
            .with_host_module(HostModule::new("fixture").function("note", move |args| {
                calls.borrow_mut().push(args.number(0)?);
                Ok(HostValue::Null)
            }))
            .unwrap(),
    );
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window =
        cx.add_window(|window, cx| Mounted(runtime.try_load(dir.path(), window, cx).unwrap()));
    let root = window.update(cx, |host, _, _| host.0.clone()).unwrap();
    let mut visual = VisualTestContext::from_window(*window.deref(), cx);
    visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(notes.borrow().is_empty());
    std::fs::write(dir.path().join("main.js"), source.replace("VERSION", "2")).unwrap();
    visual.update(|window, cx| {
        runtime.reload_now(&root, window, cx).unwrap();
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    for _ in 0..3 {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    }
    assert_eq!(
        &*notes.borrow(),
        &[2.],
        "only the new application may report"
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
