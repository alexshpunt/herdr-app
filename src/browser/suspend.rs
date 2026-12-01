//! WebView2 lifetime transitions for live pages. Native calls are queued on the
//! foreground executor, after the current GPUI update and Browser borrow end.
use std::{cell::Cell, rc::Rc};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2, ICoreWebView2_3, ICoreWebView2_19,
    },
    TrySuspendCompletedHandler,
};
use windows_core::Interface;

pub(super) struct Suspension {
    visible: Cell<bool>,
    requested: Cell<Option<bool>>,
    pending: Cell<bool>,
    alive: Cell<bool>,
}

impl Suspension {
    pub(super) fn new() -> Rc<Self> {
        Rc::new(Self {
            visible: Cell::new(false),
            requested: Cell::new(None),
            pending: Cell::new(false),
            alive: Cell::new(true),
        })
    }

    pub(super) fn is_active(&self) -> bool {
        self.alive.get() && self.visible.get()
    }

    pub(super) fn invalidate(&self) {
        self.alive.set(false);
    }
}

pub(super) fn visibility(
    executor: &gpui::ForegroundExecutor,
    view: ICoreWebView2,
    state: Rc<Suspension>,
    visible: bool,
) {
    state.visible.set(visible);
    if state.requested.replace(Some(visible)) == Some(visible) {
        return;
    }
    executor
        .spawn(async move {
            if !state.alive.get() {
                return;
            }
            let visible = state.visible.get();
            if let Ok(memory) = view.cast::<ICoreWebView2_19>() {
                let level = if visible {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                };
                // SAFETY: the WebView2 object is used on its owning foreground thread.
                if let Err(error) = unsafe { memory.SetMemoryUsageTargetLevel(level) } {
                    tracing::warn!("live page memory target failed: {error}");
                }
            }
            let Ok(suspend) = view.cast::<ICoreWebView2_3>() else {
                return;
            };
            if visible {
                // SAFETY: the controller is alive and this is its owning thread.
                if let Err(error) = unsafe { suspend.Resume() } {
                    tracing::warn!("live page resume failed: {error}");
                }
            } else if !state.pending.replace(true) {
                let completed_state = state.clone();
                let completed_view = suspend.clone();
                let callback =
                    TrySuspendCompletedHandler::create(Box::new(move |result, suspended| {
                        completed_state.pending.set(false);
                        if let Err(error) = result {
                            tracing::warn!("live page suspend failed: {error}");
                        } else if !suspended {
                            tracing::debug!("live page could not suspend");
                        }
                        // A show can race an in-flight TrySuspend. Resume after its
                        // completion as well, or a now-visible page can stay frozen.
                        if completed_state.alive.get() && completed_state.visible.get() {
                            // SAFETY: WebView2 invokes completion on the owning thread.
                            if let Err(error) = unsafe { completed_view.Resume() } {
                                tracing::warn!("live page resume after suspend failed: {error}");
                            }
                        }
                        Ok(())
                    }));
                // SAFETY: the view is invisible and belongs to this foreground thread.
                if let Err(error) = unsafe { suspend.TrySuspend(&callback) } {
                    state.pending.set(false);
                    tracing::warn!("live page suspend request failed: {error}");
                }
            }
        })
        .detach();
}
