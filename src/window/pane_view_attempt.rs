//! The caller gets a final result only when App can verify the destination.
use super::*;

pub(super) const TIMEOUT: Duration = Duration::from_secs(44);

pub(super) struct Attempt {
    pub id: String,
    address: String,
    session: String,
    view: &'static str,
    generation: u64,
    exact: bool,
    pub reply: Option<std::sync::mpsc::Sender<Value>>,
}

pub(super) struct Refusal {
    attempt: Attempt,
    code: String,
}

fn reason(code: &str) -> (&str, &'static str) {
    let message = match code {
        "busy" => "Wait for Pi to finish its turn before switching.",
        "queued" => "Wait for Pi to process its queued messages before switching.",
        "draft" => "Send or clear the current draft before switching.",
        "dialog" => "Answer or close Pi’s open dialog before switching.",
        "switching" => "Wait for the current pane switch to finish.",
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
        _ => {
            return (
                "refused",
                "Pi refused to switch. Check the current pane state before retrying.",
            );
        }
    };
    (code, message)
}

impl AppWindow {
    pub(super) fn refuse_view_attempt(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.begin_view_attempt(pane, address, view, false, window, cx) {
            self.finish_view_attempt(pane, &id, "refused", Some(code), cx);
        }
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
        if let Some(attempt) = self.pane_view_attempts.get(pane) {
            self.reply = Some(json!({"outcome":"refused", "attemptId":attempt.id,
                "code":"switching", "reason":reason("switching").1}));
            return None;
        }
        let session = self
            .live
            .get(address)
            .and_then(crate::agents::pi_label)
            .and_then(|label| Self::owned(&label, "session"));
        let Some(session) = session else {
            self.fail("The pane does not have a saved Pi session.");
            return None;
        };
        let id = format!(
            "{}-{}-{}",
            crate::agents::now_ms(),
            std::process::id(),
            mods::new_overlay_id()
        );
        self.pane_view_refusals.remove(pane);
        self.pane_view_attempts.insert(
            pane.to_owned(),
            Attempt {
                id: id.clone(),
                address: address.to_owned(),
                session,
                view,
                generation: self.core_generation,
                exact,
                reply: None,
            },
        );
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

    pub(super) fn finish_view_attempt(
        &mut self,
        pane: &str,
        id: &str,
        outcome: &'static str,
        code: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self
            .pane_view_attempts
            .get(pane)
            .is_none_or(|attempt| attempt.id != id)
        {
            return;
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
            result["reason"] = json!(message);
            self.pane_view_refusals.insert(
                pane.to_owned(),
                Refusal {
                    attempt,
                    code: code.to_owned(),
                },
            );
        } else if outcome == "failed" {
            result["reason"] = json!("Pi could not switch views. Check the pane before retrying.");
        } else if outcome == "unknown" {
            result["reason"] =
                json!("The switch was not confirmed. Inspect the pane before retrying.");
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
            self.reply = Some(result);
        }
        self.refresh_snapshot_mods(cx);
        cx.notify();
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
        Some(json!({"view":attempt.view, "code":code, "reason":message}))
    }

    pub(super) fn observe_view_attempts(&mut self, cx: &mut Context<Self>) {
        let finished: Vec<_> = self
            .pane_view_attempts
            .iter()
            .filter_map(|(pane, attempt)| {
                let outcome = self.observe_view_attempt(pane, attempt)?;
                Some((pane.clone(), attempt.id.clone(), outcome))
            })
            .collect();
        for (pane, id, outcome) in finished {
            self.finish_view_attempt(&pane, &id, outcome, None, cx);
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

    fn observe_view_attempt(&self, pane: &str, attempt: &Attempt) -> Option<&'static str> {
        if !self.view_identity(pane, attempt) {
            return Some("unknown");
        }
        let record = self.live.get(&attempt.address)?;
        destination_outcome(record, attempt, || self.pane_view_mode(pane))
    }
}

fn destination_outcome(
    record: &Value,
    attempt: &Attempt,
    visible_mode: impl FnOnce() -> &'static str,
) -> Option<&'static str> {
    let labels = &record["labels"];
    let pi = crate::agents::pi_label(record)?;
    if !crate::agents::current_pi(record) {
        return None;
    }
    if pi["session"] != attempt.session {
        return Some("unknown");
    }
    if attempt.exact && labels["herdr.rpc.attempt"] != attempt.id {
        return None;
    }
    if labels["herdr.rpc.transition"]
        .as_str()
        .is_some_and(|value| !value.is_empty())
    {
        return None;
    }
    if attempt.exact
        && labels["herdr.rpc.error"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    {
        return Some("failed");
    }
    let rpc = crate::agents::rpc_pane(record).is_some();
    let ready = if attempt.view == "gui-v2" {
        rpc
    } else {
        !rpc && pi["pid"] == record["pid"] && labels["herdr.view"] == attempt.view
    };
    (ready && visible_mode() == attempt.view).then_some("committed")
}

#[cfg(test)]
mod tests {
    use super::{Attempt, destination_outcome, reason};
    use serde_json::{Value, json};

    fn attempt(view: &'static str) -> Attempt {
        Attempt {
            id: "request".into(),
            address: "t1".into(),
            session: "s1".into(),
            view,
            generation: 1,
            exact: true,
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
        assert_eq!(
            destination_outcome(&core, &attempt("gui-v2"), || "gui-v2"),
            Some("committed")
        );
        assert_eq!(destination_outcome(&core, &attempt("tui"), || "tui"), None);
        core["labels"]["herdr.rpc.attempt"] = json!("older-request");
        assert_eq!(
            destination_outcome(&core, &attempt("gui-v2"), || "gui-v2"),
            None
        );
        let mut core = record(false);
        core["labels"]["herdr.rpc.transition"] = json!("Returning to Pi…");
        assert_eq!(destination_outcome(&core, &attempt("tui"), || "tui"), None);
        core["labels"]["herdr.rpc.transition"] = json!("");
        assert_eq!(
            destination_outcome(&core, &attempt("tui"), || "gui-v2"),
            None
        );
        assert_eq!(
            destination_outcome(&core, &attempt("tui"), || "tui"),
            Some("committed")
        );
    }

    #[test]
    fn distinguishes_correlated_failure_from_an_untrusted_reason_or_stale_session() {
        let mut core = record(false);
        core["labels"]["herdr.rpc.error"] = json!("raw failure should not leave Core");
        assert_eq!(
            destination_outcome(&core, &attempt("gui-v2"), || "tui"),
            Some("failed")
        );
        core["labels"]["herdr.pi"] = json!(r#"{"version":1,"pid":1,"session":"changed"}"#);
        assert_eq!(
            destination_outcome(&core, &attempt("gui-v2"), || "tui"),
            Some("unknown")
        );
        assert_eq!(reason("secret from publisher").0, "refused");
    }
}
