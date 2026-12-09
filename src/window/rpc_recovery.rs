//! Native recovery for a GUI v2 pane. The script can report how a graceful
//! switch went; only the native confirmation can authorize the force request.
use super::*;

const HANDOFF_WAIT: Duration = Duration::from_secs(8);
const RETURN_WAIT: Duration = Duration::from_secs(16);
const RECOVERY_BUTTON_BORDER: f32 = 2.;
const NO_RENDERER: &str = "GUI v2 renderer unavailable";
const NO_REPLY: &str = "GUI v2 did not respond to the TUI switch";
const WARMING_EXPIRED: &str = "GUI v2 is still connecting to Pi";
pub(super) const PROBE_SLOT: &str = "#stereo-rpc-probe";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    address: String,
    route: Value,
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
    fn matches_renderer(&self, renderer: Option<RendererGeneration>) -> bool {
        matches!(self.stage, Stage::Forcing | Stage::Failed(_)) || self.renderer == renderer
    }
}

enum Stage {
    Graceful {
        request: String,
        attempt: String,
    },
    Available(&'static str),
    Confirm {
        reason: &'static str,
        cancel: FocusHandle,
        previous: Option<WeakFocusHandle>,
    },
    Forcing,
    Failed(String),
}

impl AppWindow {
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
        copy.rpc_connection = connected.then_some((renderer, target));
        self.observe_view_attempts(window, cx);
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
        self.observe_view_attempts(window, cx);
        let stale: Vec<String> = self
            .rpc_recovery
            .iter()
            .filter_map(|(pane, entry)| {
                (!self.rpc_recovery_current(pane, &entry.target)
                    || !entry.matches_renderer(self.rpc_renderer(pane, cx))
                    || (matches!(entry.stage, Stage::Confirm { .. })
                        && !self.pane_in_shown_tab(pane)))
                .then(|| pane.clone())
            })
            .collect();
        for pane in stale {
            if let Some(Recovery {
                stage: Stage::Confirm { cancel, .. },
                ..
            }) = self.rpc_recovery.remove(&pane)
                && cancel.is_focused(window)
            {
                self.restore_focus(window, cx);
            }
        }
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
            Some(Stage::Confirm { reason, .. }) => Some(*reason),
            Some(Stage::Forcing | Stage::Failed(_)) => None,
            _ if self.rpc_renderer_failed(pane, cx) => Some(NO_RENDERER),
            _ => None,
        }
    }

    pub(super) fn request_rpc_return(
        &mut self,
        pane: String,
        mode: &'static str,
        recover: bool,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_in_shown_tab(&pane) {
            return self.fail("Show this pane before switching it to TUI.");
        }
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
            Some(Stage::Graceful { .. } | Stage::Forcing | Stage::Confirm { .. })
        ) {
            return self.refuse_view_attempt(&pane, &target.address, mode, "switching", cx);
        }
        if mode == "tui" && self.rpc_recovery_reason(&pane, &target, cx).is_some() {
            // The header can open the warning, but cannot authorize a force request.
            self.offer_rpc_tui(&pane, &target, window, cx);
            return self.refuse_view_attempt(
                &pane,
                &target.address,
                mode,
                "recovery-confirmation",
                cx,
            );
        }
        if self.rpc_renderer_failed(&pane, cx) {
            return self.refuse_view_attempt(&pane, &target.address, mode, "unavailable", cx);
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
        if !mods::queue_command_to(copy_id, &command) {
            self.finish_view_attempt(&pane, &id, "refused", Some("unavailable"), window, cx);
            if mode == "tui" {
                self.rpc_recovery.insert(
                    pane,
                    Recovery {
                        target,
                        renderer,
                        stage: Stage::Available(NO_RENDERER),
                    },
                );
            }
            cx.notify();
            return;
        }
        let deadline = match (mode, version) {
            (_, Some(3)) => pane_view_attempt::TIMEOUT,
            ("tui", Some(2)) => HANDOFF_WAIT,
            _ => return,
        };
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
        self.watch_rpc_handoff(pane, target, id, deadline, version == Some(2), window, cx);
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
                this.finish_view_attempt(&pane, &attempt, "unknown", None, window, cx);
                if legacy {
                    if let Some(entry) = this.rpc_recovery.get_mut(&pane) {
                        entry.stage = Stage::Available(NO_REPLY);
                    }
                } else {
                    this.rpc_recovery.remove(&pane);
                }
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
        let Some((pane, target)) = self.rpc_recovery.iter().find_map(|(pane, entry)| {
            (entry.renderer == Some(renderer)
                && matches!(&entry.stage, Stage::Graceful { request: pending, .. } if request == pending)
                && self.rpc_renderer(pane, cx) == Some(renderer))
                .then(|| (pane.clone(), entry.target.clone()))
        }) else { return };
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
        let reason = Self::arg(args, "reason");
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
            _ => None,
        };
        if let Some((result, reason)) = completion {
            self.finish_view_attempt(&pane, request, result, reason, window, cx);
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
            "failed" | "unknown" if version == 3 => {
                self.rpc_recovery.remove(&pane);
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
        if matches!(
            self.rpc_recovery_stage(pane, target, cx),
            Some(Stage::Confirm { .. })
        ) {
            self.retire_view_attempt(pane, window, cx);
            return true;
        }
        let Some(reason) = self.rpc_recovery_reason(pane, target, cx) else {
            return false;
        };
        // Force is a separate operation. Neither a graceful timer nor a loaded
        // reply protocol is required for a CLI caller to be waiting here.
        self.retire_view_attempt(pane, window, cx);
        let cancel = cx.focus_handle().tab_stop(true);
        let previous = window.focused(cx).map(|focus| focus.downgrade());
        let renderer = self.rpc_renderer(pane, cx);
        self.rpc_recovery.insert(
            pane.to_owned(),
            Recovery {
                target: target.clone(),
                renderer,
                stage: Stage::Confirm {
                    reason,
                    cancel: cancel.clone(),
                    previous,
                },
            },
        );
        cancel.focus(window, cx);
        cx.notify();
        true
    }

    fn cancel_rpc_tui(
        &mut self,
        pane: &str,
        target: &Target,
        expected: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Stage::Confirm {
            reason,
            cancel,
            previous,
        }) = self.rpc_recovery_stage(pane, target, cx)
        else {
            return;
        };
        if cancel != expected {
            return;
        }
        let (reason, previous) = (
            *reason,
            previous.as_ref().and_then(WeakFocusHandle::upgrade),
        );
        if let Some(entry) = self.rpc_recovery.get_mut(pane) {
            entry.stage = Stage::Available(reason);
        }
        if let Some(previous) = previous {
            previous.focus(window, cx);
        } else {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    fn confirm_rpc_tui(
        &mut self,
        pane: String,
        target: Target,
        expected: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_in_shown_tab(&pane)
            || !self.rpc_recovery_current(&pane, &target)
            || !matches!(self.rpc_recovery_stage(&pane, &target, cx), Some(Stage::Confirm { cancel, .. }) if cancel == expected)
        {
            return;
        }
        let Some(entry) = self.rpc_recovery.get_mut(&pane) else {
            return;
        };
        entry.stage = Stage::Forcing;
        cx.notify();
        let core = self.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (address, route) = (target.address.clone(), target.route.clone());
            let result = cx.background_executor().spawn(async move { crate::agents::force_rpc_tui(&core, &address, &route) }).await;
            let failure = match result {
                Err(error) => error,
                Ok(()) => {
                    cx.background_executor().timer(RETURN_WAIT).await;
                    "Pi accepted Force TUI but the pane did not return to TUI. Check the Pi session before taking further action.".into()
                }
            };
            let _ = this.update_in(cx, |this, _, cx| {
                if this.rpc_recovery_current(&pane, &target)
                    && let Some(entry) = this.rpc_recovery.get_mut(&pane)
                    && entry.target == target && matches!(entry.stage, Stage::Forcing)
                {
                    entry.stage = Stage::Failed(failure);
                    cx.notify();
                }
            });
        }).detach();
    }

    /// Add nothing to a healthy pane, including while its graceful switch runs.
    pub(super) fn render_rpc_recovery(
        &self,
        pane: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.rpc_recovery_target(pane)?;
        let pane = pane.to_owned();
        let section = div()
            .id(ElementId::Name(format!("rpc-recovery-{pane}").into()))
            .flex()
            .flex_col()
            .gap(ui_scale::length(8.))
            .px(ui_scale::length(12.))
            .py(ui_scale::length(8.))
            .text_size(Text::Body.size())
            .text_color(c("foreground"));
        let notice = |text: SharedString| {
            div()
                .text_size(Text::Secondary.size())
                .text_color(c("muted"))
                .child(text)
        };
        if self.is_peek_pane(&pane) {
            let reason = if self.rpc_mount_failed(&pane, &target, cx) {
                NO_RENDERER
            } else if self.live[&target.address]["labels"]["herdr.rpc.error"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            {
                // The supervisor can keep the route published after losing its broker.
                // Its normal "Switch to TUI" hint does not apply to a peek.
                "GUI v2 disconnected"
            } else {
                return None;
            };
            return Some(
                section
                    .child(div().font_weight(Text::Heading.weight()).child(reason))
                    .child(
                        notice("Open the helper as a tab to recover it".into())
                            .id("rpc-peek-recovery-notice")
                            .role(gpui::Role::Status)
                            .aria_label("Open the helper as a tab to recover it"),
                    )
                    .into_any_element(),
            );
        }
        Some(match self.rpc_recovery_stage(&pane, &target, cx) {
            Some(Stage::Confirm { reason: _, cancel, .. }) => {
                let escape = (pane.clone(), target.clone(), cancel.clone());
                let dismiss = (pane.clone(), target.clone(), cancel.clone());
                let confirm = cancel.clone();
                section.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.cancel_rpc_tui(&escape.0, &escape.1, &escape.2, window, cx);
                        cx.stop_propagation();
                    }
                }))
                    .child(div().font_weight(Text::Heading.weight()).child("Force Pi back to TUI?"))
                    .child(notice("This discards the GUI v2 draft and pending attachments and interrupts the current turn. Pi will reopen the same saved session.".into()))
                    .child(div().flex().flex_wrap().gap(ui_scale::length(8.))
                        .child(recovery_button("rpc-force-cancel", "Cancel").track_focus(cancel)
                            .on_click(cx.listener(move |this, _, window, cx| this.cancel_rpc_tui(&dismiss.0, &dismiss.1, &dismiss.2, window, cx))))
                        .child(recovery_button("rpc-force-confirm", "Force TUI")
                            .on_click(cx.listener(move |this, _, window, cx| this.confirm_rpc_tui(pane.clone(), target.clone(), &confirm, window, cx)))))
            }
            Some(Stage::Forcing) => section.child("Returning to TUI…"),
            Some(Stage::Failed(error)) => section
                .child(div().font_weight(Text::Heading.weight()).child("Force TUI failed"))
                .child(notice(error.clone().into())),
            _ => {
                let reason = self.rpc_recovery_reason(&pane, &target, cx)?;
                section
                    .child(div().font_weight(Text::Heading.weight()).child(reason))
                    .child(notice("Choose TUI to recover this pane.".into()))
            }
        }.into_any_element())
    }
}

fn recovery_button(id: &'static str, label: &'static str) -> gpui_base::Button {
    gpui_base::Button::new(id)
        .self_start()
        .cursor_pointer()
        .min_h(ui_scale::length(24.))
        .px(ui_scale::length(10.))
        .py(ui_scale::length(4.))
        .rounded(ui_scale::length(4.))
        .border(ui_scale::length(RECOVERY_BUTTON_BORDER))
        .border_color(c("border"))
        .bg(c("raised"))
        .text_size(Text::Secondary.size())
        .text_color(c("foreground"))
        .hover(|style| style.bg(c("hover")))
        // Cancel receives programmatic focus even when opening with the pointer.
        .focus(|style| style.border_color(c("accent")))
        .accessibility_label(label)
        .child(label)
}
