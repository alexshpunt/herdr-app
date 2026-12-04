//! WebView2 creation pumps Win32 messages, including GPUI's foreground work.
//! Run it between App updates, without an App or Browser RefCell borrow.
use super::{Browser, State};
use gpui::{App, Window};
use std::{rc::{Rc, Weak}, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{GetFocus, SetFocus},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetParent, IsChild,
            WM_LBUTTONDOWN, WM_MBUTTONDOWN,
            WM_NCDESTROY, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
        },
    },
};
use wry::WebViewExtWindows;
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
        let Some((url, link_pane, live)) = weak.upgrade().map(|state| {
            let state = state.borrow();
            (state.url.clone(), state.link_pane.clone(), state.live.as_ref().map(|live| (live.scheme.clone(), live.html.clone(), live.storage_key.clone(), live.messages.clone(), live.theme.clone())))
        }) else { return; };
        let mut context = wry::WebContext::new(Some(crate::mods::app_dir().join("browser")));
        let mut container = None;
        let built = parent.and_then(|parent| {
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
                Browser::builder(&url, &mut context, link_pane).build_as_child(&parent)?
            };
            // Wry gives the controller its own child container as parent.
            // Comparing the host's children before and after the build could
            // pick a different view if creation reentered the message pump.
            let mut hwnd = windows::Win32::Foundation::HWND::default();
            if unsafe { view.controller().ParentWindow(&mut hwnd) }.is_ok() && !hwnd.0.is_null() {
                container = Some(hwnd.0 as isize);
            }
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
        if matches!(built, Some(Ok(_))) {
            install_focus_handoff(container);
        }
        let mut context = Some(context);
        let host = cx.clone();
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
                    Ok(view) => {
                        browser.context = context.take();
                        browser.native = Some(view);
                        browser.hwnd = container;
                        if let Some(container) = container {
                            follow_native_focus(host, weak.clone(), container);
                        }
                    },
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
        if matches!(built, Some(Ok(_))) {
            remove_focus_handoff(container);
        }
        drop(built);
        drop(context);
        if let Some(state) = restart {
            let _ = cx.update(|window, app| create(&state, window, app));
        }
    }).detach();
}

// WebView2 can accept keyboard input in a child HWND without delivering a
// controller GotFocus callback. On Windows the OS owns that focus; observe it
// without asking WebView2 or GPUI to move it. Stop with the browser generation.
fn follow_native_focus(
    host: gpui::AsyncWindowContext,
    state: Weak<std::cell::RefCell<Browser>>,
    container: isize,
) {
    host.spawn(async move |host| {
        let mut previous: Option<String> = None;
        loop {
            let (visible, pane) = {
                let Some(state) = state.upgrade() else { break };
                let browser = state.borrow();
                if browser.hwnd != Some(container) { break; }
                let pane = browser.link_pane.lock().unwrap().clone();
                (browser.visible, pane)
            };
            let pane = pane.filter(|_| visible && native_has_focus(container as HWND));
            if let Some(pane) = pane.as_ref().filter(|pane| previous.as_ref() != Some(*pane))
                && host.update(|window, app| {
                    if let Some(root) = window.root::<crate::window::AppWindow>().flatten() {
                        root.update(app, |app, cx| app.follow_pane_focus(pane, cx));
                    }
                }).is_err()
            {
                break;
            }
            previous = pane;
            // Do not probe a hidden view's HWND. Slow down until it is drawn again.
            let delay = if visible { 65 } else { 350 };
            host.background_executor().timer(Duration::from_millis(delay)).await;
        }
    }).detach();
}

pub(super) fn native_has_focus(container: HWND) -> bool {
    unsafe {
        let host = GetParent(container);
        if host.is_null() || GetForegroundWindow() != host { return false; }
        let owns = |focus: HWND| focus == container || IsChild(container, focus) != 0;
        if owns(GetFocus()) { return true; }
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(0, &mut info) != 0 && info.hwndActive == host && owns(info.hwndFocus)
    }
}

fn install_focus_handoff(container: Option<isize>) {
    let Some(container) = container else { return };
    // This runs on the GPUI window thread. The container HWND identifies
    // this registration when a host has more than one inline page.
    unsafe {
        let host = GetParent(container as HWND);
        if !host.is_null() && SetWindowSubclass(host, Some(focus_proc), container as usize, 0) == 0 {
            tracing::warn!("WebView2 keyboard focus handoff unavailable");
        }
    }
}

fn remove_focus_handoff(container: Option<isize>) {
    let Some(container) = container else { return };
    unsafe {
        let host = GetParent(container as HWND);
        if !host.is_null() {
            RemoveWindowSubclass(host, Some(focus_proc), container as usize);
        }
    }
}

unsafe extern "system" fn focus_proc(
    host: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        // Clicks within WebView2 go to its child HWNDs, not here. For clicks
        // on the GPUI surface, restore OS focus before GPUI handles the click.
        WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN | WM_XBUTTONDOWN => {
            handoff_focus(host, id as HWND);
        }
        WM_NCDESTROY => unsafe { RemoveWindowSubclass(host, Some(focus_proc), id); },
        _ => {}
    }
    unsafe { DefSubclassProc(host, msg, wparam, lparam) }
}

fn handoff_focus(host: HWND, container: HWND) {
    // Don't activate a background window or take focus from any other child.
    unsafe {
        if host.is_null() || GetForegroundWindow() != host || GetParent(container) != host {
            return;
        }
        let focused = GetFocus();
        if focused == container || IsChild(container, focused) != 0 {
            SetFocus(host);
        }
    }
}

pub(super) fn return_focus(container: Option<isize>) {
    let Some(container) = container.map(|container| container as HWND) else { return };
    // Hiding or destroying a focused child can leave Herdr with no focused HWND.
    handoff_focus(unsafe { GetParent(container) }, container);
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
        remove_focus_handoff(container);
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
