//! Native pane actions and modal presentation of the recovery state machine.
use super::*;
use gpui::prelude::FluentBuilder as _;
use gpui_base::{Button, Dialog, FocusTrapElement as _, Popup, Tooltip};
use std::cell::Cell;

const MENU_WIDTH: f32 = 252.;
const MENU_ROW: f32 = 30.;
const TRIGGER_WIDTH: f32 = 28.;
const TRIGGER_INSET: f32 = 4.;
const POPUP_GAP: f32 = 4.;
const DIALOG_WIDTH: f32 = 432.;
const VIEWPORT_INSET: f32 = 16.;
const CARD_PADDING: f32 = 16.;
const CARD_GAP: f32 = 10.;
const CONTROL_GAP: f32 = 8.;
const RADIUS: f32 = 8.;
const CONTROL_RADIUS: f32 = 5.;
const RING_WIDTH: f32 = 2.;
const DANGER_HOVER_BLEND: f32 = 0.12;
const PANE_ACTIONS_LABEL: &str = "Pane actions";
const DOT_SIZE: f32 = 2.;
const DOT_STEP: f32 = 5.;

pub(in crate::window) enum Overlay {
    Menu(Menu),
    Dialog(RecoveryDialog),
}

pub(in crate::window) struct Menu {
    pane: String,
    address: String,
    previous: Option<WeakFocusHandle>,
    frame: FocusHandle,
    rows: [FocusHandle; 3],
    trigger: Rc<Cell<Bounds<Pixels>>>,
}

#[derive(Clone)]
pub(in crate::window) struct RecoveryDialog {
    pane: String,
    target: Target,
    previous: Option<WeakFocusHandle>,
    frame: FocusHandle,
    primary: FocusHandle,
    secondary: FocusHandle,
    retry: FocusHandle,
    since: Instant,
}

impl AppWindow {
    pub(in crate::window) fn rpc_modal_focus(&self) -> Option<&FocusHandle> {
        match &self.rpc_overlay {
            Some(Overlay::Dialog(dialog)) => Some(&dialog.frame),
            _ => None,
        }
    }

    pub(super) fn rpc_dialog_for(&self, pane: &str) -> bool {
        matches!(&self.rpc_overlay, Some(Overlay::Dialog(d)) if d.pane == pane)
    }
    pub(in crate::window) fn rpc_modal_tab(
        &self,
        reverse: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(Overlay::Dialog(dialog)) = &self.rpc_overlay else {
            return false;
        };
        // AppWindow is its own root, not gpui_base::Root. Cycle only the
        // controls in the current dialog so Tab never reaches the pane.
        let controls: &[&FocusHandle] =
            match self.rpc_recovery_stage(&dialog.pane, &dialog.target, cx) {
                Some(Stage::Confirm(_)) => &[&dialog.primary, &dialog.secondary],
                Some(Stage::Failed { .. }) if self.retry_rpc_reason(dialog, cx).is_some() => {
                    &[&dialog.secondary, &dialog.retry, &dialog.primary]
                }
                Some(Stage::Failed { .. }) => &[&dialog.secondary, &dialog.primary],
                _ => &[&dialog.frame],
            };
        cycle_focus(controls.iter().copied(), reverse, window, cx);
        true
    }

    pub(super) fn rpc_dialog_is(&self, frame: &FocusHandle) -> bool {
        self.rpc_modal_focus() == Some(frame)
    }

    pub(super) fn focus_rpc_dialog_default(&self, window: &mut Window, cx: &mut App) {
        if let Some(Overlay::Dialog(dialog)) = &self.rpc_overlay {
            dialog.primary.focus(window, cx);
        }
    }

    pub(super) fn open_rpc_dialog(
        &mut self,
        pane: &str,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A menu closes when its action opens a dialog. Restore to its trigger,
        // not to a now-unmounted menu row. A retry preserves the same origin.
        let previous = match self.rpc_overlay.take() {
            Some(Overlay::Menu(menu)) => menu.previous,
            Some(Overlay::Dialog(dialog)) => dialog.previous,
            None => window.focused(cx).map(|focus| focus.downgrade()),
        };
        let dialog = RecoveryDialog {
            pane: pane.to_owned(),
            target: target.clone(),
            previous,
            frame: cx.focus_handle(),
            primary: cx.focus_handle(),
            secondary: cx.focus_handle(),
            retry: cx.focus_handle(),
            since: Instant::now(),
        };
        dialog.primary.focus(window, cx);
        self.rpc_overlay = Some(Overlay::Dialog(dialog));
        cx.notify();
    }

    pub(super) fn close_rpc_overlay(
        &mut self,
        restore_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(overlay) = self.rpc_overlay.take() else {
            return;
        };
        let (pane, previous) = match overlay {
            Overlay::Menu(menu) => (menu.pane, menu.previous),
            Overlay::Dialog(dialog) => (dialog.pane, dialog.previous),
        };
        if restore_previous
            && self.pane_in_shown_tab(&pane)
            && let Some(focus) = previous.and_then(|focus| focus.upgrade())
        {
            focus.focus(window, cx);
        } else {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn prune_rpc_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stale = match &self.rpc_overlay {
            Some(Overlay::Menu(menu)) => {
                self.rpc_actions_address(&menu.pane).as_ref() != Some(&menu.address)
            }
            Some(Overlay::Dialog(dialog)) => {
                !self.pane_in_shown_tab(&dialog.pane)
                    || self
                        .rpc_recovery_stage(&dialog.pane, &dialog.target, cx)
                        .is_none()
            }
            None => false,
        };
        if stale {
            self.close_rpc_overlay(false, window, cx);
        }
    }

    fn dismiss_rpc_dialog(
        &mut self,
        expected: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Overlay::Dialog(dialog)) = &self.rpc_overlay else {
            return;
        };
        if &dialog.frame != expected {
            return;
        }
        match self.rpc_recovery_stage(&dialog.pane, &dialog.target, cx) {
            Some(Stage::Confirm(reason)) => {
                let reason = *reason;
                if let Some(entry) = self.rpc_recovery.get_mut(&dialog.pane) {
                    entry.stage = Stage::Available(reason);
                }
            }
            Some(Stage::Forcing { .. }) => return,
            _ => {}
        }
        self.close_rpc_overlay(true, window, cx);
    }

    pub(super) fn reopen_rpc_failure(
        &mut self,
        pane: &str,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_in_shown_tab(pane)
            && self.rpc_modal_focus().is_none()
            && !self.overlays.iter().any(|o| o.kind.modal_keys())
            && matches!(
                self.rpc_recovery_stage(pane, target, cx),
                Some(Stage::Failed { .. })
            )
        {
            self.open_rpc_dialog(pane, target, window, cx);
        }
    }

    fn rpc_actions_address(&self, pane: &str) -> Option<String> {
        if !self.pane_in_shown_tab(pane) {
            return None;
        }
        let address = self.pane_view_address(pane)?;
        let record = self.live.get(&address)?;
        (crate::agents::rpc_pane(record).is_some()
            || (self.view_mod("stereo-view").is_some()
                && self.pane_view_mode(pane) == "tui"
                && crate::agents::current_pi(record)
                && record["keep"] == true
                && crate::agents::pi_label(record)
                    .is_some_and(|pi| pi["pid"] == record["pid"] && pi["rpcCapable"] == 1)))
        .then_some(address)
    }

    fn toggle_rpc_menu(
        &mut self,
        pane: &str,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rpc_modal_focus().is_some()
            || self.overlays.iter().any(|o| o.kind.modal_keys())
            || self.rpc_actions_address(pane).as_deref() != Some(address)
        {
            return;
        }
        if matches!(&self.rpc_overlay, Some(Overlay::Menu(menu)) if menu.pane == pane) {
            self.close_rpc_overlay(true, window, cx);
            return;
        }
        let menu = Menu {
            pane: pane.to_owned(),
            address: address.to_owned(),
            previous: window.focused(cx).map(|focus| focus.downgrade()),
            frame: cx.focus_handle(),
            rows: std::array::from_fn(|_| cx.focus_handle()),
            trigger: Rc::new(Cell::new(Bounds::default())),
        };
        if self.rpc_recovery_target(pane).is_some() {
            &menu.rows[0]
        } else {
            &menu.rows[1]
        }
        .focus(window, cx);
        self.rpc_overlay = Some(Overlay::Menu(menu));
        cx.notify();
    }

    fn rpc_menu_is(&self, frame: &FocusHandle) -> bool {
        matches!(&self.rpc_overlay, Some(Overlay::Menu(menu)) if &menu.frame == frame)
    }

    pub(in crate::window) fn render_rpc_actions(
        &self,
        pane: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let address = self.rpc_actions_address(pane)?;
        let menu = match &self.rpc_overlay {
            Some(Overlay::Menu(menu)) if menu.pane == pane && menu.address == address => Some(menu),
            _ => None,
        };
        let pane = pane.to_owned();
        let id = ElementId::Name(format!("rpc-actions-{pane}").into());
        let trigger = Button::new(id.clone())
            .w(ui_scale::length(TRIGGER_WIDTH))
            .h_full()
            .rounded(ui_scale::length(CONTROL_RADIUS))
            .border(ui_scale::length(RING_WIDTH))
            .border_color(c("foreground").opacity(0.))
            .cursor_pointer()
            .hover(|s| s.bg(c("hover")))
            .focus(|s| s.border_color(c("ring")))
            .selected(menu.is_some())
            .styles(|s| s.selected(|s| s.bg(c("selected"))))
            .accessibility_label(PANE_ACTIONS_LABEL)
            .aria_expanded(menu.is_some())
            .when(menu.is_none(), |button| {
                button
                    .tooltip_content_key(PANE_ACTIONS_LABEL)
                    .tooltip(|_, cx| cx.new(|_| PaneActionsTooltip).into())
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_rpc_menu(&pane, &address, window, cx)
            }))
            .child(
                div()
                    .flex()
                    .gap(ui_scale::length(DOT_STEP - DOT_SIZE))
                    .children((0..3).map(|_| {
                        div()
                            .size(ui_scale::length(DOT_SIZE))
                            .rounded_full()
                            .bg(c("foreground"))
                    })),
            );
        let popup = Popup::new((id, "popup"), trigger)
            .anchor(Anchor::TopRight)
            .offset(ui_scale::length(POPUP_GAP))
            .h_full();
        let popup = if let Some(menu) = menu {
            let trigger = menu.trigger.clone();
            popup
                .on_position(move |_, bounds| trigger.set(bounds))
                .content(self.render_rpc_menu(menu, cx))
        } else {
            popup
        };
        Some(
            div()
                .flex_none()
                .h_full()
                .px(ui_scale::length(TRIGGER_INSET))
                .child(popup)
                .into_any_element(),
        )
    }

    fn render_rpc_menu(&self, menu: &Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let target = self.rpc_recovery_target(&menu.pane);
        let reload = target.is_some();
        let failed = target.as_ref().is_some_and(|target| {
            matches!(
                self.rpc_recovery_stage(&menu.pane, target, cx),
                Some(Stage::Failed { .. })
            )
        });
        let force = failed
            || target
                .as_ref()
                .is_some_and(|target| self.rpc_recovery_reason(&menu.pane, target, cx).is_some());
        let disabled_reason = if reload {
            "View is healthy"
        } else {
            "Already in TUI"
        };
        let row_focus: Vec<_> = menu
            .rows
            .iter()
            .zip([reload, true, force])
            .filter_map(|(focus, enabled)| enabled.then(|| focus.clone()))
            .collect();
        let [
            reload_frame,
            copy_frame,
            force_frame,
            keys_frame,
            outside_frame,
        ] = std::array::from_fn(|_| menu.frame.clone());
        let (reload_pane, force_pane) = (menu.pane.clone(), menu.pane.clone());
        let (address, trigger) = (menu.address.clone(), menu.trigger.clone());
        let reload_target = target.clone();
        div()
            .id("rpc-pane-menu")
            .role(Role::Menu)
            .aria_label("Pane actions menu")
            .track_focus(&menu.frame)
            .focus_trap("rpc-pane-menu", &menu.frame)
            .w(ui_scale::length(MENU_WIDTH))
            .p(ui_scale::length(POPUP_GAP))
            .flex()
            .flex_col()
            .bg(c("popover"))
            .rounded(ui_scale::length(RADIUS))
            .border_1()
            .border_color(c("border"))
            .shadow_lg()
            .on_mouse_down_out(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.rpc_menu_is(&outside_frame) && !trigger.get().contains(&event.position)
                    {
                        this.close_rpc_overlay(true, window, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if !this.rpc_menu_is(&keys_frame) {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => this.close_rpc_overlay(true, window, cx),
                    "up" | "down" | "tab" => {
                        let reverse = event.keystroke.key == "up"
                            || (event.keystroke.key == "tab" && event.keystroke.modifiers.shift);
                        cycle_focus(row_focus.iter(), reverse, window, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                menu_row(
                    "rpc-reload-view",
                    "Reload Stereo View",
                    !reload,
                    false,
                    &menu.rows[0],
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.rpc_menu_is(&reload_frame)
                        && let Some(target) = &reload_target
                        && this.rpc_recovery_current(&reload_pane, target)
                    {
                        this.close_rpc_overlay(true, window, cx);
                        this.reload_rpc_view(&reload_pane, window, cx);
                    }
                })),
            )
            .child(
                menu_row(
                    "rpc-copy-address",
                    "Copy pane address",
                    false,
                    false,
                    &menu.rows[1],
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.rpc_menu_is(&copy_frame) {
                        cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                        this.close_rpc_overlay(true, window, cx);
                    }
                })),
            )
            .child(
                div()
                    .h(ui_scale::length(1.))
                    .bg(c("border"))
                    .my(ui_scale::length(POPUP_GAP)),
            )
            .child(
                menu_row("rpc-offer-force", "Force TUI…", !force, true, &menu.rows[2])
                    .when(!force, |row| {
                        row.aria_description(disabled_reason)
                            .child(div().text_size(Text::Caption.size()).child(disabled_reason))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.rpc_menu_is(&force_frame)
                            && let Some(target) = &target
                        {
                            if failed {
                                this.reopen_rpc_failure(&force_pane, target, window, cx);
                            } else {
                                this.offer_rpc_tui(&force_pane, target, window, cx);
                            }
                        }
                    })),
            )
    }

    fn retry_rpc_reason(&self, dialog: &RecoveryDialog, cx: &App) -> Option<&'static str> {
        if !self.pane_in_shown_tab(&dialog.pane)
            || !self.rpc_recovery_current(&dialog.pane, &dialog.target)
        {
            return None;
        }
        let entry = self.rpc_recovery.get(&dialog.pane)?;
        match &entry.stage {
            Stage::Failed { reason, error, .. } if error.can_retry() => {
                if self.rpc_renderer_failed(&dialog.pane, cx) {
                    Some(NO_RENDERER)
                } else {
                    (entry.renderer == self.rpc_renderer(&dialog.pane, cx)).then_some(*reason)
                }
            }
            _ => None,
        }
    }

    fn rpc_dialog_action(
        &mut self,
        dialog: &RecoveryDialog,
        action: DialogAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.rpc_dialog_is(&dialog.frame) {
            return;
        }
        match action {
            DialogAction::Dismiss => self.dismiss_rpc_dialog(&dialog.frame, window, cx),
            DialogAction::Secondary => {
                match self.rpc_recovery_stage(&dialog.pane, &dialog.target, cx) {
                    Some(Stage::Confirm(_)) => self.confirm_rpc_tui(
                        &dialog.pane,
                        &dialog.target,
                        &dialog.frame,
                        window,
                        cx,
                    ),
                    Some(Stage::Failed { error, .. }) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(error.message().to_owned()))
                    }
                    _ => {}
                }
            }
            DialogAction::Retry => {
                if let Some(reason) = self.retry_rpc_reason(dialog, cx) {
                    self.arm_rpc_confirmation(&dialog.pane, &dialog.target, reason, window, cx);
                }
            }
        }
    }

    pub(in crate::window) fn render_rpc_dialog(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(Overlay::Dialog(dialog)) = &self.rpc_overlay else {
            return None;
        };
        let stage = self.rpc_recovery_stage(&dialog.pane, &dialog.target, cx)?;
        let body = div().text_size(Text::Body.size()).text_color(c("muted"));
        let actions = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(ui_scale::length(CONTROL_GAP));
        let press = |action| {
            let dialog = dialog.clone();
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.rpc_dialog_action(&dialog, action, window, cx)
            })
        };
        let (title, danger, content) = match stage {
            Stage::Confirm(reason) => (
                "Force Pi back to TUI?",
                false,
                div()
                    .flex()
                    .flex_col()
                    .gap(ui_scale::length(CARD_GAP))
                    .child(
                        div()
                            .text_size(Text::Body.size())
                            .text_color(c("muted"))
                            .child(format!("{reason}.")),
                    )
                    .child(
                        body.flex()
                            .flex_col()
                            .gap(ui_scale::length(POPUP_GAP))
                            .child("Force TUI discards any unsent draft and pending attachments.")
                            .child("It interrupts any running turn."),
                    )
                    .child(div().text_size(Text::Body.size()).child(
                        "Pi reopens the same saved session in this pane. Saved history is kept.",
                    ))
                    .child(
                        actions
                            .child(
                                dialog_button("rpc-force-cancel", "Cancel", false)
                                    .track_focus(&dialog.primary)
                                    .on_click(press(DialogAction::Dismiss)),
                            )
                            .child(
                                dialog_button("rpc-force-confirm", "Force TUI", true)
                                    .track_focus(&dialog.secondary)
                                    .on_click(press(DialogAction::Secondary)),
                            ),
                    ),
            ),
            Stage::Forcing { .. } => {
                (
                    "Returning to TUI…",
                    false,
                    div()
                        .flex()
                        .flex_col()
                        .gap(ui_scale::length(CARD_GAP))
                        .child(body.child("Waiting for Pi to confirm the switch."))
                        .child(actions.child(
                            dialog_button("rpc-force-cancel", "Cancel", false).disabled(true),
                        )),
                )
            }
            Stage::Failed { error, .. } => {
                let retry = self.retry_rpc_reason(dialog, cx).is_some();
                let why = if error.can_retry() {
                    "The pane or its view changed. Check it before starting a new recovery."
                } else {
                    "Retry is unavailable while the first switch may still take effect."
                };
                (
                    "Force TUI failed",
                    true,
                    div()
                        .flex()
                        .flex_col()
                        .gap(ui_scale::length(CARD_GAP))
                        .child(body.child(error.message()))
                        .when(!retry, |d| {
                            d.child(
                                div()
                                    .text_size(Text::Secondary.size())
                                    .text_color(c("muted"))
                                    .child(why),
                            )
                        })
                        .child(
                            actions
                                .child(
                                    dialog_button("rpc-copy-details", "Copy details", false)
                                        .track_focus(&dialog.secondary)
                                        .on_click(press(DialogAction::Secondary)),
                                )
                                .child(
                                    dialog_button("rpc-force-retry", "Try again…", false)
                                        .track_focus(&dialog.retry)
                                        .disabled(!retry)
                                        .on_click(press(DialogAction::Retry)),
                                )
                                .child(
                                    dialog_button("rpc-force-close", "Close", false)
                                        .track_focus(&dialog.primary)
                                        .on_click(press(DialogAction::Dismiss)),
                                ),
                        ),
                )
            }
            _ => return None,
        };
        let heading = div()
            .flex()
            .items_center()
            .gap(ui_scale::length(CONTROL_GAP))
            .text_size(Text::Title.size())
            .font_weight(Text::Title.weight())
            .text_color(c(if danger { "blocked" } else { "foreground" }))
            .when(matches!(stage, Stage::Forcing { .. }), |d| {
                d.child(waiting_spinner(dialog.since))
            })
            .child(title);
        let inset = ui_scale::length(VIEWPORT_INSET);
        let popup = div()
            .id("rpc-force-dialog")
            .occlude()
            .overflow_y_scroll()
            .w(ui_scale::length(DIALOG_WIDTH).min((viewport.width - inset * 2.).max(px(0.))))
            .max_h((viewport.height - inset * 2.).max(px(0.)))
            .p(ui_scale::length(CARD_PADDING))
            .flex()
            .flex_col()
            .gap(ui_scale::length(CARD_GAP))
            .bg(c("popover"))
            .border_1()
            .border_color(c("border"))
            .rounded(ui_scale::length(RADIUS))
            .shadow_lg()
            .child(heading)
            .child(content);
        let (enter, escape) = (dialog.clone(), dialog.frame.clone());
        let (on_enter, on_escape) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(
            Dialog::new(cx)
                .focus_handle(dialog.frame.clone())
                .accessibility_label(title)
                .close_on_backdrop_press(false)
                .backdrop(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(black().opacity(0.42))
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(crate::browser::cover()),
                )
                .on_ok(move |_, window, cx| {
                    let action = if enter.secondary.is_focused(window) {
                        DialogAction::Secondary
                    } else if enter.retry.is_focused(window) {
                        DialogAction::Retry
                    } else {
                        DialogAction::Dismiss
                    };
                    let _ = on_enter.update(cx, |this, cx| {
                        this.rpc_dialog_action(&enter, action, window, cx)
                    });
                    false
                })
                .on_cancel(move |_, window, cx| {
                    let _ = on_escape
                        .update(cx, |this, cx| this.dismiss_rpc_dialog(&escape, window, cx));
                    false
                })
                .popup(popup)
                .into_any_element(),
        )
    }
}

#[derive(Clone, Copy)]
enum DialogAction {
    Dismiss,
    Secondary,
    Retry,
}

fn cycle_focus<'a>(
    mut handles: impl ExactSizeIterator<Item = &'a FocusHandle> + Clone,
    reverse: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let count = handles.len();
    let focused = handles.clone().position(|handle| handle.is_focused(window));
    let next = if reverse {
        focused.map_or(count - 1, |i| (i + count - 1) % count)
    } else {
        focused.map_or(0, |i| (i + 1) % count)
    };
    handles
        .nth(next)
        .expect("nonempty focus cycle")
        .focus(window, cx);
}

fn menu_row(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    danger: bool,
    focus: &FocusHandle,
) -> Button {
    Button::new(id)
        .role(Role::MenuItem)
        .track_focus(focus)
        .accessibility_label(label)
        .disabled(disabled)
        .w_full()
        .min_h(ui_scale::length(MENU_ROW))
        .justify_between()
        .px(ui_scale::length(CONTROL_GAP))
        .border(ui_scale::length(RING_WIDTH))
        .border_color(c("foreground").opacity(0.))
        .rounded(ui_scale::length(CONTROL_RADIUS))
        .text_size(Text::Secondary.size())
        .text_color(c(if disabled {
            "muted"
        } else if danger {
            "blocked"
        } else {
            "foreground"
        }))
        .when(!disabled, |button| button.cursor_pointer())
        .hover(|s| s.bg(c("hover")))
        .focus(|s| s.bg(c("hover")).border_color(c("ring")))
        .child(label)
}

struct PaneActionsTooltip;

impl Render for PaneActionsTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Tooltip::new("rpc-pane-actions-tooltip")
            .m(ui_scale::length(POPUP_GAP))
            .px(ui_scale::length(CONTROL_GAP))
            .py(ui_scale::length(POPUP_GAP))
            .rounded(ui_scale::length(CONTROL_RADIUS))
            .bg(c("popover"))
            .border_1()
            .border_color(c("border"))
            .font_family(settings::get().ui_font_family.clone())
            .text_size(Text::Secondary.size())
            .text_color(c("foreground"))
            .child(PANE_ACTIONS_LABEL)
    }
}

fn dialog_button(id: &'static str, label: &'static str, danger: bool) -> Button {
    let fill = c(if danger { "blocked" } else { "raised" });
    let hover = if danger {
        fill.blend(c("foreground").opacity(DANGER_HOVER_BLEND))
    } else {
        c("hover")
    };
    Button::new(id)
        .cursor_pointer()
        .accessibility_label(label)
        .min_h(ui_scale::length(MENU_ROW))
        .px(ui_scale::length(CARD_GAP))
        .py(ui_scale::length(POPUP_GAP))
        .rounded(ui_scale::length(CONTROL_RADIUS))
        .border(ui_scale::length(RING_WIDTH))
        .border_color(c(if danger { "blocked" } else { "border" }))
        .bg(fill)
        .text_size(Text::Secondary.size())
        .text_color(c(if danger { "background" } else { "foreground" }))
        .hover(move |s| s.bg(hover))
        .focus(move |s| {
            if danger {
                // Paint the ring against the popup, not over the red fill.
                s.shadow(vec![
                    BoxShadow::new(px(0.), px(0.), c("accent"))
                        .spread_radius(ui_scale::length(RING_WIDTH)),
                ])
            } else {
                s.border_color(c("accent"))
            }
        })
        .styles(|s| s.disabled(|s| s.text_color(c("muted")).cursor_default()))
        .child(label)
}

fn waiting_spinner(since: Instant) -> impl IntoElement {
    let diameter = ui_scale::length(14.);
    let dot = ui_scale::length(DOT_SIZE);
    let color = c("accent");
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let current = (since.elapsed().as_millis() / 90 % 8) as usize;
            let center = bounds.center();
            for index in 0..8 {
                let angle = std::f32::consts::TAU * index as f32 / 8.;
                let half_dot = dot * 0.5;
                let radius = (diameter - dot) * 0.5;
                let offset = point(
                    radius * angle.cos() - half_dot,
                    radius * angle.sin() - half_dot,
                );
                let opacity = 1. - ((current + 8 - index) % 8) as f32 * 0.1;
                window.paint_quad(quad(
                    Bounds::new(center + offset, size(dot, dot)),
                    half_dot,
                    color.opacity(opacity),
                    px(0.),
                    black().opacity(0.),
                    BorderStyle::Solid,
                ));
            }
            window.request_animation_frame();
        },
    )
    .size(diameter)
    .flex_none()
}
