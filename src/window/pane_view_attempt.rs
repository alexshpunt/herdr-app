//! The caller gets a final result only when App can verify the destination.
use super::rpc_recovery::{RendererGeneration, Target};
use super::*;

#[cfg(test)]
pub(super) use crate::commands::LEGACY_PANE_VIEW_TIMEOUT as TIMEOUT;
pub(super) const SWITCHING_REASON: &str = "Wait for the current pane switch to finish.";

type ViewReply = std::sync::mpsc::Sender<Value>;
const CAPABILITY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone)]
struct SwitchReviewAction {
    reference: String,
    generation: String,
}

fn switch_causes(value: &Value) -> Option<(bool, Vec<String>)> {
    if value["outcome"] != "pane-switch-causes" {
        return None;
    }
    let causes = value["causes"].as_array()?;
    if causes.is_empty() || causes.len() > 40 {
        return None;
    }
    let mut question = false;
    let mut reviews = Vec::new();
    for cause in causes {
        match cause["type"].as_str()? {
            "question" if cause.as_object()?.len() == 1 => question = true,
            "review" if cause.as_object()?.len() == 2 => {
                let generation = cause["token"].as_str()?;
                let id = uuid::Uuid::parse_str(generation).ok()?;
                if id.to_string() != generation
                    || id.get_version_num() != 4
                    || id.get_variant() != uuid::Variant::RFC4122
                    || reviews.iter().any(|item| item == generation)
                {
                    return None;
                }
                reviews.push(generation.to_owned());
            }
            _ => return None,
        }
    }
    Some((question, reviews))
}

// The tree reads this exact label. Refuse ambiguous, malformed or replaced rows.

fn switch_review_owned(record: &Value, session: &str, generation: &str) -> Option<Value> {
    let label: Value =
        serde_json::from_str(record["labels"]["herdr.plannotator.reviews"].as_str()?).ok()?;
    if label["version"] != 1 {
        return None;
    }
    let rows = label["reviews"].as_array()?;
    let mut matches = rows.iter().filter(|row| row["generation"] == generation);
    let row = matches.next()?;
    let id = row["id"].as_str()?;
    let parsed = url::Url::parse(row["url"].as_str()?).ok()?;
    let file_count = row.get("fileCount")?;
    if matches.next().is_some()
        || id.trim().is_empty()
        || rows
            .iter()
            .filter(|other| other["id"].as_str() == Some(id))
            .count()
            != 1
        || row["session"] != session
        || row["title"].as_str()?.trim().is_empty()
        || !(file_count.is_null()
            || file_count
                .as_u64()
                .is_some_and(|count| count <= 9_007_199_254_740_991))
        || !matches!(row["waitsFor"].as_str(), Some("feedback" | "approve"))
        || time::OffsetDateTime::parse(
            row["createdAt"].as_str()?,
            &time::format_description::well_known::Rfc3339,
        )
        .is_err()
        || !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(row.clone())
}

pub(super) struct RecentReturn {
    address: String,
    session: String,
    generation: u64,
    root: u64,
    at: std::time::Instant,
}

pub(super) struct CapabilityWait {
    id: String,
    writer: Writer,
}

#[derive(Clone, PartialEq)]
struct Writer {
    root: u64,
    pid: u64,
    rpc: Option<Target>,
    renderer: Option<RendererGeneration>,
    profile: Option<String>,
    helper: Option<String>,
}

pub(super) struct QueuedView {
    id: String,
    parent: String,
    view: &'static str,
    person: bool,
    writer: Writer,
    reply: Option<ViewReply>,
}

pub(super) struct Correlation {
    pub exact: bool,
    pub followup_id: Option<String>,
    pub person: bool,
}

pub(super) struct Attempt {
    pub id: String,
    address: String,
    session: String,
    view: &'static str,
    generation: u64,
    exact: bool,
    gui_proof: bool,
    source_rpc: Option<(Target, Option<RendererGeneration>)>,
    source_root: Option<u64>,
    entry_acknowledged: bool,
    pub(super) person: bool,
    writer: Option<Writer>,
    pub reply: Option<ViewReply>,
}

pub(super) struct Refusal {
    attempt: Attempt,
    code: String,
    reason_override: Option<String>,
    proof: Option<String>,
    actions: Vec<SwitchReviewAction>,
}

fn reason(code: &str) -> (&str, &'static str) {
    let message = match code {
        "busy" => "Wait for Pi to finish its turn before switching.",
        "queued" => "Wait for Pi to process its queued messages before switching.",
        "draft" => "Send or clear the current draft before switching.",
        "dialog" => "Answer or close Pi’s open dialog before switching.",
        "switching" => SWITCHING_REASON,
        "superseded" => "A newer view selection replaced this request.",
        "legacy-refusal" => "Pi refused to switch. Check the current pane state before retrying.",
        "hidden-pane" => "Show this pane before switching it to TUI.",
        "headless-rpc" => "Direct RPC agents cannot yet switch to the terminal or GUI v1.",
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
        "stereo-reload" => "Reload Pi to update GUI v2: run /reload in the terminal.",
        "capability-wait" => {
            "Stereo View did not confirm it is ready after returning to TUI. Try again."
        }
        "capability-wait-identity" => {
            "Pi’s process, session, connection or pane changed while waiting for Stereo View. Try again."
        }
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
        "unsupported-peek" => "Open the helper as a tab to recover it.",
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

/// Decode only known, non-secret handoff diagnostics from the helper.
fn handoff_diagnostic(value: &Value) -> Option<String> {
    if value["stage"] == "handoff" && value["reasonCode"] == "internal" {
        let stage = match value["handoffStage"].as_str() {
            Some("owner") => " at stage owner",
            Some("readiness") => " at stage readiness",
            Some("fence-prepare") => " at stage fence-prepare",
            Some("stereo-stage") => " at stage stereo-stage",
            Some("fence-commit") => " at stage fence-commit",
            Some("cleanup") => " at stage cleanup",
            Some("shutdown") => " at stage shutdown",
            _ => "",
        };
        return Some(format!(
            "Pi handoff: internal error{stage}. The switch may have completed; inspect the pane before retrying."
        ));
    }
    if value["stage"] == "helper"
        && value["reasonCode"] == "helper-silent"
        && value["seconds"] == 10
    {
        let stage = match value["helperStage"].as_str()? {
            "helper" => "helper",
            "starting" => "starting",
            "identity" => "identity",
            "sampling" => "sampling",
            "waiting" => "waiting",
            _ => return None,
        };
        return Some(format!(
            "Pi handoff helper: silent for 10 s at stage {stage}. The switch may have completed; inspect the pane before retrying."
        ));
    }
    if value["stage"] != "startup" {
        return None;
    }
    let detail = match value["reasonCode"].as_str()? {
        "stalled" if value["seconds"] == 10 => "no Pi activity for 10 s",
        "identity-lost" => "Pi process identity changed",
        "exited" => "Pi process exited",
        "unavailable" => "Pi process activity is unavailable",
        "transport" => "connection to Pi was lost",
        _ => return None,
    };
    Some(format!(
        "Pi handoff startup: {detail}. The switch may have completed; inspect the pane before retrying."
    ))
}

#[cfg(test)]
mod diagnostic_tests {
    use super::handoff_diagnostic;
    use super::{switch_causes, switch_review_owned};
    use serde_json::{Value, json};

    #[test]
    fn switch_cause_and_row_validation_fail_closed() {
        let token = "11111111-1111-4111-8111-111111111111";
        let cause = json!({"outcome":"pane-switch-causes","causes":[{"type":"question"},{"type":"review","token":token}]});
        assert_eq!(switch_causes(&cause), Some((true, vec![token.to_owned()])));
        assert!(switch_causes(&json!({"outcome":"pane-switch-causes","causes":[{"type":"review","token":token},{"type":"review","token":token}]})).is_none());
        assert!(switch_causes(&json!({"outcome":"pane-switch-causes","causes":[{"type":"review","token":"11111111-1111-4111-0111-111111111111"}]})).is_none());
        assert!(
            switch_causes(&json!({"outcome":"pane-switch-causes","causes":[{"type":"unknown"}]}))
                .is_none()
        );
        let row = json!({"id":"review", "url":"http://127.0.0.1:42", "session":"s", "generation":token, "title":"Plan", "fileCount":null, "waitsFor":"approve", "createdAt":"2026-01-01T00:00:00Z"});
        let record = |rows: Vec<Value>| json!({"labels":{"herdr.plannotator.reviews":json!({"version":1,"reviews":rows}).to_string()}});
        assert_eq!(
            switch_review_owned(&record(vec![row.clone()]), "s", token),
            Some(row.clone())
        );
        assert!(switch_review_owned(&record(vec![row.clone()]), "other", token).is_none());
        let mut duplicate_id = row.clone();
        duplicate_id["generation"] = json!("22222222-2222-4222-8222-222222222222");
        assert!(
            switch_review_owned(&record(vec![row.clone(), duplicate_id]), "s", token).is_none()
        );
        for (field, invalid) in [
            ("createdAt", json!("not-a-date")),
            ("waitsFor", json!("unknown")),
            ("url", json!("file:///tmp/other")),
            ("fileCount", json!(-1)),
        ] {
            let mut malformed = row.clone();
            malformed[field] = invalid;
            assert!(
                switch_review_owned(&record(vec![malformed]), "s", token).is_none(),
                "{field}"
            );
        }
        assert!(switch_review_owned(&record(vec![row.clone(), row]), "s", token).is_none());
    }

    #[test]
    fn legacy_entry_timer_tracks_current_pi_liveness_capability() {
        let mut pi = json!({"version":1,"pid":7,"session":"s1"});
        let mut record = json!({"state":"live","pid":1,"foreground":{"pid":7,"argv":["pi"]},
            "labels":{"herdr.pi":pi.to_string()}});
        assert!(super::needs_legacy_entry_timer(true, &record));
        pi["handoffLiveness"] = json!(1);
        record["labels"]["herdr.pi"] = json!(pi.to_string());
        assert!(!super::needs_legacy_entry_timer(true, &record));
        assert!(super::needs_legacy_entry_timer(false, &record));
        record["foreground"]["pid"] = json!(8);
        assert!(super::needs_legacy_entry_timer(true, &record));
    }
    #[test]
    fn internal_handoff_diagnostics_include_only_allowlisted_stages() {
        for stage in [
            "owner",
            "readiness",
            "fence-prepare",
            "stereo-stage",
            "fence-commit",
            "cleanup",
            "shutdown",
        ] {
            let message = handoff_diagnostic(
                &json!({"stage":"handoff", "reasonCode":"internal", "handoffStage":stage}),
            )
            .unwrap();
            assert!(message.contains(&format!("at stage {stage}")));
            assert!(message.contains("inspect the pane"));
        }
        for stage in [json!("secret-fixture"), json!(null), json!(17)] {
            let message = handoff_diagnostic(
                &json!({"stage":"handoff", "reasonCode":"internal", "handoffStage":stage}),
            )
            .unwrap();
            assert!(!message.contains("secret-fixture"));
            assert!(!message.contains("at stage"));
        }
    }
    #[test]
    fn silent_helper_diagnostic_accepts_only_known_stages_and_timeout() {
        for stage in ["helper", "starting", "identity", "sampling", "waiting"] {
            let response = json!({"outcome":"unknown", "stage":"helper", "reasonCode":"helper-silent",
                                  "seconds":10, "helperStage":stage, "untrusted":"secret-fixture"});
            let reason = handoff_diagnostic(&response).expect("known helper stage");
            assert!(reason.contains(&format!("stage {stage}")));
            assert!(reason.contains("inspect the pane"));
            assert!(!reason.contains("secret-fixture"));
        }
        for stage in [json!("secret-fixture"), json!(null), json!(10)] {
            assert!(
                handoff_diagnostic(&json!({"stage":"helper", "reasonCode":"helper-silent",
                "seconds":10, "helperStage":stage}))
                .is_none()
            );
        }
        for seconds in [json!(9), json!(11), json!("10"), json!(null)] {
            assert!(
                handoff_diagnostic(&json!({"stage":"helper", "reasonCode":"helper-silent",
                "seconds":seconds, "helperStage":"starting"}))
                .is_none()
            );
        }
        assert!(
            handoff_diagnostic(&json!({"stage":"startup", "reasonCode":"helper-silent",
            "seconds":10, "helperStage":"starting"}))
            .is_none()
        );
        assert!(handoff_diagnostic(&json!({"stage":"helper", "reasonCode":"exited"})).is_none());
    }

    #[test]
    fn startup_diagnostics_accept_only_known_codes_without_echoing_untrusted_fields() {
        for code in [
            "stalled",
            "identity-lost",
            "exited",
            "unavailable",
            "transport",
        ] {
            let response = json!({"outcome":"unknown", "stage":"startup", "reasonCode":code,
                                  "seconds":10, "untrusted":"secret-fixture"});
            let reason = handoff_diagnostic(&response).expect("known code");
            assert!(!reason.contains("secret-fixture"));
            assert!(reason.contains("inspect the pane"));
        }
        assert!(
            handoff_diagnostic(&json!({"stage":"startup", "reasonCode":"stalled", "seconds":9}))
                .is_none()
        );
        assert!(
            handoff_diagnostic(&json!({"stage":"startup", "reasonCode":"secret-fixture"}))
                .is_none()
        );
        assert!(
            handoff_diagnostic(&json!({"stage":"secret-fixture", "reasonCode":"exited"})).is_none()
        );
        assert!(handoff_diagnostic(&json!({"stage":"handoff", "reasonCode":"internal"})).is_some());
    }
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

impl QueuedView {
    fn result(&self, outcome: &str, code: &str, message: &str) -> Value {
        json!({"outcome":outcome,"attemptId":self.id,"view":self.view,"code":code,"reason":message})
    }

    fn supersede(self) {
        let (code, message) = reason("superseded");
        if let Some(reply) = &self.reply {
            let _ = reply.send(self.result("refused", code, message));
        }
    }

    fn cancel(self, app: &mut AppWindow, window: &mut Window, cx: &mut Context<AppWindow>) {
        let result = self.result(
            "unknown",
            "pane-changed",
            "The switch was not confirmed for this Pi. Check the pane before retrying.",
        );
        if let Some(reply) = self.reply {
            let _ = reply.send(result);
        } else if self.person {
            app.show_command_failure("pane.view", &result, window, cx);
        }
    }
}

impl Writer {
    fn same_scope(&self, other: &Self) -> bool {
        self.root == other.root && self.profile == other.profile && self.helper == other.helper
    }

    fn same_route(&self, other: &Self) -> bool {
        self.pid == other.pid
            && self.rpc == other.rpc
            && self
                .renderer
                .is_none_or(|renderer| other.renderer == Some(renderer))
    }
}
impl AppWindow {
    pub(super) fn refuse_peek_view(&mut self, view: &'static str) {
        let (code, message) = reason("unsupported-peek");
        // A peek has no model pane. Report a result, but do not register an
        // attempt or leave a refusal hint on the tab behind the overlay.
        self.reply = Some(json!({"outcome":"refused", "attemptId":attempt_id(),
            "view":view, "code":code, "reason":message}));
    }

    pub(super) fn switch_pane_view(
        &mut self,
        a: &Value,
        person: bool,
        followup_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requested = Self::arg(a, "view");
        let pane = match self.pane_view_target(a) {
            Ok(pane) => pane,
            Err(PaneViewTargetError::Peek) => {
                let view = match requested {
                    Some("tui") => "tui",
                    Some("gui") => "gui",
                    Some("gui-v2") => "gui-v2",
                    Some("toggle")
                        if self.peek().is_some_and(|(_, peek)| {
                            self.pane_view_mode(&peek.pane) == "gui-v2"
                        }) =>
                    {
                        "tui"
                    }
                    Some("toggle") => "gui",
                    _ => return self.fail("Choose GUI v2, GUI v1 or TUI."),
                };
                return self.refuse_peek_view(view);
            }
            Err(PaneViewTargetError::Missing) => return self.fail("no such terminal pane"),
        };
        // A person's explicit choice supersedes the not-yet-dispatched default.
        if person {
            self.cancel_fresh_pi_loading(&pane, window, cx);
        }
        let Some(address) = self
            .pane_view_address(&pane)
            .filter(|a| self.live.contains_key(a))
        else {
            return self.fail("no running terminal in pane");
        };
        let recover = match a.get("recover") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            _ => return self.fail("recover must be a boolean"),
        };
        if recover && requested != Some("tui") {
            return self.fail("recover requires view: tui");
        }
        // This label records the launch mode, unlike the transient broker route.
        // A marked TUI fallback is not an RPC pane and keeps its normal switches.
        if self.live[&address]["labels"]["herdr.rpc.headless"] == "true" {
            let view = match requested {
                Some("gui") => Some("gui"),
                Some("tui" | "toggle") => Some("tui"),
                _ => None,
            };
            if let Some(view) = view {
                return self.refuse_view_attempt(&pane, &address, view, "headless-rpc", cx);
            }
        }
        // A confirmation or dispatched Force reserves the pane independently
        // of the ordinary pending-intent queue. Never replay a competing view
        // request after the user has been asked to consent.
        if self.rpc_view_slot_reserved(&pane, &address, cx)
            || self.startup_address_reserved(&address)
        {
            let view = match requested {
                Some("gui-v2") => "gui-v2",
                Some("gui") => "gui",
                Some("tui" | "toggle") => "tui",
                _ => return self.fail("Choose GUI v2, GUI v1 or TUI."),
            };
            return self.refuse_view_attempt(&pane, &address, view, "switching", cx);
        }
        if !recover && followup_id.is_none() && self.queue_pane_view(&pane, requested, person, cx) {
            return;
        }
        let record = &self.live[&address];
        let rpc = crate::agents::rpc_pane(record).is_some();
        let transition = gui_v2_transition(record).or_else(|| {
            (!rpc && self.pane_view_attempts.contains_key(&pane)).then_some(SWITCHING_REASON)
        });
        if let Some(reason) = transition {
            let view = match requested {
                Some("gui-v2") => "gui-v2",
                Some("tui") => "tui",
                Some("gui") => "gui",
                Some("toggle") if rpc || self.pane_view_mode(&pane) == "gui" => "tui",
                Some("toggle") => "gui-v2",
                _ => return self.fail("Choose GUI v2, GUI v1 or TUI."),
            };
            let reason = reason.to_owned();
            return self.refuse_view_attempt_with_reason(
                &pane,
                &address,
                view,
                "switching",
                Some(&reason),
                cx,
            );
        }
        if rpc {
            let mode = match requested {
                Some("gui-v2") => {
                    // No new handoff: verify the current route's renderer before replying.
                    if self
                        .begin_view_attempt(
                            &pane,
                            &address,
                            "gui-v2",
                            Correlation {
                                exact: false,
                                followup_id,
                                person,
                            },
                            window,
                            cx,
                        )
                        .is_some()
                    {
                        self.observe_view_attempts(window, cx);
                    }
                    return;
                }
                Some("gui") => "gui",
                Some("tui" | "toggle") => "tui",
                _ => return self.fail("Choose GUI v2, GUI v1 or TUI."),
            };
            if mode == "tui" && !self.pane_in_shown_tab(&pane) {
                return self.refuse_view_attempt(&pane, &address, mode, "hidden-pane", cx);
            }
            return self.request_rpc_return(pane, mode, recover, followup_id, person, window, cx);
        }
        if recover {
            return self.fail("No current GUI v2 Pi in this pane.");
        }
        let toggle_from_gui = requested == Some("toggle") && self.pane_view_mode(&pane) == "gui";
        let wants_gui_v2 =
            requested == Some("gui-v2") || (requested == Some("toggle") && !toggle_from_gui);
        let use_gui_v2 = if wants_gui_v2 {
            match self.gui_v2_unavailable(&pane, &address, record, cx) {
                None => true,
                Some((code, reason)) if requested == Some("gui-v2") || code == "stereo-reload" => {
                    if code == "stereo-reload"
                        && self.wait_for_return_capability(
                            &pane,
                            &address,
                            person,
                            followup_id.clone(),
                            window,
                            cx,
                        )
                    {
                        return;
                    }
                    return self.refuse_view_attempt_with_reason(
                        &pane,
                        &address,
                        "gui-v2",
                        code,
                        Some(&reason),
                        cx,
                    );
                }
                Some(_) => false,
            }
        } else {
            false
        };
        if use_gui_v2 {
            return self.request_gui_v2_entry(pane, address, person, followup_id, window, cx);
        }
        let mode = match requested {
            Some("gui") => "gui",
            Some("tui") => "tui",
            Some("toggle") if toggle_from_gui => "tui",
            Some("toggle") => "gui",
            _ => return self.fail("pane.view view is gui, tui or toggle"),
        };
        if let Some(id) = followup_id {
            if self.pane_view_mode(&pane) == mode && self.pane_view_choice(&pane) == mode {
                self.reply = Some(json!({"outcome":"committed","attemptId":id,"view":mode}));
                return;
            }
            if self
                .begin_view_attempt(
                    &pane,
                    &address,
                    mode,
                    Correlation {
                        exact: false,
                        followup_id: Some(id),
                        person,
                    },
                    window,
                    cx,
                )
                .is_none()
            {
                return;
            }
        }
        self.written_views.insert(address.clone(), mode.to_owned());
        self.write_pane_view(address, window, cx);
        self.sync(window, cx);
    }

    pub(super) fn can_wait_for_return_capability(
        &self,
        pane: &str,
        address: &str,
        cx: &App,
    ) -> bool {
        let Some(record) = self.live.get(address) else {
            return false;
        };
        let Some(recent) = self.pane_view_recent_returns.get(pane) else {
            return false;
        };
        missing_switch_capability(record)
            && recent.at.elapsed() < CAPABILITY_WAIT
            && recent.address == address
            && recent.generation == self.core_generation
            && record["pid"].as_u64() == Some(recent.root)
            && crate::agents::pi_label(record).is_some_and(|pi| pi["session"] == recent.session)
            && self
                .view_writer(pane, address, &recent.session, cx)
                .is_some()
    }

    fn wait_for_return_capability(
        &mut self,
        pane: &str,
        address: &str,
        person: bool,
        followup_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_wait_for_return_capability(pane, address, cx) {
            return false;
        }
        let recent = &self.pane_view_recent_returns[pane];
        let Some(writer) = self.view_writer(pane, address, &recent.session, cx) else {
            return false;
        };
        let exact = self.rpc_probe_version(cx) == Some(3);
        let Some(id) = self.begin_gui_entry_attempt(
            pane,
            address,
            Correlation {
                exact,
                followup_id,
                person,
            },
            window,
            cx,
        ) else {
            return true;
        };
        self.pane_view_capability_waits.insert(
            pane.to_owned(),
            CapabilityWait {
                id: id.clone(),
                writer,
            },
        );
        let pane = pane.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(CAPABILITY_WAIT).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.observe_capability_waits(window, cx);
                if this
                    .pane_view_capability_waits
                    .get(&pane)
                    .is_some_and(|wait| wait.id == id)
                {
                    this.finish_view_attempt(
                        &pane,
                        &id,
                        "refused",
                        Some("capability-wait"),
                        window,
                        cx,
                    );
                }
            });
        })
        .detach();
        true
    }

    fn observe_capability_waits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<_> = self.pane_view_capability_waits.keys().cloned().collect();
        for pane in panes {
            let Some(wait) = self.pane_view_capability_waits.get(&pane) else {
                continue;
            };
            let Some(attempt) = self.pane_view_attempts.get(&pane) else {
                self.pane_view_capability_waits.remove(&pane);
                continue;
            };
            let id = wait.id.clone();
            let address = attempt.address.clone();
            let exact = attempt.exact;
            let identity_ok = attempt.id == id
                && self.view_identity(&pane, attempt)
                && self
                    .view_writer(&pane, &address, &attempt.session, cx)
                    .as_ref()
                    == Some(&wait.writer);
            if !identity_ok {
                self.finish_view_attempt(
                    &pane,
                    &id,
                    "refused",
                    Some("capability-wait-identity"),
                    window,
                    cx,
                );
                continue;
            }
            let record = &self.live[&address];
            let admission = self.gui_v2_unavailable_without_attempt(&pane, &address, record, cx);
            // A stale or incomplete capability is not ready yet, including one
            // advertised by an old process. Keep waiting for this writer's contract.
            if admission
                .as_ref()
                .is_some_and(|(code, _)| *code == "stereo-reload")
            {
                continue;
            }
            if let Some((code, _)) = admission {
                self.finish_view_attempt(&pane, &id, "refused", Some(code), window, cx);
            } else {
                self.pane_view_capability_waits.remove(&pane);
                self.dispatch_gui_v2_entry(pane, address, id, exact, window, cx);
            }
        }
    }

    fn request_gui_v2_entry(
        &mut self,
        pane: String,
        address: String,
        person: bool,
        followup_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let exact = self.rpc_probe_version(cx) == Some(3);
        let Some(id) = self.begin_gui_entry_attempt(
            &pane,
            &address,
            Correlation {
                exact,
                followup_id,
                person,
            },
            window,
            cx,
        ) else {
            return;
        };
        self.dispatch_gui_v2_entry(pane, address, id, exact, window, cx);
    }

    fn dispatch_gui_v2_entry(
        &mut self,
        pane: String,
        address: String,
        id: String,
        exact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let record = self.live[&address].clone();
        let core = self.core.clone();
        if needs_legacy_entry_timer(exact, &record) {
            self.start_legacy_view_timer(&pane, &id, window, cx);
        }
        let mut wire = json!({"action":"pane-rpc", "resultVersion":3});
        if exact {
            wire["attemptId"] = json!(id);
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::agents::pi_request(&core, &address, &record, wire) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(value) = result {
                    match value["outcome"].as_str() {
                        Some("legacy-refused") => this.finish_legacy_view_refusal(
                            &pane,
                            &id,
                            value["reason"].as_str().unwrap_or_default(),
                            window,
                            cx,
                        ),
                        Some("refused") => this.finish_proven_view_refusal(
                            &pane,
                            &id,
                            value["code"].as_str(),
                            exact.then_some(id.as_str()),
                            window,
                            cx,
                        ),
                        Some("failed") => {
                            this.finish_view_attempt(&pane, &id, "failed", None, window, cx)
                        }
                        Some("unknown") => {
                            this.observe_view_attempts(window, cx);
                            let message = handoff_diagnostic(&value).unwrap_or_else(||
                                "Pi handoff startup: unconfirmed transport. The switch may have completed; inspect the pane before retrying.".to_owned());
                            tracing::warn!(reason = %message, "Pi view handoff unconfirmed");
                            this.complete_view_attempt(&pane, &id, ("unknown", None), Some(&message), None, window, cx)
                        }
                        Some("switching") => {
                            this.acknowledge_gui_entry(&pane, &id, window, cx);
                            None
                        }
                        // A source reservation or lost reply does not prove whether the destination attached.
                        _ => {
                            this.observe_view_attempts(window, cx);
                            None
                        }
                    };
                } else {
                    // A transport failure can happen after the Pi committed the handoff.
                    // Finish promptly, but never report a refusal or retry automatically.
                    this.observe_view_attempts(window, cx);
                    let message = "Pi handoff transport: connection or helper failed. The switch may have completed; inspect the pane before retrying.";
                    tracing::warn!(stage = "transport", reason = message, "Pi view handoff unconfirmed");
                    this.complete_view_attempt(&pane, &id, ("unknown", None), Some(message), None, window, cx);
                }
            });
        })
        .detach();
    }

    fn view_writer(&self, pane: &str, address: &str, session: &str, cx: &App) -> Option<Writer> {
        if self.swapped.contains_key(pane)
            || self.model.address_of(pane).as_deref() != Some(address)
        {
            return None;
        }
        let record = self.live.get(address)?;
        let label = crate::agents::pi_label(record)?;
        let root = record["pid"].as_u64()?;
        let pid = label["pid"].as_u64()?;
        let rpc = self.rpc_recovery_target(pane);
        if record["state"] != "live"
            || record["keep"] != true
            || label["session"] != session
            || (pid != root && rpc.is_none())
        {
            return None;
        }
        let renderer = rpc.as_ref().and_then(|_| self.rpc_renderer(pane, cx));
        Some(Writer {
            root,
            pid,
            rpc,
            renderer,
            profile: writer_profile(record),
            // Managed IPC lives inside the Pi profile even when no target label is available.
            helper: Self::owned(&label, "request"),
        })
    }

    fn queued_writer(
        &self,
        pane: &str,
        attempt: &Attempt,
        from: &Writer,
        cx: &App,
    ) -> Option<Writer> {
        if !self.view_identity(pane, attempt) {
            return None;
        }
        let writer = self.view_writer(pane, &attempt.address, &attempt.session, cx)?;
        if !from.same_scope(&writer) {
            return None;
        }
        // Only a correlated destination may replace the captured writer. A
        // stale Core label or another renderer generation cannot inherit intent.
        let moved_to_destination = attempt.exact
            && from.rpc.is_some() != writer.rpc.is_some()
            && self.pane_view_mode(pane) == attempt.view
            && self.live[&attempt.address]["labels"]["herdr.rpc.attempt"] == attempt.id;
        (from.same_route(&writer) || moved_to_destination).then_some(writer)
    }

    fn intent_writer(&self, pane: &str, attempt: &Attempt, cx: &App) -> Option<Writer> {
        let from = attempt.writer.as_ref()?;
        if let Some(writer) = self.queued_writer(pane, attempt, from, cx) {
            return Some(writer);
        }
        // During a correlated replacement Core can publish the root before it
        // has a live Pi route to bind. Keep the predecessor's identity until
        // settlement, rather than borrowing a different writer.
        if !attempt.exact
            || !self.view_identity(pane, attempt)
            || self.swapped.contains_key(pane)
            || self
                .view_writer(pane, &attempt.address, &attempt.session, cx)
                .is_some()
        {
            return None;
        }
        let record = self.live.get(&attempt.address)?;
        (record["state"] == "live"
            && record["keep"] == true
            && record["pid"].as_u64() == Some(from.root)
            && writer_profile(record) == from.profile
            && record["labels"]["herdr.rpc.attempt"] == attempt.id
            && gui_v2_transition(record).is_some()
            && crate::agents::pi_label(record).is_none_or(|pi| {
                pi["session"] == attempt.session && Self::owned(&pi, "request") == from.helper
            }))
        .then(|| from.clone())
    }

    pub(super) fn can_queue_pane_view(&self, pane: &str, cx: &App) -> bool {
        self.pane_view_attempts
            .get(pane)
            .is_some_and(|attempt| self.intent_writer(pane, attempt, cx).is_some())
    }

    pub(super) fn opening_gui_notice(&self, pane: &str, cx: &App) -> Option<&'static str> {
        let attempt = self.pane_view_attempts.get(pane)?;
        if attempt.view != "gui-v2" || self.intent_writer(pane, attempt, cx).is_none() {
            return None;
        }
        let returning = self
            .pane_view_intents
            .get(pane)
            .is_some_and(|queued| queued.parent == attempt.id && queued.view == "tui");
        Some(if returning {
            "Opening GUI v2… TUI requested after the switch."
        } else {
            "Opening GUI v2…"
        })
    }

    pub(super) fn startup_gui_attempt(&self, pane: &str) -> Option<(String, String)> {
        let attempt = self.pane_view_attempts.get(pane)?;
        (attempt.view == "gui-v2" && self.view_identity(pane, attempt))
            .then(|| (attempt.id.clone(), attempt.session.clone()))
    }
    pub(super) fn pending_pane_view(&self, pane: &str) -> Option<&'static str> {
        self.pane_view_intents
            .get(pane)
            .map(|queued| queued.view)
            .or_else(|| {
                self.pane_view_attempts
                    .get(pane)
                    .filter(|attempt| self.view_identity(pane, attempt))
                    .map(|attempt| attempt.view)
            })
    }

    pub(super) fn queue_pane_view(
        &mut self,
        pane: &str,
        requested: Option<&str>,
        person: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let view = match requested {
            Some("tui") => "tui",
            Some("gui") => "gui",
            Some("gui-v2") => "gui-v2",
            Some("toggle") if self.pending_pane_view(pane) == Some("tui") => "gui-v2",
            Some("toggle") => "tui",
            _ => return false,
        };
        let Some(attempt) = self.pane_view_attempts.get(pane) else {
            // A newer command in the same update beats a scheduled replay.
            if let Some(previous) = self.pane_view_intents.remove(pane) {
                previous.supersede();
                self.publish_model(cx);
                cx.notify();
            }
            return false;
        };
        let Some(writer) = self.intent_writer(pane, attempt, cx) else {
            return false;
        };
        let queued = QueuedView {
            id: attempt_id(),
            parent: attempt.id.clone(),
            view,
            person,
            writer,
            reply: None,
        };
        self.reply = Some(json!({"outcome":"queued","attemptId":queued.id,"view":view}));
        if let Some(previous) = self.pane_view_intents.insert(pane.to_owned(), queued) {
            previous.supersede();
        }
        // The pane control reads the published snapshot, even while Core is idle.
        self.publish_model(cx);
        cx.notify();
        true
    }

    pub(super) fn reply_to_pane_view(&mut self, result: Value, reply: ViewReply) {
        match result["outcome"].as_str() {
            Some("queued") => {
                if let Some(queued) = self
                    .pane_view_intents
                    .values_mut()
                    .find(|queued| result["attemptId"] == queued.id)
                {
                    queued.reply = Some(reply);
                    return;
                }
            }
            Some("switching") => {
                if let Some(attempt) = self
                    .pane_view_attempts
                    .values_mut()
                    .find(|attempt| result["attemptId"] == attempt.id)
                {
                    attempt.reply = Some(reply);
                    return;
                }
            }
            _ => {}
        }
        let _ = reply.send(result);
    }

    fn settle_queued_view(
        &mut self,
        pane: &str,
        attempt: &Attempt,
        outcome: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(queued) = self
            .pane_view_intents
            .get(pane)
            .filter(|queued| queued.parent == attempt.id)
        else {
            return;
        };
        // An unknown outcome may still cross the input fence. A deliberate startup
        // cancellation also invalidates follow-ups: do not reopen GUI after TUI wins.
        let expected = (!matches!(outcome, "unknown" | "cancelled"))
            .then(|| self.queued_writer(pane, attempt, &queued.writer, cx))
            .flatten();
        let pane = pane.to_owned();
        let queued_id = queued.id.clone();
        let address = attempt.address.clone();
        let session = attempt.session.clone();
        let generation = attempt.generation;
        cx.defer_in(window, move |this, window, cx| {
            if this
                .pane_view_intents
                .get(&pane)
                .is_none_or(|intent| intent.id != queued_id)
            {
                return;
            }
            let intent = this
                .pane_view_intents
                .remove(&pane)
                .expect("matching queued intent");
            let current = this.view_writer(&pane, &address, &session, cx);
            if expected.is_none() || current != expected || generation != this.core_generation {
                intent.cancel(this, window, cx);
            } else {
                this.replay_pane_view(&pane, intent, window, cx);
            }
            this.publish_model(cx);
            cx.notify();
        });
    }

    fn replay_pane_view(
        &mut self,
        pane: &str,
        intent: QueuedView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Use the ordinary path, not a saved Core write or an RPC force command.
        let saved = self.reply.take();
        self.switch_pane_view(
            &json!({"pane":pane,"view":intent.view}),
            intent.person,
            Some(intent.id.clone()),
            window,
            cx,
        );
        let mut result = self.reply.take().unwrap_or_default();
        self.reply = saved;
        if let Some(error) = result["error"].as_str() {
            result = intent.result("refused", "unavailable", error);
        } else if result["outcome"].is_null() {
            result = intent.result(
                "unknown",
                "unavailable",
                "The requested view could not be verified.",
            );
        } else {
            result["attemptId"] = json!(intent.id);
            result["view"] = json!(intent.view);
        }
        if let Some(reply) = intent.reply {
            self.reply_to_pane_view(result, reply);
        } else if intent.person {
            self.show_command_failure("pane.view", &result, window, cx);
        }
    }
    pub(super) fn refuse_view_attempt(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        code: &str,
        cx: &mut Context<Self>,
    ) {
        self.refuse_view_attempt_with_reason(pane, address, view, code, None, cx);
    }

    pub(super) fn refuse_view_attempt_with_reason(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        code: &str,
        reason_override: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let id = attempt_id();
        let pending = self.pane_view_attempts.contains_key(pane);
        let (code, message) = reason(if pending { "switching" } else { code });
        let reason_override = reason_override.filter(|_| !pending);
        self.reply = Some(json!({"outcome":"refused", "attemptId":id, "view":view,
            "code":code, "reason":reason_override.unwrap_or(message)}));
        // A preflight refusal is a result even if the pane has not published
        // a saved session. Only the persistent hint needs that identity.
        if !pending && let Some(attempt) = self.view_attempt(id, pane, address, view, false, cx) {
            self.pane_view_refusals.insert(
                pane.to_owned(),
                Refusal {
                    attempt,
                    code: code.to_owned(),
                    reason_override: reason_override.map(str::to_owned),
                    proof: None,
                    actions: Vec::new(),
                },
            );
            self.publish_model(cx);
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
            session: session.clone(),
            view,
            generation: self.core_generation,
            exact,
            gui_proof,
            source_rpc,
            source_root: self
                .live
                .get(address)
                .and_then(|record| record["pid"].as_u64()),
            entry_acknowledged: false,
            person: false,
            writer: self.view_writer(pane, address, &session, cx),
            reply: None,
        })
    }

    pub(super) fn begin_view_attempt(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        correlation: Correlation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.begin_view_attempt_inner(pane, address, view, correlation, false, window, cx)
    }

    fn begin_gui_entry_attempt(
        &mut self,
        pane: &str,
        address: &str,
        correlation: Correlation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.begin_view_attempt_inner(pane, address, "gui-v2", correlation, true, window, cx)
    }

    fn begin_view_attempt_inner(
        &mut self,
        pane: &str,
        address: &str,
        view: &'static str,
        correlation: Correlation,
        defer_timer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.pane_view_attempts.contains_key(pane)
            || self.rpc_view_slot_reserved(pane, address, cx)
        {
            self.refuse_view_attempt(pane, address, view, "switching", cx);
            return None;
        }
        let id = correlation.followup_id.unwrap_or_else(attempt_id);
        let supervised = correlation.exact
            && (view != "gui-v2"
                || self
                    .live
                    .get(address)
                    .is_some_and(crate::agents::supports_handoff_liveness));
        let Some(mut attempt) =
            self.view_attempt(id.clone(), pane, address, view, correlation.exact, cx)
        else {
            self.fail("The pane does not have a saved Pi session.");
            return None;
        };
        attempt.person = correlation.person;
        self.pane_view_refusals.remove(pane);
        self.pane_view_attempts.insert(pane.to_owned(), attempt);
        self.reply = Some(json!({"outcome":"switching", "attemptId":id}));
        if !defer_timer && !supervised {
            self.start_legacy_view_timer(pane, &id, window, cx);
        }
        self.publish_model(cx);
        Some(id)
    }

    fn start_legacy_view_timer(
        &self,
        pane: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Old peers have no phase-specific liveness signal.
        let pane = pane.to_owned();
        let watched = id.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(crate::commands::LEGACY_PANE_VIEW_TIMEOUT)
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.observe_view_attempts(window, cx);
                this.finish_view_attempt(&pane, &watched, "unknown", None, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn acknowledge_gui_entry(
        &mut self,
        pane: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(attempt) = self
            .pane_view_attempts
            .get_mut(pane)
            .filter(|attempt| attempt.id == id)
        {
            attempt.entry_acknowledged = true;
        }
        // The snapshot may already show the destination or a lost source.
        self.observe_view_attempts(window, cx);
    }

    pub(super) fn retire_view_attempt(
        &mut self,
        pane: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self
            .pane_view_attempts
            .get(pane)
            .map(|attempt| attempt.id.clone())
        {
            self.finish_view_attempt(pane, &id, "unknown", None, window, cx);
        }
    }

    pub(super) fn retire_renderer_bound_view_attempt(
        &mut self,
        pane: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .pane_view_attempts
            .get(pane)
            .is_some_and(|attempt| attempt.source_rpc.is_some())
        {
            self.retire_view_attempt(pane, window, cx);
        }
    }

    pub(super) fn finish_legacy_view_refusal(
        &mut self,
        pane: &str,
        id: &str,
        message: &str,
        window: &mut Window,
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
            None,
            window,
            cx,
        )
    }

    pub(super) fn finish_view_attempt(
        &mut self,
        pane: &str,
        id: &str,
        outcome: &'static str,
        code: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        self.complete_view_attempt(pane, id, (outcome, code), None, None, window, cx)
    }

    pub(super) fn finish_proven_view_refusal(
        &mut self,
        pane: &str,
        id: &str,
        code: Option<&str>,
        proof: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        self.complete_view_attempt(pane, id, ("refused", code), None, proof, window, cx)
    }

    fn complete_view_attempt(
        &mut self,
        pane: &str,
        id: &str,
        (outcome, code): (&str, Option<&str>),
        legacy_reason: Option<&str>,
        proof: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        // Once the loading action wins, no asynchronous GUI result may settle
        // this caller until the reserved cancellation is resolved.
        if self.startup_blocks_completion(pane, id) {
            return None;
        }
        if self
            .pane_view_attempts
            .get(pane)
            .is_none_or(|attempt| attempt.id != id)
        {
            return None;
        }
        if outcome == "refused" {
            self.startup_refused(pane, id);
        }
        let mut attempt = self
            .pane_view_attempts
            .remove(pane)
            .expect("matching attempt");
        let reply = attempt.reply.take();
        // A synchronous completion is reported by the command caller (or replay).
        let synchronous = self
            .reply
            .as_ref()
            .is_some_and(|value| value["attemptId"] == id);
        let notify_person = attempt.person && reply.is_none() && !synchronous;
        self.pane_view_capability_waits.remove(pane);
        if outcome == "committed"
            && attempt.view == "tui"
            && attempt.source_rpc.is_some()
            && self.view_identity(pane, &attempt)
            && let Some(root) = self
                .live
                .get(&attempt.address)
                .and_then(|record| record["pid"].as_u64())
            && attempt
                .writer
                .as_ref()
                .is_some_and(|writer| writer.root == root)
        {
            self.pane_view_recent_returns.insert(
                pane.to_owned(),
                RecentReturn {
                    address: attempt.address.clone(),
                    session: attempt.session.clone(),
                    generation: attempt.generation,
                    root,
                    at: std::time::Instant::now(),
                },
            );
        }
        self.settle_queued_view(pane, &attempt, outcome, window, cx);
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
                    reason_override: legacy_reason.map(str::to_owned),
                    proof: proof.map(str::to_owned),
                    actions: Vec::new(),
                },
            );
        } else if outcome == "failed" {
            result["reason"] = json!(
                "Pi handoff reported an error without further detail. Check the pane before retrying."
            );
        } else if outcome == "unknown" {
            let message = if code == Some("legacy-renderer") {
                "This Stereo View cannot confirm that GUI v2 mounted. Check the pane before retrying."
            } else if code == Some("renderer-return-timeout") {
                "Renderer did not confirm the return from GUI v2 within 30 s. The return may have completed; inspect the pane before retrying."
            } else if code == Some("renderer-return-timeout-legacy") {
                "Renderer did not confirm the return from GUI v2 within 8 s. The return may have completed; inspect the pane before retrying."
            } else {
                "The switch was not confirmed. Inspect the pane before retrying."
            };
            result["reason"] = json!(legacy_reason.unwrap_or(message));
        }
        if let Some((stage, reason_code, message)) = completion_cause(outcome, code) {
            result["stage"] = json!(stage);
            result["reasonCode"] = json!(reason_code);
            result["reason"] = json!(message);
        }
        // The requester may have disconnected while the handoff continued.
        tracing::info!(
            outcome,
            view = result["view"].as_str().unwrap_or("unknown"),
            "Pi view handoff finished"
        );
        if let Some(reply) = reply {
            let _ = reply.send(result.clone());
        }
        if notify_person && !self.begin_switch_notice(pane, id, &result, window, cx) {
            self.show_command_failure("pane.view", &result, window, cx);
        }
        // A preflight failure can finish synchronously before control takes the reply.
        if self
            .reply
            .as_ref()
            .is_some_and(|value| value["attemptId"] == id)
        {
            self.reply = Some(result.clone());
        }
        self.publish_model(cx);
        cx.notify();
        Some(result)
    }

    fn switch_refusal_current(&self, pane: &str, id: &str, cx: &App) -> bool {
        let Some(refusal) = self.pane_view_refusals.get(pane) else {
            return false;
        };
        let attempt = &refusal.attempt;
        attempt.id == id
            && self.view_identity(pane, attempt)
            && self.pane_view_mode(pane) != attempt.view
            && attempt.writer.as_ref().is_some_and(|writer| {
                self.view_writer(pane, &attempt.address, &attempt.session, cx)
                    .as_ref()
                    == Some(writer)
            })
    }

    fn begin_switch_notice(
        &mut self,
        pane: &str,
        id: &str,
        result: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(refusal) = self.pane_view_refusals.get(pane) else {
            return false;
        };
        if !matches!(refusal.code.as_str(), "dialog" | "pending-work")
            || !refusal.attempt.exact
            || !self.switch_refusal_current(pane, id, cx)
        {
            return false;
        }
        let Some(proof) = refusal.proof.clone() else {
            return false;
        };
        let address = refusal.attempt.address.clone();
        let session = refusal.attempt.session.clone();
        let Some(record) = self.live.get(&address).cloned() else {
            return false;
        };
        let core = self.core.clone();
        let pane = pane.to_owned();
        let id = id.to_owned();
        let result = result.clone();
        cx.spawn_in(window, async move |this, cx| {
            let wire = json!({"action":"pane-switch-causes", "proof":proof});
            let answer = cx
                .background_executor()
                .spawn(async move { crate::agents::pi_request(&core, &address, &record, wire) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.switch_refusal_current(&pane, &id, cx) {
                    return;
                }
                let causes = answer.ok().and_then(|value| switch_causes(&value));
                let Some((question, generations)) = causes else {
                    this.show_command_failure("pane.view", &result, window, cx);
                    return;
                };
                let Some(refusal) = this.pane_view_refusals.get(&pane) else {
                    return;
                };
                let Some(record) = this.live.get(&refusal.attempt.address) else {
                    return;
                };
                if generations
                    .iter()
                    .any(|generation| switch_review_owned(record, &session, generation).is_none())
                {
                    this.show_command_failure("pane.view", &result, window, cx);
                    return;
                }
                let actions: Vec<SwitchReviewAction> = generations
                    .into_iter()
                    .map(|generation| SwitchReviewAction {
                        reference: uuid::Uuid::new_v4().to_string(),
                        generation,
                    })
                    .collect();
                let reviews: Vec<Value> = actions
                    .iter()
                    .map(|action| json!({"ref": action.reference}))
                    .collect();
                if let Some(refusal) = this.pane_view_refusals.get_mut(&pane) {
                    refusal.actions = actions;
                }
                let body = match (question, reviews.len()) {
                    (true, 0) => "A form is pending. Answer or close it, then switch.",
                    (true, 1) => "A review and a form are open. Approve or close the review and answer or close the form, then switch.",
                    (true, _) => "Reviews and a form are open. Approve or close the reviews and answer or close the form, then switch.",
                    (false, 1) => "Plannotator review is open. Approve or close it, then switch.",
                    (false, _) => "Plannotator reviews are open. Approve or close them, then switch.",
                };
                let destination = if result["view"] == "tui" { "TUI" } else { "GUI v2" };
                let spec = json!({"kind":"toast", "notification":{
                    "title":format!("Switch to {destination} failed"), "body":body, "level":"error",
                    "paneSwitch":{"version":1,"question":question,"reviews":reviews}
                }});
                this.open_overlay(mods::new_overlay_id(), spec, window, cx);
            });
        })
        .detach();
        true
    }

    pub(super) fn open_switch_review(
        &mut self,
        reference: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut matches = self.pane_view_refusals.iter().flat_map(|(pane, refusal)| {
            refusal
                .actions
                .iter()
                .filter(move |action| action.reference == reference)
                .map(move |action| {
                    (
                        pane.clone(),
                        refusal.attempt.id.clone(),
                        action.generation.clone(),
                    )
                })
        });
        let Some((pane, id, generation)) = matches.next() else {
            return false;
        };
        if matches.next().is_some() || !self.switch_refusal_current(&pane, &id, cx) {
            return false;
        }
        let refusal = &self.pane_view_refusals[&pane];
        let Some(proof) = refusal.proof.clone() else {
            return false;
        };
        let address = refusal.attempt.address.clone();
        let session = refusal.attempt.session.clone();
        let Some(record) = self.live.get(&address).cloned() else {
            return false;
        };
        if switch_review_owned(&record, &session, &generation).is_none() {
            return false;
        }
        let reference = reference.to_owned();
        let core = self.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let wire = json!({"action":"pane-switch-causes", "proof":proof, "generation":generation});
            let query_address = address.clone();
            let answer = cx.background_executor().spawn(async move {
                crate::agents::pi_request(&core, &query_address, &record, wire)
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let valid = this.switch_refusal_current(&pane, &id, cx)
                    && this.pane_view_refusals.get(&pane).is_some_and(|refusal|
                        refusal.actions.iter().any(|action| action.reference == reference && action.generation == generation));
                let row = valid.then(|| this.live.get(&address).and_then(|record|
                    switch_review_owned(record, &session, &generation))).flatten();
                let review = answer.ok().and_then(|answer| answer.get("review").cloned());
                let row = row.filter(|row| review.as_ref().is_some_and(|review|
                    review["generation"] == generation && review["session"] == session
                    && review["id"] == row["id"] && review["url"] == row["url"]));
                let Some(row) = row else {
                    this.error_notice("Review unavailable", "The original review or pane changed. Open the current review from the tree.", window, cx);
                    return;
                };
                let args = json!({"terminal": address, "mod":"plannotator-browser",
                    "props":{"url":row["url"],"session":row["session"],"review":row["id"]},
                    "name":row["title"],"entry":row["id"]});
                let result = this.run_as("mod.peek", args, false, window, cx);
                this.show_command_failure("mod.peek", &result, window, cx);
            });
        }).detach();
        true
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
            json!({"view":attempt.view, "code":code, "reason":refusal.reason_override.as_deref().unwrap_or(message)}),
        )
    }

    pub(super) fn observe_view_attempts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.observe_view_attempts_inner(window, cx, true);
    }

    pub(super) fn observe_view_attempts_inner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        publish_loading: bool,
    ) {
        let before = publish_loading.then(|| self.visible_startup_panes());
        self.sync_startup_loading(window, cx);
        if before.is_some_and(|panes| panes != self.visible_startup_panes()) {
            self.publish_model(cx);
        }
        self.pane_view_recent_returns
            .retain(|_, recent| recent.at.elapsed() < CAPABILITY_WAIT);
        self.observe_capability_waits(window, cx);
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
            self.finish_view_attempt(&pane, &id, outcome, code, window, cx);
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
            self.publish_model(cx);
        }
    }

    fn observe_view_attempt(&self, pane: &str, attempt: &Attempt, cx: &App) -> Option<Completion> {
        if self.pane_view_capability_waits.contains_key(pane) {
            return None;
        }
        if attempt.generation != self.core_generation {
            return Some(("unknown", Some("core-changed")));
        }
        if self.pane_view_address(pane).as_deref() != Some(attempt.address.as_str()) {
            return Some(("unknown", Some("pane-changed")));
        }
        let Some(record) = self.live.get(&attempt.address) else {
            // Live is a Core projection; a vanished acknowledged source cannot
            // provide proof of the handoff's outcome.
            return attempt
                .entry_acknowledged
                .then_some(("unknown", Some("source-missing")));
        };
        if attempt.entry_acknowledged && entry_source_lost(record, attempt.source_root) {
            return Some(("unknown", Some("source-lost")));
        }
        let target = self.rpc_recovery_target(pane);
        if let (Some(target), Some((source, renderer))) = (&target, &attempt.source_rpc) {
            // A real TUI destination may temporarily have no renderer while detaching.
            // Retire only while a GUI v2 route still exists.
            if source != target {
                return Some(("unknown", Some("rpc-target-changed")));
            }
            if renderer.is_some() && self.rpc_renderer(pane, cx) != *renderer {
                return Some(("unknown", Some("renderer-changed")));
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

// Only these local codes may become user-visible diagnostic fields or messages.
fn completion_cause(
    outcome: &str,
    code: Option<&str>,
) -> Option<(&'static str, &'static str, &'static str)> {
    match (outcome, code?) {
        ("unknown", "core-changed") => Some((
            "identity",
            "core-changed",
            "Core changed during the switch. Inspect the pane before retrying.",
        )),
        ("unknown", "pane-changed") => Some((
            "identity",
            "pane-changed",
            "The pane changed during the switch. Inspect the pane before retrying.",
        )),
        ("unknown", "source-missing") => Some((
            "source",
            "source-missing",
            "The acknowledged Pi source disappeared during the switch. Inspect the pane before retrying.",
        )),
        ("unknown", "source-lost") => Some((
            "source",
            "source-lost",
            "The acknowledged Pi source stopped or was replaced during the switch. Inspect the pane before retrying.",
        )),
        ("unknown", "rpc-target-changed") => Some((
            "route",
            "rpc-target-changed",
            "The Pi connection changed during the switch. Inspect the pane before retrying.",
        )),
        ("unknown", "renderer-changed") => Some((
            "route",
            "renderer-changed",
            "The GUI renderer changed during the switch. Inspect the pane before retrying.",
        )),
        ("unknown", "session-changed") => Some((
            "identity",
            "session-changed",
            "The Pi session changed during the switch. Inspect the pane before retrying.",
        )),
        ("failed", "rpc-failed") => Some((
            "handoff",
            "rpc-failed",
            "Pi reported a handoff error. Inspect the pane before retrying.",
        )),
        _ => None,
    }
}

// The source execs the supervisor in place. A missing Pi label is normal while
// the destination loads history, but a lost/replaced root cannot publish its result.
fn entry_source_lost(record: &Value, source_root: Option<u64>) -> bool {
    record["state"] != "live"
        || source_root.is_some_and(|pid| {
            record["pid"].as_u64().is_some_and(|current| current != pid)
                || record["exit_fallback_started"]["previous_pid"].as_u64() == Some(pid)
        })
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

fn needs_legacy_entry_timer(exact: bool, record: &Value) -> bool {
    !exact || !crate::agents::supports_handoff_liveness(record)
}
fn missing_switch_capability(record: &Value) -> bool {
    match record["labels"].get("herdr.stereo.switch") {
        None | Some(Value::Null) => true,
        Some(Value::String(value)) => value.is_empty(),
        _ => false,
    }
}

fn writer_profile(record: &Value) -> Option<String> {
    let profile: Value = serde_json::from_str(record["labels"]["pierdr.target"].as_str()?).ok()?;
    AppWindow::owned(&profile, "agentDir")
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
        return Some(("unknown", Some("session-changed")));
    }
    if attempt.exact {
        if labels["herdr.rpc.attempt"] != attempt.id {
            return None;
        }
        if exact_view_failed(record, &attempt.id) {
            return Some(("failed", Some("rpc-failed")));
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
            source_root: Some(1),
            entry_acknowledged: false,
            person: false,
            writer: None,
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
    fn completion_diagnostics_are_allowlisted_and_actionable() {
        for (outcome, code) in [
            ("unknown", "core-changed"),
            ("unknown", "pane-changed"),
            ("unknown", "source-missing"),
            ("unknown", "source-lost"),
            ("unknown", "rpc-target-changed"),
            ("unknown", "renderer-changed"),
            ("unknown", "session-changed"),
            ("failed", "rpc-failed"),
        ] {
            let (stage, actual, reason) = super::completion_cause(outcome, Some(code)).unwrap();
            assert!(!stage.is_empty());
            assert_eq!(actual, code);
            assert!(reason.contains("Inspect the pane before retrying"));
        }
        assert_eq!(
            super::completion_cause("unknown", Some("secret-fixture")),
            None
        );
        assert_eq!(super::completion_cause("unknown", Some("rpc-failed")), None);
    }

    #[test]
    fn distinguishes_correlated_failure_from_an_untrusted_reason_or_stale_session() {
        let mut core = record(false);
        core["labels"]["herdr.rpc.error"] = json!("raw failure should not leave Core");
        let gui = attempt("gui-v2");
        assert_eq!(
            destination_outcome(&core, &gui, || "tui", || unreachable!()),
            Some(("failed", Some("rpc-failed")))
        );
        core["labels"]["herdr.rpc.attempt"] = json!("stale-request");
        assert_eq!(
            destination_outcome(&core, &gui, || "tui", || unreachable!()),
            None
        );
        core["labels"]["herdr.pi"] = json!(r#"{"version":1,"pid":1,"session":"changed"}"#);
        assert_eq!(
            destination_outcome(&core, &gui, || "tui", || unreachable!()),
            Some(("unknown", Some("session-changed")))
        );
        assert_eq!(reason("secret from publisher").0, "refused");
    }
}
