//! App-owned loading while a saved GUI v2 supervisor starts.
use super::*;

/// A presentation hint only. The escape action requires an independently
/// verified descriptor and fresh recovery record; argv here grants no authority.
fn saved_gui_starting(record: &Value) -> bool {
    if record["state"] != "live"
        || record["keep"] != true
        || record["pid"].as_u64().is_none()
        || record["labels"]["herdr.rpc.headless"] == "true"
    {
        return false;
    }
    let Some(argv) = record["recover"].as_array() else {
        return false;
    };
    // Core may wrap the exact recovery command in its managed login envelope.
    // Never scan arbitrary arguments for a plausible command.
    let argv = if argv.len() == 9
        && argv[0] == "/bin/sh"
        && argv[1]
            .as_str()
            .is_some_and(|path| path.starts_with('/') && path.ends_with("/login-exec.sh"))
        && argv[2].as_str().is_some_and(|path| path.starts_with('/'))
    {
        &argv[3..]
    } else {
        argv.as_slice()
    };
    let Some(terminal) = record["address"]
        .as_str()
        .and_then(|a| a.rsplit('/').next())
    else {
        return false;
    };
    let plan = argv
        .get(3)
        .and_then(Value::as_str)
        .and_then(|path| path.rsplit('/').next())
        .and_then(|name| name.strip_prefix(&format!("{terminal}-")))
        .and_then(|name| name.strip_suffix(".json"));
    let valid_plan = plan.is_some_and(|id| {
        id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                }
            })
    });
    argv.len() == 6
        && valid_plan
        && argv.iter().all(Value::is_string)
        && argv[0].as_str().is_some_and(|path| path.starts_with('/'))
        && argv[1]
            .as_str()
            .is_some_and(|path| path.ends_with("/rpc-pane-runtime.ts"))
        && argv[2] == "recover"
        && argv[3].as_str().is_some_and(|path| path.ends_with(".json"))
        // This is the source view to restore on fallback, not the destination.
        && matches!(argv[4].as_str(), Some("tui" | "gui"))
}

use crate::agents::startup::{self, StartupTarget};
use gpui_base::Button;

pub(super) struct Loading {
    address: String,
    generation: u64,
    root: u64,
    attempt: Option<String>,
    expected_session: Option<String>,
    descriptor: String,
    verified_session: Option<String>,
    saw_start: bool,
    since: Instant,
    focus: FocusHandle,
    timer: bool,
    identity: Rc<()>,
    stage: Stage,
}

enum Stage {
    Waiting,
    Checking,
    Ready(StartupTarget),
    /// A UI reservation is acquired synchronously before any background work.
    Cancelling(StartupTarget),
    Unknown(StartupTarget),
    /// Keep the owner prop stable for this renderer after revealing it.
    Committed(super::rpc_recovery::Target),
    /// A legacy cold start finished in TUI; suppress its stale recover hint.
    Settled,
}

impl Stage {
    fn reserved(&self) -> bool {
        matches!(self, Self::Cancelling(_) | Self::Unknown(_))
    }
}

impl Loading {
    fn reserved(&self) -> bool {
        self.stage.reserved()
    }
    fn visible(&self) -> bool {
        !matches!(self.stage, Stage::Committed(_) | Stage::Settled)
    }
}
fn loading_message(stage: &Stage, elapsed: Duration) -> String {
    if matches!(stage, Stage::Cancelling(_)) {
        "Opening TUI when Pi finishes starting…".into()
    } else {
        format!("Loading… {} s", elapsed.as_secs())
    }
}

fn descriptor_session(record: &Value) -> Option<String> {
    let label = record["labels"]["herdr.rpc.startup"].as_str()?;
    let descriptor: Value = serde_json::from_str(label).ok()?;
    (descriptor["version"] == 2)
        .then(|| descriptor["session"].as_str().map(str::to_owned))
        .flatten()
}

fn observed_start(record: &Value) -> bool {
    record["labels"]["herdr.view"] == "gui-v2"
        || record["labels"]["herdr.rpc.transition"] == "Opening GUI v2…"
        || descriptor_session(record).is_some()
        || crate::agents::rpc_pane(record).is_some()
}
fn cold_tui_settled(
    record: &Value,
    root: u64,
    expected_session: Option<&str>,
    saw_start: bool,
) -> bool {
    if !saw_start
        || record["state"] != "live"
        || record["pid"].as_u64() != Some(root)
        || record["labels"]["herdr.view"] != "tui"
        || record["labels"]["herdr.rpc"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        || record["labels"]["herdr.rpc.transition"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    {
        return false;
    }
    crate::agents::pi_label(record).is_some_and(|pi| {
        pi["pid"].as_u64() == Some(root)
            && pi["rpcOwner"].is_null()
            && expected_session.is_none_or(|session| pi["session"] == session)
    })
}
impl AppWindow {
    pub(super) fn startup_refused(&mut self, pane: &str, id: &str) {
        if self.startup_loading.get(pane).is_some_and(|state| {
            !state.reserved() && !state.saw_start && state.attempt.as_deref() == Some(id)
        }) {
            self.startup_loading.remove(pane);
        }
    }

    pub(super) fn startup_blocks_completion(&self, pane: &str, id: &str) -> bool {
        self.startup_loading
            .get(pane)
            .is_some_and(|s| s.reserved() && s.attempt.as_deref() == Some(id))
    }
    #[cfg(test)]
    pub(super) fn reserve_startup_for_test(&mut self, pane: &str, target: StartupTarget) {
        self.startup_loading
            .get_mut(pane)
            .expect("loading surface")
            .stage = Stage::Cancelling(target);
    }
    #[cfg(test)]
    pub(super) fn activate_startup_for_test(
        &mut self,
        pane: &str,
        address: &str,
        attempt: String,
        descriptor: String,
        target: StartupTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.startup_loading.insert(
            pane.to_owned(),
            Loading {
                address: address.to_owned(),
                generation: self.core_generation,
                root: 17,
                attempt: Some(attempt),
                expected_session: Some(target.session().to_owned()),
                descriptor,
                verified_session: Some(target.session().to_owned()),
                saw_start: true,
                since: Instant::now(),
                focus: cx.focus_handle(),
                timer: false,
                identity: Rc::new(()),
                stage: Stage::Ready(target),
            },
        );
        self.start_tui_from_loading(pane, window, cx);
    }

    pub(super) fn visible_startup_panes(&self) -> std::collections::HashSet<String> {
        self.startup_loading
            .iter()
            .filter(|(_, state)| state.visible())
            .map(|(pane, _)| pane.clone())
            .chain(self.fresh_pi_loading.keys().cloned())
            .collect()
    }

    pub(super) fn startup_visible(&self, pane: &str) -> bool {
        self.fresh_pi_loading.contains_key(pane)
            || self.startup_loading.get(pane).is_some_and(Loading::visible)
    }
    pub(super) fn startup_focus(&self, pane: &str) -> Option<FocusHandle> {
        self.fresh_pi_loading
            .get(pane)
            .map(|s| s.focus.clone())
            .or_else(|| {
                self.startup_loading
                    .get(pane)
                    .filter(|s| s.visible())
                    .map(|s| s.focus.clone())
            })
    }

    pub(super) fn startup_address_reserved(&self, address: &str) -> bool {
        self.startup_loading
            .values()
            .any(|s| s.address == address && s.reserved())
    }

    fn startup_has_peek(&self, address: &str) -> bool {
        self.peek()
            .is_some_and(|(_, peek)| self.pane_view_address(&peek.pane).as_deref() == Some(address))
    }

    pub(super) fn startup_owner(&self, pane: &str) -> bool {
        self.startup_loading
            .get(pane)
            .is_some_and(|s| !matches!(s.stage, Stage::Settled))
    }

    fn startup_identity_current(&self, pane: &str, state: &Loading) -> bool {
        self.core_generation == state.generation
            && self.pane_view_address(pane).as_deref() == Some(state.address.as_str())
            && self
                .live
                .get(&state.address)
                .is_some_and(|record| record["pid"].as_u64() == Some(state.root))
            && (matches!(state.stage, Stage::Committed(_))
                || state.attempt.as_ref().is_none_or(|id| {
                    self.startup_gui_attempt(pane)
                        .is_some_and(|(current, _)| &current == id)
                }))
    }

    pub(super) fn sync_startup_loading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<String> = self
            .model
            .tabs()
            .flat_map(|tab| tab.root.terminals().into_iter().map(|n| n.id.clone()))
            .collect();
        let existing: Vec<String> = self.startup_loading.keys().cloned().collect();
        for pane in existing {
            let Some(state) = self.startup_loading.get(&pane) else {
                continue;
            };
            let current = panes.contains(&pane) && self.startup_identity_current(&pane, state);
            let returned = current
                && match &state.stage {
                    Stage::Cancelling(target) | Stage::Unknown(target) => self
                        .live
                        .get(&state.address)
                        .is_some_and(|r| target.returned_pi(r)),
                    _ => false,
                };
            let attempt = state.attempt.clone();
            if returned {
                // Keep a presentation-only settled marker: Core can retain the old
                // recover command and descriptor after the real TUI has appeared.
                let state = self
                    .startup_loading
                    .get_mut(&pane)
                    .expect("loading remains in this UI update");
                state.stage = Stage::Settled;
                state.attempt = None;
                if let Some(id) = attempt {
                    self.finish_view_attempt(
                        &pane,
                        &id,
                        "cancelled",
                        Some("startup-confirmed"),
                        window,
                        cx,
                    );
                }
                continue;
            }
            if !current
                && !state.reserved()
                && state.visible()
                && state.attempt.is_some()
                && self.startup_gui_attempt(&pane).is_none()
                && self.core_generation == state.generation
                && self.pane_view_address(&pane).as_deref() == Some(state.address.as_str())
                && self
                    .live
                    .get(&state.address)
                    .is_some_and(|r| r["pid"].as_u64() == Some(state.root))
            {
                // A failed caller can settle before the supervisor finishes execing
                // the TUI. Keep covering the same root until its terminal outcome.
                self.startup_loading
                    .get_mut(&pane)
                    .expect("loading remains in this UI update")
                    .attempt = None;
                continue;
            }
            if !current {
                let reserved = state.reserved();
                self.startup_loading.remove(&pane);
                // Ordinary switches retain their existing source-loss diagnostics.
                // Only a reserved startup action owns completion here.
                if reserved && let Some(id) = attempt {
                    self.finish_view_attempt(
                        &pane,
                        &id,
                        "unknown",
                        Some("pane-changed"),
                        window,
                        cx,
                    );
                }
                continue;
            }
            let record = &self.live[&state.address];
            if matches!(state.stage, Stage::Settled) {
                let label = record["labels"]["herdr.rpc.startup"].as_str().unwrap_or("");
                if self.startup_gui_attempt(&pane).is_some()
                    || record["labels"]["herdr.rpc.transition"] == "Opening GUI v2…"
                    || (!label.is_empty() && label != state.descriptor)
                {
                    self.startup_loading.remove(&pane);
                }
                continue;
            }
            let saw_start = state.saw_start || observed_start(record);
            let cold_returned = state.attempt.is_none()
                && !state.reserved()
                && cold_tui_settled(
                    record,
                    state.root,
                    state
                        .expected_session
                        .as_deref()
                        .or(state.verified_session.as_deref()),
                    saw_start,
                );
            let state = self
                .startup_loading
                .get_mut(&pane)
                .expect("loading remains in this UI update");
            state.saw_start = saw_start;
            if cold_returned {
                state.stage = Stage::Settled;
                continue;
            }
            let state = self
                .startup_loading
                .get(&pane)
                .expect("loading remains in this UI update");
            if let Stage::Committed(route) = &state.stage {
                if self.rpc_recovery_target(&pane).as_ref() != Some(route) {
                    self.startup_loading.remove(&pane);
                }
            } else if !state.reserved()
                && let Some(route) = self.rpc_recovery_target(&pane)
                && self.rpc_mount_confirmed(&pane, &route, cx)
            {
                self.startup_loading
                    .get_mut(&pane)
                    .expect("loading remains in this UI update")
                    .stage = Stage::Committed(route);
            }
        }
        for pane in panes {
            let Some(address) = self.pane_view_address(&pane) else {
                continue;
            };
            let Some(record) = self.live.get(&address) else {
                continue;
            };
            let attempt = self.startup_gui_attempt(&pane);
            let eligible = record["labels"]["herdr.rpc.headless"] != "true"
                && (attempt.is_some() || saved_gui_starting(record));
            if !self.startup_loading.contains_key(&pane) {
                if !eligible
                    || self
                        .rpc_recovery_target(&pane)
                        .is_some_and(|target| self.rpc_mount_confirmed(&pane, &target, cx))
                {
                    continue;
                }
                let Some(root) = record["pid"].as_u64().filter(|pid| *pid > 0) else {
                    continue;
                };
                // A stale saved GUI command can outlive a completed legacy fallback.
                // Without evidence of an active start, do not cover a current root TUI.
                if attempt.is_none()
                    && !observed_start(record)
                    && cold_tui_settled(record, root, None, true)
                {
                    continue;
                }
                self.startup_loading.insert(
                    pane.clone(),
                    Loading {
                        address: address.clone(),
                        generation: self.core_generation,
                        root,
                        attempt: attempt.as_ref().map(|(id, _)| id.clone()),
                        expected_session: attempt.as_ref().map(|(_, session)| session.clone()),
                        descriptor: String::new(),
                        verified_session: None,
                        saw_start: observed_start(record),
                        since: Instant::now(),
                        focus: cx.focus_handle(),
                        timer: false,
                        identity: Rc::new(()),
                        stage: Stage::Waiting,
                    },
                );
                if self.model.focused_pane().as_deref() == Some(pane.as_str())
                    && self.rpc_modal_focus().is_none()
                    && !self.overlays.iter().any(|o| o.kind.modal_keys())
                {
                    self.focused_block = None;
                    if let Some(focus) = self.startup_focus(&pane) {
                        focus.focus(window, cx);
                    }
                }
            }
            let Some(state) = self.startup_loading.get(&pane) else {
                continue;
            };
            if !state.visible() || state.reserved() {
                continue;
            }
            let label = record["labels"]["herdr.rpc.startup"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            let session = attempt
                .as_ref()
                .map(|(_, session)| session.clone())
                .or_else(|| descriptor_session(record));
            let state = self
                .startup_loading
                .get_mut(&pane)
                .expect("loading remains in this UI update");
            if state.descriptor != label {
                if !label.is_empty() {
                    state.verified_session = None;
                }
                state.descriptor = label.clone();
                state.stage = Stage::Waiting;
            }
            if matches!(state.stage, Stage::Waiting) && !label.is_empty() && session.is_some() {
                state.stage = Stage::Checking;
                let session = session.expect("session was checked above");
                let identity = state.identity.clone();
                let address = address.clone();
                let pane = pane.clone();
                let core = self.core.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { StartupTarget::read(&core, &address, &session) })
                        .await;
                    let _ = this.update_in(cx, |this, _, cx| {
                        let valid = this.startup_loading.get(&pane).is_some_and(|s| {
                            Rc::ptr_eq(&s.identity, &identity)
                                && s.descriptor == label
                                && matches!(s.stage, Stage::Checking)
                                && this.startup_identity_current(&pane, s)
                        });
                        if valid {
                            let state = this
                                .startup_loading
                                .get_mut(&pane)
                                .expect("loading identity was just checked");
                            state.stage = match result {
                                Ok(target) => {
                                    state.verified_session = Some(target.session().to_owned());
                                    Stage::Ready(target)
                                }
                                Err(_) => Stage::Waiting,
                            };
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            self.schedule_startup_tick(&pane, window, cx);
        }
    }

    fn schedule_startup_tick(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.startup_loading.get_mut(pane) else {
            return;
        };
        if state.timer || !state.visible() {
            return;
        }
        state.timer = true;
        let identity = state.identity.clone();
        let pane = pane.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(state) = this.startup_loading.get_mut(&pane) else {
                    return;
                };
                if !Rc::ptr_eq(&state.identity, &identity) {
                    return;
                }
                state.timer = false;
                this.sync(window, cx);
            });
        })
        .detach();
    }

    fn start_tui_from_loading(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.startup_loading.get(pane) else {
            return;
        };
        let Stage::Ready(target) = &state.stage else {
            return;
        };
        if !self.startup_identity_current(pane, state)
            || self.startup_has_peek(&state.address)
            || self
                .live
                .get(&state.address)
                .and_then(|r| r["labels"]["herdr.rpc.startup"].as_str())
                != Some(state.descriptor.as_str())
            || self
                .rpc_recovery_target(pane)
                .is_some_and(|route| self.rpc_mount_confirmed(pane, &route, cx))
        {
            return;
        }
        let target = target.clone();
        let identity = state.identity.clone();
        let pane = pane.to_owned();
        self.startup_loading
            .get_mut(&pane)
            .expect("loading remains in this UI update")
            .stage = Stage::Cancelling(target.clone());
        let core = self.core.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let prep_core = core.clone();
            let prep_target = target.clone();
            let prepared = cx
                .background_executor()
                .spawn(async move { startup::prepare_startup(&prep_core, &prep_target) })
                .await;
            let prepared = match this.update_in(cx, |this, window, cx| {
                let valid = this.startup_loading.get(&pane).is_some_and(|s| {
                    Rc::ptr_eq(&s.identity, &identity)
                        && matches!(&s.stage, Stage::Cancelling(current) if current == &target)
                        && this.startup_identity_current(&pane, s)
                        && this
                            .live
                            .get(&s.address)
                            .and_then(|r| r["labels"]["herdr.rpc.startup"].as_str())
                            == Some(s.descriptor.as_str())
                        && !this.startup_has_peek(&s.address)
                });
                if !valid {
                    if let Some(state) = this.startup_loading.get_mut(&pane)
                        && Rc::ptr_eq(&state.identity, &identity)
                        && matches!(&state.stage, Stage::Cancelling(current) if current == &target)
                    {
                        state.stage = Stage::Waiting;
                        this.sync(window, cx);
                    }
                    return None;
                }
                match prepared {
                    Ok(prepared) => Some(prepared),
                    Err(_) => {
                        this.startup_loading
                            .get_mut(&pane)
                            .expect("loading identity was just checked")
                            .stage = Stage::Waiting;
                        cx.notify();
                        None
                    }
                }
            }) {
                Ok(Some(prepared)) => prepared,
                _ => return,
            };
            let result = cx
                .background_executor()
                .spawn(async move { startup::dispatch_startup(&core, prepared) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(state) = this.startup_loading.get_mut(&pane) else {
                    return;
                };
                if !Rc::ptr_eq(&state.identity, &identity)
                    || !matches!(&state.stage, Stage::Cancelling(current) if current == &target)
                {
                    return;
                }
                match result {
                    Ok(()) => {} // The matching live TUI, not the ACK, completes the handoff.
                    Err(crate::agents::ForceTuiFailure::NotSent(_)) => state.stage = Stage::Waiting,
                    Err(crate::agents::ForceTuiFailure::Unconfirmed(_)) => {
                        state.stage = Stage::Unknown(target)
                    }
                }
                this.sync(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn render_startup_loading(&self, pane: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.startup_loading.get(pane) else {
            return div().into_any_element();
        };
        let enabled =
            matches!(state.stage, Stage::Ready(_)) && !self.startup_has_peek(&state.address);
        let pane = pane.to_owned();
        let button = Button::new(SharedString::from(format!("startup-tui-{pane}")))
            .track_focus(&state.focus)
            .accessibility_label("Open in TUI")
            .disabled(!enabled)
            .min_h(ui_scale::length(28.))
            .px(ui_scale::length(8.))
            .rounded(ui_scale::length(4.))
            .border_1()
            .border_color(c("border").opacity(0.))
            .text_color(c(if enabled { "foreground" } else { "muted" }))
            .type_role("settings.help")
            .when(enabled, |b| b.cursor_pointer())
            .hover(|s| s.bg(c("hover")))
            .focus(|s| s.border_color(c("ring")))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_tui_from_loading(&pane, window, cx)
            }))
            .child("Open in TUI");
        div()
            .size_full()
            .occlude()
            .bg(c("surface"))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(ui_scale::length(8.))
                    .child(
                        div()
                            .type_role("settings.label")
                            .text_color(c("muted"))
                            .child(loading_message(&state.stage, state.since.elapsed())),
                    )
                    .child(button)
                    .when(matches!(state.stage, Stage::Unknown(_)), |d| {
                        d.child(
                            div()
                                .type_role("settings.help")
                                .text_color(c("muted"))
                                .child("Switch not confirmed. Check this pane before retrying."),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Stage, cold_tui_settled, saved_gui_starting, startup};
    use serde_json::{Value, json};
    #[test]
    fn uncertain_or_accepted_cancellation_keeps_reservation() {
        let target = startup::test_target("t1", "12345678-1234-4234-8234-123456789abc");
        assert!(!Stage::Waiting.reserved());
        assert!(Stage::Cancelling(target.clone()).reserved());
        assert!(Stage::Unknown(target).reserved());
    }

    #[test]
    fn cold_fallback_needs_fresh_root_pi_and_no_active_handoff() {
        let session = "12345678-1234-4234-8234-123456789abc";
        let mut record = json!({"state":"live", "pid":42, "labels":{
            "herdr.view":"tui", "herdr.pi":json!({"version":1,"pid":42,"session":session}).to_string()}});
        assert!(!cold_tui_settled(&record, 42, Some(session), false));
        assert!(cold_tui_settled(&record, 42, Some(session), true));
        assert!(!cold_tui_settled(&record, 43, Some(session), true));
        assert!(!cold_tui_settled(&record, 42, Some("another"), true));
        record["labels"]["herdr.rpc.transition"] = json!("Opening GUI v2…");
        assert!(!cold_tui_settled(&record, 42, Some(session), true));
        record["labels"]["herdr.rpc.transition"] = json!("");
        record["labels"]["herdr.rpc"] = json!("stale route");
        assert!(!cold_tui_settled(&record, 42, Some(session), true));
    }
    #[test]
    fn cold_loading_hint_accepts_only_the_managed_login_envelope() {
        let command = json!([
            "/usr/bin/node",
            "/package/rpc-pane-runtime.ts",
            "recover",
            "/plans/t1-abcdefab-cdef-4abc-8def-abcdefabcdef.json",
            "tui",
            "{}"
        ]);
        let mut record = json!({"address":"machine/t1", "state":"live", "keep":true, "pid":42, "labels":{}, "recover":command});
        let mut wrapped = vec![
            json!("/bin/sh"),
            json!("/package/login-exec.sh"),
            json!("/bin/bash"),
        ];
        wrapped.extend(record["recover"].as_array().unwrap().iter().cloned());
        record["recover"] = json!(wrapped);
        assert!(saved_gui_starting(&record));
        record["recover"][1] = json!("login-exec.sh");
        assert!(!saved_gui_starting(&record));
        record["recover"][1] = json!("/package/login-exec.sh");
        record["recover"][2] = json!("bash");
        assert!(!saved_gui_starting(&record));
        record["recover"][2] = json!("/bin/bash");
        record["recover"]
            .as_array_mut()
            .unwrap()
            .insert(3, json!("extra"));
        assert!(!saved_gui_starting(&record));
    }

    #[test]
    fn cold_loading_hint_never_accepts_headless_or_other_recovery() {
        let mut record = json!({"address":"machine/t1", "state":"live", "keep":true, "pid":42,
            "recover":["/usr/bin/node", "/package/rpc-pane-runtime.ts", "recover", "/plans/t1-abcdefab-cdef-4abc-8def-abcdefabcdef.json", "tui", "{}"],
            "labels":{}});
        assert!(saved_gui_starting(&record));
        record["labels"]["herdr.rpc.headless"] = json!("true");
        assert!(!saved_gui_starting(&record));
        record["labels"]["herdr.rpc.headless"] = Value::Null;
        record["recover"][4] = json!("headless");
        assert!(!saved_gui_starting(&record));
        record["recover"][4] = json!("tui");
        record["state"] = json!("asleep");
        assert!(!saved_gui_starting(&record));
        record["state"] = json!("live");
        record["keep"] = json!(false);
        assert!(!saved_gui_starting(&record));
    }
}
