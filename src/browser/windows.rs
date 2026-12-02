//! WebView2 creation pumps Win32 messages, including GPUI's foreground work.
//! Run it between App updates, without an App or Browser RefCell borrow.
use super::{Browser, State};
use gpui::{App, Window};
use std::rc::Rc;
use wry::raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};

pub(super) fn create(state: &State, window: &Window, cx: &App) {
    {
        let mut browser = state.borrow_mut();
        if browser.native.is_some() || browser.error.is_some() || browser.creating || browser.live.as_ref().is_some_and(|live| !live.enabled) {
            return;
        }
        browser.creating = true;
    }
    let generation = state.borrow().live.as_ref().map(|live| live.generation);
    let weak = Rc::downgrade(state);
    window.spawn(cx, async move |cx| {
        // Acquire the HWND from a still-open window in this poll. Release the
        // App borrow BEFORE calling Wry: even its synchronous build pumps work.
        let Ok(parent) = cx.update(|window, _| parent(window)) else {
            if let Some(state) = weak.upgrade() { state.borrow_mut().creating = false; }
            return;
        };
        let Some((url, live)) = weak.upgrade().map(|state| {
            let state = state.borrow();
            (state.url.clone(), state.live.as_ref().map(|live| (live.scheme.clone(), live.html.clone(), live.storage_key.clone(), live.messages.clone(), live.theme.clone())))
        }) else { return; };
        let mut context = wry::WebContext::new(Some(crate::mods::app_dir().join("browser")));
        let mut container = None;
        let built = parent.and_then(|parent| {
            let host = parent.0.hwnd.get() as windows_sys::Win32::Foundation::HWND;
            let before = super::win32::children_of_class(host, "WRY_WEBVIEW");
            let view = if let Some((scheme, html, key, messages, live_theme)) = live {
                let origin = super::live_protocol::webview_origin(&scheme);
                let document = super::live_protocol::document_url(&origin);
                let saved = crate::mods::shared(&key).unwrap_or(serde_json::Value::Null);
                let callback_cx = cx.clone();
                let callback_state = weak.clone();
                let theme = super::live_theme::Snapshot::current();
                let view = super::live_protocol::builder(&mut context, scheme, html, saved, &theme, move |message| {
                    let Some(generation) = generation else { return };
                    if !super::enqueue_live_message(&mut messages.borrow_mut(), generation, message) { return; }
                    let state = callback_state.clone();
                    callback_cx.spawn(async move |cx| {
                        if let Some(state) = state.upgrade() {
                            let _ = cx.update(|window, app| super::drain_live_messages(&state, window, app));
                        }
                    }).detach();
                }).build_as_child(&parent)?;
                super::network::install(&view, origin)
                    .map_err(|error| wry::Error::WebView2Error(error.into()))?;
                if let Some(generation) = generation {
                    if let Err(error) = super::live_link::install(
                        &view,
                        super::live_link::Source::new(weak.clone(), generation),
                        cx.clone(),
                    ) {
                        // Link opening is optional. The network filter above is not.
                        tracing::warn!(%error, "live page link menu unavailable");
                    }
                }
                if let Err(error) = live_theme.install(&view, theme, cx.clone()) {
                    tracing::warn!(%error, "live page theme updates unavailable");
                }
                view.load_url(&document)?;
                view
            } else {
                Browser::builder(&url, &mut context).build_as_child(&parent)?
            };
            // Wry's own container window: overlays are cut out of it.
            container = super::win32::children_of_class(host, "WRY_WEBVIEW").into_iter().find(|h| !before.contains(h)).map(|h| h as isize);
            Ok(view)
        });
        // The pane may have gone away or navigated while the build pumped
        // messages. Never keep its state borrowed across native calls either.
        let Some((latest_url, bounds)) = weak.upgrade().map(|state| {
            let browser = state.borrow();
            (browser.url.clone(), browser.bounds)
        }) else { return; };
        let mut built = Some(built.and_then(|view| {
            if let Some(bounds) = bounds { view.set_bounds(bounds)?; }
            view.set_visible(false)?;
            if latest_url != url { view.load_url(&latest_url)?; }
            Ok(view)
        }));
        let mut context = Some(context);
        let _ = cx.update(|window, _| {
            if let Some(state) = weak.upgrade() {
                let mut browser = state.borrow_mut();
                if generation != browser.live.as_ref().map(|live| live.generation) {
                    browser.creating = false;
                    window.refresh();
                    return;
                }
                debug_assert!(browser.native.is_none());
                match built.take().unwrap() {
                    Ok(view) => { browser.context = context.take(); browser.native = Some(view); browser.hwnd = container; },
                    Err(error) => {
                        browser.error = Some(error.to_string());
                        if browser.live.is_some() { crate::mods::request(crate::mods::Request::Refresh); }
                    },
                }
                window.refresh();
            }
        });
        let restart = weak.upgrade().filter(|state| {
            let mut state = state.borrow_mut();
            state.creating = false;
            state.native.is_none() && state.error.is_none() && state.live.as_ref().is_some_and(|live| live.enabled && Some(live.generation) != generation)
        });
        // Teardown can reenter GPUI, so drop the view and then its context
        // outside the App update if creation was superseded or the window closed.
        drop(built);
        drop(context);
        if let Some(state) = restart {
            let _ = cx.update(|window, app| create(&state, window, app));
        }
    }).detach();
}

pub(super) fn return_focus(container: Option<isize>) {
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::{
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::{GetForegroundWindow, GetParent, IsChild},
        },
    };
    let Some(container) = container else { return };
    let container = container as HWND;
    // Hiding or destroying WebView2 while it owns focus can leave the active
    // Herdr window with no focused HWND. Leave focus alone if it moved away.
    unsafe {
        let host = GetParent(container);
        if host.is_null() || GetForegroundWindow() != host {
            return;
        }
        let focused = GetFocus();
        if focused == container || IsChild(container, focused) != 0 {
            SetFocus(host);
        }
    }
}

pub(super) fn close(
    host: &gpui::AsyncWindowContext,
    container: Option<isize>,
    view: wry::WebView,
    context: Option<wry::WebContext>,
    repaint: bool,
) {
    // Like creation, native teardown can dispatch messages back to GPUI.
    host.spawn(async move |host| {
        return_focus(container);
        drop(view);
        drop(context);
        if repaint {
            let _ = host.update(|window, _| request_present_after_hide(window));
        }
    }).detach();
}

thread_local! {
    static PENDING_REFRESHES: std::cell::RefCell<std::collections::HashSet<gpui::WindowId>> = Default::default();
}

struct PendingRefresh(gpui::WindowId);

impl Drop for PendingRefresh {
    fn drop(&mut self) {
        // A window can close before its next frame runs.
        let _ = PENDING_REFRESHES.try_with(|pending| pending.borrow_mut().remove(&self.0));
    }
}

pub(super) fn request_present_after_hide(window: &Window) {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *DISABLED.get_or_init(|| std::env::var("HERDR_DISABLE_WEBVIEW_REPRESENT").as_deref() == Ok("1")) {
        return;
    }

    let id = window.window_handle().window_id();
    if !PENDING_REFRESHES.with_borrow_mut(|pending| pending.insert(id)) {
        return;
    }
    let pending = PendingRefresh(id);
    // A native child can disappear after the parent has drawn. Queue a full
    // frame once per window, even if the terminal underneath is idle.
    window.on_next_frame(move |window, _| {
        drop(pending);
        tracing::debug!(?id, "requesting an extra full frame after WebView2 hide");
        window.refresh();
    });
}

fn parent(window: &Window) -> anyhow::Result<Parent> {
    match HasWindowHandle::window_handle(window)?.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(Parent(handle)),
        _ => Err(wry::Error::UnsupportedWindowHandle.into()),
    }
}

struct Parent(Win32WindowHandle);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: read from the open GPUI window in the same foreground poll
        // in which Wry creates its child, before any message-pumping wait.
        // Win32 validates HWNDs on use: closing the parent during a wait
        // destroys its child and makes later creation calls fail.
        Ok(unsafe { WindowHandle::borrow_raw(self.0.into()) })
    }
}
