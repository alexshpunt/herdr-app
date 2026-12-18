//! Wait for a newly opened, interactive Pi before requesting its default view.
use super::*;
use gpui_base::Button;

pub(super) struct Loading {
    address: String,
    generation: u64,
    root: Option<u64>,
    since: Instant,
    pub(super) focus: FocusHandle,
    identity: Rc<()>,
    timer: bool,
}

impl AppWindow {
    pub(super) fn begin_fresh_pi_loading(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.model.pane_of(address) else {
            return;
        };
        if !self.pane_in_shown_tab(&pane)
            || self.model.focused_pane().as_deref() != Some(pane.as_str())
        {
            return;
        }
        let focus = cx.focus_handle();
        self.fresh_pi_loading.insert(
            pane,
            Loading {
                address: address.to_owned(),
                generation: self.core_generation,
                root: self
                    .live
                    .get(address)
                    .and_then(|r| r["pid"].as_u64())
                    .filter(|pid| *pid > 0),
                since: Instant::now(),
                focus: focus.clone(),
                identity: Rc::new(()),
                timer: false,
            },
        );
        self.focused_block = None;
        focus.focus(window, cx);
        self.sync(window, cx);
    }

    pub(super) fn cancel_fresh_pi_loading(
        &mut self,
        pane: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fresh_pi_loading.remove(pane).is_some() {
            self.sync(window, cx);
        }
    }

    pub(super) fn sync_fresh_pi_loading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<_> = self.fresh_pi_loading.keys().cloned().collect();
        for pane in panes {
            let state = &self.fresh_pi_loading[&pane];
            let valid = state.generation == self.core_generation
                && self.pane_view_address(&pane).as_deref() == Some(state.address.as_str())
                && self.pane_in_shown_tab(&pane)
                && self.model.focused_pane().as_deref() == Some(pane.as_str())
                && state.focus.contains_focused(window, cx)
                && state.root.is_none_or(|root| {
                    self.live
                        .get(&state.address)
                        .is_none_or(|r| r["pid"].as_u64() == Some(root))
                });
            if !valid {
                self.fresh_pi_loading.remove(&pane);
                continue;
            }
            let state = self
                .fresh_pi_loading
                .get_mut(&pane)
                .expect("pane was just checked");
            if state.root.is_none() {
                state.root = self
                    .live
                    .get(&state.address)
                    .and_then(|r| r["pid"].as_u64())
                    .filter(|pid| *pid > 0);
            }
            if state.timer {
                continue;
            }
            state.timer = true;
            let identity = state.identity.clone();
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(state) = this.fresh_pi_loading.get_mut(&pane) else {
                        return;
                    };
                    if !Rc::ptr_eq(&state.identity, &identity) {
                        return;
                    }
                    state.timer = false;
                    this.advance_fresh_pi_loading(&pane, window, cx);
                });
            })
            .detach();
        }
    }

    fn advance_fresh_pi_loading(
        &mut self,
        pane: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.fresh_pi_loading.get(pane) else {
            return;
        };
        let valid = state.generation == self.core_generation
            && self.pane_view_address(pane).as_deref() == Some(state.address.as_str())
            && self.pane_in_shown_tab(pane)
            && self.model.focused_pane().as_deref() == Some(pane)
            && state.focus.contains_focused(window, cx)
            && state.root.is_none_or(|root| {
                self.live
                    .get(&state.address)
                    .is_none_or(|r| r["pid"].as_u64() == Some(root))
            });
        if !valid || state.since.elapsed() >= crate::commands::LEGACY_PANE_VIEW_TIMEOUT {
            self.fresh_pi_loading.remove(pane);
            self.sync(window, cx);
            return;
        }
        let address = state.address.clone();
        let ready = state.root.is_some()
            && self.live.get(&address).is_some_and(|record| {
                self.gui_v2_unavailable(pane, &address, record, cx)
                    .is_none()
            });
        if ready {
            // Remove the intent before dispatch: an unconfirmed handoff is never retried.
            self.fresh_pi_loading.remove(pane);
            self.switch_pane_view(
                &json!({"pane":pane,"view":"gui-v2"}),
                true,
                None,
                window,
                cx,
            );
        }
        self.sync(window, cx);
    }

    pub(super) fn render_fresh_pi_loading(&self, pane: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.fresh_pi_loading.get(pane) else {
            return div().into_any_element();
        };
        let pane = pane.to_owned();
        let key_pane = pane.clone();
        let button = Button::new(SharedString::from(format!("fresh-pi-tui-{pane}")))
            .track_focus(&state.focus)
            .accessibility_label("Open in TUI")
            .min_h(ui_scale::length(28.))
            .px(ui_scale::length(8.))
            .rounded(ui_scale::length(4.))
            .border_1()
            .border_color(c("border").opacity(0.))
            .text_color(c("foreground"))
            .type_role("settings.help")
            .cursor_pointer()
            .hover(|s| s.bg(c("hover")))
            .focus(|s| s.border_color(c("ring")))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.cancel_fresh_pi_loading(&pane, window, cx)
            }))
            .child("Open in TUI");
        div()
            .size_full()
            .occlude()
            .bg(c("surface"))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_fresh_pi_loading(&key_pane, window, cx);
                    cx.stop_propagation();
                }
            }))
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
                            .child(format!(
                                "Opening GUI v2… {} s",
                                state.since.elapsed().as_secs()
                            )),
                    )
                    .child(button),
            )
            .into_any_element()
    }
}
