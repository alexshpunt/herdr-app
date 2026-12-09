//! The caller gets a final result only when App can verify the destination.
use super::rpc_recovery::{RendererGeneration, Target};
use super::*;

pub(super) const TIMEOUT: Duration = Duration::from_secs(44);

pub(super) struct Attempt {
    pub id: String,
    address: String,
    session: String,
    view: &'static str,
    generation: u64,
    exact: bool,
    gui_proof: bool,
    source_rpc: Option<(Target, Option<RendererGeneration>)>,
    pub reply: Option<std::sync::mpsc::Sender<Value>>,
}

pub(super) struct Refusal {
    attempt: Attempt,
    code: String,
    legacy_reason: Option<String>,
}

fn reason(code: &str) -> (&str, &'static str) {
    let message = match code {
        "busy" => "Wait for Pi to finish its turn before switching.",
        "queued" => "Wait for Pi to process its queued messages before switching.",
        "draft" => "Send or clear the current draft before switching.",
        "dialog" => "Answer or close Pi’s open dialog before switching.",
        "switching" => "Wait for the current pane switch to finish.",
        "legacy-refusal" => "Pi refused to switch. Check the current pane state before retrying.",
        "hidden-pane" => "Show this pane before switching it to TUI.",
        "wrong-pane" => "GUI v2 can switch only this Pi’s own pane.",
        "terminal-starting" => "Wait for the remote terminal to start before switching.",
        "terminal-running" => {
            "Stop the background terminal or wait for it to finish before switching."
        }
        "terminal-delivering" => {
            "Wait for Pi to receive the background terminal’s completion before switching."
        }
        "background-wait" => "Wait for the background agent wait to finish before switching.",
        "web-search" => "Wait for the background web search to finish before switching.",
        "pending-work" => "Wait for background work to finish before switching.",
        "unavailable" => "GUI v2 is unavailable. Reconnect or use the pane’s recovery action.",
        "warming" => "GUI v2 is still connecting to Pi.",
        "unsaved-session" => "Send a message before switching an unsaved session.",
        "session-folder" => {
            "Reopen the saved session in its own working directory before switching."
        }
        "branch" => "Continue the branch or switch to its latest saved entry first.",
        "model" => "Select a model before switching this Pi to GUI v2.",
        "session-changed" => "Pi’s session changed before the switch.",
        "recovery-confirmation" => "Confirm recovery in the pane to return to TUI.",
        "check-switch-status" => {
            "Check the previous switch in the pane before taking further action."
        }
        _ => {
            return (
                "refused",
                "Pi refused to switch. Check the current pane state before retrying.",
            );
        }
    };
    (code, message)
}

fn attempt_id() -> String {
    format!(
        "{}-{}-{}",
        crate::agents::now_ms(),
        std::process::id(),
        mods::new_overlay_id()
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuiMount {
    Waiting,
    Connected,
    Failed,
    Legacy,
}

type Completion = (&'static str, Option<&'static str>);

impl AppWindow {
    pub(super) fn refuse_view_attempt(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        code: &str,
        cx: &mut Context<Self>,
    ) {
        let id = attempt_id();
        let pending = self.pane_view_attempts.contains_key(pane);
        let (code, message) = reason(if pending { "switching" } else { code });
        self.reply = Some(json!({"outcome":"refused", "attemptId":id, "view":view,
            "code":code, "reason":message}));
        // A preflight refusal is a result even if the pane has not published
        // a saved session. Only the persistent hint needs that identity.
        if !pending && let Some(attempt) = self.view_attempt(id, pane, address, view, false, cx) {
            self.pane_view_refusals.insert(
                pane.to_owned(),
                Refusal {
                    attempt,
                    code: code.to_owned(),
                    legacy_reason: None,
                },
            );
            self.refresh_snapshot_mods(cx);
            cx.notify();
        }
    }

    fn view_attempt(
        &self,
        id: String,
        pane: &str,
        address: &str,
        view: &'static str,
        exact: bool,
        cx: &App,
    ) -> Option<Attempt> {
        let session = self
            .live
            .get(address)
            .and_then(crate::agents::pi_label)
            .and_then(|label| Self::owned(&label, "session"))?;
        let gui_proof = view == "gui-v2"
            && self
                .view_mod("stereo-view")
                .is_some_and(|view| view.hint.rpc_return_results() == Some(3));
        let source_rpc = self
            .rpc_recovery_target(pane)
            .map(|target| (target, self.rpc_renderer(pane, cx)));
        Some(Attempt {
            id,
            address: address.to_owned(),
            session,
            view,
            generation: self.core_generation,
            exact,
            gui_proof,
            source_rpc,
            reply: None,
        })
    }

    pub(super) fn begin_view_attempt(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        exact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.pane_view_attempts.contains_key(pane)
            || self.rpc_view_slot_reserved(pane, address, cx)
        {
            self.refuse_view_attempt(pane, address, view, "switching", cx);
            return None;
        }
        let id = attempt_id();
        let Some(attempt) = self.view_attempt(id.clone(), pane, address, view, exact, cx) else {
            self.fail("The pane does not have a saved Pi session.");
            return None;
        };
        self.pane_view_refusals.remove(pane);
        self.pane_view_attempts.insert(pane.to_owned(), attempt);
        self.reply = Some(json!({"outcome":"switching", "attemptId":id}));
        let pane = pane.to_owned();
        let watched = id.clone();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TIMEOUT).await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.observe_view_attempts(cx);
                this.finish_view_attempt(&pane, &watched, "unknown", None, cx);
            });
        })
        .detach();
        self.refresh_snapshot_mods(cx);
        Some(id)
    }

    pub(super) fn retire_view_attempt(&mut self, pane: &str, cx: &mut Context<Self>) {
        if let Some(id) = self
            .pane_view_attempts
            .get(pane)
            .map(|attempt| attempt.id.clone())
        {
            self.finish_view_attempt(pane, &id, "unknown", None, cx);
        }
    }

    pub(super) fn retire_renderer_bound_view_attempt(
        &mut self,
        pane: &str,
        cx: &mut Context<Self>,
    ) {
        if self
            .pane_view_attempts
            .get(pane)
            .is_some_and(|attempt| attempt.source_rpc.is_some())
        {
            self.retire_view_attempt(pane, cx);
        }
    }

    pub(super) fn finish_legacy_view_refusal(
        &mut self,
        pane: &str,
        id: &str,
        message: &str,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        let message: String = message
            .chars()
            .take(500)
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let message = message.trim();
        self.complete_view_attempt(
            pane,
            id,
            ("refused", Some("legacy-refusal")),
            (!message.is_empty()).then_some(message),
            cx,
        )
    }

    pub(super) fn finish_view_attempt(
        &mut self,
        pane: &str,
        id: &str,
        outcome: &'static str,
        code: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        self.complete_view_attempt(pane, id, (outcome, code), None, cx)
    }

    fn complete_view_attempt(
        &mut self,
        pane: &str,
        id: &str,
        (outcome, code): (&str, Option<&str>),
        legacy_reason: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        if self
            .pane_view_attempts
            .get(pane)
            .is_none_or(|attempt| attempt.id != id)
        {
            return None;
        }
        let mut attempt = self
            .pane_view_attempts
            .remove(pane)
            .expect("matching attempt");
        let reply = attempt.reply.take();
        let mut result = json!({"outcome":outcome, "attemptId":id, "view":attempt.view});
        if outcome == "refused" {
            let (code, message) = reason(code.unwrap_or("refused"));
            result["code"] = json!(code);
            result["reason"] = json!(legacy_reason.unwrap_or(message));
            self.pane_view_refusals.insert(
                pane.to_owned(),
                Refusal {
                    attempt,
                    code: code.to_owned(),
                    legacy_reason: legacy_reason.map(str::to_owned),
                },
            );
        } else if outcome == "failed" {
            result["reason"] = json!("Pi could not switch views. Check the pane before retrying.");
        } else if outcome == "unknown" {
            let message = if code == Some("legacy-renderer") {
                "This Stereo View cannot confirm that GUI v2 mounted. Check the pane before retrying."
            } else {
                "The switch was not confirmed. Inspect the pane before retrying."
            };
            result["reason"] = json!(message);
        }
        if let Some(reply) = reply {
            let _ = reply.send(result.clone());
        }
        // A preflight failure can finish synchronously before control takes the reply.
        if self
            .reply
            .as_ref()
            .is_some_and(|value| value["attemptId"] == id)
        {
            self.reply = Some(result.clone());
        }
        self.refresh_snapshot_mods(cx);
        cx.notify();
        Some(result)
    }

    fn view_identity(&self, pane: &str, attempt: &Attempt) -> bool {
        attempt.generation == self.core_generation
            && self.pane_view_address(pane).as_deref() == Some(attempt.address.as_str())
    }

    pub(super) fn pane_view_refusal(&self, pane: &str) -> Option<Value> {
        let refusal = self.pane_view_refusals.get(pane)?;
        let attempt = &refusal.attempt;
        if !self.view_identity(pane, attempt) || self.pane_view_mode(pane) == attempt.view {
            return None;
        }
        let record = self.live.get(&attempt.address)?;
        let label = crate::agents::pi_label(record)?;
        if label["session"] != attempt.session {
            return None;
        }
        let (code, message) = reason(&refusal.code);
        Some(
            json!({"view":attempt.view, "code":code, "reason":refusal.legacy_reason.as_deref().unwrap_or(message)}),
        )
    }

    pub(super) fn observe_view_attempts(&mut self, cx: &mut Context<Self>) {
        let finished: Vec<_> = self
            .pane_view_attempts
            .iter()
            .filter_map(|(pane, attempt)| {
                let outcome = self.observe_view_attempt(pane, attempt, cx)?;
                Some((pane.clone(), attempt.id.clone(), outcome))
            })
            .collect();
        for (pane, id, (outcome, code)) in finished {
            if outcome == "failed" {
                self.clear_failed_rpc_handoff(&pane, &id);
            }
            self.finish_view_attempt(&pane, &id, outcome, code, cx);
        }
        let cleared: Vec<_> = self
            .pane_view_refusals
            .keys()
            .filter(|pane| self.pane_view_refusal(pane).is_none())
            .cloned()
            .collect();
        if !cleared.is_empty() {
            for pane in cleared {
                self.pane_view_refusals.remove(&pane);
            }
            self.refresh_snapshot_mods(cx);
        }
    }

    fn observe_view_attempt(&self, pane: &str, attempt: &Attempt, cx: &App) -> Option<Completion> {
        if !self.view_identity(pane, attempt) {
            return Some(("unknown", None));
        }
        let record = self.live.get(&attempt.address)?;
        let target = self.rpc_recovery_target(pane);
        if let (Some(target), Some((source, renderer))) = (&target, &attempt.source_rpc) {
            // A real TUI destination may temporarily have no renderer while detaching.
            // Retire only while a GUI v2 route still exists.
            if source != target || (renderer.is_some() && self.rpc_renderer(pane, cx) != *renderer)
            {
                return Some(("unknown", None));
            }
        }
        destination_outcome(
            record,
            attempt,
            || self.pane_view_mode(pane),
            || {
                let Some(target) = target else {
                    return GuiMount::Waiting;
                };
                if !attempt.gui_proof {
                    GuiMount::Legacy
                } else if self.rpc_mount_failed(pane, &target, cx) {
                    GuiMount::Failed
                } else if self.rpc_mount_confirmed(pane, &target, cx) {
                    GuiMount::Connected
                } else {
                    GuiMount::Waiting
                }
            },
        )
    }
}

pub(super) fn exact_view_failed(record: &Value, id: &str) -> bool {
    let labels = &record["labels"];
    labels["herdr.rpc.attempt"] == id
        && labels["herdr.rpc.transition"]
            .as_str()
            .is_none_or(str::is_empty)
        && labels["herdr.rpc.error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
}

fn destination_outcome(
    record: &Value,
    attempt: &Attempt,
    visible_mode: impl FnOnce() -> &'static str,
    gui_mount: impl FnOnce() -> GuiMount,
) -> Option<Completion> {
    let labels = &record["labels"];
    let pi = crate::agents::pi_label(record)?;
    if !crate::agents::current_pi(record) {
        return None;
    }
    if pi["session"] != attempt.session {
        return Some(("unknown", None));
    }
    if attempt.exact {
        if labels["herdr.rpc.attempt"] != attempt.id {
            return None;
        }
        if exact_view_failed(record, &attempt.id) {
            return Some(("failed", None));
        }
    }
    if labels["herdr.rpc.transition"]
        .as_str()
        .is_some_and(|value| !value.is_empty())
    {
        return None;
    }
    let rpc = crate::agents::rpc_pane(record).is_some();
    if visible_mode() != attempt.view {
        return None;
    }
    if attempt.view == "gui-v2" {
        if !rpc {
            return None;
        }
        return match gui_mount() {
            GuiMount::Connected => Some(("committed", None)),
            GuiMount::Failed => Some(("refused", Some("unavailable"))),
            GuiMount::Legacy => Some(("unknown", Some("legacy-renderer"))),
            GuiMount::Waiting => None,
        };
    }
    (!rpc && pi["pid"] == record["pid"] && labels["herdr.view"] == attempt.view)
        .then_some(("committed", None))
}

#[cfg(test)]
mod tests {
    use super::{Attempt, GuiMount, destination_outcome, reason};
    use serde_json::{Value, json};

    fn attempt(view: &'static str) -> Attempt {
        Attempt {
            id: "request".into(),
            address: "t1".into(),
            session: "s1".into(),
            view,
            generation: 1,
            exact: true,
            gui_proof: true,
            source_rpc: None,
            reply: None,
        }
    }

    fn record(rpc: bool) -> Value {
        let mut pi = json!({"version":1,"pid":1,"session":"s1"});
        let mut labels = json!({"herdr.rpc.attempt":"request","herdr.view":"tui"});
        if rpc {
            pi["pid"] = json!(2);
            pi["rpcOwner"] = json!(1);
            labels["herdr.view"] = json!("gui-v2");
            labels["herdr.rpc"] = json!(
                json!({"version":1,"owner":1,"pid":2,"session":"s1",
                "socket":"/tmp/pi-rpc-preview-abc123/s"})
                .to_string()
            );
        }
        labels["herdr.pi"] = json!(pi.to_string());
        json!({"state":"live","pid":1,"labels":labels})
    }

    #[test]
    fn commits_only_the_matching_route_in_its_destination_mode() {
        let mut core = record(true);
        let gui = attempt("gui-v2");
        let destination = |mount| destination_outcome(&core, &gui, || "gui-v2", || mount);
        assert_eq!(destination(GuiMount::Waiting), None);
        assert_eq!(
            destination(GuiMount::Failed),
            Some(("refused", Some("unavailable")))
        );
        assert_eq!(destination(GuiMount::Connected), Some(("committed", None)));
        assert_eq!(
            destination(GuiMount::Legacy),
            Some(("unknown", Some("legacy-renderer")))
        );
        assert_eq!(
            destination_outcome(&core, &attempt("tui"), || "tui", || unreachable!()),
            None
        );
        core["labels"]["herdr.rpc.attempt"] = json!("older-request");
        assert_eq!(
            destination_outcome(&core, &gui, || "gui-v2", || GuiMount::Connected),
            None
        );
        let mut core = record(false);
        core["labels"]["herdr.rpc.transition"] = json!("Returning to Pi…");
        let tui = attempt("tui");
        assert_eq!(
            destination_outcome(&core, &tui, || "tui", || unreachable!()),
            None
        );
        core["labels"]["herdr.rpc.transition"] = json!("");
        assert_eq!(
            destination_outcome(&core, &tui, || "gui-v2", || unreachable!()),
            None
        );
        assert_eq!(
            destination_outcome(&core, &tui, || "tui", || unreachable!()),
            Some(("committed", None))
        );
    }

    #[test]
    fn distinguishes_correlated_failure_from_an_untrusted_reason_or_stale_session() {
        let mut core = record(false);
        core["labels"]["herdr.rpc.error"] = json!("raw failure should not leave Core");
        let gui = attempt("gui-v2");
        assert_eq!(
            destination_outcome(&core, &gui, || "tui", || unreachable!()),
            Some(("failed", None))
        );
        core["labels"]["herdr.pi"] = json!(r#"{"version":1,"pid":1,"session":"changed"}"#);
        assert_eq!(
            destination_outcome(&core, &gui, || "tui", || unreachable!()),
            Some(("unknown", None))
        );
        assert_eq!(reason("secret from publisher").0, "refused");
    }
}
