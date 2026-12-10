//! A transient script interruption should recover without another user action.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{Empty, IntoElement as _, TestAppContext, VisualTestContext};
use herdr_shell::ShellRuntime;

#[gpui::test]
fn a_single_interrupted_render_retries_without_an_external_event(cx: &mut TestAppContext) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let home =
        std::env::temp_dir().join(format!("herdr-render-retry-{}-{nonce}", std::process::id()));
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join("main.js"),
        r#"
        import { div, View } from 'gpui-kit';
        export default class extends View {
            init() { this.first = true; }
            render() {
                if (this.first) { this.first = false; while (true) {} }
                return div().child('recovered');
            }
        }
    "#,
    )
    .unwrap();
    cx.update(herdr_shell::init);
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let root = visual
        .update(|window, app| runtime.try_load(&home, window, app))
        .unwrap();
    let draw = |visual: &mut VisualTestContext| {
        let root = root.clone();
        visual.draw(
            gpui::Point::default(),
            gpui::size(gpui::px(400.), gpui::px(300.)),
            move |_, _| root.into_any_element(),
        );
    };
    draw(&mut visual);
    assert_eq!(runtime.read_metrics().script_renders(), 1);
    visual.run_until_parked();
    draw(&mut visual);
    assert_eq!(
        runtime.read_metrics().script_renders(),
        2,
        "interrupted view must retry without a user event"
    );
    drop(visual);
    let _ = fs::remove_dir_all(home);
}
