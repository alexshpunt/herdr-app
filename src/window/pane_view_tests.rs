#[test]
fn fresh_pi_wait_can_be_cancelled_without_changing_another_pane() {
    in_own_process("fresh_pi_wait_cancel");
}

#[gpui::test]
fn fresh_pi_wait_cancel(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("fresh_pi_wait_cancel") { return; }
    let (view, cx) = open_window(cx, "unused", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        let mut tab = super::Tab::new("tab", "", "pane", "t1");
        tab.root.split("pane", super::Axis::Row, crate::model::pane("other", "t2"), "split".into());
        this.model.add_space("local", "local", "/", tab);
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17,"labels":{}}));
        this.live.insert("t2".into(), json!({"address":"t2", "state":"live", "pid":18,"labels":{}}));
        this.sync(window, cx);
        this.begin_fresh_pi_loading("t1", window, cx);
        assert!(this.startup_visible("pane"));
        assert!(!this.startup_visible("other"));
        this.cancel_fresh_pi_loading("pane", window, cx);
        assert!(!this.startup_visible("pane"));
        assert_eq!(this.pane_view_mode("pane"), "tui");
        assert_eq!(this.pane_view_mode("other"), "tui");
    });
}

#[test]
fn fresh_pi_wait_does_not_follow_a_replaced_root() {
    in_own_process("fresh_pi_wait_replaced_root");
}

#[gpui::test]
fn fresh_pi_wait_replaced_root(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("fresh_pi_wait_replaced_root") { return; }
    let (view, cx) = open_window(cx, "unused", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17,"labels":{}}));
        this.sync(window, cx);
        this.begin_fresh_pi_loading("t1", window, cx);
        assert!(this.startup_visible("pane"));
        this.live.get_mut("t1").unwrap()["pid"] = json!(18);
        this.sync_fresh_pi_loading(window, cx);
        assert!(!this.startup_visible("pane"));
        assert!(this.pending_pane_view("pane").is_none());
    });
}
#[test]
fn fresh_pi_wait_does_not_dispatch_after_focus_moves() {
    in_own_process("fresh_pi_focus_moves");
}

#[gpui::test]
fn fresh_pi_focus_moves(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("fresh_pi_focus_moves") { return; }
    let (view, cx) = open_window(cx, "unused", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17,"labels":{}}));
        this.sync(window, cx);
        this.begin_fresh_pi_loading("t1", window, cx);
        assert!(this.startup_visible("pane"));
        let other_focus = cx.focus_handle();
        other_focus.focus(window, cx);
        this.sync_fresh_pi_loading(window, cx);
        assert!(!this.startup_visible("pane"));
        assert!(this.pending_pane_view("pane").is_none());
    });
    cx.executor().advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    view.update(cx, |this, _| {
        assert!(!this.startup_visible("pane"));
        assert!(this.pending_pane_view("pane").is_none());
    });
}

#[test]
fn fresh_pi_dispatches_once_and_does_not_retry_an_unknown_handoff() {
    in_own_process("fresh_pi_unknown_handoff");
}

#[gpui::test]
fn fresh_pi_unknown_handoff(cx: &mut gpui::TestAppContext) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde_json::json;
    if !running_alone("fresh_pi_unknown_handoff") { return; }
    let (sent, received) = std::sync::mpsc::channel();
    let core = crate::hc::test_rpc(move |request| match request["method"].as_str() {
        Some("machine.exec") if request["params"]["argv"][1] == "--input-type=commonjs" => {
            let receipt = json!({"state":"ready", "path":"/fixture/extension", "revision":"a".repeat(64),
                "request":"/fixture/current/request.mjs"});
            Ok(json!({"code":0, "stdout":STANDARD.encode(format!("herdr-pi-install:{receipt}\n"))}))
        }
        Some("machine.exec") => {
            sent.send(request["params"].clone()).unwrap();
            Ok(json!({"code":0, "stdout":STANDARD.encode(json!({"outcome":"unknown"}).to_string())}))
        }
        _ => Ok(json!({})),
    });
    crate::pi_install::ensure(&core, None).unwrap();
    let probe = r#"import { View, div } from 'gpui-kit';
import { props, run } from 'herdr';
export default class Probe extends View {
  init(_, cx) { if (props().rpcProbe) cx.spawn(async () => { run('pane.view_result', {outcome:'ready', connected:true}); }); }
  render() { return div().size_full(); }
}
"#;
    let (view, cx) = open_window_on(cx, core, "stereo-view", probe,
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    let manifest = crate::mods::app_dir().join("mods/stereo-view/mod.json");
    std::fs::write(&manifest, r#"{"place":"none","rpc_return_result":true,"rpc_return_result_version":2,"rpc_probe":1}"#).unwrap();
    let pi = json!({"version":1, "pid":17, "session":"chat", "inspect":1, "rpcCapable":1, "rpcSaved":false,
        "node":"node", "request":"request.mjs", "hc":"hc", "socket":"/test/socket", "token":"test-token"});
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "status":"idle", "labels":{"herdr.pi":pi.to_string(), "herdr.stereo.switch":json!({"pid":17,"contract":1}).to_string(), "herdr.view":"tui"}}));
        this.sync(window, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        assert!(this.rpc_probe_ready(cx));
        this.begin_fresh_pi_loading("t1", window, cx);
        assert!(this.startup_visible("pane"));
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    let request = received.try_recv().expect("fresh Pi dispatches the existing handoff");
    assert_eq!(request["argv"][2], "t1");
    let wire = STANDARD.decode(request["input"].as_str().unwrap()).unwrap();
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&wire).unwrap(), json!({"action":"pane-rpc", "resultVersion":3}));
    cx.executor().advance_clock(std::time::Duration::from_secs(5));
    cx.run_until_parked();
    assert!(received.try_recv().is_err(), "unknown handoff must never be retried automatically");
    view.update(cx, |this, _| {
        assert!(!this.fresh_pi_loading.contains_key("pane"), "the default intent is consumed");
        assert!(this.startup_visible("pane"), "an unknown handoff keeps the startup safety surface");
    });
}

#[test]
fn startup_reservation_holds_the_original_gui_caller_until_same_tui() {
    in_own_process("startup_reservation_blocks_gui_commit");
}

#[gpui::test]
fn startup_reservation_blocks_gui_commit(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    use std::sync::mpsc::{self, TryRecvError};
    if !running_alone("startup_reservation_blocks_gui_commit") { return; }
    let (view, cx) = open_window(cx, "unused", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    let session = "12345678-1234-4234-8234-123456789abc";
    let (reply, result) = mpsc::channel();
    let id = view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "labels":{"herdr.view":"tui", "herdr.pi":json!({"version":1,"pid":17,"session":session}).to_string()}}));
        let id = this.begin_view_attempt("pane", "t1", "gui-v2", super::pane_view_attempt::Correlation {
            exact:true, followup_id:None, person:false,
        }, window, cx).unwrap();
        this.reply_to_pane_view(json!({"outcome":"switching", "attemptId":id}), reply);
        this.sync_startup_loading(window, cx);
        this.reserve_startup_for_test("pane", crate::agents::startup::test_target("t1", session));
        assert!(this.startup_blocks_completion("pane", &id));
        assert!(this.finish_view_attempt("pane", &id, "committed", None, window, cx).is_none());
        assert_eq!(result.try_recv(), Err(TryRecvError::Empty));
        this.live.get_mut("t1").unwrap()["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":17,"session":"another"}).to_string());
        this.sync_startup_loading(window, cx);
        assert_eq!(result.try_recv(), Err(TryRecvError::Empty));
        id
    });
    view.update_in(cx, |this, window, cx| {
        this.live.get_mut("t1").unwrap()["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":17,"session":session}).to_string());
        this.sync_startup_loading(window, cx);
        assert!(!this.startup_visible("pane"));
    });
    let terminal = result.try_recv().expect("same-session TUI completes the caller");
    assert_eq!(terminal["attemptId"], id);
    assert_eq!(terminal["outcome"], "cancelled");
    assert_eq!(result.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn startup_loading_is_published_for_the_exact_pane() {
    in_own_process("startup_loading_snapshots");
}

#[gpui::test]
fn startup_loading_snapshots(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("startup_loading_snapshots") { return; }
    let (view, cx) = open_window(cx, "unused", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        let mut tab = super::Tab::new("tab", "", "pane", "t1");
        tab.root.split("pane", super::Axis::Row, crate::model::pane("other", "t2"), "split".into());
        this.model.add_space("local", "local", "/", tab);
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "keep":true, "pid":17,
            "recover":["/usr/bin/node", "/package/rpc-pane-runtime.ts", "recover",
                "/plans/t1-abcdefab-cdef-4abc-8def-abcdefabcdef.json", "tui", ""],
            "labels":{"herdr.view":"gui-v2"}}));
        this.live.insert("t2".into(), json!({"address":"t2", "state":"live", "pid":18, "labels":{}}));
        this.sync(window, cx);
        let (panes, focused) = crate::mods::pane_snapshots_for_test();
        let pane = panes.as_array().unwrap().iter().find(|p| p["pane"] == "pane").unwrap();
        let other = panes.as_array().unwrap().iter().find(|p| p["pane"] == "other").unwrap();
        assert_eq!(pane["rpc_startup_loading"], true);
        assert_eq!(pane["pending_view"], serde_json::Value::Null);
        assert_eq!(other["rpc_startup_loading"], false);
        assert_eq!(focused["pane"], "pane");
        assert_eq!(focused["rpc_startup_loading"], true);
        assert_eq!(focused["pending_view"], serde_json::Value::Null);

        this.live.get_mut("t1").unwrap()["labels"] = json!({"herdr.view":"tui",
            "herdr.pi":json!({"version":1,"pid":17,"session":"session"}).to_string()});
        this.observe_view_attempts(window, cx);
        let (panes, focused) = crate::mods::pane_snapshots_for_test();
        let pane = panes.as_array().unwrap().iter().find(|p| p["pane"] == "pane").unwrap();
        let other = panes.as_array().unwrap().iter().find(|p| p["pane"] == "other").unwrap();
        assert_eq!(pane["rpc_startup_loading"], false);
        assert_eq!(other["rpc_startup_loading"], false);
        assert_eq!(focused["rpc_startup_loading"], false);
        assert_eq!(pane["pending_view"], serde_json::Value::Null);
    });
}

#[test]
fn startup_stale_activation_is_fenced_before_socket_dispatch() {
    in_own_process("startup_fresh_read_fences_dispatch");
}

#[gpui::test]
fn startup_fresh_read_fences_dispatch(cx: &mut gpui::TestAppContext) {
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex, mpsc};
    use std::sync::atomic::{AtomicUsize, Ordering};
    if !running_alone("startup_fresh_read_fences_dispatch") { return; }
    let session = "12345678-1234-4234-8234-123456789abc";
    let address = "peer/t1";
    let descriptor = json!({"version":2,"owner":17,"session":session,
        "plan":"abcdefab-cdef-4abc-8def-abcdefabcdef", "escape":"/tmp/pi-rpc-preview-Abc123/e",
        "attempt":"01234567-89ab-4cde-8abc-0123456789ab"});
    let record = json!({"address":"t1", "state":"live", "keep":true,"pid":17,
        "recovery":{"revision":1,"last_attempt_ms":null,"state":"running",
            "command":["/usr/bin/node","/pkg/rpc-pane-runtime.ts","recover",
                "/tmp/herdr-orchestration/pane-recovery/t1-abcdefab-cdef-4abc-8def-abcdefabcdef.json","tui",""]},
        "labels":{"herdr.rpc.startup":descriptor.to_string(),
            "herdr.pi":json!({"version":1,"pid":17,"session":session}).to_string()}});
    let mut replacement = record.clone();
    let mut next = descriptor.clone();
    next["attempt"] = json!("11234567-89ab-4cde-8abc-0123456789ab");
    replacement["labels"]["herdr.rpc.startup"] = json!(next.to_string());
    let mut route = record.clone();
    route["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":18,"rpcOwner":17,"session":session}).to_string());
    route["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":17,"pid":18,"session":session,"socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string());
    let reads = Arc::new(AtomicUsize::new(0));
    let sends = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (fresh_tx, fresh_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let counts = reads.clone();
    let calls = sends.clone();
    let core = crate::hc::test_rpc(move |request| match request["method"].as_str() {
        Some("terminal.get") => {
            assert_eq!(request["params"]["terminal"], "peer/t1");
            if counts.fetch_add(1, Ordering::SeqCst) == 0 {
                fresh_tx.send(()).unwrap();
                release_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
                Ok(replacement.clone())
            } else { Ok(route.clone()) }
        }
        Some("machine.exec") => {
            let argv = &request["params"]["argv"];
            if argv[2].as_str().is_some_and(|script| script.contains("net.createConnection")) {
                calls.lock().unwrap().push(request["params"].clone());
                Ok(json!({"code":0,"stdout":"eyJvdXRjb21lIjoic3dpdGNoaW5nIn0K"}))
            } else { Ok(json!({"code":0})) }
        }
        _ => Ok(json!({})),
    });
    let (view, cx) = open_window_on(cx, core, "unused", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    crate::pi_install::set_recovery_node_for_test(Some("peer"), "/usr/bin/node");
    let attempt = view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("peer", "peer", "/", super::Tab::new("tab", "", "pane", address));
        this.live.insert(address.into(), record.clone());
        let attempt = this.begin_view_attempt("pane", address, "gui-v2", super::pane_view_attempt::Correlation {
            exact:true, followup_id:None, person:false,
        }, window, cx).unwrap();
        this.activate_startup_for_test("pane", address, attempt.clone(), descriptor.to_string(),
            crate::agents::startup::test_target(address, session), window, cx);
        assert!(this.startup_blocks_completion("pane", &attempt));
        attempt
    });
    // The test controller releases the held fresh read only after the actual request arrives.
    let controller = std::thread::spawn(move || {
        fresh_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        release_tx.send(()).unwrap();
    });
    cx.run_until_parked();
    controller.join().unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 1, "fresh Core read was not reached");
    assert!(sends.lock().unwrap().is_empty(), "stale activation sent to a socket");
    // Matching route publication is not a replacement and must reach exactly one socket dispatch.
    view.update_in(cx, |this, window, cx| {
        this.activate_startup_for_test("pane", address, attempt.clone(), descriptor.to_string(),
            crate::agents::startup::test_target(address, session), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let sent = sends.lock().unwrap();
    assert_eq!(sent.len(), 1, "positive control must dispatch exactly once");
    assert_eq!(sent[0]["on"], "peer");
    assert_eq!(sent[0]["argv"][4], "/tmp/pi-rpc-preview-Abc123/e");
    let payload: Value = serde_json::from_str(sent[0]["argv"][5].as_str().unwrap()).unwrap();
    assert_eq!(payload["attempt"], descriptor["attempt"]);
    assert_eq!(payload["terminal"], "t1");
}
const PEEK_STEREO: &str = r#"
import { View, div } from "gpui-kit";
export default class Stereo extends View {
    render() { return div().child("Stereo"); }
}
"#;

/// Passive width probe fixture: answers `peek-width` requests from shared test
/// knobs, can hold replies, records cancels, and reports its laid-out width.
const WAITING_STEREO: &str = r#"
import { View, div } from "gpui-kit";
import { nextCommand, run, shared, setShared, props } from "herdr";
const pending = [];
function held(req) {
  return shared("test.hold") === true || shared(`test.hold.${req.flowId}`) === true;
}
function replyFor(req) {
  const mode = shared(`test.mode.${req.flowId}`) ?? "measured";
  const reply = { v: 1, key: req.key, terminal: req.terminal, flowId: req.flowId, status: mode,
    stamp: { terminal: req.terminal, flowId: req.flowId, route: req.route, revision: 1, epoch: "e1", seq: 1,
      basisGeneration: "pwg-1", typographyRevision: 1 } };
  if (mode === "measured" || mode === "badstamp") {
    reply.width = shared(`test.width.${req.flowId}`) ?? 300;
    if (mode === "badstamp") reply.stamp.route = { ...req.route, owner: (req.route.owner ?? 0) + 1 };
  }
  if (mode === "unavailable" || mode === "badreason") {
    reply.reason = mode === "badreason" ? "timeout" : (shared("test.reason") ?? "flow-closed");
  }
  return reply;
}
export default class Stereo extends View {
  init(_props, cx) {
    if (!props()?.peekWidthProbe) return;
    cx.spawn(async () => {
      for (;;) {
        const line = await nextCommand();
        let req; try { req = JSON.parse(line); } catch { continue; }
        if (req?.type === "peek-width-cancel") {
          setShared("test.cancels", [...(shared("test.cancels") ?? []), req.key]);
          continue;
        }
        if (req?.type !== "peek-width") continue;
        setShared("test.requests", [...(shared("test.requests") ?? []), req]);
        if (held(req)) { pending.push(req); continue; }
        run("terminal.peek.width", replyFor(req));
      }
    });
    cx.timer.every(20, () => {
      for (let i = pending.length - 1; i >= 0; i--) {
        const req = pending[i];
        if (held(req)) continue;
        pending.splice(i, 1);
        run("terminal.peek.width", replyFor(req));
      }
    });
  }
  render() {
    if (!props()?.peekWidthProbe) return div().size_full().child("Review");
    return div().absolute().top_0().left_0().w(100000).h(1.0).opacity(0.0)
      .on_size_change((size) => setShared("test.probeWidth", size.width));
  }
}
"#;

fn install_waiting_stereo_mod() {
    let dir = crate::mods::app_dir().join("mods/stereo-view");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mod.json"), r#"{"place":"none"}"#).unwrap();
    std::fs::write(dir.join("main.js"), WAITING_STEREO).unwrap();
}

#[test]
fn mod_peek_native_surface_respects_overlay_order() {
    in_own_process("mod_peek_surface_order");
}

#[gpui::test]
fn mod_peek_surface_order(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("mod_peek_surface_order") { return; }
    let script = r#"
import { View, div } from "gpui-kit";
import { props } from "herdr";
import { BrowserState, Browser } from "herdr-browser";
export default class Probe extends View {
    init() { this.browser = BrowserState(props().url); }
    render() { return div().size_full().child(Browser(this.browser).size_full()); }
}
"#;
    let under = "https://surface-test.invalid/under";
    let peek = "https://surface-test.invalid/peek";
    let (view, cx) = open_window(cx, "review", script, json!({
        "id":"under", "type":"block", "content":{"mod":"review", "props":{"url":under}}
    }));
    let terminal = "machine/owner";
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("owner-tab", "", "owner-pane", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        assert_eq!(this.run_as("mod.peek", json!({"terminal":terminal, "mod":"review", "props":{"url":peek}}), false, window, cx), json!({"ok":true}));
    });
    let frame = |cx: &mut gpui::VisualTestContext| {
        crate::browser::clear_test_surfaces();
        cx.update(|window, cx| { window.simulate_next_frame(cx); window.draw(cx).clear(cx); });
        cx.run_until_parked();
    };
    // Repeat without invalidation: native hitboxes must survive cached views.
    for _ in 0..3 {
        frame(cx);
        let (_, under_holes) = crate::browser::test_surface(under).expect("underlying browser was rendered");
        let (peek_visible, peek_holes) = crate::browser::test_surface(peek).expect("peek browser was rendered");
        assert!(!under_holes.is_empty(), "the peek must cover the native surface behind it");
        assert!(peek_visible && peek_holes.is_empty(), "the peek must not cover its own native surface");
    }
    view.update_in(cx, |this, window, cx| {
        this.open_overlay("above-peek".into(), json!({
            "kind":"dialog", "width":1.0, "height":1.0,
            "layout":{"id":"above", "type":"block", "content":{"mod":"missing"}}
        }), window, cx);
    });
    for _ in 0..3 {
        frame(cx);
        let (_, holes) = crate::browser::test_surface(peek).expect("peek browser remains rendered");
        assert!(!holes.is_empty(), "a later overlay must cover the peek surface");
    }
    view.update_in(cx, |this, window, cx| this.close_overlay("above-peek", window, cx));
    frame(cx);
    let (visible, holes) = crate::browser::test_surface(peek).expect("peek browser remains rendered");
    assert!(visible && holes.is_empty(), "the peek surface returns when the later overlay closes");
}

#[test]
fn switch_review_unknown_reference_does_not_open_a_peek() {
    in_own_process("switch_review_unknown_reference");
}

#[gpui::test]
fn switch_review_unknown_reference(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("switch_review_unknown_reference") { return; }
    let (view, cx) = open_window(cx, "review", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    view.update_in(cx, |this, window, cx| {
        let result = this.run_as("pane.open_switch_review", json!({"ref":"11111111-1111-4111-8111-111111111111"}), false, window, cx);
        assert!(result.get("error").is_some());
        assert!(this.overlays.iter().all(|overlay| overlay.mod_peek.is_none()));
    });
}

#[test]
fn mod_peek_keeps_its_instance_and_rejects_invalid_replacements() {
    in_own_process("mod_peek_request");
}

#[gpui::test]
fn mod_peek_request(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("mod_peek_request") { return; }
    let (view, cx) = open_window(cx, "review", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/owner";
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("owner-tab", "", "owner-pane", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        let request = json!({"terminal":terminal, "mod":"review", "props":{"value":42}, "name":"Review", "entry":"review-1"});
        assert_eq!(this.run_as("mod.peek", request.clone(), false, window, cx), json!({"ok":true}));
        let overlay = this.overlays.iter().find(|o| o.id == "terminal-peek").unwrap();
        let pane = overlay.mod_peek.as_ref().unwrap().pane.clone();
        let copy = &this.copies[&pane];
        assert!(copy.root.is_some(), "{:?}", copy.error);
        assert_eq!(copy.inst.props, json!({"value":42, "pane":pane}));
        let copy_id = copy.id;
        for invalid in [
            json!({"terminal":terminal,"mod":"missing","props":{}}),
            json!({"terminal":"missing","mod":"review","props":{}}),
            json!({"terminal":terminal,"mod":"review","props":[]}),
            json!({"terminal":terminal,"mod":"review","props":{},"entry":42}),
        ] {
            assert!(this.run_as("mod.peek", invalid, false, window, cx).get("error").is_some());
            assert_eq!(this.copies[&pane].id, copy_id);
        }
        assert_eq!(this.run_as("mod.peek.keep", json!({}), false, window, cx), json!({"ok":true}));
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"));
        assert_eq!(this.copies[&pane].id, copy_id);
        assert_eq!(this.model.space_of(&pane).unwrap().id, "space");
        assert_eq!(this.model.tab_of(&pane).unwrap().name, "Review");
        assert_eq!(this.run_as("mod.peek", request, false, window, cx), json!({"ok":true}));
        let closing = this.overlays.iter().find_map(|o| o.mod_peek.as_ref()).unwrap().pane.clone();
        this.close_overlay("terminal-peek", window, cx);
        assert!(!this.copies.contains_key(&closing));
    });
}

#[test]
fn mod_peek_escape_respects_focused_input() {
    in_own_process("mod_peek_escape");
}

#[gpui::test]
fn mod_peek_escape(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("mod_peek_escape") { return; }
    let probe = r#"
import { View, div } from "gpui-kit";
import { Input, InputState } from "gpui-base";
import { nextCommand, setShared } from "herdr";
export default class Probe extends View {
    init(_, cx) {
        this.field = InputState.new({ value: "search" });
        this.field.on("focus", () => setShared("peek-test.focused", true));
        cx.spawn(async () => { for (;;) if (await nextCommand() === "focus") this.field.focus(); });
    }
    render() {
        return div().size_full().on_key_down((event, cx) => {
            if (event.key === "escape") {
                this.field.blur();
                setShared("peek-test.consumed", true);
                cx.stop_propagation();
            }
        }).child(Input.new(this.field));
    }
}
"#;
    let (view, cx) = open_window(cx, "review", probe, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/owner";
    cx.update(|window, cx| {
        window.activate_window();
        view.update(cx, |this, cx| {
            this.model = crate::model::Model::default();
            this.model.add_space("space", "test", "/", super::Tab::new("owner-tab", "", "owner-pane", terminal));
            this.documents.entry(String::new()).or_default().available = true;
            this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
            assert_eq!(this.run_as("mod.peek", json!({"terminal":terminal, "mod":"review", "props":{}}), false, window, cx), json!({"ok":true}));
        });
    });
    let settle = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.update(|window, cx| { window.simulate_next_frame(cx); window.draw(cx).clear(cx); });
            cx.run_until_parked();
        }
    };
    settle(cx);
    view.read_with(cx, |this, _| {
        let pane = &this.overlays.iter().find_map(|o| o.mod_peek.as_ref()).unwrap().pane;
        crate::mods::send_command_to(this.copies[pane].id, "focus");
    });
    settle(cx);
    assert_eq!(crate::mods::shared("peek-test.focused"), Some(json!(true)));
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert_eq!(crate::mods::shared("peek-test.consumed"), Some(json!(true)));
    view.read_with(cx, |this, _| assert!(this.overlays.iter().any(|o| o.mod_peek.is_some())));
    // Focus the overlay body, not the input that consumed the first Escape.
    cx.update(|window, cx| view.update(cx, |this, cx| {
        this.overlays.iter().find(|o| o.mod_peek.is_some()).unwrap().focus.focus(window, cx);
    }));
    settle(cx);
    cx.simulate_keystrokes("escape");
    settle(cx);
    view.read_with(cx, |this, _| assert!(this.overlays.iter().all(|o| o.mod_peek.is_none())));
}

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
        assert_eq!(peek_header_props(this), json!({"terminal":terminal, "overlay":"terminal-peek"}));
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

fn peek_header_props(this: &super::AppWindow) -> serde_json::Value {
    this.peek().unwrap().0.layout.as_ref().unwrap().visible_blocks().into_iter()
        .find_map(|node| match node.content() {
            Some(super::Content::Mod { name, props }) if name == "peek" => Some(props.clone()),
            _ => None,
        }).expect("peek has a header")
}

#[test]
fn ask_peek_targets_a_flow_without_taking_the_composer() {
    in_own_process("ask_peek_target");
}

#[gpui::test]
fn ask_peek_target(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("ask_peek_target") { return; }
    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("other", "", "under", "other"));
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        for args in [
            json!({"terminal":terminal, "view":"ask"}),
            json!({"terminal":terminal, "view":"ask", "flowId":""}),
            json!({"terminal":terminal, "view":"other", "flowId":"flow-1"}),
            json!({"terminal":terminal, "flowId":"flow-1"}),
            json!({"terminal":terminal, "view":"ask", "flowId":42}),
        ] {
            assert!(this.run_as("terminal.peek", args, false, window, cx).get("error").is_some());
            assert!(this.peek().is_none());
        }
        let reply = this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx);
        assert!(reply.get("error").is_none(), "{reply}");
        let pane = this.peek().unwrap().1.pane.clone();
        assert_eq!(peek_header_props(this), json!({"terminal":terminal, "flowId":"flow-1", "overlay":"terminal-peek"}));
        let slot = format!("{pane}#view");
        let props = &this.copies[&slot].inst.props;
        assert_eq!(props["terminal"], terminal);
        assert_eq!(props["peekView"], "ask");
        assert_eq!(props["peekHeader"], "ask");
        assert_eq!(props["flowId"], "flow-1");
        assert_eq!(props["rpcReadOnly"], true);

        this.model.add_tab("space", super::Tab::new("helper", "", "tab-pane", terminal));
        this.model.select_tab("helper");
        this.sync(window, cx);
        assert_eq!(this.peek().unwrap().1.pane, pane);
        assert_eq!(this.copies[&slot].inst.props["flowId"], "flow-1");
        assert_eq!(this.copies[&slot].inst.props["rpcReadOnly"], true);
        assert!(this.copies["tab-pane#view"].inst.props["rpcReadOnly"].is_null());
        this.live.get_mut(terminal).unwrap()["labels"]["herdr.rpc"] = json!("stale route");
        this.sync(window, cx);
        assert!(this.peek().is_none(), "a lost ask route must not expose an interactive terminal");
        assert!(!this.copies.contains_key(&slot));
        assert!(!this.terms.contains_key(&pane));
        let reply = this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx);
        assert!(reply.get("error").is_some());
        assert!(this.peek().is_none());
        let notice = &this.copies[&this.overlays.last().unwrap().slot].inst.props;
        assert_eq!(notice["title"], "Question unavailable");
        assert_eq!(notice["body"], "The agent's GUI connection is no longer available.");
    });
}

#[test]
fn ask_peek_content_fits_at_display_scales() {
    in_own_process("ask_peek_content_geometry");
}

#[gpui::test]
fn ask_peek_content_geometry(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};
    use serde_json::json;
    if !running_alone("ask_peek_content_geometry") { return; }

    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    cx.simulate_resize(size(px(1000.0), px(1000.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
    });

    for (scale, height) in [(1.0, 200.0), (1.5, 200.0), (1.5, 200.333_33)] {
        cx.simulate_scale_factor_change(scale);
        view.update_in(cx, |this, window, cx| {
            assert_eq!(this.run_as("terminal.peek.fit", json!({"terminal":terminal, "flowId":"flow-1", "height":height}), false, window, cx), json!({"ok":true}));
        });
        let actual = view.read_with(cx, |this, _| {
            let pane = &this.peek().unwrap().1.pane;
            f32::from(this.bounds.borrow().get(pane).expect("ask pane is drawn").size.height)
        });
        let expected = f32::from(crate::settings::z(height));
        assert!((actual - expected).abs() * scale <= 0.5 + 0.001,
            "scale {scale}, reported {height}: content {actual}, expected {expected}");
    }
}

#[test]
fn ask_peek_fits_reported_form_height() {
    in_own_process("ask_peek_fit_geometry");
}

#[gpui::test]
fn ask_peek_fit_geometry(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::{json, Value};
    if !running_alone("ask_peek_fit_geometry") { return; }

    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    let other = "machine/other";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.live.insert(other.into(), parked_rpc_terminal(other));
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
    });

    // Test-mode GPUI draws during the command's update; read that frame before
    // advancing the executor or requesting another draw.
    let frame = |cx: &mut VisualTestContext, expected_height: f32| {
        let bounds = cx.debug_bounds("terminal-peek-overlay").expect("peek is drawn");
        let viewport = cx.update(|window, _| window.viewport_size());
        let close = |actual: f32, expected: f32| assert!((actual - expected).abs() < 0.1, "expected {expected}, got {actual}");
        close(f32::from(bounds.size.width), f32::from(viewport.width) * 0.8);
        close(f32::from(bounds.size.height), expected_height);
        close(f32::from(bounds.origin.x), f32::from(viewport.width) * 0.1);
        close(f32::from(bounds.origin.y), (f32::from(viewport.height) - expected_height) / 2.0);
    };
    let report = |cx: &mut VisualTestContext, args: Value| {
        view.update_in(cx, |this, window, cx| this.run_as("terminal.peek.fit", args, false, window, cx));
    };
    frame(cx, 640.0);
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200}));
    frame(cx, 236.0);
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":350}));
    frame(cx, 386.0);
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200}));
    frame(cx, 236.0);

    for invalid in [
        json!({"terminal":terminal, "flowId":"flow-1", "height":-1}),
        json!({"terminal":terminal, "flowId":"flow-1", "height":"200"}),
        json!({"terminal":terminal, "flowId":"flow-1", "height":null}),
        json!({"terminal":other, "flowId":"flow-1", "height":300}),
        json!({"terminal":terminal, "flowId":"flow-2", "height":300}),
    ] {
        report(cx, invalid);
        frame(cx, 236.0);
    }

    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-2"}), false, window, cx), json!({"ok":true}));
    });
    frame(cx, 640.0);
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":100}));
    frame(cx, 640.0);
    report(cx, json!({"terminal":terminal, "flowId":"flow-2", "height":900}));
    frame(cx, 640.0);

    cx.simulate_resize(size(px(1000.0), px(400.0)));
    frame(cx, 320.0);
    cx.simulate_resize(size(px(1000.0), px(1200.0)));
    frame(cx, 936.0);

    // Returning to a flow restores its last accepted height, not a stale report.
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
    });
    frame(cx, 236.0);
    view.update_in(cx, |this, window, cx| this.close_overlay("terminal-peek", window, cx));
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":300}));
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
    });
    frame(cx, 236.0);

    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":other, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
    });
    frame(cx, 960.0);
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal}), false, window, cx), json!({"ok":true}));
    });
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200}));
    frame(cx, 960.0);
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("mod.peek", json!({"terminal":terminal, "mod":"stereo-view", "props":{}}), false, window, cx), json!({"ok":true}));
    });
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200}));
    frame(cx, 960.0);
}

#[test]
fn ask_peek_fits_reported_form_width() {
    in_own_process("ask_peek_fit_width_geometry");
}

#[gpui::test]
fn ask_peek_fit_width_geometry(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::{json, Value};
    if !running_alone("ask_peek_fit_width_geometry") { return; }

    let (view, cx) = open_window(cx, "stereo-view", PEEK_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    let other = "machine/other";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.live.insert(other.into(), parked_rpc_terminal(other));
        assert!(this.window_json(window).get("ask_peek_max_form_width").is_none(), "no cap outside an Ask peek");
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
        assert_eq!(this.window_json(window)["ask_peek_max_form_width"], json!(998.0), "1000 DIP less two snapped 1 DIP borders");
    });

    let close = |actual: f32, expected: f32, what: &str| {
        assert!((actual - expected).abs() <= 0.01, "{what}: expected {expected}, got {actual}");
    };
    let frame = |cx: &mut VisualTestContext, expected_width: f32, expected_height: f32| {
        let bounds = cx.debug_bounds("terminal-peek-overlay").expect("peek is drawn");
        let viewport = cx.update(|window, _| window.viewport_size());
        close(f32::from(bounds.size.width), expected_width, "width");
        close(f32::from(bounds.size.height), expected_height, "height");
        close(f32::from(bounds.origin.x), (f32::from(viewport.width) - expected_width) / 2.0, "x");
        close(f32::from(bounds.origin.y), (f32::from(viewport.height) - expected_height) / 2.0, "y");
    };
    let pane_width = |cx: &mut VisualTestContext| view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        f32::from(this.bounds.borrow().get(pane).expect("ask pane is drawn").size.width)
    });
    let report = |cx: &mut VisualTestContext, args: Value| {
        view.update_in(cx, |this, window, cx| this.run_as("terminal.peek.fit", args, false, window, cx));
    };

    frame(cx, 800.0, 640.0);
    // A height-only report keeps the old default width, like old Stereo sends.
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200}));
    frame(cx, 800.0, 236.0);
    close(pane_width(cx), 798.0, "form width without a width report");

    let renderer = view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        this.copies[&format!("{pane}#view")].id
    });
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200, "width":320}));
    frame(cx, 322.0, 236.0);
    close(pane_width(cx), 320.0, "form width");
    assert_eq!(view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        this.copies[&format!("{pane}#view")].id
    }), renderer, "a fit report must not remount the renderer");

    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":250}));
    frame(cx, 322.0, 286.0);
    close(pane_width(cx), 320.0, "height-only report keeps width");

    for invalid in [
        json!({"terminal":terminal, "flowId":"flow-1", "height":100, "width":-1}),
        json!({"terminal":terminal, "flowId":"flow-1", "height":100, "width":0}),
        json!({"terminal":terminal, "flowId":"flow-1", "height":100, "width":"320"}),
        json!({"terminal":terminal, "flowId":"flow-1", "height":-1, "width":400}),
        json!({"terminal":other, "flowId":"flow-1", "height":100, "width":400}),
        json!({"terminal":terminal, "flowId":"flow-2", "height":100, "width":400}),
    ] {
        report(cx, invalid);
        frame(cx, 322.0, 286.0);
        close(pane_width(cx), 320.0, "invalid or stale report leaves width");
    }

    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":100, "width":900}));
    frame(cx, 902.0, 136.0);
    close(pane_width(cx), 900.0, "wider form");

    view.update_in(cx, |this, window, cx| {
        this.close_overlay("terminal-peek", window, cx);
        assert!(this.window_json(window).get("ask_peek_max_form_width").is_none(), "closing removes the cap");
    });
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":300, "width":500}));
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
        assert_eq!(this.window_json(window)["ask_peek_max_form_width"], json!(998.0));
    });
    frame(cx, 902.0, 136.0);
    close(pane_width(cx), 900.0, "reopening restores the accepted width");

    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal}), false, window, cx), json!({"ok":true}));
        assert!(this.window_json(window).get("ask_peek_max_form_width").is_none(), "ordinary peek has no Ask cap");
    });
    frame(cx, 800.0, 640.0);
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("mod.peek", json!({"terminal":terminal, "mod":"stereo-view", "props":{}}), false, window, cx), json!({"ok":true}));
        assert!(this.window_json(window).get("ask_peek_max_form_width").is_none(), "mod peek has no Ask cap");
    });
    frame(cx, 800.0, 640.0);
}

const PEEK_WIDTH_PROBE: &str = r#"
import { View, div } from "gpui-kit";
import { shared, setShared, window } from "herdr";
export default class Probe extends View {
  init(_props, cx) {
    cx.timer.every(100, () => {
      const cap = window()?.ask_peek_max_form_width ?? null;
      if (cap !== shared("probe.ask-cap")) setShared("probe.ask-cap", cap);
    });
  }
  render() { return div().size_full(); }
}
"#;

#[test]
fn ask_peek_width_caps_at_the_viewport_and_reacts_to_zoom() {
    in_own_process("ask_peek_width_cap");
}

#[gpui::test]
fn ask_peek_width_cap(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    use std::time::Duration;
    if !running_alone("ask_peek_width_cap") { return; }

    let (view, cx) = open_window(cx, "stereo-view", PEEK_WIDTH_PROBE, json!({
        "id":"root", "type":"row", "children": [
            {"id":"main", "type":"block", "content":{"tab":"active"}},
            {"id":"probe", "type":"block", "content":{"mod":"stereo-view", "props":{"probe":true}}}
        ]
    }));
    let terminal = "machine/helper";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        assert_eq!(this.run_as("terminal.peek", json!({"terminal":terminal, "view":"ask", "flowId":"flow-1"}), false, window, cx), json!({"ok":true}));
    });
    let report = |cx: &mut VisualTestContext, args: serde_json::Value| {
        view.update_in(cx, |this, window, cx| this.run_as("terminal.peek.fit", args, false, window, cx));
    };
    report(cx, json!({"terminal":terminal, "flowId":"flow-1", "height":200, "width":600}));
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    let tick = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
    };
    let bounds = |cx: &mut VisualTestContext, width: f32, height: f32| {
        let bounds = cx.debug_bounds("terminal-peek-overlay").expect("peek is drawn");
        let viewport = cx.update(|window, _| window.viewport_size());
        let close = |actual: f32, expected: f32, what: &str, tolerance: f32| {
            assert!((actual - expected).abs() <= tolerance, "{what}: expected {expected}, got {actual}");
        };
        close(f32::from(bounds.size.width), width, "width", 0.01);
        // At 1.1 zoom the snapped header can land half a device pixel above 34 DIP.
        close(f32::from(bounds.size.height), height, "height", 0.51);
        close(f32::from(bounds.origin.x), (f32::from(viewport.width) - width) / 2.0, "x", 0.01);
        close(f32::from(bounds.origin.y), (f32::from(viewport.height) - height) / 2.0, "y", 0.51);
        assert!(bounds.origin.x >= px(0.0) && bounds.origin.x + bounds.size.width <= viewport.width, "popup stays in viewport horizontally");
        assert!(bounds.origin.y >= px(0.0) && bounds.origin.y + bounds.size.height <= viewport.height, "popup stays in viewport vertically");
    };
    let pane_width = |cx: &mut VisualTestContext| view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        f32::from(this.bounds.borrow().get(pane).expect("ask pane is drawn").size.width)
    });
    let renderer = view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        this.copies[&format!("{pane}#view")].id
    });
    let cap = |cx: &mut VisualTestContext| {
        tick(cx);
        crate::mods::shared("probe.ask-cap")
    };
    let cap_number = |cx: &mut VisualTestContext| cap(cx).and_then(|v| v.as_f64()).map(|v| v as f32);

    draw(cx);
    bounds(cx, 602.0, 236.0);
    assert!((pane_width(cx) - 600.0).abs() <= 0.01);
    assert!((cap_number(cx).expect("window() carries the form cap") - 998.0).abs() <= 0.01);

    cx.simulate_resize(size(px(350.0), px(800.0)));
    draw(cx);
    bounds(cx, 350.0, 236.0);
    assert!((pane_width(cx) - 348.0).abs() <= 0.01, "narrow form gets viewport less borders");
    assert!((cap_number(cx).expect("cap follows the narrower viewport") - 348.0).abs() <= 0.01);
    assert_eq!(view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        this.copies[&format!("{pane}#view")].id
    }), renderer, "a narrow viewport must not remount the renderer");

    cx.simulate_resize(size(px(1000.0), px(800.0)));
    draw(cx);
    bounds(cx, 602.0, 236.0);
    assert!((pane_width(cx) - 600.0).abs() <= 0.01, "widening restores the natural width");
    assert!((cap_number(cx).expect("cap grows with the viewport") - 998.0).abs() <= 0.01);

    cx.update(|window, cx| view.update(cx, |this, cx| this.run("app.zoom_in", json!({}), window, cx)));
    assert!((crate::settings::zoom() - 1.1).abs() < 1e-5);
    draw(cx);
    bounds(cx, 662.0, 259.0);
    assert!((pane_width(cx) - 660.0).abs() <= 0.01, "zoom scales the natural width");
    let zoomed_cap = cap(cx).and_then(|v| v.as_f64()).expect("zoomed cap is a number") as f32;
    let expected_cap = 998.0_f32 / 1.1_f32;
    assert!((zoomed_cap - expected_cap).abs() <= 0.01, "cap is in design DIP at zoom 1, got {zoomed_cap}");

    cx.simulate_resize(size(px(350.0), px(800.0)));
    draw(cx);
    bounds(cx, 350.0, 259.0);
    assert!((pane_width(cx) - 348.0).abs() <= 0.01);
    let narrow_zoomed_cap = cap(cx).and_then(|v| v.as_f64()).expect("narrow zoomed cap is a number") as f32;
    let expected_narrow_cap = 348.0_f32 / 1.1_f32;
    assert!((narrow_zoomed_cap - expected_narrow_cap).abs() <= 0.01, "zoom and viewport share one cap, got {narrow_zoomed_cap}");
    assert_eq!(view.read_with(cx, |this, _| {
        let pane = &this.peek().unwrap().1.pane;
        this.copies[&format!("{pane}#view")].id
    }), renderer, "zoom and resize must not remount the renderer");

    view.update_in(cx, |this, window, cx| this.close_overlay("terminal-peek", window, cx));
    draw(cx);
    assert_eq!(cap(cx), Some(serde_json::Value::Null), "closing removes the cap from window()");
}

#[test]
fn waiting_peek_review_first_uses_measured_shared_width() {
    in_own_process("waiting_peek_review_first_width");
}

#[gpui::test]
fn waiting_peek_review_first_width(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_review_first_width") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"review", "terminal":terminal, "id":"review-1", "mod":"review", "props":{}, "title":"Review"},
            {"kind":"ask", "terminal":terminal, "flowId":"flow-1", "title":"Q1"}
        ]}));
        crate::mods::set_shared("test.width.flow-1".into(), json!(320));
        crate::mods::set_shared("test.hold".into(), json!(true));
        assert_eq!(this.run_as("mod.peek", json!({
            "terminal":terminal, "mod":"review", "props":{}, "name":"Review", "entry":"review-1"
        }), false, window, cx), json!({"ok":true}));
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"), "no provisional Review frame before the width is known");
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..4 {
            cx.executor().advance_clock(std::time::Duration::from_millis(30));
            cx.run_until_parked();
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    settle(cx);
    view.update(cx, |this, _| {
        assert!(this.copies.contains_key(super::WAITING_PEEK_PROBE_SLOT), "hidden probe copy is mounted");
        let requests = crate::mods::shared("test.requests").unwrap_or_else(|| json!([]));
        let requests = requests.as_array().expect("request list");
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert_eq!(requests[0]["v"], 1);
        assert_eq!(requests[0]["type"], "peek-width");
        assert!(requests[0]["key"].as_str().is_some_and(|key| !key.is_empty()));
        assert_eq!(requests[0]["terminal"], terminal);
        assert_eq!(requests[0]["flowId"], "flow-1");
        assert_eq!(requests[0]["route"], json!({
            "socket":"/tmp/pi-rpc-preview-Abc123/s", "owner":101, "pid":102,
            "session":"saved", "machine":"machine"
        }));
        let probe_width = crate::mods::shared("test.probeWidth").and_then(|v| v.as_f64());
        assert!(probe_width.is_some_and(|w| w > 99_000.0), "hidden probe was actually laid out: {probe_width:?}");
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"), "held measurement must not paint a provisional frame");
    });
    // Delivering the held measurement opens the first visible Review frame at the measured width.
    view.update(cx, |_, _| crate::mods::set_shared("test.hold".into(), json!(false)));
    settle(cx);
    let frame = |cx: &mut VisualTestContext, width: f32, height: f32| {
        let bounds = cx.debug_bounds("terminal-peek-overlay").expect("peek is drawn");
        let viewport = cx.update(|window, _| window.viewport_size());
        let close = |actual: f32, expected: f32, what: &str| {
            assert!((actual - expected).abs() <= 0.01, "{what}: expected {expected}, got {actual}");
        };
        close(f32::from(bounds.size.width), width, "width");
        close(f32::from(bounds.size.height), height, "height");
        close(f32::from(bounds.origin.x), (f32::from(viewport.width) - width) / 2.0, "x");
        close(f32::from(bounds.origin.y), (f32::from(viewport.height) - height) / 2.0, "y");
    };
    frame(cx, 322.0, 640.0);
    let request_count = |_cx: &mut VisualTestContext| {
        crate::mods::shared("test.requests").and_then(|v| v.as_array().map(Vec::len)).unwrap_or(0)
    };
    let before = request_count(cx);
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek", json!({
            "terminal":terminal, "view":"ask", "flowId":"flow-1"
        }), false, window, cx), json!({"ok":true}));
        assert_eq!(this.window_json(window)["ask_peek_shared_width"], json!(320.0));
    });
    settle(cx);
    assert_eq!(request_count(cx), before, "navigation keeps the settled width without another lookup");
    frame(cx, 322.0, 640.0);
    // Height-only fit: a reported width is ignored while shared; height still fits.
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.run_as("terminal.peek.fit", json!({
            "terminal":terminal, "flowId":"flow-1", "height":200, "width":900
        }), false, window, cx), json!({"ok":true}));
    });
    settle(cx);
    frame(cx, 322.0, 236.0);
    view.update_in(cx, |this, window, _| {
        assert_eq!(this.window_json(window)["ask_peek_shared_width"], json!(320.0));
    });
    // Resize below the natural width: the 70% cap takes over and stays centered.
    cx.simulate_resize(size(px(400.0), px(800.0)));
    settle(cx);
    frame(cx, 280.0, 236.0);
    // Fractional display scale: edges remain centered and within the cap.
    cx.simulate_scale_factor_change(1.5);
    settle(cx);
    let bounds = cx.debug_bounds("terminal-peek-overlay").expect("peek is drawn at fractional scale");
    let viewport = cx.update(|window, _| window.viewport_size());
    let width = f32::from(bounds.size.width);
    assert!(width <= 280.0 + 1e-3 && width > 270.0, "capped width stays within 70%: {width}");
    assert!((f32::from(bounds.origin.x) - (f32::from(viewport.width) - width) / 2.0).abs() <= 0.01);
    assert!(bounds.origin.x >= px(0.0) && bounds.origin.x + bounds.size.width <= viewport.width);
}

#[test]
fn waiting_peek_known_cap_settles_with_uncovered_peer() {
    in_own_process("waiting_peek_known_cap");
}

#[gpui::test]
fn waiting_peek_known_cap(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_known_cap") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    let tui = "machine/tui";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.live.insert(tui.into(), json!({"address":tui, "state":"live", "pid":201, "labels":{}}));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"review", "terminal":terminal, "id":"review-1", "mod":"review", "props":{}, "title":"Review"},
            {"kind":"ask", "terminal":terminal, "flowId":"flow-1", "title":"Q1"},
            {"kind":"ask", "terminal":tui, "flowId":"flow-tui", "title":"TUI question"}
        ]}));
        crate::mods::set_shared("test.width.flow-1".into(), json!(900));
        assert_eq!(this.run_as("mod.peek", json!({
            "terminal":terminal, "mod":"review", "props":{}, "name":"Review", "entry":"review-1"
        }), false, window, cx), json!({"ok":true}));
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..5 {
            cx.executor().advance_clock(std::time::Duration::from_millis(30));
            cx.run_until_parked();
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    settle(cx);
    let bounds = cx.debug_bounds("terminal-peek-overlay").expect("known cap opens Review without waiting for the uncovered TUI peer");
    assert!((f32::from(bounds.size.width) - 700.0).abs() <= 0.01);
    assert!((f32::from(bounds.origin.x) - 150.0).abs() <= 0.01);
    assert!((f32::from(bounds.size.height) - 640.0).abs() <= 0.01);
    view.update(cx, |this, _| {
        let requests = crate::mods::shared("test.requests").unwrap_or_else(|| json!([]));
        let requests = requests.as_array().expect("request list");
        assert_eq!(requests.len(), 1, "only the validated GUI v2 flow is requested: {requests:?}");
        assert_eq!(requests[0]["flowId"], "flow-1");
        assert!(this.waiting_peek.as_ref().is_some_and(|state| state.open));
    });
    // Fractional scale keeps the 70% outer cap, centered.
    cx.simulate_scale_factor_change(1.5);
    settle(cx);
    let bounds = cx.debug_bounds("terminal-peek-overlay").expect("capped Review at fractional scale");
    let viewport = cx.update(|window, _| window.viewport_size());
    let width = f32::from(bounds.size.width);
    assert!(width <= 700.0 + 1e-3 && width > 690.0, "outer width stays at the 70% cap: {width}");
    assert!((f32::from(bounds.origin.x) - (f32::from(viewport.width) - width) / 2.0).abs() <= 0.01);
}

#[test]
fn waiting_peek_review_only_and_authoritative_empty() {
    in_own_process("waiting_peek_review_only_empty");
}

#[gpui::test]
fn waiting_peek_review_only_empty(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_review_only_empty") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"review", "terminal":terminal, "id":"review-1", "mod":"review", "props":{}, "title":"Review"}
        ]}));
        assert_eq!(this.run_as("mod.peek", json!({
            "terminal":terminal, "mod":"review", "props":{}, "name":"Review", "entry":"review-1"
        }), false, window, cx), json!({"ok":true}));
    });
    let settle = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    settle(cx);
    let bounds = cx.debug_bounds("terminal-peek-overlay").expect("Review-only opens immediately at the clamped default");
    assert!((f32::from(bounds.size.width) - 700.0).abs() <= 0.01);
    assert!((f32::from(bounds.origin.x) - 150.0).abs() <= 0.01);
    view.update(cx, |this, _| {
        assert!(crate::mods::shared("test.requests").is_none(), "Review-only makes no passive lookup");
        assert!(!this.copies.contains_key(super::WAITING_PEEK_PROBE_SLOT));
    });
    // Authoritative empty deck closes the waiting peek.
    view.update(cx, |_, _| {
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[]}));
    });
    settle(cx);
    view.update(cx, |this, _| {
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"), "authoritative empty deck closes the peek");
        assert!(this.waiting_peek.is_none());
    });
}

#[test]
fn waiting_peek_unavailable_fallback_is_review_only_and_not_pending() {
    in_own_process("waiting_peek_unavailable_fallback");
}

#[gpui::test]
fn waiting_peek_unavailable_fallback(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_unavailable_fallback") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"review", "terminal":terminal, "id":"review-1", "mod":"review", "props":{}, "title":"Review"},
            {"kind":"ask", "terminal":terminal, "flowId":"flow-1", "title":"Q1"}
        ]}));
        crate::mods::set_shared("test.mode.flow-1".into(), json!("pending"));
        assert_eq!(this.run_as("mod.peek", json!({
            "terminal":terminal, "mod":"review", "props":{}, "name":"Review", "entry":"review-1"
        }), false, window, cx), json!({"ok":true}));
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..5 {
            cx.executor().advance_clock(std::time::Duration::from_millis(30));
            cx.run_until_parked();
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    settle(cx);
    view.update(cx, |this, _| {
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"), "pending must not open a provisional Review");
        let requests = crate::mods::shared("test.requests").unwrap_or_else(|| json!([]));
        assert_eq!(requests.as_array().map(Vec::len), Some(1));
    });
    let first_key = view.read_with(cx, |_, _| {
        crate::mods::shared("test.requests").unwrap()[0]["key"].as_str().unwrap().to_owned()
    });
    // Authoritative unavailable on a new deck generation opens Review at 70%.
    view.update(cx, |_, _| {
        crate::mods::set_shared("test.hold".into(), json!(true));
        crate::mods::set_shared("test.mode.flow-1".into(), json!("unavailable"));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"review", "terminal":terminal, "id":"review-1", "mod":"review", "props":{}, "title":"Review"},
            {"kind":"ask", "terminal":terminal, "flowId":"flow-1", "title":"Q1"},
            {"kind":"review", "terminal":terminal, "id":"review-2", "mod":"review", "props":{}, "title":"Review 2"}
        ]}));
    });
    settle(cx);
    view.update(cx, |this, _| {
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"), "held unavailable result must not guess");
        let requests = crate::mods::shared("test.requests").unwrap_or_else(|| json!([]));
        let requests = requests.as_array().expect("request list");
        assert_eq!(requests.len(), 2, "new deck generation requests a fresh key: {requests:?}");
        assert_ne!(requests[1]["key"].as_str().unwrap(), first_key);
        let cancels = crate::mods::shared("test.cancels").unwrap_or_else(|| json!([]));
        assert!(cancels.as_array().is_some_and(|c| c.iter().any(|key| key == first_key.as_str())), "old deck key is cancelled: {cancels}");
    });
    view.update(cx, |_, _| crate::mods::set_shared("test.hold".into(), json!(false)));
    settle(cx);
    let bounds = cx.debug_bounds("terminal-peek-overlay").expect("authoritative unavailable opens Review at the cap");
    assert!((f32::from(bounds.size.width) - 700.0).abs() <= 0.01);
    assert!((f32::from(bounds.origin.x) - 150.0).abs() <= 0.01);
}

#[test]
fn waiting_peek_healthy_tui_is_uncovered_without_inventing_width() {
    in_own_process("waiting_peek_tui_uncovered");
}

#[gpui::test]
fn waiting_peek_tui_uncovered(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_tui_uncovered") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    let tui = "machine/tui";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.live.insert(tui.into(), json!({"address":tui, "state":"live", "pid":201, "labels":{}}));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"review", "terminal":terminal, "id":"review-1", "mod":"review", "props":{}, "title":"Review"},
            {"kind":"ask", "terminal":tui, "flowId":"flow-tui", "title":"TUI question"}
        ]}));
        assert_eq!(this.run_as("mod.peek", json!({
            "terminal":terminal, "mod":"review", "props":{}, "name":"Review", "entry":"review-1"
        }), false, window, cx), json!({"ok":true}));
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..5 {
            cx.executor().advance_clock(std::time::Duration::from_millis(30));
            cx.run_until_parked();
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    settle(cx);
    view.update(cx, |this, _| {
        assert!(this.overlays.iter().all(|o| o.id != "terminal-peek"), "uncovered TUI does not open a guessed or fallback frame");
        assert!(crate::mods::shared("test.requests").is_none(), "no GUI route means no passive request");
        assert!(!this.copies.contains_key(super::WAITING_PEEK_PROBE_SLOT));
        assert!(this.waiting_peek.as_ref().is_some_and(|state| !state.open && state.questions.len() == 1));
    });
}

#[test]
fn waiting_peek_targeted_question_opens_with_unresolved_measurements() {
    in_own_process("waiting_peek_targeted_question_unresolved");
}

#[gpui::test]
fn waiting_peek_targeted_question_unresolved(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_targeted_question_unresolved") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    let sibling = "machine/sibling";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.live.insert(sibling.into(), parked_rpc_terminal(sibling));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"ask", "terminal":terminal, "flowId":"flow-target", "title":"Target"},
            {"kind":"ask", "terminal":sibling, "flowId":"flow-sibling", "title":"Sibling"}
        ]}));
        crate::mods::set_shared("test.hold.flow-target".into(), json!(true));
        crate::mods::set_shared("test.hold.flow-sibling".into(), json!(true));
        crate::mods::set_shared("test.width.flow-target".into(), json!(320));
        crate::mods::set_shared("test.width.flow-sibling".into(), json!(380));
        assert_eq!(this.run_as("terminal.peek", json!({
            "terminal":terminal, "view":"ask", "flowId":"flow-target"
        }), false, window, cx), json!({"ok":true}));
        assert!(this.waiting_peek.as_ref().is_some_and(|state| state.open), "targeted question opens while both measurements are pending");
        assert_eq!(peek_header_props(this), json!({"terminal":terminal, "flowId":"flow-target", "overlay":"terminal-peek"}));
        let pane = this.peek().unwrap().1.pane.clone();
        let props = &this.copies[&format!("{pane}#view")].inst.props;
        assert_eq!(props["terminal"], terminal);
        assert_eq!(props["flowId"], "flow-target");
        assert_eq!(props["peekView"], "ask");
        assert_eq!(props["rpcReadOnly"], true);
        assert!(this.window_json(window).get("ask_peek_shared_width").is_none(), "no passive width yet");
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..4 {
            cx.executor().advance_clock(std::time::Duration::from_millis(30));
            cx.run_until_parked();
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    let frame = |cx: &mut VisualTestContext, width: f32, height: f32| {
        let bounds = cx.debug_bounds("terminal-peek-overlay").expect("peek is drawn");
        let viewport = cx.update(|window, _| window.viewport_size());
        let close = |actual: f32, expected: f32, what: &str| {
            assert!((actual - expected).abs() <= 0.01, "{what}: expected {expected}, got {actual}");
        };
        close(f32::from(bounds.size.width), width, "width");
        close(f32::from(bounds.size.height), height, "height");
        close(f32::from(bounds.origin.x), (f32::from(viewport.width) - width) / 2.0, "x");
        close(f32::from(bounds.origin.y), (f32::from(viewport.height) - height) / 2.0, "y");
    };
    let report = |cx: &mut VisualTestContext, args: serde_json::Value| {
        view.update_in(cx, |this, window, cx| this.run_as("terminal.peek.fit", args, false, window, cx));
    };
    settle(cx);
    frame(cx, 800.0, 640.0);
    report(cx, json!({"terminal":terminal, "flowId":"flow-target", "height":200, "width":420}));
    settle(cx);
    frame(cx, 422.0, 236.0);
    view.update_in(cx, |this, window, _| {
        assert!(this.window_json(window).get("ask_peek_shared_width").is_none(), "natural Ask fit stays active while the shared deck is pending");
        let pane = &this.peek().unwrap().1.pane;
        let width = f32::from(this.bounds.borrow().get(pane).expect("ask pane is drawn").size.width);
        assert!((width - 420.0).abs() <= 0.01, "form keeps natural reported width: {width}");
    });
    // A measured sibling alone must not cap the larger target while its own
    // width is still pending.
    view.update(cx, |_, _| crate::mods::set_shared("test.hold.flow-sibling".into(), json!(false)));
    settle(cx);
    frame(cx, 422.0, 236.0);
    view.update_in(cx, |this, window, _| {
        assert!(this.window_json(window).get("ask_peek_shared_width").is_none(), "partial sibling measurement is not the shared width");
        assert!(this.peek().is_some_and(|(_, peek)| peek.ask_flow.as_deref() == Some("flow-target")));
    });
    view.update(cx, |_, _| crate::mods::set_shared("test.hold.flow-target".into(), json!(false)));
    settle(cx);
    frame(cx, 382.0, 236.0);
    view.update_in(cx, |this, window, _| {
        assert_eq!(this.window_json(window)["ask_peek_shared_width"], json!(380.0));
        assert!(this.waiting_peek.as_ref().is_some_and(|state| state.open), "pending sibling does not block the open question");
        assert_eq!(peek_header_props(this), json!({"terminal":terminal, "flowId":"flow-target", "overlay":"terminal-peek"}));
        assert!(this.peek().is_some_and(|(_, peek)| peek.ask_flow.as_deref() == Some("flow-target")));
        let requests = crate::mods::shared("test.requests").unwrap_or_else(|| json!([]));
        let requests = requests.as_array().expect("request list");
        assert!(requests.iter().any(|req| req["terminal"] == terminal && req["flowId"] == "flow-target"));
        assert!(requests.iter().any(|req| req["terminal"] == sibling && req["flowId"] == "flow-sibling"));
    });
}

#[test]
fn waiting_peek_stale_target_shows_unavailable_notice() {
    in_own_process("waiting_peek_stale_target_notice");
}

#[gpui::test]
fn waiting_peek_stale_target_notice(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size, VisualTestContext};
    use serde_json::json;
    if !running_alone("waiting_peek_stale_target_notice") { return; }
    install_waiting_stereo_mod();
    let (view, cx) = open_window(cx, "review", WAITING_STEREO, json!({
        "id":"context", "type":"block", "content":{"tab":"active"}
    }));
    let terminal = "machine/helper";
    let sibling = "machine/sibling";
    cx.simulate_resize(size(px(1000.0), px(800.0)));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "under", terminal));
        this.documents.entry(String::new()).or_default().available = true;
        this.live.insert(terminal.into(), parked_rpc_terminal(terminal));
        this.live.insert(sibling.into(), parked_rpc_terminal(sibling));
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
            {"kind":"ask", "terminal":terminal, "flowId":"flow-target", "title":"Target"}
        ]}));
        crate::mods::set_shared("test.hold.flow-target".into(), json!(true));
        assert_eq!(this.run_as("terminal.peek", json!({
            "terminal":terminal, "view":"ask", "flowId":"flow-target"
        }), false, window, cx), json!({"ok":true}));
        assert!(this.peek().is_some(), "targeted question opens before the deck changes");
    });
    let settle = |cx: &mut VisualTestContext| {
        for _ in 0..4 {
            cx.executor().advance_clock(std::time::Duration::from_millis(30));
            cx.run_until_parked();
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    cx.run_until_parked();
    settle(cx);
    view.update(cx, |_, _| crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[
        {"kind":"ask", "terminal":sibling, "flowId":"flow-sibling", "title":"Sibling"}
    ]})));
    // A shared-state write or rebuilt frame refreshes the waiting deck.
    view.update_in(cx, |this, window, cx| this.update_waiting_peek(window, cx));
    settle(cx);
    view.update(cx, |this, _| {
        assert!(this.peek().is_none(), "answered target question closes");
        assert!(this.waiting_peek.is_none(), "waiting peek state is cleared");
        assert!(this.overlays.iter().all(|o| {
            this.copies[&o.slot].inst.props["title"] != "Question unavailable"
        }), "normal completion does not report a lost GUI connection");
    });
    view.update_in(cx, |this, window, cx| {
        crate::mods::set_shared("project-spaces.waiting-forms".into(), json!({"version":1, "forms":[]}));
        let reply = this.run_as("terminal.peek", json!({
            "terminal":terminal, "view":"ask", "flowId":"flow-target"
        }), false, window, cx);
        assert_eq!(reply, json!({"ok":true}));
        assert!(this.peek().is_none(), "stale target does not fall into a plain peek");
        let notice = &this.copies[&this.overlays.last().unwrap().slot].inst.props;
        assert_eq!(notice["title"], "Question unavailable");
        assert_eq!(notice["body"], "This question is no longer waiting for an answer.");
    });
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
        assert!(this.copies[&format!("{pane}#view")].error.is_some(), "the transactional reload must fail");
        assert!(this.render_rpc_recovery(&pane, cx).is_some(), "the failed reload must explain recovery");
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
            bounds.origin.x + bounds.size.width * 0.5,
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
    let default = view.update(cx, |this, _| this.person.default_pane_view);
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
                assert_eq!(this.person.default_pane_view, default);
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
        // An unlabeled terminal follows the default; an explicit label wins.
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
        assert_eq!(this.pane_view_mode("b"), default.unwrap_or_default().as_str());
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
        assert_eq!(this.person.default_pane_view, default);
        let gui = this
            .pane_view_options("b", cx)
            .into_iter()
            .find(|v| v["id"] == "gui")
            .unwrap();
        assert_eq!(gui["available"], false);
        assert!(gui["reason"].is_string());
        assert!(!this.visible().1.iter().any(|(slot, _)| slot == "b#view"));
    });
}

#[test]
fn headless_rpc_refuses_a_terminal_or_legacy_view() {
    in_own_process("headless_rpc_view_refusal");
}

#[gpui::test]
fn headless_rpc_view_refusal(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("headless_rpc_view_refusal") {
        return;
    }
    let (view, cx) = open_window(cx, "pane-probe", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        let record = json!({"address":"t1", "state":"live", "keep":true, "pid":17, "labels":{
            "herdr.rpc.headless":"true", "herdr.view":"gui-v2",
            "herdr.pi":json!({"version":1,"pid":18,"session":"chat","rpcOwner":17}).to_string(),
            "herdr.rpc":json!({"version":1,"pid":18,"owner":17,"session":"chat",
                "socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string()
        }});
        this.live.insert("t1".into(), record);
        for (requested, expected) in [("tui", "tui"), ("gui", "gui"), ("toggle", "tui")] {
            let result = this.run_as("pane.view", json!({"pane":"pane", "view":requested}), false, window, cx);
            assert_eq!(result["outcome"], "refused", "{result}");
            assert_eq!(result["code"], "headless-rpc", "{result}");
            assert_eq!(result["view"], expected, "{result}");
            assert!(result["reason"].as_str().is_some_and(|s| s.contains("cannot yet switch")), "{result}");
            assert!(!this.pane_view_attempts.contains_key("pane"));
        }
        // A missing route during start or recovery must not let a switch through either.
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc"] = json!("");
        let result = this.run_as("pane.view", json!({"pane":"pane", "view":"tui", "recover":true}), false, window, cx);
        assert_eq!(result["code"], "headless-rpc", "{result}");
        assert!(!this.rpc_recovery.contains_key("pane"));

        // The headless tool restriction alone also marks legacy TUI fallbacks.
        this.live.get_mut("t1").unwrap()["labels"].as_object_mut().unwrap().remove("herdr.rpc.headless");
        let result = this.run_as("pane.view", json!({"pane":"pane", "view":"tui"}), false, window, cx);
        assert_ne!(result["code"], "headless-rpc", "{result}");
    });
}

#[test]
fn targeted_legacy_views_leave_other_panes_and_settings_unchanged() {
    in_own_process("targeted_pane_settings");
}

#[gpui::test]
fn targeted_pane_settings(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("targeted_pane_settings") {
        return;
    }
    let (labels, received) = std::sync::mpsc::channel();
    let core = crate::hc::test_rpc(move |request| {
        if request["method"] == "terminal.label" && request["params"]["labels"]["herdr.view"].is_string() {
            let _ = labels.send(request["params"].clone());
        }
        Ok(json!({}))
    });
    let (view, cx) = open_window_on(cx, core,
        "pane-probe", "export default () => null;",
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    let path = crate::settings::path();
    let before = b"{\n  \"default_pane_view\": \"tui\",\n  \"zoom\": 1,\n  \"font_size\": 9,\n  \"ui_font_size_unit\": \"pt\"\n}\n";
    std::fs::write(&path, before).unwrap();
    view.update_in(cx, |this, window, cx| {
        this.reload_config(window, cx);
        assert_eq!(std::fs::read(&path).unwrap().as_slice(), before, "the baseline must not need a settings migration");
        this.model = crate::model::Model::default();
        let mut tab = super::Tab::new("tab", "", "sleeping", "t1");
        tab.root.split("sleeping", super::Axis::Row, crate::model::pane("other", "t2"), "split".into());
        this.model.add_space("local", "local", "/", tab);
        this.live.insert("t1".into(), json!({"address":"t1", "state":"asleep", "keep":true}));
        this.live.insert("t2".into(), json!({"address":"t2", "state":"live"}));
        for mode in ["tui", "gui"] {
            let result = this.run_as("pane.view", json!({"pane":"sleeping","view":mode}), false, window, cx);
            assert!(result.get("error").is_none(), "{result}");
            assert_eq!(this.pane_view_choice("sleeping"), mode);
            assert_eq!(this.pane_view_choice("other"), "tui");
            let after = std::fs::read_to_string(&path).unwrap();
            assert_eq!(after.as_bytes(), before, "targeted {mode} rewrote settings.json: {after}");
        }
    });
    cx.run_until_parked();
    let written: Vec<_> = received.try_iter().map(|params| json!([params["terminal"], params["labels"]["herdr.view"]])).collect();
    assert_eq!(written, [json!(["t1", "tui"]), json!(["t1", "gui"])]);
}

#[test]
fn gui_v2_projection_agrees_with_the_command_for_refused_panes() {
    in_own_process("gui_v2_pane_admission");
}

#[gpui::test]
fn gui_v2_pane_admission(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("gui_v2_pane_admission") {
        return;
    }
    let no_op = r#"import { View, div } from "gpui-kit";
export default class Noop extends View { render() { return div(); } }
"#;
    let (view, cx) = open_window(
        cx,
        "stereo-view",
        no_op,
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}),
    );
    view.update_in(cx, |this, window, cx| {
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("local-tab", "", "local-pane", "t1"));
        this.model.add_space("peer", "peer", "/", super::Tab::new("peer-tab", "", "peer-pane", "peer/t1"));
        let mut pi = json!({"version":1, "session":"chat", "pid":17, "rpcCapable":1, "rpcSaved":true});
        let record = |address: &str, pi: &serde_json::Value| json!({
            "address": address, "state":"live", "pid":17, "foreground":{"pid":pi["pid"]}, "keep":true,
            "status":"idle", "labels":{"herdr.pi":pi.to_string(), "herdr.stereo.switch":json!({"pid":17,"contract":1}).to_string()}
        });
        let gui_v2 = |this: &super::AppWindow, pane: &str, cx: &gpui::App| this.pane_view_options(pane, cx).into_iter()
            .find(|option| option["id"] == "gui-v2").expect("GUI v2 option for a Pi pane");
        let refused = |this: &mut super::AppWindow, pane: &str, code: &str, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
            let option = gui_v2(this, pane, cx);
            let result = this.run_as("pane.view", json!({"view":"gui-v2", "pane":pane}), false, window, cx);
            assert_eq!(option["available"], false, "{option}");
            assert_eq!(result["outcome"], "refused", "{result}");
            assert_eq!(result["code"], code, "{result}");
            assert_eq!(option["reason"], result["reason"], "{option}, {result}");
            result["reason"].as_str().expect("refusal reason").to_owned()
        };

        this.live.insert("t1".into(), record("t1", &pi));
        let incompatible = refused(this, "local-pane", "unavailable", window, cx);
        assert!(incompatible.contains("Stereo View") && incompatible.contains("Update"), "{incompatible}");
        std::fs::write(
            crate::mods::app_dir().join("mods/stereo-view/mod.json"),
            r#"{"place":"none","rpc_return_result":true,"rpc_return_result_version":2,"rpc_probe":1}"#,
        )
        .unwrap();
        this.sync_folders(window, cx);
        let marked_noop = refused(this, "local-pane", "unavailable", window, cx);
        let copy = &this.copies[super::rpc_recovery::PROBE_SLOT];
        assert!(copy.root.is_some() && copy.error.is_none(), "the marked no-op must be loadable");
        assert!(marked_noop.contains("Stereo View"), "{marked_noop}");
        assert_eq!(this.pane_view_mode("local-pane"), "tui");

        this.live.insert("t2".into(), record("t2", &pi));
        this.swapped.insert("local-pane".into(), "t2".into());
        refused(this, "local-pane", "wrong-pane", window, cx);
        this.swapped.remove("local-pane");

        let switching = "Starting this Pi in GUI v2…";
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.transition"] = json!(switching);
        assert_eq!(refused(this, "local-pane", "switching", window, cx), switching);
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.transition"] = json!("");
        this.view_writes_in_flight.insert("t1".into());
        refused(this, "local-pane", "switching", window, cx);
        this.view_writes_in_flight.clear();

        this.live.insert("peer/t1".into(), record("peer/t1", &pi));
        let peer = refused(this, "peer-pane", "unavailable", window, cx);
        assert_eq!(peer, marked_noop);

        pi["pid"] = json!(18);
        // This is the exact shell-hosted report from released App 383f91f5.
        pi["rpcRefusal"] = json!("GUI v2 needs a direct Pi pane. This sidebar chat keeps a shell open around Pi.");
        this.live.insert("t1".into(), record("t1", &pi));
        let migration = refused(this, "local-pane", "unavailable", window, cx);
        assert!(migration.contains("Previous sessions"), "{migration}");
        assert!(migration.contains("save") && migration.contains("quit"), "{migration}");

        pi["rpcRefusal"] = json!(migration);
        this.live.insert("peer/t1".into(), record("peer/t1", &pi));
        assert_eq!(refused(this, "peer-pane", "unavailable", window, cx), migration);

        pi["pid"] = json!(17);
        pi.as_object_mut().unwrap().remove("rpcRefusal");
        this.live.insert("t1".into(), record("t1", &pi));
        this.live.insert("peer/t1".into(), record("peer/t1", &pi));
    });

    let folder = crate::mods::app_dir().join("mods/stereo-view");
    let source = folder.join("main.js");
    let reload = |cx: &mut gpui::VisualTestContext, script| {
        std::fs::write(&source, script).unwrap();
        save_notified(&view, vec!["mods/stereo-view/main.js".into()], cx);
        cx.run_until_parked();
    };
    let acknowledge = r#"import { View, div } from "gpui-kit";
import { props, run } from "herdr";
export default class Probe extends View {
  init(_, cx) {
    if (props().rpcProbe) cx.spawn(async () => { run("pane.view_result", {outcome:"ready", connected:true}); });
  }
  render() { return div(); }
}
"#;
    reload(cx, acknowledge);
    let probe_slot = super::rpc_recovery::PROBE_SLOT;
    let (copy, generation) = view.update(cx, |this, cx| {
        for pane in ["local-pane", "peer-pane"] {
            assert!(this.pane_view_options(pane, cx).into_iter()
                .any(|option| option["id"] == "gui-v2" && option["available"] == true));
        }
        let probe = &this.copies[probe_slot];
        assert!(!this.visible().1.iter().any(|(slot, _)| slot == probe_slot));
        let script = probe.root.as_ref().unwrap().read(cx).script_view().unwrap();
        (probe.id, script.read(cx).application_generation_id().unwrap())
    });

    view.update_in(cx, |this, window, cx| {
        let expected = "Reload Pi to update GUI v2: run /reload in the terminal.";
        for label in [None, Some("invalid"), Some(r#"{"pid":18,"contract":1}"#), Some(r#"{"pid":17,"contract":2}"#)] {
            let labels = this.live.get_mut("t1").unwrap()["labels"].as_object_mut().unwrap();
            if let Some(value) = label { labels.insert("herdr.stereo.switch".into(), json!(value)); }
            else { labels.remove("herdr.stereo.switch"); } // An old Core has no such label.
            let option = this.pane_view_options("local-pane", cx).into_iter().find(|item| item["id"] == "gui-v2").unwrap();
            assert_eq!(option["available"], false);
            assert_eq!(option["reason"], expected);
            for (command, args) in [("pane.view", json!({"pane":"local-pane","view":"gui-v2"})),
                ("pane.view:toggle", json!({"pane":"local-pane"}))] {
                let result = this.run_as(command, args, false, window, cx);
                assert_eq!(result["outcome"], "refused");
                assert_eq!(result["code"], "stereo-reload");
                assert_eq!(result["reason"], expected);
                assert_eq!(this.pane_view_mode("local-pane"), "tui");
            }
        }
        this.live.get_mut("t1").unwrap()["labels"]["herdr.stereo.switch"] = json!(r#"{"pid":17,"contract":1}"#);
        assert!(this.pane_view_options("local-pane", cx).into_iter().any(|item| item["id"] == "gui-v2" && item["available"] == true));
    });

    // A replacement may carry exactly the same manifest without answering.
    // The vanished incarnation must not leave the control enabled.
    reload(cx, no_op);
    view.update_in(cx, |this, window, cx| {
        let probe = &this.copies[probe_slot];
        assert!(probe.error.is_none(), "{:?}", probe.error);
        let script = probe.root.as_ref().unwrap().read(cx).script_view().unwrap();
        assert_ne!(script.read(cx).application_generation_id(), Some(generation));
        this.run_from_copy(copy, Some(generation), "pane.view_result",
            json!({"outcome":"ready", "connected":true}), window, cx);
        let option = this.pane_view_options("local-pane", cx).into_iter()
            .find(|option| option["id"] == "gui-v2").unwrap();
        assert_eq!(option["available"], false, "{option}");
        assert_eq!(this.pane_view_mode("local-pane"), "tui");
    });
}

#[test]
fn pane_view_toggle_uses_gui_v2_without_changing_the_legacy_default() {
    in_own_process("pane_view_toggle_modes");
}

#[gpui::test]
fn pane_view_toggle_modes(cx: &mut gpui::TestAppContext) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde_json::json;
    if !running_alone("pane_view_toggle_modes") {
        return;
    }
    let (exec, calls) = std::sync::mpsc::channel();
    let diagnostic_reply = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let helper_diagnostic = diagnostic_reply.clone();
    let core = crate::hc::test_rpc(move |request| match request["method"].as_str() {
        Some("machine.exec") if request["params"]["argv"][1] == "--input-type=commonjs" => {
            let receipt = json!({"state":"ready", "path":"/fixture/extension", "revision":"a".repeat(64),
                "request":"/fixture/current/request.mjs"});
            Ok(json!({"code":0, "stdout":STANDARD.encode(format!("herdr-pi-install:{receipt}\n"))}))
        }
        Some("machine.exec") => {
            let _ = exec.send(request["params"].clone());
            let response = if helper_diagnostic.load(std::sync::atomic::Ordering::SeqCst) {
                json!({"outcome":"unknown", "stage":"handoff", "reasonCode":"internal",
                    "handoffStage":"fence-commit", "untrusted":"secret-fixture"})
            } else {
                json!({"outcome":"switching"})
            };
            Ok(json!({"code":0, "stdout":STANDARD.encode(response.to_string())}))
        }
        _ => Ok(json!({})),
    });
    crate::pi_install::ensure(&core, None).unwrap();
    let probe = r#"import { View, div } from 'gpui-kit';
import { nextCommand, props, run, setShared } from 'herdr';
export default class Probe extends View {
  init(_, cx) {
    if (props().rpcProbe) {
      cx.spawn(async () => { run("pane.view_result", {outcome:"ready", connected:true}); });
      return;
    }
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command?.startsWith('rpc-return:')) setShared('pane-view.return', command);
      }
    });
  }
  render() { return div().size_full(); }
}
"#;
    let (view, cx) = open_window_on(cx, core, "stereo-view", probe,
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    let manifest = crate::mods::app_dir().join("mods/stereo-view/mod.json");
    std::fs::write(&manifest, r#"{"place":"none","rpc_return_result":true,"rpc_return_result_version":2,"rpc_probe":1}"#).unwrap();
    let mut pi = json!({"version":1, "pid":17, "session":"chat", "inspect":1, "rpcCapable":1, "rpcSaved":true,
        "node":"node", "request":"request.mjs", "hc":"hc", "socket":"/test/socket", "token":"test-token"});
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "status":"idle", "labels":{"herdr.pi":pi.to_string(), "herdr.stereo.switch":json!({"pid":17,"contract":1}).to_string(), "herdr.view":"tui"}}));
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        assert!(this.rpc_probe_ready(cx));
        let default = this.person.default_pane_view;
        let result = this.run_as("pane.view:toggle", json!({}), false, window, cx);
        assert_eq!(result["outcome"], "switching", "{result}");
        assert!(result["attemptId"].is_string());
        let again = this.run_as("pane.view:toggle", json!({}), false, window, cx);
        assert_eq!(again["outcome"], "queued", "{again}");
        assert_eq!(again["view"], "tui", "{again}");
        assert_eq!(this.person.default_pane_view, default);
        assert!(!this.written_views.contains_key("t1"));
    });
    cx.run_until_parked();
    let request = calls.try_recv().expect("toggle requests the GUI v2 handoff");
    assert!(request["on"].is_null());
    assert_eq!(request["argv"][1], "/fixture/current/request.mjs");
    assert_eq!(request["argv"][2], "t1");
    let input = STANDARD.decode(request["input"].as_str().unwrap()).unwrap();
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&input).unwrap(),
        json!({"action":"pane-rpc", "resultVersion":3}));

    pi["pid"] = json!(18);
    pi["rpcOwner"] = json!(17);
    view.update_in(cx, |this, window, cx| {
        let record = this.live.get_mut("t1").unwrap();
        record["labels"]["herdr.pi"] = json!(pi.to_string());
        record["labels"]["herdr.rpc"] = json!(json!({"version":1, "owner":17, "pid":18, "session":"chat",
            "socket":"/tmp/pi-rpc-preview-abc123/s"}).to_string());
        this.sync(window, cx);
        assert_eq!(this.pane_view_mode("pane"), "gui-v2");
        this.observe_view_attempts(window, cx);
        assert!(!this.pane_view_attempts.contains_key("pane"), "the old renderer cannot confirm GUI v2");
    });
    cx.run_until_parked();
    // Replaying a person request to an already-mounted legacy renderer cannot
    // confirm the destination synchronously and must not report a failure.
    let count = view.update_in(cx, |this, window, cx| {
        let parent = this.begin_view_attempt("pane", "t1", "tui", super::pane_view_attempt::Correlation {
            exact: false, followup_id: None, person: false,
        }, window, cx).unwrap();
        this.reply.take();
        let queued = this.run_as("pane.view", json!({"pane":"pane", "view":"gui-v2"}), true, window, cx);
        assert_eq!(queued["outcome"], "queued");
        let count = this.overlays.len();
        this.finish_view_attempt("pane", &parent, "refused", Some("busy"), window, cx);
        count
    });
    cx.run_until_parked();
    view.update_in(cx, |this, _, _| {
        assert_eq!(this.overlays.len(), count + 1);
        let notice = &this.copies[&this.overlays.last().unwrap().slot].inst.props;
        assert_eq!(notice["title"], "pane.view unconfirmed");
        assert_eq!(notice["body"], "This Stereo View cannot confirm that GUI v2 mounted. Check the pane before retrying.");
    });

    view.update_in(cx, |this, window, cx| {
        let result = this.run_as("pane.view:toggle", json!({}), false, window, cx);
        assert_eq!(result["outcome"], "switching", "{result}");
    });
    cx.run_until_parked();
    assert!(crate::mods::shared("pane-view.return")
        .as_ref().and_then(serde_json::Value::as_str)
        .is_some_and(|command| command.starts_with("rpc-return:tui:")));

    let (legacy_reply, legacy_result) = std::sync::mpsc::channel();
    view.update_in(cx, |this, window, cx| {
        pi["pid"] = json!(17);
        pi.as_object_mut().unwrap().remove("rpcOwner");
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "labels":{"herdr.pi":pi.to_string(), "herdr.view":"tui"}}));
        this.observe_view_attempts(window, cx);
        assert!(!this.pane_view_attempts.contains_key("pane"), "the TUI destination finishes the switch");

        let gui_option = this.pane_view_options("pane", cx).into_iter()
            .find(|option| option["id"] == "gui-v2").unwrap();
        assert_eq!(gui_option["available"], true, "the GUI v2 control must remain selectable after a return: {gui_option}");
        // A capability published just after the return must not cause a false reload refusal.
        let result = this.run_as("pane.view", json!({"pane":"pane", "view":"gui-v2"}), false, window, cx);
        assert_eq!(result["outcome"], "switching", "{result}");
        this.reply_to_pane_view(result, legacy_reply);
        assert_eq!(this.pending_pane_view("pane"), Some("gui-v2"));
        assert!(calls.try_recv().is_err(), "do not contact Pi until its capability is published");
        this.live.get_mut("t1").unwrap()["labels"]["herdr.stereo.switch"] = json!(r#"{"pid":18,"contract":1}"#);
        this.observe_view_attempts(window, cx);
        assert_eq!(this.pending_pane_view("pane"), Some("gui-v2"));
        assert!(calls.try_recv().is_err(), "a capability from another PID must not start a handoff");
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.live.get_mut("t1").unwrap()["labels"]["herdr.stereo.switch"] = json!(r#"{"pid":17,"contract":1}"#);
        this.observe_view_attempts(window, cx);
    });
    cx.run_until_parked();
    calls.try_recv().expect("the matching capability starts the handoff");
    cx.executor().advance_clock(super::pane_view_attempt::TIMEOUT - std::time::Duration::from_millis(500));
    cx.run_until_parked();
    view.update(cx, |this, _| {
        assert_eq!(this.pending_pane_view("pane"), Some("gui-v2"), "legacy timeout starts at dispatch, not while waiting for capability");
    });
    assert!(legacy_result.try_recv().is_err(), "the reply remains pending before the full dispatch interval");
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    let result = legacy_result.try_recv().expect("legacy handoff expires after the full dispatch interval");
    assert_eq!(result["outcome"], "unknown", "{result}");
    view.update(cx, |this, _| {
        assert_eq!(this.pending_pane_view("pane"), None);
    });
    let (timeout_reply, timeout_result) = std::sync::mpsc::channel();
    view.update_in(cx, |this, window, cx| {
        // A second confirmed return without a capability is bounded, not an indefinite wait.
        let mut gui_pi = pi.clone();
        gui_pi["pid"] = json!(18);
        gui_pi["rpcOwner"] = json!(17);
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "labels":{"herdr.pi":gui_pi.to_string(), "herdr.rpc":json!({"version":1,"owner":17,"pid":18,
                "session":"chat","socket":"/tmp/pi-rpc-preview-abc123/s"}).to_string(), "herdr.view":"gui-v2"}}));
        this.begin_view_attempt("pane", "t1", "tui", super::pane_view_attempt::Correlation {
            exact: false, followup_id: None, person: false,
        }, window, cx).unwrap();
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "status":"idle", "labels":{"herdr.pi":pi.to_string(), "herdr.view":"tui"}}));
        this.observe_view_attempts(window, cx);
        let result = this.run_as("pane.view", json!({"pane":"pane", "view":"gui-v2"}), false, window, cx);
        assert_eq!(result["outcome"], "switching", "{result}");
        this.reply_to_pane_view(result, timeout_reply);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(1999));
    cx.run_until_parked();
    assert!(timeout_result.try_recv().is_err(), "the request remains pending inside the window");
    cx.executor().advance_clock(std::time::Duration::from_millis(1));
    cx.run_until_parked();
    let result = timeout_result.try_recv().expect("the request settles at the bound");
    assert_eq!(result["outcome"], "refused", "{result}");
    assert_eq!(result["code"], "capability-wait", "{result}");
    assert_eq!(result["reason"], "Stereo View did not confirm it is ready after returning to TUI. Try again.");
    assert!(calls.try_recv().is_err(), "a missing capability must never dispatch a handoff");

    for change in ["process", "pane"] {
        let (reply, result) = std::sync::mpsc::channel();
        view.update_in(cx, |this, window, cx| {
            let mut gui_pi = pi.clone();
            gui_pi["pid"] = json!(18);
            gui_pi["rpcOwner"] = json!(17);
            this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
                "labels":{"herdr.pi":gui_pi.to_string(), "herdr.rpc":json!({"version":1,"owner":17,"pid":18,
                    "session":"chat","socket":"/tmp/pi-rpc-preview-abc123/s"}).to_string(), "herdr.view":"gui-v2"}}));
            this.begin_view_attempt("pane", "t1", "tui", super::pane_view_attempt::Correlation {
                exact: false, followup_id: None, person: false,
            }, window, cx).unwrap();
            this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
                "status":"idle", "labels":{"herdr.pi":pi.to_string(), "herdr.view":"tui"}}));
            this.observe_view_attempts(window, cx);
            let pending = this.run_as("pane.view", json!({"pane":"pane", "view":"gui-v2"}), false, window, cx);
            assert_eq!(pending["outcome"], "switching", "{pending}");
            this.reply_to_pane_view(pending, reply);
            match change {
                "process" => this.live.get_mut("t1").unwrap()["pid"] = json!(19),
                "pane" => { this.swapped.insert("pane".into(), "t2".into()); }
                _ => unreachable!(),
            }
            this.observe_view_attempts(window, cx);
        });
        let result = result.try_recv().expect("identity change settles the wait");
        assert_eq!(result["outcome"], "refused", "{change}: {result}");
        assert_eq!(result["code"], "capability-wait-identity", "{change}: {result}");
        assert_eq!(result["reason"], "Pi’s process, session, connection or pane changed while waiting for Stereo View. Try again.", "{change}: {result}");
        assert!(calls.try_recv().is_err(), "identity change must never dispatch a handoff");
        view.update(cx, |this, _| { this.swapped.remove("pane"); });
    }

    // Exercise the helper's actual IPC reply through the command result and log.
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    struct LogWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for LogWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let output = captured.clone();
    let subscriber = tracing_subscriber::fmt().without_time().with_ansi(false)
        .with_writer(move || LogWriter(output.clone())).finish();
    let guard = tracing::subscriber::set_default(subscriber);
    diagnostic_reply.store(true, std::sync::atomic::Ordering::SeqCst);
    let (reply, result) = std::sync::mpsc::channel();
    view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":17, "keep":true,
            "status":"idle", "labels":{"herdr.pi":pi.to_string(),
                "herdr.stereo.switch":json!({"pid":17,"contract":1}).to_string(), "herdr.view":"tui"}}));
        let pending = this.run_as("pane.view", json!({"pane":"pane", "view":"gui-v2"}), false, window, cx);
        assert_eq!(pending["outcome"], "switching", "{pending}");
        this.reply_to_pane_view(pending, reply);
    });
    cx.run_until_parked();
    let result = result.try_recv().expect("helper diagnostic completes the command");
    assert_eq!(result["outcome"], "unknown", "{result}");
    let reason = result["reason"].as_str().unwrap();
    assert!(reason.contains("fence-commit") && !reason.contains("secret-fixture"), "{result}");
    let log = String::from_utf8(captured.lock().unwrap().clone()).unwrap();
    assert!(log.contains("fence-commit") && !log.contains("secret-fixture"), "{log}");
    drop(guard);
    diagnostic_reply.store(false, std::sync::atomic::Ordering::SeqCst);

    view.update_in(cx, |this, window, cx| {
        // A Pi without Stereo uses the per-pane legacy toggle, not the upgrade refusal.
        let default = this.person.default_pane_view;
        let without_stereo = json!({"version":1,"pid":19,"session":"chat"});
        this.live.insert("t1".into(), json!({"address":"t1", "state":"live", "pid":19, "keep":true,
            "labels":{"herdr.pi":without_stereo.to_string(), "herdr.view":"tui"}}));
        let result = this.run_as("pane.view:toggle", json!({}), false, window, cx);
        assert_eq!(result, json!({"ok":true}));
        assert_eq!(this.written_views["t1"], "gui");
        assert_eq!(this.person.default_pane_view, default);
    });
}

#[test]
fn correlated_return_error_clears_graceful_recovery() {
    in_own_process("correlated_return_error");
}

#[gpui::test]
fn correlated_return_error(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    use std::sync::mpsc::{self, TryRecvError};
    if !running_alone("correlated_return_error") {
        return;
    }
    let renderer = r#"import { View, div } from 'gpui-kit';
import { nextCommand } from 'herdr';
export default class Stereo extends View {
  init(_, cx) { cx.spawn(async () => { for (;;) await nextCommand(); }); }
  render() { return div(); }
}
"#;
    let (view, cx) = open_window(cx, "stereo-view", renderer,
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    std::fs::write(crate::mods::app_dir().join("mods/stereo-view/mod.json"),
        r#"{"place":"none","rpc_return_result_version":2,"rpc_return_result_versions":[2,3]}"#).unwrap();
    let gui = json!({"address":"t1", "state":"live", "keep":true, "pid":17, "labels":{
        "herdr.pi":json!({"version":1,"pid":18,"session":"chat","rpcOwner":17}).to_string(),
        "herdr.rpc":json!({"version":1,"pid":18,"owner":17,"session":"chat",
            "socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string(),
        "herdr.view":"gui-v2"
    }});
    view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), gui);
        this.sync(window, cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let (reply, result) = mpsc::channel();
    let id = view.update_in(cx, |this, window, cx| {
        let copy = &this.copies["pane#view"];
        let script = copy.root.as_ref().unwrap().read(cx).script_view().unwrap();
        let generation = script.read(cx).application_generation_id();
        this.run_from_copy(copy.id, generation, "pane.view_result", json!({"outcome":"ready", "connected":true}), window, cx);
        let switching = this.run_as("pane.view", json!({"pane":"pane", "view":"tui"}), false, window, cx);
        assert_eq!(switching["outcome"], "switching", "{switching}");
        let id = switching["attemptId"].as_str().unwrap().to_owned();
        this.reply_to_pane_view(switching, reply);
        assert!(this.rpc_recovery.contains_key("pane"), "the active return has graceful recovery");
        id
    });
    view.update_in(cx, |this, window, cx| {
        let labels = &mut this.live.get_mut("t1").unwrap()["labels"];
        labels["herdr.rpc.attempt"] = json!("stale-request");
        labels["herdr.rpc.error"] = json!("secret-fixture");
        this.observe_view_attempts(window, cx);
        assert!(this.pane_view_attempts.contains_key("pane"));
        assert!(this.rpc_recovery.contains_key("pane"), "a stale error cannot clear the active return");
        assert_eq!(result.try_recv(), Err(TryRecvError::Empty));
        this.clear_failed_rpc_handoff("pane", "stale-request");
        this.clear_failed_rpc_handoff("other-pane", &id);
        assert!(this.rpc_recovery.contains_key("pane"), "only the matching pane and attempt may clear recovery");
        let labels = &mut this.live.get_mut("t1").unwrap()["labels"];
        labels["herdr.rpc.attempt"] = json!(id);
        labels["herdr.rpc.transition"] = json!("switching");
        this.observe_view_attempts(window, cx);
        assert!(this.rpc_recovery.contains_key("pane"), "an in-flight transition is not a finished error");
        assert_eq!(result.try_recv(), Err(TryRecvError::Empty));
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.transition"] = json!("");
        this.observe_view_attempts(window, cx);
        assert!(!this.rpc_recovery.contains_key("pane"), "the correlated failure clears graceful recovery");
        assert!(!this.pane_view_attempts.contains_key("pane"));
    });
    let failure = result.try_recv().expect("the matching error finishes the return");
    assert_eq!(failure["outcome"], "failed");
    assert_eq!(failure["attemptId"], id);
    assert_eq!(failure["view"], "tui");
    assert_eq!(failure["stage"], "handoff");
    assert_eq!(failure["reasonCode"], "rpc-failed");
    assert!(!failure.to_string().contains("secret-fixture"));
}

#[test]
fn pane_view_remembers_only_the_last_request_during_gui_mount() {
    in_own_process("pane_view_pending_enter");
}

#[gpui::test]
fn pane_view_pending_enter(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    use std::sync::mpsc::{self, TryRecvError};
    if !running_alone("pane_view_pending_enter") {
        return;
    }
    gpui::force_a11y_active(true);
    let renderer = r#"import { View, div } from 'gpui-kit';
import { nextCommand, panes, setShared, shared } from 'herdr';
export default class Stereo extends View {
  init(_, cx) {
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command?.startsWith('rpc-return:')) {
          setShared('pending-enter.returns', [...(shared('pending-enter.returns') ?? []), command]);
        }
      }
    });
  }
  render() {
    const target = panes().find(p => p.pane === 'pane')?.pending_view ?? 'none';
    return div().id('pending-target').role('button').accessibility_label(target).child('GUI v2');
  }
}
"#;
    let (view, cx) = open_window(cx, "stereo-view", renderer,
        json!({"id":"context", "type":"block", "content":{"tab":"active"}}));
    std::fs::write(crate::mods::app_dir().join("mods/stereo-view/mod.json"),
        r#"{"place":"none","rpc_return_result_version":2,"rpc_return_result_versions":[2,3]}"#).unwrap();
    let tui = json!({"address":"t1", "state":"live", "keep":true, "pid":17, "labels":{
        "herdr.pi":json!({"version":1,"pid":17,"session":"chat"}).to_string(), "herdr.view":"tui"
    }});
    let (entry_reply, entry_result) = mpsc::channel();
    let start = |this: &mut super::AppWindow, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
        this.begin_view_attempt("pane", "t1", "gui-v2", super::pane_view_attempt::Correlation {
            exact: true, followup_id: None, person: false,
        }, window, cx).unwrap()
    };
    let (entry, gui) = view.update_in(cx, |this, window, cx| {
        this.sync_folders(window, cx);
        this.model = crate::model::Model::default();
        this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
        this.live.insert("t1".into(), tui.clone());
        let entry = start(this, window, cx);
        let result = this.reply.take().unwrap();
        assert!(this.pane_view_notice("pane", cx).is_some(), "the terminal shows the in-flight GUI switch before Core publishes a transition");
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.transition"] = json!("broker transition");
        assert_eq!(this.pane_view_notice("pane", cx).as_deref(), Some("broker transition"));
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.error"] = json!("broker error");
        assert_eq!(this.pane_view_notice("pane", cx).as_deref(), Some("broker error"));
        this.live.insert("t1".into(), tui.clone());
        let mut other_session = tui.clone();
        other_session["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":17,"session":"other"}).to_string());
        this.live.insert("t1".into(), other_session);
        assert!(this.pane_view_notice("pane", cx).is_none(), "a different Pi session cannot inherit the notice");
        this.live.insert("t1".into(), tui.clone());
        this.reply_to_pane_view(result, entry_reply);
        let mut gui = tui.clone();
        gui["labels"] = json!({
            "herdr.pi":json!({"version":1,"pid":18,"session":"chat","rpcOwner":17}).to_string(),
            "herdr.rpc":json!({"version":1,"pid":18,"owner":17,"session":"chat",
                "socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string(),
            "herdr.rpc.attempt":entry, "herdr.view":"gui-v2"
        });
        this.live.insert("t1".into(), gui.clone());
        this.sync(window, cx);
        (entry, gui)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let request = |cx: &mut gpui::VisualTestContext, mode: &str| {
        let (reply, result) = mpsc::channel();
        view.update_in(cx, |this, window, cx| {
            this.handle(super::Request::Control {
                cmd: json!({"do":"pane.view", "args":{"pane":"pane", "view":mode}}), reply,
            }, window, cx);
        });
        result
    };
    let target = |cx: &mut gpui::VisualTestContext| view.update(cx, |this, _| this.pending_pane_view("pane"));
    let assert_displayed_target = |cx: &mut gpui::VisualTestContext, mode: &str| {
        cx.refresh().unwrap();
        let actual = cx.update(|window, _| {
            window.a11y_snapshot().into_iter()
                .find(|node| node.author_id.as_deref() == Some("pending-target"))
                .and_then(|node| node.label)
        });
        assert_eq!(
            actual.as_deref(), Some(mode),
            "the rendered pane must show pending {mode} while Core is idle",
        );
    };
    assert_eq!(target(cx), Some("gui-v2"));
    assert_displayed_target(cx, "gui-v2");
    let first = request(cx, "tui");
    assert_eq!(target(cx), Some("tui"));
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty), "a return requested during mount must wait for that mount");
    assert_displayed_target(cx, "tui");
    let middle = request(cx, "gui-v2");
    assert_eq!(target(cx), Some("gui-v2"));
    assert_displayed_target(cx, "gui-v2");
    let latest = request(cx, "tui");
    assert_eq!(target(cx), Some("tui"));
    assert_displayed_target(cx, "tui");
    let first = first.try_recv().expect("the replaced return settles");
    let middle = middle.try_recv().expect("the replaced GUI request settles");
    for result in [&first, &middle] {
        assert_eq!(result["outcome"], "refused");
        assert_eq!(result["code"], "superseded");
        assert!(result["attemptId"].is_string());
        assert_ne!(result["attemptId"], entry);
    }
    assert_ne!(first["attemptId"], middle["attemptId"]);
    assert_eq!(latest.try_recv(), Err(TryRecvError::Empty));
    assert!(crate::mods::shared("pending-enter.returns").is_none());
    assert_eq!(entry_result.try_recv(), Err(TryRecvError::Empty));

    view.update_in(cx, |this, window, cx| {
        let copy = &this.copies["pane#view"];
        let script = copy.root.as_ref().unwrap().read(cx).script_view().unwrap();
        let generation = script.read(cx).application_generation_id();
        this.run_from_copy(copy.id, generation, "pane.view_result", json!({"outcome":"ready", "connected":true}), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(entry_result.try_recv().unwrap(), json!({"outcome":"committed","attemptId":entry,"view":"gui-v2"}));
    assert_eq!(entry_result.try_recv(), Err(TryRecvError::Disconnected));
    let returns = crate::mods::shared("pending-enter.returns").expect("mount acknowledgement drains the latest target");
    let returns = returns.as_array().unwrap();
    assert_eq!(returns.len(), 1, "only the final target reaches Pi");
    let id = returns[0].as_str().unwrap().strip_prefix("rpc-return:tui:").unwrap().strip_suffix(":3").unwrap();
    assert_ne!(id, entry);
    assert_ne!(first["attemptId"], id);
    assert_ne!(middle["attemptId"], id);
    assert_eq!(latest.try_recv(), Err(TryRecvError::Empty), "the correlated TUI destination is not visible yet");
    view.update_in(cx, |this, window, cx| {
        assert_eq!(this.live["t1"], gui);
        let mut returned = tui.clone();
        returned["labels"]["herdr.rpc.attempt"] = json!(id);
        this.live.insert("t1".into(), returned);
        this.sync(window, cx);
    });
    let result = latest.try_recv().expect("the latest request settles at the TUI writer");
    assert_eq!(result, json!({"outcome":"committed", "attemptId":id, "view":"tui"}));
    assert_eq!(latest.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(target(cx), None);

    let entry = view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), tui.clone());
        start(this, window, cx)
    });
    let opening = view.update(cx, |this, cx| this.pane_view_notice("pane", cx).unwrap());
    let back = request(cx, "tui");
    assert_eq!(back.try_recv(), Err(TryRecvError::Empty));
    view.update_in(cx, |this, _, cx| {
        let notice = this.pane_view_notice("pane", cx).expect("queued TUI is visible");
        assert_ne!(notice, opening, "the queued return changes the notice");
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.transition"] = json!("broker transition");
        assert_eq!(this.pane_view_notice("pane", cx).as_deref(), Some(notice.as_str()));
        this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.error"] = json!("broker error");
        assert_eq!(this.pane_view_notice("pane", cx).as_deref(), Some("broker error"));
        this.live.insert("t1".into(), tui.clone());
    });
    view.update_in(cx, |this, window, cx| {
        this.finish_view_attempt("pane", &entry, "refused", Some("busy"), window, cx);
    });
    cx.run_until_parked();
    let result = back.try_recv().expect("a failed entry can already be at the latest target");
    assert_eq!(result["outcome"], "committed");
    assert_eq!(result["view"], "tui");
    assert!(!view.update(cx, |this, _| this.written_views.contains_key("t1")));
    assert_eq!(target(cx), None);

    for invalidation in ["unknown outcome", "core", "profile", "helper", "writer", "session"] {
        let entry = view.update_in(cx, |this, window, cx| {
            this.live.insert("t1".into(), tui.clone());
            start(this, window, cx)
        });
        let queued = request(cx, "tui");
        assert_eq!(queued.try_recv(), Err(TryRecvError::Empty));
        view.update_in(cx, |this, window, cx| {
            let record = this.live.get_mut("t1").unwrap();
            match invalidation {
                "unknown outcome" => {}
                "core" => this.core_generation += 1,
                "profile" => record["labels"]["pierdr.target"] = json!(r#"{"agentDir":"/other"}"#),
                "helper" => record["labels"]["herdr.pi"] = json!(r#"{"version":1,"pid":17,"session":"chat","request":"/different-profile/pi-helper"}"#),
                "writer" => record["pid"] = json!(19),
                "session" => record["labels"]["herdr.pi"] = json!(r#"{"version":1,"pid":17,"session":"different"}"#),
                _ => unreachable!(),
            }
            let (outcome, code) = if invalidation == "unknown outcome" {
                ("unknown", None)
            } else {
                ("refused", Some("busy"))
            };
            this.finish_view_attempt("pane", &entry, outcome, code, window, cx);
        });
        cx.run_until_parked();
        let result = queued.try_recv().expect("an invalidated intent settles without replay");
        assert_eq!(result["outcome"], "unknown", "{invalidation}: {result}");
        assert_eq!(result["view"], "tui");
        assert_ne!(result["attemptId"], entry);
        assert_eq!(target(cx), None);
    }
    // The source execs the supervisor in place. A missing Pi label is normal
    // during history loading, but a Core fallback proves that root was lost.
    for loss in ["removed", "finished", "replaced", "fallback"] {
        let (reply, result) = mpsc::channel();
        let entry = view.update_in(cx, |this, window, cx| {
            this.live.insert("t1".into(), tui.clone());
            let entry = start(this, window, cx);
            let switching = this.reply.take().unwrap();
            this.reply_to_pane_view(switching, reply);
            this.acknowledge_gui_entry("pane", &entry, window, cx);
            entry
        });
        let queued = request(cx, "tui");
        assert_eq!(queued.try_recv(), Err(TryRecvError::Empty));
        view.update_in(cx, |this, window, cx| {
            let record = this.live.get_mut("t1").unwrap();
            record["labels"].as_object_mut().unwrap().remove("herdr.pi");
            this.observe_view_attempts(window, cx);
            assert!(this.pane_view_attempts.contains_key("pane"), "missing label alone is not loss");
            if loss == "removed" {
                this.live.remove("t1");
            } else {
                let record = this.live.get_mut("t1").unwrap();
                match loss {
                    "finished" => record["state"] = json!("finished"),
                    "replaced" => record["pid"] = json!(19),
                    "fallback" => record["exit_fallback_started"] = json!({"previous_pid":17}),
                    _ => unreachable!(),
                }
            }
            this.observe_view_attempts(window, cx);
        });
        let outcome = result.try_recv().expect("lost source settles the request");
        assert_eq!(outcome["attemptId"], entry);
        assert_eq!(outcome["outcome"], "unknown");
        assert_eq!(outcome["stage"], "source");
        assert_eq!(outcome["reasonCode"], if loss == "removed" { "source-missing" } else { "source-lost" });
        assert!(outcome["reason"].as_str().unwrap().contains("Inspect the pane"));
        let deferred = queued.try_recv().expect("queued request settles without retry");
        assert_eq!(deferred["outcome"], "unknown");
        assert_eq!(deferred["view"], "tui");
        assert_eq!(target(cx), None);
        assert_eq!(crate::mods::shared("pending-enter.returns").unwrap().as_array().unwrap().len(), 1);
    }

    // Observer diagnostics distinguish changed identity from a correlated Pi error,
    // without leaking publisher-provided error text or replaying a queued switch.
    for case in ["core", "pane", "session", "rpc-error"] {
        let (reply, result) = mpsc::channel();
        let entry = view.update_in(cx, |this, window, cx| {
            this.live.insert("t1".into(), tui.clone());
            let entry = start(this, window, cx);
            let switching = this.reply.take().unwrap();
            this.reply_to_pane_view(switching, reply);
            this.acknowledge_gui_entry("pane", &entry, window, cx);
            entry
        });
        let queued = request(cx, "tui");
        view.update_in(cx, |this, window, cx| {
            match case {
                "core" => this.core_generation += 1,
                "pane" => {
                    this.model = crate::model::Model::default();
                    this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t2"));
                }
                "session" => this.live.get_mut("t1").unwrap()["labels"]["herdr.pi"] = json!(r#"{"version":1,"pid":17,"session":"different"}"#),
                "rpc-error" => {
                    let labels = &mut this.live.get_mut("t1").unwrap()["labels"];
                    labels["herdr.rpc.attempt"] = json!("stale-request");
                    labels["herdr.rpc.error"] = json!("secret-fixture");
                    this.observe_view_attempts(window, cx);
                    assert!(this.pane_view_attempts.contains_key("pane"), "stale error must not finish the attempt");
                    this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc.attempt"] = json!(entry);
                }
                _ => unreachable!(),
            }
            this.observe_view_attempts(window, cx);
        });
        cx.run_until_parked();
        let outcome = result.try_recv().expect("observer settles the request");
        let (expected, code) = match case {
            "core" => ("unknown", "core-changed"),
            "pane" => ("unknown", "pane-changed"),
            "session" => ("unknown", "session-changed"),
            _ => ("failed", "rpc-failed"),
        };
        assert_eq!(outcome["outcome"], expected);
        assert_eq!(outcome["reasonCode"], code);
        assert!(!outcome.to_string().contains("secret-fixture"));
        assert!(outcome["reason"].as_str().unwrap().contains("Inspect the pane"));
        let deferred = queued.try_recv().expect("queued request settles");
        if case != "rpc-error" {
            assert_eq!(deferred["outcome"], "unknown");
            assert_eq!(crate::mods::shared("pending-enter.returns").unwrap().as_array().unwrap().len(), 1);
        }
        assert_eq!(target(cx), None);
        if case == "pane" {
            view.update_in(cx, |this, _, _| {
                this.model = crate::model::Model::default();
                this.model.add_space("local", "local", "/", super::Tab::new("tab", "", "pane", "t1"));
            });
        }
    }

    // GUI return attempts retain their original route and renderer generation.
    for case in ["route", "renderer"] {
        view.update_in(cx, |this, window, cx| {
            this.live.insert("t1".into(), gui.clone());
            this.sync(window, cx);
        });
        cx.run_until_parked();
        let (reply, result) = mpsc::channel();
        let entry = view.update_in(cx, |this, window, cx| {
            assert!(this.rpc_recovery_target("pane").is_some());
            assert!(this.rpc_renderer("pane", cx).is_some());
            let id = this.begin_view_attempt("pane", "t1", "tui", super::pane_view_attempt::Correlation {
                exact: true, followup_id: None, person: false,
            }, window, cx).unwrap();
            let switching = this.reply.take().unwrap();
            this.reply_to_pane_view(switching, reply);
            id
        });
        let queued = request(cx, "gui-v2");
        assert_eq!(queued.try_recv(), Err(TryRecvError::Empty));
        view.update_in(cx, |this, window, cx| {
            if case == "route" {
                let mut route: serde_json::Value = serde_json::from_str(this.live["t1"]["labels"]["herdr.rpc"].as_str().unwrap()).unwrap();
                let original = this.rpc_recovery_target("pane").unwrap();
                // Broker socket suffixes have exactly six alphanumeric characters.
                route["socket"] = json!("/tmp/pi-rpc-preview-Def456/s");
                this.live.get_mut("t1").unwrap()["labels"]["herdr.rpc"] = json!(route.to_string());
                let changed = this.rpc_recovery_target("pane").expect("replacement route is valid");
                assert_ne!(original, changed, "the broker published a different route");
            } else {
                this.copies.remove("pane#view");
            }
            this.observe_view_attempts(window, cx);
        });
        cx.run_until_parked();
        let outcome = result.try_recv().expect("route change settles the attempt");
        assert_eq!(outcome["attemptId"], entry);
        assert_eq!(outcome["outcome"], "unknown");
        assert_eq!(outcome["stage"], "route");
        assert_eq!(outcome["reasonCode"], if case == "route" { "rpc-target-changed" } else { "renderer-changed" });
        assert!(outcome["reason"].as_str().unwrap().contains("Inspect the pane"));
        assert_eq!(queued.try_recv().unwrap()["outcome"], "unknown");
        assert_eq!(target(cx), None);
        assert_eq!(crate::mods::shared("pending-enter.returns").unwrap().as_array().unwrap().len(), 1);
    }

    // A queued person request cancelled after an uncertain parent reports its
    // own uncertainty once; the helper-owned parent does not notify the person.
    let count = view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), tui.clone());
        let entry = start(this, window, cx);
        this.reply.take();
        let queued = this.run_as("pane.view", json!({"pane":"pane", "view":"tui"}), true, window, cx);
        assert_eq!(queued["outcome"], "queued");
        let count = this.overlays.len();
        this.finish_view_attempt("pane", &entry, "unknown", None, window, cx);
        count
    });
    cx.run_until_parked();
    view.update_in(cx, |this, _, _| {
        assert_eq!(this.overlays.len(), count + 1);
        let notice = &this.copies[&this.overlays.last().unwrap().slot].inst.props;
        assert_eq!(notice["title"], "pane.view unconfirmed");
        assert_eq!(notice["body"], "The switch was not confirmed for this Pi. Check the pane before retrying.");
    });

    // Observer and timer completions must notify the person, not only helper replies.
    view.update_in(cx, |this, window, cx| {
        for by_observer in [true, false] {
            this.live.insert("t1".into(), tui.clone());
            let entry = start(this, window, cx);
            this.reply.take();
            this.pane_view_attempts.get_mut("pane").unwrap().person = true;
            this.acknowledge_gui_entry("pane", &entry, window, cx);
            let count = this.overlays.len();
            if by_observer {
                this.live.remove("t1");
                this.observe_view_attempts(window, cx);
            } else {
                this.finish_view_attempt("pane", &entry, "unknown", None, window, cx);
            }
            assert_eq!(this.overlays.len(), count + 1);
            this.finish_view_attempt("pane", &entry, "unknown", None, window, cx);
            assert_eq!(this.overlays.len(), count + 1, "late replies do not notify twice");
        }
    });

    // Person-triggered startup and transport uncertainty must remain visible.
    view.update_in(cx, |this, window, cx| {
        for reason in ["startup stalled", "transport lost"] {
            let count = this.overlays.len();
            let outcome = json!({"outcome":"unknown", "reason":reason});
            this.show_command_failure("pane.view", &outcome, window, cx);
            assert_eq!(this.overlays.len(), count + 1);
            let overlay = this.overlays.last().unwrap();
            assert_eq!(this.copies[&overlay.slot].inst.props["body"], reason);
            assert_eq!(this.copies[&overlay.slot].inst.props["title"], "pane.view unconfirmed");
        }
    });

    // A caller can disappear while the handoff continues. Its outcome must
    // still reach the App log even though the reply has no receiver.
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    struct LogWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for LogWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let output = captured.clone();
    let subscriber = tracing_subscriber::fmt().without_time().with_ansi(false)
        .with_writer(move || LogWriter(output.clone())).finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), tui.clone());
        let entry = start(this, window, cx);
        let result = this.reply.take().unwrap();
        let (reply, receiver) = mpsc::channel();
        this.reply_to_pane_view(result, reply);
        drop(receiver);
        this.finish_view_attempt("pane", &entry, "unknown", None, window, cx);
    });
    let log = String::from_utf8(captured.lock().unwrap().clone()).unwrap();
    assert!(log.contains("Pi view handoff finished") && log.contains("unknown"), "{log}");
    assert_eq!(crate::mods::shared("pending-enter.returns").unwrap().as_array().unwrap().len(), 1);

    // Person-originated RPC returns notify on asynchronous failure; helper
    // requests deliver results without opening a person-facing overlay.
    for person in [true, false] {
        view.update_in(cx, |this, window, cx| {
            // These scenarios reuse a synthetic GUI route. The previous synthetic
            // return (or direct completion below) does not drive recovery's normal
            // lifecycle, so discard that route's recovery state between cases.
            this.rpc_recovery.remove("pane");
            this.live.insert("t1".into(), gui.clone());
            this.sync(window, cx);
            let result = this.run_as("pane.view", json!({"pane":"pane", "view":"tui"}), person, window, cx);
            assert_eq!(result["outcome"], "switching", "{result}");
            let id = result["attemptId"].as_str().unwrap();
            assert_eq!(this.pane_view_attempts["pane"].person, person);
            let count = this.overlays.len();
            this.finish_view_attempt("pane", id, "unknown", Some("renderer-return-timeout"), window, cx);
            assert_eq!(this.overlays.len(), count + usize::from(person));
            // Directly finishing the attempt above bypasses recovery cleanup.
            this.rpc_recovery.remove("pane");
        });
    }

    // A synchronous result belongs to the command caller, not the attempt's
    // asynchronous notification path.
    view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), tui.clone());
        let id = this.begin_view_attempt("pane", "t1", "gui-v2", super::pane_view_attempt::Correlation {
            exact: true, followup_id: None, person: true,
        }, window, cx).unwrap();
        let count = this.overlays.len();
        this.finish_view_attempt("pane", &id, "refused", Some("unavailable"), window, cx);
        assert_eq!(this.overlays.len(), count);
        let result = this.reply.take().unwrap();
        this.show_command_failure("pane.view", &result, window, cx);
        assert_eq!(this.overlays.len(), count + 1);
    });

    // A person request queued during GUI entry retains its origin on replay.
    view.update_in(cx, |this, window, cx| {
        this.live.insert("t1".into(), tui.clone());
        let entry = start(this, window, cx);
        this.reply.take();
        let result = this.run_as("pane.view", json!({"pane":"pane", "view":"tui"}), true, window, cx);
        assert_eq!(result["outcome"], "queued");
        let mut mounted = gui.clone();
        mounted["labels"]["herdr.rpc.attempt"] = json!(entry);
        this.live.insert("t1".into(), mounted);
        this.sync(window, cx);
        let copy = &this.copies["pane#view"];
        let script = copy.root.as_ref().unwrap().read(cx).script_view().unwrap();
        let generation = script.read(cx).application_generation_id();
        this.run_from_copy(copy.id, generation, "pane.view_result", json!({"outcome":"ready", "connected":true}), window, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        let attempt = &this.pane_view_attempts["pane"];
        assert!(attempt.person, "replayed attempt retains the person origin");
        let id = attempt.id.clone();
        let count = this.overlays.len();
        this.finish_view_attempt("pane", &id, "unknown", Some("renderer-return-timeout"), window, cx);
        assert_eq!(this.overlays.len(), count + 1);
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
            .pane_view_options("a", cx)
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
    // Reopen halfway through the first gate's timeout. Its old timer must not
    // expire the new gate, which has its own full timeout.
    cx.executor().advance_clock(std::time::Duration::from_millis(2500));
    cx.run_until_parked();
    // Every switch to the view waits again.
    set_view(cx, "tui");
    view.update(cx, |this, _| {
        assert_eq!(this.pane_view_mode("a"), "tui");
        assert!(this.view_gates.borrow().is_empty(), "leaving the view ends its gate");
    });
    set_view(cx, "gui");
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("a"), "tui", "a second entry waits for ready() again"));
    cx.executor().advance_clock(std::time::Duration::from_millis(2500));
    cx.run_until_parked();
    view.update(cx, |this, _| assert_eq!(this.pane_view_mode("a"), "tui", "the previous gate's timer must not expire the new gate"));
    // A mod that never answers is shown after its own timeout.
    cx.executor().advance_clock(std::time::Duration::from_millis(2400));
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
