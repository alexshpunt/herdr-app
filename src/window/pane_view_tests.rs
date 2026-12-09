const PEEK_STEREO: &str = r#"
import { View, div } from "gpui-kit";
export default class Stereo extends View {
    render() { return div().child("Stereo"); }
}
"#;

#[test]
fn sidebar_peek_mounts_only_a_validated_gui_v2_route_and_drops_it_on_close() {
    in_own_process("sidebar_peek_gui_v2");
}

#[gpui::test]
fn sidebar_peek_gui_v2(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("sidebar_peek_gui_v2") {
        return;
    }
    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    view.update_in(cx, |this, window, cx| {
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        let pane = open_sidebar_peek(this, terminal, window, cx);
        let slot = format!("{pane}#view");
        let copy = &this.copies[&slot];
        assert!(copy.root.is_some(), "{:?}", copy.error);
        assert_eq!(copy.inst.props, json!({
            "pane":pane, "terminal":terminal, "view":"gui-v2", "overlay":"terminal-peek",
            "rpcSocket":"/tmp/pi-rpc-preview-Abc123/s", "rpcOwner":101,
            "rpcSession":"saved", "rpcMachine":"machine", "rpcViewResults":3
        }));
        assert!(this.terms.contains_key(&pane));
        assert_eq!(this.pane_view_mode(&pane), "gui-v2");
        assert!(this.model.pane_of(terminal).is_none());
        this.bounds.borrow_mut().insert(pane.clone(), gpui::Bounds::default());

        this.close_overlay("terminal-peek", window, cx);
        assert!(!this.copies.contains_key(&slot));
        assert!(!this.terms.contains_key(&pane));
        assert!(!this.bounds.borrow().contains_key(&pane));
        let reopened = open_sidebar_peek(this, terminal, window, cx);
        assert_ne!(reopened, pane, "a reopened peek is a different recovery target");
        assert!(this.copies.contains_key(&format!("{reopened}#view")));

        // The live label changes after returning to TUI. Even if the user's
        // legacy view is GUI, the open peek returns to its terminal.
        this.live.get_mut(terminal).unwrap()["labels"]["herdr.rpc"] = json!("stale route");
        this.sync(window, cx);
        assert!(!this.copies.contains_key(&format!("{reopened}#view")));
        assert_eq!(this.pane_view_mode(&reopened), "tui");
        assert!(this.terms[&reopened].focus.is_focused(window));
    });
}

fn parked_rpc_terminal(terminal: &str) -> serde_json::Value {
    use serde_json::json;
    json!({
        "address": terminal, "state":"live", "keep":false, "pid":101, "labels":{
            "herdr.pi":json!({"version":1,"pid":102,"session":"saved","rpcOwner":101}).to_string(),
            "herdr.rpc":json!({"version":1,"pid":102,"owner":101,"session":"saved",
                "socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string(),
            "herdr.view":"gui"
        }
    })
}

fn open_sidebar_peek(
    this: &mut super::AppWindow,
    terminal: &str,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<super::AppWindow>,
) -> String {
    use serde_json::json;
    let reply = this.run_as("terminal.peek", json!({"terminal":terminal}), false, window, cx);
    assert!(reply.get("error").is_none(), "{reply}");
    this.overlays.iter().find(|o| o.id == "terminal-peek").unwrap()
        .layout.as_ref().unwrap().visible_blocks().into_iter()
        .find(|n| matches!(n.content(), Some(super::Content::Terminal { .. }))).unwrap().id.clone()
}

#[test]
fn sidebar_peek_reports_broker_loss_without_switching_the_tab() {
    in_own_process("sidebar_peek_broker_loss");
}

#[gpui::test]
fn sidebar_peek_broker_loss(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("sidebar_peek_broker_loss") {
        return;
    }
    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", "other"));
        this.live.insert("other".into(), parked_rpc_terminal("other"));
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.sync(window, cx);
        let pane = open_sidebar_peek(this, terminal, window, cx);
        assert!(this.render_rpc_recovery(&pane, cx).is_none());
        let renderer = this.copies[&format!("{pane}#view")].id;

        // The supervisor leaves the route published and labels the outage.
        // App must explain it even though Stereo itself still renders.
        this.live.get_mut(terminal).unwrap()["labels"]["herdr.rpc.error"] =
            json!("GUI v2 broker disconnected. Switch to TUI to recover.");
        this.sync(window, cx);
        assert!(!this.rpc_renderer_failed(&pane, cx));
        assert_eq!(this.copies[&format!("{pane}#view")].id, renderer);
        assert!(this.render_rpc_recovery(&pane, cx).is_some());
        for args in [
            json!({"view":"tui", "pane":pane, "recover":true}),
            json!({"view":"tui", "terminal":terminal}),
            json!({"view":"tui"}),
        ] {
            let reply = this.run_as("pane.view", args, true, window, cx);
            assert_eq!(reply["outcome"], "refused");
            assert_eq!(reply["code"], "unsupported-peek");
            assert_eq!(reply["view"], "tui");
            assert_eq!(reply["reason"], "Open the helper as a tab to recover it.");
            assert!(reply["attemptId"].as_str().is_some_and(|id| !id.is_empty()));
        }
        assert!(this.rpc_recovery.is_empty(), "neither peek nor backdrop can start switching");
        assert!(this.pane_view_attempts.is_empty());
        assert!(this.pane_view_refusals.is_empty(), "the backdrop tab must not get a refusal hint");
        assert_eq!(this.model.focused_pane().as_deref(), Some("under"));
        assert_eq!(this.pane_view_mode("under"), "gui-v2");
    });

    std::fs::write(crate::mods::app_dir().join("mods/stereo-view/main.js"), "throw new Error('test unavailable');").unwrap();
    save_notified(&view, vec!["mods/stereo-view/main.js".into()], cx);
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        let pane = this.peek().unwrap().1.pane.clone();
        this.live.get_mut(terminal).unwrap()["labels"]["herdr.rpc.error"] = serde_json::Value::Null;
        this.sync(window, cx);
        assert!(this.rpc_renderer_failed(&pane, cx), "the reloaded renderer failed");
        assert!(this.render_rpc_recovery(&pane, cx).is_some());
        assert!(this.rpc_recovery.is_empty());
    });
}

#[test]
fn sidebar_peek_defers_to_a_hidden_tab_and_closes_before_tab_attach() {
    in_own_process("sidebar_peek_writer");
}

#[gpui::test]
fn sidebar_peek_writer(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("sidebar_peek_writer") {
        return;
    }
    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("other", "", "under", "other"));
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        let writable = open_sidebar_peek(this, terminal, window, cx);
        let writable_slot = format!("{writable}#view");
        assert!(this.copies[&writable_slot].inst.props["rpcReadOnly"].is_null());

        this.model.add_tab("space", super::Tab::new("helper", "", "tab-pane", terminal));
        this.model.select_tab("helper");
        this.sync(window, cx);
        assert!(this.peek().is_none(), "close the writer peek when a tab attaches");
        assert!(!this.copies.contains_key(&writable_slot));
        assert!(!this.terms.contains_key(&writable));
        let tab = &this.copies["tab-pane#view"];
        assert!(tab.inst.props["rpcReadOnly"].is_null());
        let tab_copy = tab.id;

        this.model.select_tab("other");
        this.sync(window, cx);
        assert!(!this.pane_in_shown_tab("tab-pane"));
        for _ in 0..2 {
            let reader = open_sidebar_peek(this, terminal, window, cx);
            assert_eq!(this.copies[&format!("{reader}#view")].inst.props["rpcReadOnly"], true);
            assert_eq!(this.pane_view_target(&json!({"terminal":terminal})), Ok("tab-pane".into()));
            this.close_overlay("terminal-peek", window, cx);
            assert_eq!(this.copies["tab-pane#view"].id, tab_copy);
        }
    });
}

#[test]
fn sidebar_peek_modal_identity_follows_the_keyboard_not_the_tab() {
    in_own_process("sidebar_peek_modal_identity");
}

#[gpui::test]
fn sidebar_peek_modal_identity(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("sidebar_peek_modal_identity") {
        return;
    }
    let script = r#"
import { View, div } from "gpui-kit";
import { window } from "herdr";
export default class Stereo extends View {
    render() { return div().child(window()?.modal_overlay ?? "none"); }
}
"#;
    let (view, cx) = open_window(cx, "stereo-view", script, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    view.update_in(cx, |this, window, cx| {
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        open_sidebar_peek(this, terminal, window, cx);
        assert_eq!(this.window_json(window)["modal_overlay"], "terminal-peek");
    });
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    view.update_in(cx, |this, window, cx| {
        this.open_overlay("dialog-over-peek".into(),
            json!({"mod":"stereo-view", "kind":"dialog"}), window, cx);
        assert_eq!(this.window_json(window)["modal_overlay"], "dialog-over-peek");
        this.close_overlay("dialog-over-peek", window, cx);
        assert_eq!(this.window_json(window)["modal_overlay"], "terminal-peek");
        assert!(this.peek().unwrap().0.focus.is_focused(window));
        this.close_overlay("terminal-peek", window, cx);
        assert!(this.window_json(window)["modal_overlay"].is_null());
    });
}

#[test]
fn pane_views_keep_their_copies_and_keyboard_across_switches() {
    in_own_process("pane_view_switching");
}

#[gpui::test]
fn pane_view_switching(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("pane_view_switching") {
        return;
    }
    let probe = r#"import { View, div } from 'gpui-kit';
import { Input, InputState } from 'gpui-base';
import { nextCommand, props, setShared, shared } from 'herdr';
export default class Probe extends View {
  init(_, cx) {
    this.pane = props().pane;
    this.field = InputState.new({ value: this.pane });
    cx.spawn(async () => {
      for (;;) {
        if (await nextCommand() === 'focus') {
          const key = 'pane-view.focus.' + this.pane;
          setShared(key, (shared(key) ?? 0) + 1);
          this.field.focus();
        }
      }
    });
  }
  render() { return div().size_full().child(Input.new(this.field)); }
}
"#;
    let layout = json!({"id":"context", "type":"block", "content":{"tab":"active"}});
    let (view, cx) = open_window(cx, "pane-probe", probe, layout);
    let manifest = crate::mods::app_dir().join("mods/pane-probe/mod.json");
    std::fs::write(
        manifest,
        r#"{"place":"none","pane_view":{"id":"gui","label":"GUI","when":[{"label":"bridge"}]}}"#,
    )
    .unwrap();
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.folders.retain(|id, _| id == "pane-probe");
        this.model = crate::model::Model::default();
        let mut tab = super::Tab::new("tab", "", "a", "term-a");
        tab.root.split(
            "a",
            super::Axis::Row,
            crate::model::pane("b", "term-b"),
            "split".into(),
        );
        tab.focus("a");
        this.model.add_space("space", "test", "/", tab);
        for term in ["term-a", "term-b"] {
            this.live.insert(
                term.into(),
                json!({"state":"live", "labels":{"bridge":"ready", "herdr.view":"gui"}}),
            );
        }
        window.activate_window();
        this.sync(window, cx);
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    };
    draw(cx);
    // Clicking outside the input in the other GUI pane must hand it the keyboard.
    let point_in_b = view.update(cx, |this, _| {
        let bounds = this.bounds.borrow()["b"];
        gpui::point(
            bounds.origin.x + bounds.size.width / 2.0,
            bounds.origin.y + bounds.size.height - gpui::px(10.0),
        )
    });
    cx.simulate_mouse_down(
        point_in_b,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point_in_b,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    draw(cx);
    assert_eq!(crate::mods::shared("pane-view.focus.b"), Some(json!(1)));
    view.update_in(cx, |this, window, cx| {
        this.model.focus_pane("a");
        this.focused_pane = None;
        this.sync(window, cx);
    });
    draw(cx);
    view.update_in(cx, |this, window, cx| {
        for term in ["term-a", "term-b"] {
            this.live.get_mut(term).unwrap()["labels"]["herdr.view"] = json!("tui");
        }
        this.sync(window, cx);
    });
    draw(cx);
    let baseline_focus = crate::mods::shared("pane-view.focus.a")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let (copy_a, copy_b, grid) = view.update(cx, |this, cx| {
        let owned = this.owned_mods();
        assert!(owned.contains_key("a#view") && owned.contains_key("b#view"));
        let visible = this.visible().1;
        assert!(!visible.iter().any(|(slot, _)| slot.ends_with("#view")));
        (
            this.copies["a#view"].id,
            this.copies["b#view"].id,
            this.terms["a"].view.read(cx).dimensions(),
        )
    });
    for cycle in 0..10 {
        for mode in ["gui", "tui"] {
            view.update_in(cx, |this, window, cx| {
                // The offline test core rejects writes; its label represents the acknowledged value.
                this.live.get_mut("term-a").unwrap()["labels"]["herdr.view"] = json!(mode);
                let result = this.run_as(
                    "pane.view",
                    json!({"pane":"a", "view":mode}),
                    false,
                    window,
                    cx,
                );
                assert!(result.get("error").is_none(), "{result}");
                assert_eq!(this.pane_view_mode("a"), mode);
                assert_eq!(this.pane_view_mode("b"), "tui");
                assert_eq!(
                    serde_json::to_value(&this.person).unwrap()["default_pane_view"],
                    mode
                );
                let visible = this.visible().1;
                assert_eq!(
                    visible.iter().any(|(slot, _)| slot == "a#view"),
                    mode == "gui"
                );
                assert!(!visible.iter().any(|(slot, _)| slot == "b#view"));
                assert_eq!(this.copies["a#view"].id, copy_a);
                assert_eq!(this.copies["b#view"].id, copy_b);
            });
            draw(cx);
            view.update(cx, |this, cx| {
                assert_eq!(this.terms["a"].view.read(cx).dimensions(), grid)
            });
            if mode == "gui" {
                assert_eq!(
                    crate::mods::shared("pane-view.focus.a"),
                    Some(json!(baseline_focus + cycle + 1))
                );
            } else {
                cx.update(|window, cx| {
                    view.update(cx, |this, _| {
                        assert!(this.terms["a"].focus.is_focused(window))
                    })
                });
            }
        }
    }
    view.update_in(cx, |this, window, cx| {
        // An unlabeled terminal follows the last choice; an explicit label wins.
        this.live.get_mut("term-b").unwrap()["labels"]
            .as_object_mut()
            .unwrap()
            .remove("herdr.view");
        this.run_as(
            "pane.view",
            json!({"pane":"a", "view":"gui"}),
            false,
            window,
            cx,
        );
        assert_eq!(this.pane_view_mode("b"), "gui");
        this.live.get_mut("term-b").unwrap()["labels"]["herdr.view"] = json!("tui");
        assert_eq!(this.pane_view_mode("b"), "tui");
        this.run_as(
            "pane.view",
            json!({"pane":"a", "view":"tui"}),
            false,
            window,
            cx,
        );
        this.live.get_mut("term-b").unwrap()["labels"]["herdr.view"] = json!("gui");
        let result = this.run_as(
            "pane.view",
            json!({"terminal":"term-b", "view":"gui"}),
            false,
            window,
            cx,
        );
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(this.pane_view_mode("a"), "tui");
        assert_eq!(this.pane_view_mode("b"), "gui");
        this.swapped.insert("a".into(), "remote/child".into());
        this.live.insert(
            "remote/child".into(),
            json!({"state":"live", "labels":{"bridge":"ready"}}),
        );
        let swapped = this.run_as(
            "pane.view",
            json!({"terminal":"remote/child", "view":"gui"}),
            false,
            window,
            cx,
        );
        assert!(
            swapped.get("error").is_none(),
            "a shown remote terminal must be targetable: {swapped}"
        );
        assert_eq!(
            this.written_views.get("remote/child").map(String::as_str),
            Some("gui")
        );
        this.live.get_mut("term-b").unwrap()["labels"]
            .as_object_mut()
            .unwrap()
            .remove("bridge");
        this.sync(window, cx);
        assert_eq!(
            this.pane_view_mode("b"),
            "tui",
            "a missing bridge falls back to the terminal"
        );
        assert_eq!(
            this.person.default_pane_view,
            Some(crate::settings::PaneView::Gui)
        );
        let gui = this
            .pane_view_options("b")
            .into_iter()
            .find(|v| v["id"] == "gui")
            .unwrap();
        assert_eq!(gui["available"], false);
        assert!(gui["reason"].is_string());
        assert!(!this.visible().1.iter().any(|(slot, _)| slot == "b#view"));
    });
}

#[test]
fn a_screen_the_gui_cannot_draw_shows_the_terminal_until_it_closes() {
    in_own_process("pane_view_hold");
}

#[gpui::test]
fn pane_view_hold(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("pane_view_hold") {
        return;
    }
    let probe = r#"import { View, div } from 'gpui-kit';
import { nextCommand, props, setShared, shared } from 'herdr';
export default class Probe extends View {
  init(_, cx) {
    this.pane = props().pane;
    cx.spawn(async () => {
      for (;;) {
        if (await nextCommand() === 'focus') {
          const key = 'pane-hold.focus.' + this.pane;
          setShared(key, (shared(key) ?? 0) + 1);
        }
      }
    });
  }
  render() { return div().size_full(); }
}
"#;
    let layout = json!({"id":"context", "type":"block", "content":{"tab":"active"}});
    let (view, cx) = open_window(cx, "hold-probe", probe, layout);
    std::fs::write(
        crate::mods::app_dir().join("mods/hold-probe/mod.json"),
        r#"{"place":"none","pane_view":{"id":"gui","label":"GUI","when":[{"label":"bridge"}]}}"#,
    )
    .unwrap();
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.folders.retain(|id, _| id == "hold-probe");
        this.model = crate::model::Model::default();
        let mut tab = super::Tab::new("tab", "", "a", "term-a");
        tab.root.split(
            "a",
            super::Axis::Row,
            crate::model::pane("b", "term-b"),
            "split".into(),
        );
        tab.focus("a");
        this.model.add_space("space", "test", "/", tab);
        for term in ["term-a", "term-b"] {
            this.live.insert(
                term.into(),
                json!({"state":"live", "labels":{"bridge":"ready", "herdr.view":"gui"}}),
            );
        }
        window.activate_window();
        this.sync(window, cx);
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    };
    draw(cx);
    let focused = || {
        crate::mods::shared("pane-hold.focus.a")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
    };
    let before = focused();
    let default = view.update(cx, |this, _| this.person.default_pane_view);
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.pane_view_mode("a"), "gui");
        assert_eq!(this.pane_view_hold("a"), None);
        this.live.get_mut("term-a").unwrap()["labels"][super::VIEW_HOLD_LABEL] =
            json!("Pi opened a screen the GUI can't show");
        this.sync(window, cx);
        assert_eq!(this.pane_view_mode("a"), "tui");
        assert_eq!(this.pane_view_mode("b"), "gui");
        assert_eq!(
            this.pane_view_hold("a").as_deref(),
            Some("Pi opened a screen the GUI can't show")
        );
        assert_eq!(this.pane_view_hold("b"), None);
        // The saved choice and the default for new panes stay as they were.
        assert_eq!(this.live["term-a"]["labels"]["herdr.view"], "gui");
        assert!(this.written_views.get("term-a").is_none());
        assert_eq!(this.person.default_pane_view, default);
        assert!(!this.visible().1.iter().any(|(slot, _)| slot == "a#view"));
        let gui = this
            .pane_view_options("a")
            .into_iter()
            .find(|v| v["id"] == "gui")
            .unwrap();
        assert_eq!(gui["available"], false);
        assert_eq!(gui["reason"], "Pi opened a screen the GUI can't show");
        let result = this.run_as(
            "pane.view",
            json!({"pane":"a", "view":"gui"}),
            false,
            window,
            cx,
        );
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(
            this.pane_view_mode("a"),
            "tui",
            "an explicit choice cannot show a screen the GUI cannot draw"
        );
    });
    draw(cx);
    view.update_in(cx, |this, window, cx| {
        this.live.get_mut("term-a").unwrap()["labels"]
            .as_object_mut()
            .unwrap()
            .remove(super::VIEW_HOLD_LABEL);
        this.sync(window, cx);
        assert_eq!(this.pane_view_mode("a"), "gui");
        assert_eq!(this.pane_view_hold("a"), None);
        assert!(this.visible().1.iter().any(|(slot, _)| slot == "a#view"));
    });
    draw(cx);
    assert!(
        focused() > before,
        "the GUI takes the keyboard back when the screen closes"
    );
    // The banner is a row of its own: the terminal under it gives up those rows (it is
    // never covered), and takes them back when the banner goes.
    view.update_in(cx, |this, window, cx| {
        this.live.get_mut("term-b").unwrap()["labels"]["herdr.view"] = json!("tui");
        this.live.get_mut("term-a").unwrap()["labels"][super::VIEW_HOLD_LABEL] =
            json!("Pi opened a screen the GUI can't show");
        this.sync(window, cx);
    });
    draw(cx);
    let rows = |cx: &mut gpui::VisualTestContext, pane: &str| {
        view.update(cx, |this, cx| this.terms[pane].view.read(cx).dimensions())
    };
    let (cols_a, rows_a) = rows(cx, "a");
    let (cols_b, rows_b) = rows(cx, "b");
    assert_eq!(cols_a, cols_b, "the banner takes rows, not columns");
    assert!(
        rows_a < rows_b,
        "the terminal under the banner gives up its rows"
    );
    view.update_in(cx, |this, window, cx| {
        this.live.get_mut("term-a").unwrap()["labels"]["herdr.view"] = json!("tui");
        this.sync(window, cx);
    });
    draw(cx);
    assert_eq!(
        rows(cx, "a"),
        rows(cx, "b"),
        "the terminal gets its rows back"
    );
}

#[test]
fn footer_mod_resizes_only_its_own_slot() {
    in_own_process("footer_mod_height");
}

#[gpui::test]
fn footer_mod_height(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("footer_mod_height") {
        return;
    }
    let probe = r#"import { View, div } from 'gpui-kit';
import { props, run } from 'herdr';
export default class Footer extends View {
  init() { run('pane.header_height', {pane: props().pane, px: 120}); }
  render() { return div().size_full(); }
}"#;
    let layout = json!({"id":"context","type":"block","content":{"tab":"active","pane":{
        "lone":true,
        "header":{"content":"tabs","height":30},
        "footer":{"content":{"mod":"footer-probe"},"height":50}
    }}});
    let (view, cx) = open_window(cx, "footer-probe", probe, layout);
    view.update_in(cx, |this, window, cx| {
        this.model
            .add_space("s", "test", "/", super::Tab::new("t", "", "p", "term"));
        this.live
            .insert("term".into(), json!({"state":"live", "labels":{}}));
        this.sync(window, cx);
    });
    for _ in 0..3 {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
    view.update(cx, |this, _| {
        assert_eq!(this.footer_heights.get("p"), Some(&120.0));
        assert_eq!(this.header_heights.get("p"), None);
        let frame = this.pane_frame().unwrap();
        assert_eq!(
            super::pane_size::frame_slot_height(
                frame,
                "tui",
                None,
                this.footer_heights.get("p").copied()
            ),
            150.0
        );
    });
}

#[test]
fn a_pending_pane_view_keeps_the_terminal_until_it_is_ready() {
    in_own_process("pane_view_ready");
}

#[gpui::test]
fn pane_view_ready(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("pane_view_ready") {
        return;
    }
    let probe = r#"import { View, div } from 'gpui-kit';
import { nextCommand, ready } from 'herdr';
export default class Probe extends View {
  init(_, cx) {
    cx.spawn(async () => {
      let auto = false;
      for (;;) {
        const command = await nextCommand();
        if (command === 'auto') auto = true;
        if (command === 'go' || (command === 'prepare' && auto)) ready();
      }
    });
  }
  render() { return div().size_full(); }
}
"#;
    let layout = json!({"id":"context", "type":"block", "content":{"tab":"active"}});
    let (view, cx) = open_window(cx, "ready-probe", probe, layout);
    std::fs::write(
        crate::mods::app_dir().join("mods/ready-probe/mod.json"),
        r#"{"place":"none","pane_view":{"id":"gui","label":"GUI","pendingUntilReady":true,"readyTimeout":5000,"when":[{"label":"bridge"}]}}"#,
    )
    .unwrap();
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.folders.retain(|id, _| id == "ready-probe");
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "a", "term-a"));
        this.live.insert("term-a".into(), json!({"state":"live", "labels":{"bridge":"ready", "herdr.view":"gui"}}));
        window.activate_window();
        this.sync(window, cx);
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    };
    draw(cx);
    let set_view = |cx: &mut gpui::VisualTestContext, mode: &str| {
        view.update_in(cx, |this, window, cx| {
            this.live.get_mut("term-a").unwrap()["labels"]["herdr.view"] = json!(mode);
            this.sync(window, cx);
        });
        draw(cx);
    };
    view.update(cx, |this, _| {
        assert_eq!(this.pane_view_mode("a"), "tui", "the terminal stays in front until the view is ready");
        assert!(this.pane_view_preparing("a"));
        assert!(this.visible().1.iter().any(|(slot, _)| slot == "a#view"), "the view is laid out beneath the terminal");
    });
    // The mod says it is ready: the next frame shows the view.
    let copy = view.update(cx, |this, _| this.copies["a#view"].id);
    crate::mods::send_command_to(copy, "go");
    cx.run_until_parked();
    draw(cx);
    view.update(cx, |this, _| {
        assert_eq!(this.pane_view_mode("a"), "gui");
        assert!(!this.pane_view_preparing("a"));
    });
    // Every switch to the view waits again.
    set_view(cx, "tui");
    view.update(cx, |this, _| {
        assert_eq!(this.pane_view_mode("a"), "tui");
        assert!(this.view_gates.borrow().is_empty(), "leaving the view ends its gate");
    });
    set_view(cx, "gui");
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("a"), "tui", "a second entry waits for ready() again"));
    // A mod that never answers is shown after its timeout.
    cx.executor().advance_clock(std::time::Duration::from_millis(4900));
    cx.run_until_parked();
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("a"), "tui"));
    cx.executor().advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    draw(cx);
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("a"), "gui", "the timeout shows the view anyway"));
    // Once the mod answers "prepare" with ready(), a switch shows the view without waiting.
    crate::mods::send_command_to(copy, "auto");
    cx.run_until_parked();
    set_view(cx, "tui");
    set_view(cx, "gui");
    cx.run_until_parked();
    draw(cx);
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("a"), "gui", "\"prepare\" reached the mod and its ready() opened the gate"));
}

#[test]
fn a_pending_pane_view_waits_on_the_first_show_of_a_hidden_space() {
    in_own_process("pane_view_first_show");
}

#[gpui::test]
fn pane_view_first_show(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("pane_view_first_show") {
        return;
    }
    let probe = r#"import { View, div } from 'gpui-kit';
import { nextCommand, props, ready, setShared, shared } from 'herdr';
export default class Probe extends View {
  init(_, cx) {
    const key = 'first-show.prepare.' + props().pane;
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command === 'prepare') setShared(key, (shared(key) ?? 0) + 1);
        if (command === 'go') ready();
      }
    });
  }
  render() { return div().size_full(); }
}
"#;
    let layout = json!({"id":"context", "type":"block", "content":{"tab":"active"}});
    let (view, cx) = open_window(cx, "first-show-probe", probe, layout);
    std::fs::write(
        crate::mods::app_dir().join("mods/first-show-probe/mod.json"),
        r#"{"place":"none","pane_view":{"id":"gui","label":"GUI","pendingUntilReady":true,"readyTimeout":1000,"when":[{"label":"bridge"}]}}"#,
    )
    .unwrap();
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.folders.retain(|id, _| id == "first-show-probe");
        this.model = crate::model::Model::default();
        this.model.add_space("one", "one", "/", super::Tab::new("tab-one", "", "a", "term-a"));
        this.model.add_space_unshown("two", "two", "/", super::Tab::new("tab-two", "", "b", "term-b"));
        for term in ["term-a", "term-b"] {
            this.live.insert(term.into(), json!({"state":"live", "labels":{"bridge":"ready", "herdr.view":"gui"}}));
        }
        window.activate_window();
        this.sync(window, cx);
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    };
    draw(cx);
    // The second space stays hidden past the view's timeout: nothing waits for it unseen.
    cx.executor().advance_clock(std::time::Duration::from_millis(5000));
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        assert!(!this.view_gates.borrow().contains_key("b"), "a pane nobody sees has no gate");
        assert!(!this.visible().1.iter().any(|(slot, _)| slot == "b#view"), "the hidden pane has no copy yet");
        this.sync(window, cx);
    });
    draw(cx);
    // First show: the terminal stays in front while the view lays out beneath it.
    view.update_in(cx, |this, window, cx| {
        assert!(this.model.select_tab("tab-two"));
        this.sync(window, cx);
    });
    draw(cx);
    view.update(cx, |this, _| {
        assert_eq!(this.pane_view_mode("b"), "tui", "the first show waits for ready() like a switch to the GUI");
        assert!(this.pane_view_preparing("b"));
        assert!(this.visible().1.iter().any(|(slot, _)| slot == "b#view"), "the view is laid out beneath the terminal");
    });
    // The copy starts with the first show and is told to prepare in the same pass.
    cx.run_until_parked();
    assert_eq!(crate::mods::shared("first-show.prepare.b"), Some(json!(1)), "the mod got \"prepare\" when its copy started");
    let copy = view.update(cx, |this, _| this.copies["b#view"].id);
    crate::mods::send_command_to(copy, "go");
    cx.run_until_parked();
    draw(cx);
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("b"), "gui"));
    // Away and back: the view is warm, so the pane shows it at once.
    view.update_in(cx, |this, window, cx| {
        assert!(this.model.select_tab("tab-one"));
        this.sync(window, cx);
        assert!(this.model.select_tab("tab-two"));
        this.sync(window, cx);
    });
    draw(cx);
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("b"), "gui"));
}
