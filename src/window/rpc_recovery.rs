//! Native recovery for a GUI v2 pane. The script can report how a graceful
//! switch went; only the native confirmation can authorize the force request.
use super::*;

const HANDOFF_WAIT: Duration = Duration::from_secs(8);
const RETURN_WAIT: Duration = Duration::from_secs(16);
mod ui;

use crate::agents::ForceTuiFailure;
pub(super) use ui::Overlay;
const NO_RENDERER: &str = "GUI v2 renderer unavailable";
const NO_REPLY: &str = "GUI v2 did not respond to the TUI switch";
const WARMING_EXPIRED: &str = "GUI v2 is still connecting to Pi";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    address: String,
    route: Value,
}

impl Target {
    fn returned_pi(&self, record: &Value) -> bool {
        record["state"] == "live"
            && record["pid"] == self.route["owner"]
            && record["labels"]["herdr.view"] == "tui"
            && record["labels"]["herdr.rpc.transition"]
                .as_str()
                .is_none_or(str::is_empty)
            && crate::agents::pi_label(record).is_some_and(|pi| {
                pi["rpcOwner"].is_null()
                    && pi["pid"] != self.route["pid"]
                    && pi["session"] == self.route["session"]
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RendererGeneration {
    copy: u64,
    generation: u64,
}

impl Copy {
    fn renderer_generation(&self, cx: &App) -> Option<RendererGeneration> {
        let view = self.root.as_ref()?.read(cx).script_view()?.read(cx);
        Some(RendererGeneration {
            copy: self.id,
            generation: view.application_generation_id()?,
        })
    }

    pub(super) fn read_rpc_return_contract(&self, dir: &std::path::Path) -> bool {
        self.inst.props["view"] == "gui-v2"
            && std::fs::read_to_string(dir.join("mod.json"))
                .ok()
                .and_then(|source| serde_json::from_str::<mods::Hint>(&source).ok())
                .is_some_and(|hint| hint.supports_rpc_return_results())
    }

    pub(super) fn capture_rpc_return_contract(&mut self, supports_v2: bool, cx: &App) {
        self.rpc_return_v2_generation = self
            .renderer_generation(cx)
            .filter(|_| supports_v2)
            .map(|renderer| renderer.generation);
    }
}

pub(super) struct Recovery {
    target: Target,
    renderer: Option<RendererGeneration>,
    stage: Stage,
}

impl Recovery {
    fn force_started(&self) -> bool {
        matches!(self.stage, Stage::Forcing { .. } | Stage::Failed { .. })
    }

    fn matches_renderer(&self, renderer: Option<RendererGeneration>) -> bool {
        self.force_started() || self.renderer == renderer
    }
}

fn reset_after_core_reconnect(recovery: &mut HashMap<String, Recovery>) {
    // Drop old handoffs and confirmations. Reconnecting to Core says nothing
    // about an escape request Pi might still apply to this same terminal.
    recovery.retain(|_, entry| entry.force_started());
}

enum Stage {
    Graceful {
        request: String,
    },
    Available(&'static str),
    Confirm(&'static str),
    Forcing {
        reason: &'static str,
        operation: FocusHandle,
        acknowledged: bool,
    },
    Failed {
        reason: &'static str,
        error: ForceTuiFailure,
        acknowledged: bool,
    },
}

impl AppWindow {
    pub(super) fn rpc_core_reconnected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        reset_after_core_reconnect(&mut self.rpc_recovery);
        if matches!(self.rpc_overlay, Some(Overlay::Menu(_))) {
            self.close_rpc_overlay(false, window, cx);
        }
        self.prune_rpc_overlay(window, cx);
    }

    fn rpc_recovery_target(&self, pane: &str) -> Option<Target> {
        let address = self.pane_view_address(pane)?;
        let route = crate::agents::rpc_pane(self.live.get(&address)?)?;
        Some(Target { address, route })
    }

    fn rpc_recovery_current(&self, pane: &str, target: &Target) -> bool {
        self.rpc_recovery_target(pane).as_ref() == Some(target)
    }

    fn rpc_renderer(&self, pane: &str, cx: &App) -> Option<RendererGeneration> {
        self.copies
            .get(&format!("{pane}#view"))?
            .renderer_generation(cx)
    }

    fn rpc_recovery_stage(&self, pane: &str, target: &Target, cx: &App) -> Option<&Stage> {
        self.rpc_recovery
            .get(pane)
            .filter(|entry| {
                entry.target == *target && entry.matches_renderer(self.rpc_renderer(pane, cx))
            })
            .map(|entry| &entry.stage)
    }

    pub(super) fn prune_rpc_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let finished: Vec<_> = self
            .rpc_recovery
            .iter()
            .filter_map(|(pane, entry)| {
                let committed = entry.force_started();
                let shown = self.pane_in_shown_tab(pane);
                let acknowledged = matches!(
                    entry.stage,
                    Stage::Forcing {
                        acknowledged: true,
                        ..
                    } | Stage::Failed {
                        acknowledged: true,
                        ..
                    }
                );
                let returned = acknowledged && self.rpc_returned_to_tui(pane, &entry.target);
                let stale = if committed {
                    self.pane_view_address(pane).as_deref() != Some(&entry.target.address)
                        || self.live.get(&entry.target.address).is_some_and(|record| {
                            // The broker can briefly clear the RPC and Pi labels during the
                            // handoff. A different owner or session, not a missing label,
                            // proves that this is no longer the same recovery target.
                            record["pid"].as_u64().is_some()
                                && record["pid"] != entry.target.route["owner"]
                                || crate::agents::pi_label(record).is_some_and(|pi| {
                                    pi["session"] != entry.target.route["session"]
                                })
                        })
                        || self
                            .rpc_recovery_target(pane)
                            .is_some_and(|target| target != entry.target)
                } else {
                    !self.rpc_recovery_current(pane, &entry.target)
                        || !entry.matches_renderer(self.rpc_renderer(pane, cx))
                        || (matches!(entry.stage, Stage::Confirm(_)) && !shown)
                };
                (returned || stale).then(|| (pane.clone(), returned && shown))
            })
            .collect();

        for (pane, show_success) in finished {
            self.rpc_recovery.remove(&pane);
            if self.rpc_dialog_for(&pane) {
                self.close_rpc_overlay(false, window, cx);
            }
            if show_success {
                self.open_overlay(mods::new_overlay_id(), json!({
                    "kind": "toast", "notification": {
                        "title": "Back in TUI — same Pi session", "level": "success", "timeout": 3500
                    }
                }), window, cx);
            }
        }
        self.prune_rpc_overlay(window, cx);
    }

    fn rpc_returned_to_tui(&self, pane: &str, target: &Target) -> bool {
        self.pane_view_address(pane).as_deref() == Some(&target.address)
            && self.pane_view_mode(pane) == "tui"
            && self
                .live
                .get(&target.address)
                .is_some_and(|record| target.returned_pi(record))
    }

    pub(super) fn rpc_renderer_failed(&self, pane: &str, cx: &App) -> bool {
        self.copies
            .get(&format!("{pane}#view"))
            .and_then(|copy| copy.root.as_ref())
            .and_then(|root| root.read(cx).script_view())
            .is_none_or(|view| view.read(cx).render_failed())
    }

    fn rpc_recovery_reason(&self, pane: &str, target: &Target, cx: &App) -> Option<&'static str> {
        match self.rpc_recovery_stage(pane, target, cx) {
            Some(Stage::Available(reason)) => Some(*reason),
            Some(Stage::Confirm(reason)) => Some(*reason),
            Some(Stage::Forcing { .. } | Stage::Failed { .. }) => None,
            _ if self.rpc_renderer_failed(pane, cx) => Some(NO_RENDERER),
            _ => None,
        }
    }

    pub(super) fn request_rpc_tui(
        &mut self,
        pane: String,
        recover: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.rpc_recovery_target(&pane) else {
            return self.fail("No current GUI v2 Pi in this pane.");
        };
        if recover {
            if !self.offer_rpc_tui(&pane, &target, window, cx) {
                self.fail("Force TUI is only available when GUI v2 cannot switch normally.");
            }
            return;
        }
        if matches!(
            self.rpc_recovery_stage(&pane, &target, cx),
            Some(Stage::Graceful { .. } | Stage::Forcing { .. } | Stage::Confirm(_))
        ) {
            return;
        }
        if self.rpc_recovery_reason(&pane, &target, cx).is_some() {
            // The header can open the warning, but cannot authorize a force request.
            self.offer_rpc_tui(&pane, &target, window, cx);
            return;
        }
        if matches!(
            self.rpc_recovery_stage(&pane, &target, cx),
            Some(Stage::Failed { .. })
        ) {
            self.reopen_rpc_failure(&pane, &target, window, cx);
            return;
        }
        if self.rpc_renderer_failed(&pane, cx) {
            return;
        }
        let Some(copy) = self.copies.get(&format!("{pane}#view")) else {
            return;
        };
        let renderer = copy.renderer_generation(cx);
        // A legacy or independently reloaded renderer has no verified reply
        // contract. Its silence cannot distinguish outage from an ordinary refusal.
        let request = renderer
            .filter(|renderer| copy.rpc_return_v2_generation == Some(renderer.generation))
            .map(|_| mods::new_overlay_id());
        let command = match &request {
            Some(request) => format!("rpc-return:tui:{request}"),
            None => "rpc-return:tui".into(),
        };
        if !mods::queue_command_to(copy.id, &command) {
            self.rpc_recovery.insert(
                pane,
                Recovery {
                    target,
                    renderer,
                    stage: Stage::Available(NO_RENDERER),
                },
            );
            cx.notify();
            return;
        }
        let Some(request) = request else { return };
        self.rpc_recovery.insert(
            pane.clone(),
            Recovery {
                target: target.clone(),
                renderer,
                stage: Stage::Graceful {
                    request: request.clone(),
                },
            },
        );
        self.watch_rpc_handoff(pane, target, request, HANDOFF_WAIT, window, cx);
    }

    fn watch_rpc_handoff(
        &self,
        pane: String,
        target: Target,
        request: String,
        timeout: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(timeout).await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.rpc_recovery_current(&pane, &target)
                    && matches!(this.rpc_recovery_stage(&pane, &target, cx), Some(Stage::Graceful { request: pending }) if *pending == request)
                    && let Some(entry) = this.rpc_recovery.get_mut(&pane)
                {
                    entry.stage = Stage::Available(NO_REPLY);
                    cx.notify();
                }
            });
        }).detach();
    }

    pub(super) fn rpc_view_result(
        &mut self,
        copy: u64,
        generation: u64,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(request), Some(outcome)) =
            (Self::arg(args, "request"), Self::arg(args, "outcome"))
        else {
            return;
        };
        let renderer = Some(RendererGeneration { copy, generation });
        let Some((pane, target)) = self.rpc_recovery.iter().find_map(|(pane, entry)| {
            (entry.renderer == renderer && matches!(&entry.stage, Stage::Graceful { request: pending } if request == pending)
                && self.rpc_renderer(pane, cx) == renderer)
                .then(|| (pane.clone(), entry.target.clone()))
        }) else {
            return;
        };
        if !self.rpc_recovery_current(&pane, &target) {
            return;
        }
        let Some(entry) = self.rpc_recovery.get_mut(&pane) else {
            return;
        };
        match outcome {
            "refused" if Self::arg(args, "reason") == Some("warming") => {
                // The renderer's queue expired before the handoff could reach Pi.
                entry.stage = Stage::Available(WARMING_EXPIRED);
            }
            "refused" => {
                self.rpc_recovery.remove(&pane);
            }
            "unavailable" => {
                entry.stage = Stage::Available(NO_REPLY);
            }
            "switching" => {
                let request = mods::new_overlay_id();
                entry.stage = Stage::Graceful {
                    request: request.clone(),
                };
                self.watch_rpc_handoff(pane, target, request, RETURN_WAIT, window, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    fn offer_rpc_tui(
        &mut self,
        pane: &str,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.pane_in_shown_tab(pane) || !self.rpc_recovery_current(pane, target) {
            return false;
        }
        if self.rpc_dialog_for(pane) {
            return matches!(
                self.rpc_recovery_stage(pane, target, cx),
                Some(Stage::Confirm(_))
            );
        }
        if self.rpc_modal_focus().is_some() || self.overlays.iter().any(|o| o.kind.modal_keys()) {
            return false;
        }
        let Some(reason) = self.rpc_recovery_reason(pane, target, cx) else {
            return false;
        };
        self.arm_rpc_confirmation(pane, target, reason, window, cx);
        true
    }

    fn arm_rpc_confirmation(
        &mut self,
        pane: &str,
        target: &Target,
        reason: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rpc_recovery.insert(
            pane.to_owned(),
            Recovery {
                target: target.clone(),
                renderer: self.rpc_renderer(pane, cx),
                stage: Stage::Confirm(reason),
            },
        );
        self.open_rpc_dialog(pane, target, window, cx);
    }

    fn confirm_rpc_tui(
        &mut self,
        pane: &str,
        target: &Target,
        expected: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_in_shown_tab(pane)
            || !self.rpc_recovery_current(pane, target)
            || !self.rpc_dialog_is(expected)
        {
            return;
        }
        let Some(Stage::Confirm(reason)) = self.rpc_recovery_stage(pane, target, cx) else {
            return;
        };
        let reason = *reason;
        let operation = expected.clone();
        let entry = self
            .rpc_recovery
            .get_mut(pane)
            .expect("current confirmation");
        entry.stage = Stage::Forcing {
            reason,
            operation: operation.clone(),
            acknowledged: false,
        };
        operation.focus(window, cx);
        cx.notify();
        let core = self.core.clone();
        let (pane, target) = (pane.to_owned(), target.clone());
        cx.spawn_in(window, async move |this, cx| {
            let (address, route) = (target.address.clone(), target.route.clone());
            let result = cx.background_executor().spawn(async move { crate::agents::force_rpc_tui(&core, &address, &route) }).await;
            let error = match result {
                Err(error) => error,
                Ok(()) => {
                    let still_waiting = this.update_in(cx, |this, window, cx| {
                        if let Some(entry) = this.rpc_recovery.get_mut(&pane)
                            && entry.target == target
                            && let Stage::Forcing { operation: active, acknowledged, .. } = &mut entry.stage
                            && active == &operation
                        {
                            *acknowledged = true;
                        }
                        this.prune_rpc_recovery(window, cx);
                        this.rpc_recovery.get(&pane).is_some_and(|entry| {
                            matches!(&entry.stage, Stage::Forcing { operation: active, .. } if active == &operation)
                        })
                    }).unwrap_or(false);
                    if !still_waiting { return }
                    cx.background_executor().timer(RETURN_WAIT).await;
                    ForceTuiFailure::Unconfirmed("Pi accepted Force TUI but the pane did not return to TUI. Check the Pi session before taking further action.")
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.prune_rpc_recovery(window, cx);
                if let Some(entry) = this.rpc_recovery.get_mut(&pane)
                    && entry.target == target
                    && let Stage::Forcing { operation: active, acknowledged, .. } = &entry.stage
                    && active == &operation
                {
                    entry.stage = Stage::Failed { reason, error, acknowledged: *acknowledged };
                    if this.rpc_dialog_is(&operation) {
                        this.focus_rpc_dialog_default(window, cx);
                    }
                    cx.notify();
                }
            });
        }).detach();
    }

    /// Keep a recovery hint outside the dialog only when normal return is
    /// genuinely unavailable, or when a dismissed attempt still needs attention.
    pub(super) fn render_rpc_recovery(
        &self,
        pane: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.rpc_recovery_target(pane)?;
        let (title, detail) = match self.rpc_recovery_stage(pane, &target, cx) {
            Some(Stage::Failed { error, .. }) if !self.rpc_dialog_for(pane) => {
                ("Force TUI failed", error.message())
            }
            Some(Stage::Failed { .. }) => return None,
            Some(Stage::Forcing { reason, .. }) => (*reason, "Returning to TUI…"),
            _ => (
                self.rpc_recovery_reason(pane, &target, cx)?,
                "Choose TUI or open Pane actions to recover this pane.",
            ),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(ui_scale::length(4.))
                .px(ui_scale::length(12.))
                .py(ui_scale::length(8.))
                .border_l_2()
                .border_color(c("blocked"))
                .bg(c("blocked").opacity(0.08))
                .text_size(Text::Secondary.size())
                .child(
                    div()
                        .text_size(Text::Body.size())
                        .font_weight(Text::Heading.weight())
                        .child(title),
                )
                .child(div().text_color(c("muted")).child(detail))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ForceTuiFailure, Recovery, Stage, Target, reset_after_core_reconnect};
    use serde_json::{Value, json};

    #[test]
    fn rpc_tui_core_reconnect_cannot_rearm_an_unconfirmed_attempt() {
        let target = Target {
            address: "fixture/t1".into(),
            route: json!({"owner": 42, "pid": 43, "session": "saved"}),
        };
        let build = |stage| Recovery {
            target: target.clone(),
            renderer: None,
            stage,
        };
        let mut recovery = [
            ("confirm".into(), build(Stage::Confirm("fixture"))),
            (
                "graceful".into(),
                build(Stage::Graceful {
                    request: "request".into(),
                }),
            ),
            (
                "failed".into(),
                build(Stage::Failed {
                    reason: "fixture",
                    error: ForceTuiFailure::Unconfirmed("fixture"),
                    acknowledged: false,
                }),
            ),
        ]
        .into();
        reset_after_core_reconnect(&mut recovery);

        assert!(!recovery.contains_key("confirm"));
        assert!(!recovery.contains_key("graceful"));
        let failed = recovery
            .get("failed")
            .expect("Pi may still apply the earlier attempt");
        assert_eq!(failed.target, target);
        assert!(matches!(&failed.stage, Stage::Failed { error, .. } if !error.can_retry()));
    }

    #[test]
    fn rpc_tui_success_requires_the_same_live_session_after_the_handoff() {
        let target = Target {
            address: "fixture/t1".into(),
            route: json!({"owner": 42, "pid": 43, "session": "saved"}),
        };
        let observed = |owner: u32, state: &str, view: &str, transition: &str, pi: Value| {
            json!({"pid": owner, "state": state, "labels": {
                "herdr.pi": pi.to_string(), "herdr.view": view, "herdr.rpc.transition": transition
            }})
        };
        let tui = json!({"version": 1, "pid": 44, "session": "saved"});
        let preview = json!({"version": 1, "pid": 43, "session": "saved", "rpcOwner": 42});
        let other_session = json!({"version": 1, "pid": 44, "session": "some-other-session"});
        for record in [
            observed(42, "live", "tui", "", Value::Null),
            observed(42, "live", "tui", "", preview),
            observed(42, "live", "tui", "Returning to Pi…", tui.clone()),
            observed(42, "finished", "tui", "", tui.clone()),
            observed(42, "live", "gui-v2", "", tui.clone()),
            observed(42, "live", "tui", "", other_session),
            observed(99, "live", "tui", "", tui.clone()),
        ] {
            assert!(!target.returned_pi(&record), "{record}");
        }
        assert!(target.returned_pi(&observed(42, "live", "tui", "", tui)));
    }
}
