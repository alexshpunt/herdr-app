//! Native recovery for a GUI v2 pane. The script can report how a graceful
//! switch went; only the native confirmation can authorize the force request.
use super::*;

const HANDOFF_WAIT: Duration = Duration::from_secs(8);
const RETURN_CONFIRMATION_WAIT: Duration = Duration::from_secs(30);
const RETURN_WAIT: Duration = Duration::from_secs(16);
mod ui;

use crate::agents::ForceTuiFailure;
pub(super) use ui::Overlay;
const NO_RENDERER: &str = "GUI v2 renderer unavailable";
const NO_REPLY: &str = "GUI v2 did not respond to the TUI switch";
const WARMING_EXPIRED: &str = "GUI v2 is still connecting to Pi";
pub(super) const PROBE_SLOT: &str = "#stereo-rpc-probe";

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
pub(super) struct RendererGeneration {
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

    pub(super) fn read_rpc_return_contract(&self, dir: &std::path::Path) -> Option<u32> {
        if self.inst.props["view"] != "gui-v2" {
            return None;
        }
        let source = std::fs::read_to_string(dir.join("mod.json")).ok()?;
        serde_json::from_str::<mods::Hint>(&source)
            .ok()?
            .rpc_return_results()
    }

    pub(super) fn capture_rpc_return_contract(&mut self, version: Option<u32>, cx: &App) {
        self.rpc_return_contract = self
            .renderer_generation(cx)
            .zip(version)
            .map(|(renderer, version)| (renderer.generation, version));
    }

    fn rpc_return_version(&self, renderer: RendererGeneration) -> Option<u32> {
        self.rpc_return_contract
            .filter(|(generation, _)| {
                self.id == renderer.copy && *generation == renderer.generation
            })
            .map(|(_, version)| version)
    }
}

pub(super) struct Recovery {
    target: Target,
    renderer: Option<RendererGeneration>,
    stage: Stage,
}

impl Recovery {
    fn tracks_operation(&self) -> bool {
        matches!(
            self.stage,
            Stage::ReturnUnknown { .. } | Stage::Forcing { .. } | Stage::Failed { .. }
        )
    }

    fn matches_renderer(&self, renderer: Option<RendererGeneration>) -> bool {
        self.tracks_operation() || self.renderer == renderer
    }
}

fn reset_after_core_reconnect(recovery: &mut HashMap<String, Recovery>) {
    // A reconnect does not resolve a bounded return or a committed Force.
    recovery.retain(|_, entry| entry.tracks_operation());
}

enum Stage {
    Graceful {
        request: String,
        attempt: String,
    },
    Available(&'static str),
    Confirm(&'static str),
    ReturnUnknown {
        attempt: String,
        failure_reported: bool,
    },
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

#[derive(Clone, Copy)]
enum RecoveryAction {
    Switching,
    Unavailable,
    Healthy,
    Offer(&'static str),
    Confirm(&'static str),
    Status {
        retry: Option<&'static str>,
        allows_graceful: bool,
    },
}

impl AppWindow {
    pub(super) fn rpc_core_reconnected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        reset_after_core_reconnect(&mut self.rpc_recovery);
        self.observe_view_attempts(window, cx);
        if matches!(self.rpc_overlay, Some(Overlay::Menu(_))) {
            self.close_rpc_overlay(false, window, cx);
        }
        self.prune_rpc_overlay(window, cx);
    }

    fn rpc_probe_folder(&self) -> Option<&Found> {
        self.view_mod("stereo-view").filter(|folder| {
            folder.hint.rpc_probe == Some(1) && folder.hint.rpc_return_results().is_some()
        })
    }

    /// One offscreen copy runs Stereo's probe, without starting Pi or attaching a route.
    pub(super) fn sync_rpc_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let supported = self.rpc_probe_folder().is_some();
        if self.copies.contains_key(PROBE_SLOT) == supported {
            return false;
        }
        self.rpc_ready_probe = None;
        if supported {
            let copy = self.load(
                Instance {
                    name: "stereo-view".into(),
                    props: json!({"view":"gui-v2", "rpcProbe":true}),
                },
                window,
                cx,
            );
            self.copies.insert(PROBE_SLOT.into(), copy);
        } else {
            self.remove_copy(PROBE_SLOT, window, cx);
        }
        true
    }

    /// Without the App file watcher, the regular folder scan also leaves the
    /// previous source behind when an embedded dependency changes.
    pub(super) fn refresh_unwatched_rpc_probe(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.file_events.is_some() || !self.copies.contains_key(PROBE_SLOT) {
            return;
        }
        let Some(folder) = self.rpc_probe_folder() else {
            return;
        };
        let stamp = crate::files::mod_stamp(&folder.dir);
        let previous = self
            .mod_stamps
            .borrow_mut()
            .insert("stereo-view".into(), stamp.clone());
        if previous.as_ref() != Some(&stamp) {
            self.remove_copy(PROBE_SLOT, window, cx);
        }
    }

    fn rpc_probe_generation(&self, cx: &App) -> Option<RendererGeneration> {
        let folder = self.rpc_probe_folder()?;
        let copy = self.copies.get(PROBE_SLOT)?;
        if copy.error.is_some() {
            return None;
        }
        if let Some(revision) = self
            .file_events
            .as_ref()
            .and_then(|events| events.revision(&folder.dir))
            && copy.source_revision != Some(revision)
        {
            return None;
        }
        let renderer = copy.renderer_generation(cx)?;
        copy.rpc_return_version(renderer).map(|_| renderer)
    }

    pub(super) fn rpc_probe_ready(&self, cx: &App) -> bool {
        self.rpc_probe_version(cx).is_some()
    }

    pub(super) fn rpc_probe_version(&self, cx: &App) -> Option<u32> {
        let renderer = self.rpc_ready_probe?;
        if self.rpc_probe_generation(cx) != Some(renderer) {
            return None;
        }
        self.copies.get(PROBE_SLOT)?.rpc_return_version(renderer)
    }

    // Only the hidden copy's own reply attests to its current loaded incarnation.
    fn apply_rpc_probe_ready(
        &mut self,
        renderer: RendererGeneration,
        connected: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .copies
            .get(PROBE_SLOT)
            .is_none_or(|copy| copy.id != renderer.copy)
        {
            return false;
        }
        if self.rpc_probe_generation(cx) == Some(renderer) {
            let ready = connected.then_some(renderer);
            if self.rpc_ready_probe != ready {
                self.rpc_ready_probe = ready;
                self.publish_model(cx);
                cx.notify();
            }
        }
        true
    }

    pub(super) fn rpc_recovery_target(&self, pane: &str) -> Option<Target> {
        let address = self.pane_view_address(pane)?;
        let route = crate::agents::rpc_pane(self.live.get(&address)?)?;
        Some(Target { address, route })
    }

    fn rpc_recovery_current(&self, pane: &str, target: &Target) -> bool {
        self.rpc_recovery_target(pane).as_ref() == Some(target)
    }

    pub(super) fn rpc_renderer(&self, pane: &str, cx: &App) -> Option<RendererGeneration> {
        self.copies
            .get(&format!("{pane}#view"))?
            .renderer_generation(cx)
    }

    fn rpc_target_copy(&self, pane: &str, target: &Target) -> Option<&Copy> {
        let copy = self.copies.get(&format!("{pane}#view"))?;
        let props = &copy.inst.props;
        (copy.inst.name == "stereo-view"
            && props["view"] == "gui-v2"
            && props["terminal"] == target.address
            && props["rpcSocket"] == target.route["socket"]
            && props["rpcOwner"] == target.route["owner"]
            && props["rpcSession"] == target.route["session"])
            .then_some(copy)
    }

    pub(super) fn rpc_mount_confirmed(&self, pane: &str, target: &Target, cx: &App) -> bool {
        self.rpc_target_copy(pane, target).is_some_and(|copy| {
            let Some((renderer, route)) = &copy.rpc_connection else {
                return false;
            };
            route == target
                && copy.renderer_generation(cx) == Some(*renderer)
                && copy.rpc_return_version(*renderer) == Some(3)
                && copy.error.is_none()
                && copy
                    .root
                    .as_ref()
                    .and_then(|root| root.read(cx).script_view())
                    .is_some_and(|view| {
                        let view = view.read(cx);
                        view.snapshot().is_some() && !view.render_failed()
                    })
        })
    }

    pub(super) fn rpc_mount_failed(&self, pane: &str, target: &Target, cx: &App) -> bool {
        self.rpc_target_copy(pane, target)
            .is_some_and(|copy| copy.error.is_some() || self.rpc_renderer_failed(pane, cx))
    }

    fn rpc_ready(
        &mut self,
        renderer: RendererGeneration,
        connected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.apply_rpc_probe_ready(renderer, connected, cx) {
            return;
        }
        let Some(pane) = self
            .copies
            .iter()
            .find_map(|(slot, copy)| {
                (copy.id == renderer.copy)
                    .then(|| slot.strip_suffix("#view"))
                    .flatten()
            })
            .map(str::to_owned)
        else {
            return;
        };
        let Some(target) = self.rpc_recovery_target(&pane) else {
            return;
        };
        let Some(copy) = self.rpc_target_copy(&pane, &target) else {
            return;
        };
        if copy.error.is_some()
            || copy.renderer_generation(cx) != Some(renderer)
            || copy.rpc_return_version(renderer) != Some(3)
        {
            return;
        }
        let copy = self
            .copies
            .get_mut(&format!("{pane}#view"))
            .expect("matching renderer copy");
        copy.rpc_connection = connected.then(|| (renderer, target.clone()));
        if connected
            && self.rpc_recovery.get(&pane).is_some_and(|entry| {
                entry.target == target
                    && entry.renderer == Some(renderer)
                    && matches!(entry.stage, Stage::Available(reason) | Stage::Confirm(reason) if reason != NO_RENDERER)
            })
        {
            // A new connection is stronger than an earlier warm-up or no-reply
            // result from this copy. It never undoes consent already acted on.
            self.rpc_recovery.remove(&pane);
            if self.rpc_dialog_for(&pane) {
                self.close_rpc_overlay(true, window, cx);
            }
        }
        self.observe_view_attempts(window, cx);
        cx.notify();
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
        self.prune_rpc_recovery_inner(window, cx, true);
    }

    pub(super) fn prune_rpc_recovery_inner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        publish_loading: bool,
    ) {
        self.observe_view_attempts_inner(window, cx, publish_loading);
        let finished: Vec<_> = self
            .rpc_recovery
            .iter()
            .filter_map(|(pane, entry)| {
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
                let late_result = match &entry.stage {
                    Stage::ReturnUnknown {
                        attempt,
                        failure_reported,
                    } => self.rpc_return_resolved(pane, &entry.target, attempt, *failure_reported),
                    _ => false,
                };
                let stale = if entry.tracks_operation() {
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
                        || (matches!(entry.stage, Stage::Confirm(_))
                            && (!shown
                                || !matches!(
                                    self.rpc_recovery_action(pane, &entry.target, cx),
                                    RecoveryAction::Confirm(_)
                                )))
                };
                (returned || late_result || stale).then(|| {
                    (
                        pane.clone(),
                        returned && shown,
                        late_result && shown && !stale,
                    )
                })
            })
            .collect();

        for (pane, show_success, restore_focus) in finished {
            self.rpc_recovery.remove(&pane);
            if self.rpc_dialog_for(&pane) {
                self.close_rpc_overlay(restore_focus, window, cx);
            }
            if show_success {
                self.open_overlay(format!("rpc-tui-success-{}", mods::new_overlay_id()), json!({
                    "kind": "toast", "notification": {
                        "title": "Back in TUI — same Pi session", "level": "success", "timeout": 3500
                    }
                }), window, cx);
            }
        }
        self.prune_rpc_overlay(window, cx);
    }

    fn rpc_return_resolved(
        &self,
        pane: &str,
        target: &Target,
        attempt: &str,
        failure_reported: bool,
    ) -> bool {
        let Some(record) = self.live.get(&target.address) else {
            return false;
        };
        (self.rpc_recovery_current(pane, target)
            && ((failure_reported && !self.rpc_switch_in_progress(&target.address))
                || pane_view_attempt::exact_view_failed(record, attempt)))
            || (record["labels"]["herdr.rpc.attempt"] == attempt
                && self.rpc_returned_to_tui(pane, target))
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

    pub(super) fn rpc_view_slot_reserved(&self, pane: &str, address: &str, cx: &App) -> bool {
        self.rpc_recovery.get(pane).is_some_and(|entry| {
            entry.target.address == address
                && (matches!(entry.stage, Stage::Forcing { .. })
                    || matches!(
                        self.rpc_recovery_action(pane, &entry.target, cx),
                        RecoveryAction::Confirm(_)
                    ))
        })
    }

    pub(super) fn rpc_switch_in_progress(&self, address: &str) -> bool {
        self.live.get(address).is_some_and(|record| {
            record["labels"]["herdr.rpc.transition"]
                .as_str()
                .is_some_and(|label| !label.is_empty())
        })
    }

    fn rpc_recovery_action(&self, pane: &str, target: &Target, cx: &App) -> RecoveryAction {
        if !self.pane_in_shown_tab(pane) || !self.rpc_recovery_current(pane, target) {
            return RecoveryAction::Unavailable;
        }
        let switching = self.rpc_switch_in_progress(&target.address);
        let stage = self.rpc_recovery_stage(pane, target, cx);
        let renderer_failed = self.rpc_renderer_failed(pane, cx);
        match stage {
            Some(Stage::ReturnUnknown { .. }) => RecoveryAction::Status {
                retry: None,
                allows_graceful: false,
            },
            Some(Stage::Failed { reason, error, .. }) => {
                let same_renderer = self.rpc_recovery[pane].renderer == self.rpc_renderer(pane, cx);
                let retry = if switching || !error.can_retry() {
                    None
                } else if renderer_failed {
                    Some(NO_RENDERER)
                } else if *reason != NO_RENDERER
                    && same_renderer
                    && !self.rpc_mount_confirmed(pane, target, cx)
                {
                    Some(*reason)
                } else {
                    None
                };
                let allows_graceful = error.can_retry()
                    && !switching
                    && !renderer_failed
                    && self.rpc_graceful_ready(pane, target, cx);
                RecoveryAction::Status {
                    retry,
                    allows_graceful,
                }
            }
            _ if switching => RecoveryAction::Switching,
            Some(Stage::Forcing { .. }) => RecoveryAction::Switching,
            Some(Stage::Confirm(_)) if renderer_failed => RecoveryAction::Confirm(NO_RENDERER),
            Some(Stage::Confirm(reason)) if *reason != NO_RENDERER => {
                RecoveryAction::Confirm(*reason)
            }
            _ if renderer_failed => RecoveryAction::Offer(NO_RENDERER),
            Some(Stage::Graceful { .. }) => RecoveryAction::Switching,
            _ if self.pane_view_attempts.contains_key(pane) => RecoveryAction::Switching,
            Some(Stage::Available(reason)) if *reason != NO_RENDERER => {
                RecoveryAction::Offer(*reason)
            }
            _ if self.rpc_view_version(pane, target, cx) == Some(3)
                && !self.rpc_mount_confirmed(pane, target, cx) =>
            {
                RecoveryAction::Unavailable
            }
            _ => RecoveryAction::Healthy,
        }
    }

    fn rpc_graceful_ready(&self, pane: &str, target: &Target, cx: &App) -> bool {
        self.rpc_target_copy(pane, target).is_some_and(|copy| {
            copy.error.is_none()
                && copy.renderer_generation(cx).is_some_and(|renderer| {
                    // Older renderers have no connection signal; try the
                    // ordinary return through the live renderer.
                    copy.rpc_return_version(renderer) != Some(3)
                        || self.rpc_mount_confirmed(pane, target, cx)
                })
        })
    }

    fn rpc_view_version(&self, pane: &str, target: &Target, cx: &App) -> Option<u32> {
        let copy = self.rpc_target_copy(pane, target)?;
        copy.rpc_return_version(copy.renderer_generation(cx)?)
    }

    pub(super) fn request_rpc_return(
        &mut self,
        pane: String,
        mode: &'static str,
        recover: bool,
        id: Option<String>,
        person: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_in_shown_tab(&pane) {
            return self.fail("Show this pane before switching it to TUI.");
        }
        let Some(target) = self.rpc_recovery_target(&pane) else {
            return self.fail("No current GUI v2 Pi in this pane.");
        };
        let action = self.rpc_recovery_action(&pane, &target, cx);
        if recover {
            if self.offer_rpc_tui(&pane, &target, window, cx) {
                return;
            }
            return self.fail(match action {
                RecoveryAction::Switching => "Wait for the current pane switch to finish.",
                RecoveryAction::Status { .. } => "Open Pane actions to check the previous switch.",
                RecoveryAction::Unavailable => "The pane is not ready for Force TUI.",
                RecoveryAction::Healthy => {
                    "Force TUI is only available when GUI v2 cannot switch normally."
                }
                _ => "Close the open dialog before using Force TUI.",
            });
        }
        match action {
            RecoveryAction::Switching | RecoveryAction::Confirm(_) => {
                return self.refuse_view_attempt(&pane, &target.address, mode, "switching", cx);
            }
            RecoveryAction::Status {
                allows_graceful, ..
            } if !allows_graceful || mode != "tui" => {
                if mode == "tui" {
                    self.reopen_rpc_status(&pane, &target, window, cx);
                }
                return self.refuse_view_attempt(
                    &pane,
                    &target.address,
                    mode,
                    "check-switch-status",
                    cx,
                );
            }
            RecoveryAction::Offer(reason)
                if mode == "tui"
                    && (reason == NO_RENDERER
                        || self.rpc_view_version(&pane, &target, cx) == Some(3)) =>
            {
                // Older renderers cannot report a new connection. Keep their
                // normal TUI control graceful while the renderer can receive it.
                let code = if self.offer_rpc_tui(&pane, &target, window, cx) {
                    "recovery-confirmation"
                } else {
                    "unavailable"
                };
                return self.refuse_view_attempt(&pane, &target.address, mode, code, cx);
            }
            _ if self.rpc_renderer_failed(&pane, cx) => {
                return self.refuse_view_attempt(&pane, &target.address, mode, "unavailable", cx);
            }
            _ => {}
        }
        let Some(copy) = self.copies.get(&format!("{pane}#view")) else {
            return;
        };
        let copy_id = copy.id;
        let renderer = copy.renderer_generation(cx);
        // Silence from a legacy or independently reloaded renderer does not prove an outage.
        let version = renderer.and_then(|renderer| copy.rpc_return_version(renderer));
        let Some(id) = self.begin_view_attempt(
            &pane,
            &target.address,
            mode,
            pane_view_attempt::Correlation {
                exact: version == Some(3),
                followup_id: id,
                person,
            },
            window,
            cx,
        ) else {
            return;
        };
        let command = match (mode, version) {
            (_, Some(3)) => format!("rpc-return:{mode}:{id}:3"),
            ("tui", Some(2)) => format!("rpc-return:{mode}:{id}"),
            _ => format!("rpc-return:{mode}"),
        };
        let previous_force = matches!(
            action,
            RecoveryAction::Status {
                allows_graceful: true,
                ..
            }
        );
        if !mods::queue_command_to(copy_id, &command) {
            self.finish_view_attempt(&pane, &id, "refused", Some("unavailable"), window, cx);
            if mode == "tui" && !previous_force {
                self.rpc_recovery.insert(
                    pane,
                    Recovery {
                        target,
                        renderer,
                        stage: Stage::Available(NO_REPLY),
                    },
                );
            }
            cx.notify();
            return;
        }
        if previous_force {
            // The previous no-send result is superseded only once a new
            // ordinary return has actually reached the renderer's queue.
            self.rpc_recovery.remove(&pane);
            if self.rpc_dialog_for(&pane) {
                self.close_rpc_overlay(true, window, cx);
            }
        }
        if version != Some(3) && !(mode == "tui" && version == Some(2)) {
            return;
        }
        self.rpc_recovery.insert(
            pane.clone(),
            Recovery {
                target: target.clone(),
                renderer,
                stage: Stage::Graceful {
                    request: id.clone(),
                    attempt: id.clone(),
                },
            },
        );
        // Returning to the kept TUI does not transfer history, so it has a
        // bounded renderer-confirmation stage even for arbitrarily large sessions.
        let timeout = if version == Some(2) {
            HANDOFF_WAIT
        } else {
            RETURN_CONFIRMATION_WAIT
        };
        self.watch_rpc_handoff(pane, target, id, timeout, version == Some(2), window, cx);
    }

    pub(super) fn clear_failed_rpc_handoff(&mut self, pane: &str, id: &str) {
        if self.rpc_recovery.get(pane).is_some_and(
            |entry| matches!(&entry.stage, Stage::Graceful { attempt, .. } if attempt == id),
        ) {
            self.rpc_recovery.remove(pane);
        }
    }

    fn watch_rpc_handoff(
        &self,
        pane: String,
        target: Target,
        request: String,
        timeout: Duration,
        legacy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(timeout).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.observe_view_attempts(window, cx);
                let Some(Stage::Graceful {
                    request: pending,
                    attempt,
                }) = this.rpc_recovery_stage(&pane, &target, cx)
                else {
                    return;
                };
                if *pending != request || !this.rpc_recovery_current(&pane, &target) {
                    return;
                }
                let attempt = attempt.clone();
                tracing::warn!(
                    stage = "renderer-return",
                    "Renderer did not confirm the return from GUI v2 before the stage deadline"
                );
                this.finish_view_attempt(
                    &pane,
                    &attempt,
                    "unknown",
                    Some(if legacy {
                        "renderer-return-timeout-legacy"
                    } else {
                        "renderer-return-timeout"
                    }),
                    window,
                    cx,
                );
                if let Some(entry) = this.rpc_recovery.get_mut(&pane) {
                    entry.stage = if legacy {
                        Stage::Available(NO_REPLY)
                    } else {
                        Stage::ReturnUnknown {
                            attempt,
                            failure_reported: false,
                        }
                    };
                }
                this.prune_rpc_recovery(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn rpc_view_result(
        &mut self,
        copy: u64,
        generation: u64,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let renderer = RendererGeneration { copy, generation };
        if args["outcome"] == "ready" {
            if let Some(connected) = args["connected"].as_bool() {
                self.rpc_ready(renderer, connected, window, cx);
            }
            return;
        }
        let (Some(request), Some(outcome)) =
            (Self::arg(args, "request"), Self::arg(args, "outcome"))
        else {
            return;
        };
        let Some((pane, target, late_failure)) =
            self.rpc_recovery.iter().find_map(|(pane, entry)| {
                if entry.renderer != Some(renderer) || self.rpc_renderer(pane, cx) != Some(renderer)
                {
                    return None;
                }
                let late_failure = match &entry.stage {
                    Stage::Graceful {
                        request: pending, ..
                    } if request == pending => false,
                    Stage::ReturnUnknown { attempt, .. }
                        if request == attempt && outcome == "failed" =>
                    {
                        true
                    }
                    _ => return None,
                };
                Some((pane.clone(), entry.target.clone(), late_failure))
            })
        else {
            return;
        };
        let Some(version) = self
            .copies
            .get(&format!("{pane}#view"))
            .and_then(|copy| copy.rpc_return_version(renderer))
        else {
            return;
        };
        if !self.rpc_recovery_current(&pane, &target) {
            return;
        }
        if late_failure {
            if version == 3
                && let Some(Stage::ReturnUnknown {
                    failure_reported, ..
                }) = self
                    .rpc_recovery
                    .get_mut(&pane)
                    .map(|entry| &mut entry.stage)
            {
                // Core's transition update and the renderer reply can arrive in
                // either order. The reply remains valid while the switch gate is set.
                *failure_reported = true;
                self.prune_rpc_recovery(window, cx);
                cx.notify();
            }
            return;
        }
        let reason = Self::arg(args, "reason");
        if version == 3
            && (outcome == "unavailable" || (outcome == "refused" && reason == Some("warming")))
            && let Some(copy) = self.copies.get_mut(&format!("{pane}#view"))
        {
            // Do not mistake a connection observed before this outage for recovery.
            copy.rpc_connection = None;
        }
        let completion = match outcome {
            "refused" => Some((
                "refused",
                if version == 2 && reason != Some("warming") {
                    None
                } else {
                    reason
                },
            )),
            "unavailable" => Some(("refused", Some("unavailable"))),
            "failed" if version == 3 => Some(("failed", None)),
            "unknown" if version == 3 => Some(("unknown", None)),
            _ => None,
        };
        if let Some((result, reason)) = completion {
            if result == "refused" && version == 3 {
                let proof = Self::arg(args, "reservation").filter(|value| {
                    uuid::Uuid::parse_str(value).is_ok_and(|id| {
                        id.get_version_num() == 4
                            && id.get_variant() == uuid::Variant::RFC4122
                            && id.to_string() == *value
                    })
                });
                self.finish_proven_view_refusal(&pane, request, reason, proof, window, cx);
            } else {
                self.finish_view_attempt(&pane, request, result, reason, window, cx);
            }
        }
        let Some(entry) = self.rpc_recovery.get_mut(&pane) else {
            return;
        };
        match outcome {
            "refused" if reason == Some("warming") => {
                entry.stage = Stage::Available(WARMING_EXPIRED)
            }
            "refused" => {
                self.rpc_recovery.remove(&pane);
            }
            "failed" if version == 3 => {
                self.rpc_recovery.remove(&pane);
            }
            "unknown" if version == 3 => {
                entry.stage = Stage::ReturnUnknown {
                    attempt: request.to_owned(),
                    failure_reported: false,
                };
                self.prune_rpc_recovery(window, cx);
            }
            "unavailable" => entry.stage = Stage::Available(NO_REPLY),
            "switching" if version == 2 => {
                let timer = mods::new_overlay_id();
                entry.stage = Stage::Graceful {
                    request: timer.clone(),
                    attempt: request.to_owned(),
                };
                self.watch_rpc_handoff(pane, target, timer, RETURN_WAIT, true, window, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn retire_failed_rpc_reload(
        &mut self,
        pane: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A transactional reload keeps the old JS generation alive on failure,
        // but the old relay streams have already been closed.
        self.retire_renderer_bound_view_attempt(pane, window, cx);
        if self
            .rpc_recovery
            .get(pane)
            .is_some_and(|entry| matches!(entry.stage, Stage::Graceful { .. }))
        {
            self.rpc_recovery.remove(pane);
        }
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
        let action = self.rpc_recovery_action(pane, target, cx);
        if self.rpc_dialog_for(pane) {
            return matches!(action, RecoveryAction::Confirm(_));
        }
        if self.rpc_modal_focus().is_some() || self.overlays.iter().any(|o| o.kind.modal_keys()) {
            return false;
        }
        let RecoveryAction::Offer(reason) = action else {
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
        // An older CLI attempt cannot report the result of a separate Force operation.
        self.retire_view_attempt(pane, window, cx);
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
        if !self.rpc_dialog_is(expected) {
            return;
        }
        let RecoveryAction::Confirm(reason) = self.rpc_recovery_action(pane, target, cx) else {
            self.prune_rpc_recovery(window, cx);
            return;
        };
        // Belt and suspenders: an older view-verification caller must not
        // mistake the result of a separately confirmed Force for its own.
        self.retire_view_attempt(pane, window, cx);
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
        let (title, detail) = if self.is_peek_pane(pane) {
            let reason = if self.rpc_mount_failed(pane, &target, cx) {
                NO_RENDERER
            } else if self.live[&target.address]["labels"]["herdr.rpc.error"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            {
                "GUI v2 disconnected"
            } else {
                return None;
            };
            (reason, "Open the helper as a tab to recover it")
        } else {
            match self.rpc_recovery_stage(pane, &target, cx) {
                Some(Stage::Failed { error, .. }) if !self.rpc_dialog_for(pane) => {
                    let title = if error.can_retry() {
                        "Force TUI failed"
                    } else {
                        "Force TUI not confirmed"
                    };
                    (title, error.message())
                }
                Some(Stage::Failed { .. }) => return None,
                Some(Stage::Forcing { reason, .. }) => (*reason, "Returning to TUI…"),
                Some(Stage::ReturnUnknown { .. }) if !self.rpc_dialog_for(pane) => (
                    "View switch not confirmed",
                    "Open Pane actions to check the previous switch.",
                ),
                _ => match self.rpc_recovery_action(pane, &target, cx) {
                    RecoveryAction::Offer(reason) | RecoveryAction::Confirm(reason) => {
                        (reason, "Open Pane actions to recover this pane.")
                    }
                    _ => return None,
                },
            }
        };
        let detail_element = if self.is_peek_pane(pane) {
            div()
                .text_color(c("muted"))
                .child(detail)
                .id("rpc-peek-recovery-notice")
                .role(gpui::Role::Status)
                .aria_label("Open the helper as a tab to recover it")
                .into_any_element()
        } else {
            div()
                .text_color(c("muted"))
                .child(detail)
                .into_any_element()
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
                .type_role("settings.help")
                .child(div().type_role("chrome.title").child(title))
                .child(detail_element)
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
                    attempt: "attempt".into(),
                }),
            ),
            (
                "unknown-return".into(),
                build(Stage::ReturnUnknown {
                    attempt: "earlier".into(),
                    failure_reported: false,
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
        assert!(
            matches!(&recovery["unknown-return"].stage, Stage::ReturnUnknown { attempt, .. } if attempt == "earlier")
        );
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
