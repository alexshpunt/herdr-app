//! Native recovery for a GUI v2 pane. The script can report how a graceful
//! switch went; only the native confirmation can authorize the force request.
use super::*;

const HANDOFF_WAIT: Duration = Duration::from_secs(8);
const RETURN_WAIT: Duration = Duration::from_secs(16);
const NO_RENDERER: &str = "GUI v2 renderer unavailable";
const NO_REPLY: &str = "GUI v2 did not respond to the TUI switch";
const WARMING_EXPIRED: &str = "GUI v2 is still connecting to Pi";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    address: String,
    route: Value,
}

pub(super) struct Recovery {
    target: Target,
    stage: Stage,
}

enum Stage {
    Graceful {
        request: String,
        copy: u64,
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
    fn rpc_recovery_target(&self, pane: &str) -> Option<Target> {
        let address = self.pane_view_address(pane)?;
        let route = crate::agents::rpc_pane(self.live.get(&address)?)?;
        Some(Target { address, route })
    }

    fn rpc_recovery_current(&self, pane: &str, target: &Target) -> bool {
        self.rpc_recovery_target(pane).as_ref() == Some(target)
    }

    fn rpc_recovery_stage(&self, pane: &str, target: &Target) -> Option<&Stage> {
        self.rpc_recovery
            .get(pane)
            .filter(|entry| entry.target == *target)
            .map(|entry| &entry.stage)
    }

    pub(super) fn prune_rpc_recovery(&mut self) {
        self.rpc_recovery.retain(|pane, entry| {
            let address = self
                .swapped
                .get(pane)
                .cloned()
                .or_else(|| self.model.address_of(pane));
            address.as_ref() == Some(&entry.target.address)
                && self
                    .live
                    .get(&entry.target.address)
                    .and_then(crate::agents::rpc_pane)
                    .as_ref()
                    == Some(&entry.target.route)
        });
    }

    pub(super) fn rpc_renderer_failed(&self, pane: &str, cx: &App) -> bool {
        self.copies
            .get(&format!("{pane}#view"))
            .and_then(|copy| copy.root.as_ref())
            .and_then(|root| root.read(cx).script_view())
            .is_none_or(|view| view.read(cx).render_failed())
    }

    fn rpc_recovery_reason(&self, pane: &str, target: &Target, cx: &App) -> Option<&'static str> {
        match self.rpc_recovery_stage(pane, target) {
            Some(Stage::Available(reason)) => Some(*reason),
            Some(Stage::Confirm { reason, .. }) => Some(*reason),
            Some(Stage::Forcing | Stage::Failed(_)) => None,
            _ if self.rpc_renderer_failed(pane, cx) => Some(NO_RENDERER),
            _ => None,
        }
    }

    fn rpc_return_version(&self, pane: &str, copy: u64) -> Option<u32> {
        self.copies
            .get(&format!("{pane}#view"))
            .filter(|mounted| mounted.id == copy)
            .and_then(|mounted| self.view_mod(&mounted.inst.name))
            .and_then(|found| found.hint.rpc_return_results())
    }

    pub(super) fn request_rpc_return(
        &mut self,
        pane: String,
        mode: &'static str,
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
        if let Some(Stage::Graceful { copy, .. }) = self.rpc_recovery_stage(&pane, &target)
            && self.rpc_return_version(&pane, *copy).is_none()
        {
            self.rpc_recovery.remove(&pane);
        }
        if matches!(
            self.rpc_recovery_stage(&pane, &target),
            Some(Stage::Graceful { .. } | Stage::Forcing | Stage::Confirm { .. })
        ) {
            return self.refuse_view_attempt(&pane, &target.address, mode, "switching", window, cx);
        }
        if mode == "tui" && self.rpc_recovery_reason(&pane, &target, cx).is_some() {
            // The same pane-header TUI choice remains useful without its renderer.
            // It can open the warning, but cannot authorize the force request.
            self.offer_rpc_tui(&pane, &target, window, cx);
            if let Some(id) = self.begin_view_attempt(&pane, &target.address, mode, false, window, cx) {
                self.finish_view_attempt(&pane, &id, "refused", Some("recovery-confirmation"), cx);
            }
            return;
        }
        if self.rpc_renderer_failed(&pane, cx) {
            return self.refuse_view_attempt(&pane, &target.address, mode, "unavailable", window, cx);
        }
        let Some(copy) = self.copies.get(&format!("{pane}#view")) else {
            return;
        };
        let copy_id = copy.id;
        let version = self.rpc_return_version(&pane, copy_id);
        let Some(id) = self.begin_view_attempt(&pane, &target.address, mode, version == Some(3), window, cx) else { return };
        let command = match (mode, version) {
            (_, Some(3)) => format!("rpc-return:{mode}:{id}:3"),
            ("tui", Some(2)) => format!("rpc-return:{mode}:{id}"),
            _ => format!("rpc-return:{mode}"),
        };
        if !mods::queue_command_to(copy_id, &command) {
            self.finish_view_attempt(&pane, &id, "refused", Some("unavailable"), cx);
            if mode == "tui" {
                self.rpc_recovery.insert(pane, Recovery { target, stage: Stage::Available(NO_RENDERER) });
            }
            cx.notify();
            return;
        }
        // A legacy renderer has no reply contract. Silence cannot distinguish
        // a real outage from an ordinary refusal, so don't arm recovery on it.
        if version.is_none() || (version == Some(2) && mode != "tui") { return; }
        let request = id;
        self.rpc_recovery.insert(
            pane.clone(),
            Recovery {
                target: target.clone(),
                stage: Stage::Graceful {
                    request: request.clone(),
                    copy: copy_id,
                },
            },
        );
        let timeout = if version == Some(3) { pane_view_attempt::TIMEOUT } else { HANDOFF_WAIT };
        self.watch_rpc_handoff(pane, target, request, timeout, window, cx);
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
                let Some(Stage::Graceful {
                    request: pending,
                    copy,
                }) = this.rpc_recovery_stage(&pane, &target)
                else {
                    return;
                };
                if *pending != request || !this.rpc_recovery_current(&pane, &target) {
                    return;
                }
                if this.rpc_return_version(&pane, *copy) == Some(2) {
                    this.rpc_recovery.insert(
                        pane,
                        Recovery {
                            target,
                            stage: Stage::Available(NO_REPLY),
                        },
                    );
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
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(request), Some(outcome)) =
            (Self::arg(args, "request"), Self::arg(args, "outcome"))
        else {
            return;
        };
        let Some((pane, target)) = self
            .rpc_recovery
            .iter()
            .find_map(|(pane, entry)| match &entry.stage {
                Stage::Graceful {
                    request: pending,
                    copy: source,
                } if request == pending && copy == *source => {
                    Some((pane.clone(), entry.target.clone()))
                }
                _ => None,
            })
        else {
            return;
        };
        let Some(version) = self.rpc_return_version(&pane, copy) else { return };
        if !self.rpc_recovery_current(&pane, &target) { return; }
        let reason = Self::arg(args, "reason");
        match outcome {
            "refused" => self.finish_view_attempt(&pane, request, "refused", if version == 2 && reason != Some("warming") { None } else { reason }, cx),
            "unavailable" => self.finish_view_attempt(&pane, request, "refused", Some("unavailable"), cx),
            "failed" if version == 3 => self.finish_view_attempt(&pane, request, "failed", None, cx),
            _ => {}
        }
        match outcome {
            "refused" if Self::arg(args, "reason") == Some("warming") => {
                // A locally queued handoff expired before it could reach Pi.
                // Repeated clicks may recover a stalled view, but a normal refusal may not.
                self.rpc_recovery.insert(
                    pane,
                    Recovery {
                        target,
                        stage: Stage::Available(WARMING_EXPIRED),
                    },
                );
            }
            "refused" => {
                self.rpc_recovery.remove(&pane);
            }
            "failed" | "unknown" if version == 3 => {
                self.rpc_recovery.remove(&pane);
            }
            "unavailable" => {
                self.rpc_recovery.insert(
                    pane,
                    Recovery {
                        target,
                        stage: Stage::Available(NO_REPLY),
                    },
                );
            }
            "switching" => {
                let request = mods::new_overlay_id();
                self.rpc_recovery.insert(
                    pane.clone(),
                    Recovery {
                        target: target.clone(),
                        stage: Stage::Graceful {
                            request: request.clone(),
                            copy,
                        },
                    },
                );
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
        if !self.rpc_recovery_current(pane, target) {
            return false;
        }
        if matches!(
            self.rpc_recovery_stage(pane, target),
            Some(Stage::Confirm { .. })
        ) {
            return true;
        }
        let Some(reason) = self.rpc_recovery_reason(pane, target, cx) else {
            return false;
        };
        let cancel = cx.focus_handle().tab_stop(true);
        let previous = window.focused(cx).map(|focus| focus.downgrade());
        self.rpc_recovery.insert(
            pane.to_owned(),
            Recovery {
                target: target.clone(),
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Stage::Confirm {
            reason, previous, ..
        }) = self.rpc_recovery_stage(pane, target)
        else {
            return;
        };
        let (reason, previous) = (
            *reason,
            previous.as_ref().and_then(WeakFocusHandle::upgrade),
        );
        self.rpc_recovery.insert(
            pane.to_owned(),
            Recovery {
                target: target.clone(),
                stage: Stage::Available(reason),
            },
        );
        if let Some(previous) = previous {
            previous.focus(window, cx);
        }
        cx.notify();
    }

    fn confirm_rpc_tui(
        &mut self,
        pane: String,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.rpc_recovery_current(&pane, &target)
            || !matches!(
                self.rpc_recovery_stage(&pane, &target),
                Some(Stage::Confirm { .. })
            )
        {
            return;
        }
        self.rpc_recovery.insert(
            pane.clone(),
            Recovery {
                target: target.clone(),
                stage: Stage::Forcing,
            },
        );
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
                if this.rpc_recovery_current(&pane, &target) && matches!(this.rpc_recovery_stage(&pane, &target), Some(Stage::Forcing)) {
                    this.rpc_recovery.insert(pane, Recovery { target, stage: Stage::Failed(failure) });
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
        Some(match self.rpc_recovery_stage(&pane, &target) {
            Some(Stage::Confirm { reason: _, cancel, .. }) => {
                let escape = (pane.clone(), target.clone());
                let dismiss = (pane.clone(), target.clone());
                section.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.cancel_rpc_tui(&escape.0, &escape.1, window, cx);
                        cx.stop_propagation();
                    }
                }))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Force Pi back to TUI?"))
                    .child(notice("This discards the GUI v2 draft and pending attachments and interrupts the current turn. Pi will reopen the same saved session.".into()))
                    .child(div().flex().flex_wrap().gap(ui_scale::length(8.))
                        .child(recovery_button("rpc-force-cancel", "Cancel").track_focus(cancel)
                            .on_click(cx.listener(move |this, _, window, cx| this.cancel_rpc_tui(&dismiss.0, &dismiss.1, window, cx))))
                        .child(recovery_button("rpc-force-confirm", "Force TUI")
                            .on_click(cx.listener(move |this, _, window, cx| this.confirm_rpc_tui(pane.clone(), target.clone(), window, cx)))))
            }
            Some(Stage::Forcing) => section.child("Returning to TUI…"),
            Some(Stage::Failed(error)) => section
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Force TUI failed"))
                .child(notice(error.clone().into())),
            _ => {
                let reason = self.rpc_recovery_reason(&pane, &target, cx)?;
                section
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(reason))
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
        .border_1()
        .border_color(c("border"))
        .bg(c("raised"))
        .text_size(Text::Secondary.size())
        .text_color(c("foreground"))
        .hover(|style| style.bg(c("hover")))
        .focus_visible(|style| style.border_color(c("accent")))
        .accessibility_label(label)
        .child(label)
}
